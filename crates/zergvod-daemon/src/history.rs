//! The last ten minutes of footage on disk. A kill shows up on the public killboard minutes later,
//! when it has long left the replay memory. Runs only while automatic clips are on.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;

use bytes::Bytes;
use tracing::warn;
use zergvod_core::{
    AudioTrackConfig, BitstreamFormat, EncodedPacket, MarkerKind, MediaKind, ReplaySnapshot,
    TimelineMarker, VideoTrackConfig,
};

use crate::saving::{
    free_disk_bytes, save_clip, ClipJob, Extras, RunningSave, SaveReply, SessionInfo,
};

const KEEP_MS: i64 = 600_000;
const SEGMENT_US: i64 = 10_000_000;
const MAX_UNWRITTEN_BYTES: usize = 64 * 1024 * 1024;
const TOO_LONG_AGO: &str = "That moment is too long ago to save";

/// The formats and the clock of one capture session.
pub(crate) struct Footage {
    pub vcfg: VideoTrackConfig,
    pub acfgs: Vec<AudioTrackConfig>,
    pub info: SessionInfo,
}

pub(crate) struct PastClip {
    pub from_unix_ms: i64,
    pub to_unix_ms: i64,
    pub path: PathBuf,
    pub marker: Option<(i64, String)>,
    pub activity: Option<String>,
    pub save: RunningSave,
    pub reply: SaveReply,
}

enum Message {
    Footage(Arc<Footage>),
    Packet(EncodedPacket),
    Marker(i64, TimelineMarker),
    Save(PastClip),
    Stop,
}

pub(crate) struct History {
    tx: mpsc::Sender<Message>,
    unwritten: Arc<AtomicUsize>,
    thread: Option<thread::JoinHandle<()>>,
}

impl History {
    pub(crate) fn start(dir: PathBuf, min_free_bytes: u64) -> std::io::Result<Self> {
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        let (tx, rx) = mpsc::channel();
        let unwritten: Arc<AtomicUsize> = Arc::default();
        let store = Store {
            dir,
            min_free_bytes,
            footage: None,
            segments: VecDeque::new(),
            file: None,
            markers: VecDeque::new(),
            next_number: 0,
        };
        let counter = Arc::clone(&unwritten);
        let thread = thread::Builder::new()
            .name("zergvod-history".into())
            .spawn(move || store.run(&rx, &counter))?;
        Ok(Self {
            tx,
            unwritten,
            thread: Some(thread),
        })
    }

    pub(crate) fn feed(&self, footage: Footage) -> Feed {
        Feed {
            tx: self.tx.clone(),
            unwritten: Arc::clone(&self.unwritten),
            footage: Arc::new(footage),
            running: false,
        }
    }

    pub(crate) fn save(&self, clip: PastClip) {
        if let Err(mpsc::SendError(Message::Save(clip))) = self.tx.send(Message::Save(clip)) {
            clip.save.done(Err(TOO_LONG_AGO.into()), Some(clip.reply));
        }
    }
}

impl Drop for History {
    fn drop(&mut self) {
        let _ = self.tx.send(Message::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The end of a capture session that puts packets into the history.
pub(crate) struct Feed {
    tx: mpsc::Sender<Message>,
    unwritten: Arc<AtomicUsize>,
    footage: Arc<Footage>,
    running: bool,
}

impl Feed {
    /// False once the history was switched off.
    pub(crate) fn push(&mut self, packet: &EncodedPacket) -> bool {
        if !self.running {
            let behind = self.unwritten.load(Ordering::Relaxed) > MAX_UNWRITTEN_BYTES / 2;
            if behind || !packet.is_video_keyframe() {
                return true;
            }
            self.running = true;
            let _ = self.tx.send(Message::Footage(Arc::clone(&self.footage)));
        }
        let len = packet.data.len();
        if self.unwritten.fetch_add(len, Ordering::Relaxed) > MAX_UNWRITTEN_BYTES {
            // The drive is too slow. Leaves a hole and goes on at a later keyframe.
            self.unwritten.fetch_sub(len, Ordering::Relaxed);
            self.running = false;
            return true;
        }
        self.tx.send(Message::Packet(packet.clone())).is_ok()
    }

    pub(crate) fn mark(&self, pts_us: i64, marker: TimelineMarker) {
        let at = self.footage.info.unix_ms_at(pts_us);
        let _ = self.tx.send(Message::Marker(at, marker));
    }
}

/// Some seconds of footage in one file, beginning with a keyframe.
struct Segment {
    path: PathBuf,
    footage: Arc<Footage>,
    first_us: i64,
    last_us: i64,
}

impl Segment {
    fn unix_ms(&self) -> (i64, i64) {
        let info = &self.footage.info;
        (
            info.unix_ms_at(self.first_us),
            info.unix_ms_at(self.last_us),
        )
    }
}

struct Store {
    dir: PathBuf,
    min_free_bytes: u64,
    footage: Option<Arc<Footage>>,
    segments: VecDeque<Segment>,
    /// The file of the last segment.
    file: Option<BufWriter<File>>,
    markers: VecDeque<(i64, TimelineMarker)>,
    next_number: u64,
}

impl Store {
    fn run(mut self, rx: &mpsc::Receiver<Message>, unwritten: &AtomicUsize) {
        for message in rx {
            match message {
                Message::Footage(footage) => {
                    self.footage = Some(footage);
                    self.file = None;
                }
                Message::Packet(packet) => {
                    unwritten.fetch_sub(packet.data.len(), Ordering::Relaxed);
                    if let Err(err) = self.write(&packet) {
                        warn!(error = %err, "Cannot keep footage for automatic clips");
                        self.file = None;
                    }
                }
                Message::Marker(at, marker) => self.markers.push_back((at, marker)),
                Message::Save(clip) => {
                    let result = self.cut(&clip).and_then(|(footage, packets, markers)| {
                        save_clip(ClipJob {
                            path: clip.path,
                            vcfg: footage.vcfg.clone(),
                            acfgs: footage.acfgs.clone(),
                            footage: packets,
                            info: footage.info.clone(),
                            markers,
                            extras: Extras {
                                activity: clip.activity,
                                ..Extras::default()
                            },
                        })
                    });
                    clip.save.done(result, Some(clip.reply));
                }
                Message::Stop => break,
            }
        }
        self.file = None;
        let _ = fs::remove_dir_all(&self.dir);
    }

    fn write(&mut self, packet: &EncodedPacket) -> std::io::Result<()> {
        if packet.is_video_keyframe() {
            let is_full = self
                .segments
                .back()
                .is_none_or(|s| packet.pts_us - s.first_us >= SEGMENT_US);
            if self.file.is_none() || is_full {
                self.next_segment(packet.pts_us)?;
            }
        }
        let (Some(file), Some(segment)) = (&mut self.file, self.segments.back_mut()) else {
            return Ok(());
        };
        if packet.media == MediaKind::Video {
            segment.last_us = segment.last_us.max(packet.pts_us);
        }
        write_packet(file, packet)
    }

    fn next_segment(&mut self, first_us: i64) -> std::io::Result<()> {
        if let Some(mut done) = self.file.take() {
            done.flush()?;
        }
        let Some(footage) = self.footage.clone() else {
            return Ok(());
        };
        let now = footage.info.unix_ms_at(first_us);
        while let Some(old) = self
            .segments
            .front()
            .filter(|s| s.unix_ms().1 < now - KEEP_MS)
        {
            let _ = fs::remove_file(&old.path);
            self.segments.pop_front();
        }
        self.markers.retain(|(at, _)| *at >= now - KEEP_MS);
        if free_disk_bytes(&self.dir).is_some_and(|free| free < self.min_free_bytes) {
            return Ok(());
        }
        let path = self.dir.join(format!("{}.part", self.next_number));
        self.next_number += 1;
        self.file = Some(BufWriter::with_capacity(256 * 1024, File::create(&path)?));
        self.segments.push_back(Segment {
            path,
            footage,
            first_us,
            last_us: first_us,
        });
        Ok(())
    }

    #[allow(clippy::type_complexity)]
    fn cut(
        &mut self,
        clip: &PastClip,
    ) -> Result<(Arc<Footage>, ReplaySnapshot, Vec<(i64, TimelineMarker)>), String> {
        if let Some(file) = &mut self.file {
            file.flush().map_err(|e| e.to_string())?;
        }
        let (from, to) = (clip.from_unix_ms, clip.to_unix_ms);
        let overlap = |s: &Segment| {
            let (first, last) = s.unix_ms();
            to.min(last) - from.max(first)
        };
        // Footage of two capture sessions does not fit into one file.
        let best = self.segments.iter().max_by_key(|s| overlap(s));
        let footage = best
            .filter(|s| overlap(s) > 0)
            .map(|s| Arc::clone(&s.footage))
            .ok_or(TOO_LONG_AGO)?;
        // The sound of a moment can be in the file after its picture.
        let mut packets = Vec::new();
        for segment in &self.segments {
            let (first, last) = segment.unix_ms();
            if Arc::ptr_eq(&segment.footage, &footage) && first < to + 2_000 && last >= from {
                read_packets(&segment.path, &mut packets)
                    .map_err(|e| format!("Cannot read the footage: {e}"))?;
            }
        }
        let to_pts = |unix_ms: i64| (unix_ms - footage.info.base_unix_ms) * 1_000;
        let cut = ReplaySnapshot::cut(packets, to_pts(from), to_pts(to))
            .map_err(|_| TOO_LONG_AGO.to_string())?;
        let own = clip.marker.clone().map(|(at, label)| {
            let marker = TimelineMarker {
                t_ms: 0,
                kind: MarkerKind::Manual,
                label: Some(label),
            };
            (at, marker)
        });
        let markers = self
            .markers
            .iter()
            .cloned()
            .chain(own)
            .map(|(at, marker)| (to_pts(at), marker))
            .collect();
        Ok((footage, cut, markers))
    }
}

const HEADER: usize = 32;

fn write_packet(out: &mut impl Write, packet: &EncodedPacket) -> std::io::Result<()> {
    let mut head = [0u8; HEADER];
    head[0..4].copy_from_slice(&(packet.data.len() as u32).to_le_bytes());
    head[4] = packet.track_id;
    head[5] = u8::from(packet.media == MediaKind::Audio);
    head[6] = u8::from(packet.is_keyframe);
    head[7] = match packet.format {
        BitstreamFormat::AnnexB => 0,
        BitstreamFormat::LengthPrefixed4 => 1,
        BitstreamFormat::Raw => 2,
    };
    head[8..16].copy_from_slice(&packet.pts_us.to_le_bytes());
    head[16..24].copy_from_slice(&packet.dts_us.to_le_bytes());
    head[24..28].copy_from_slice(&packet.duration_us.to_le_bytes());
    out.write_all(&head)?;
    out.write_all(&packet.data)
}

/// Reads up to the first packet that is not complete.
fn read_packets(path: &Path, out: &mut Vec<EncodedPacket>) -> std::io::Result<()> {
    let mut bytes = Bytes::from(fs::read(path)?);
    while bytes.len() >= HEADER {
        let head = bytes.split_to(HEADER);
        let number = |at: usize, len: usize| {
            let mut wide = [0u8; 8];
            wide[..len].copy_from_slice(&head[at..at + len]);
            u64::from_le_bytes(wide)
        };
        let len = number(0, 4) as usize;
        if bytes.len() < len {
            break;
        }
        out.push(EncodedPacket {
            track_id: head[4],
            media: match head[5] {
                0 => MediaKind::Video,
                _ => MediaKind::Audio,
            },
            is_keyframe: head[6] != 0,
            format: match head[7] {
                0 => BitstreamFormat::AnnexB,
                1 => BitstreamFormat::LengthPrefixed4,
                _ => BitstreamFormat::Raw,
            },
            pts_us: number(8, 8) as i64,
            dts_us: number(16, 8) as i64,
            duration_us: number(24, 4) as u32,
            data: bytes.split_to(len),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saving::tests::{test_frame, test_session, test_video};
    use crate::saving::{SaveResult, Saves};
    use zergvod_core::{sidecar_path_for_clip, ClipSidecar};

    fn save(history: &History, from: i64, to: i64, path: PathBuf) -> SaveResult {
        let (reply, answer) = mpsc::sync_channel(1);
        history.save(PastClip {
            from_unix_ms: from,
            to_unix_ms: to,
            path,
            marker: Some((from + 5_000, "Kill: Al".into())),
            activity: None,
            save: Saves::default().begin(),
            reply,
        });
        answer.recv().expect("answer")
    }

    #[test]
    fn a_moment_minutes_ago_is_cut_out_and_old_footage_goes_away() {
        let dir = tempfile::tempdir().expect("tempdir");
        let buffer = dir.path().join("buffer");
        let history = History::start(buffer.clone(), 0).expect("history");
        let footage = |base| Footage {
            vcfg: test_video(),
            acfgs: Vec::new(),
            info: test_session(base),
        };
        const BASE: i64 = 1_700_000_000_000;
        let mut feed = history.feed(footage(BASE));
        // Eleven minutes.
        for index in 7..60 * 660 {
            assert!(feed.push(&test_frame(index)));
        }
        feed.mark(
            301_000_000,
            TimelineMarker {
                t_ms: 0,
                kind: MarkerKind::Manual,
                label: Some("engage".into()),
            },
        );
        // The game was started again.
        let mut feed = history.feed(footage(BASE + 700_000));
        for index in 0..60 * 12 {
            assert!(feed.push(&test_frame(index)));
        }

        let clip = |name: &str| dir.path().join(name);
        let at = |secs: i64| BASE + secs * 1_000;
        let saved = save(&history, at(300) + 200, at(333), clip("kill.mp4")).expect("saved");
        assert_eq!(saved.duration_ms, 33_000, "from the keyframe before");
        let sidecar = ClipSidecar::load(&sidecar_path_for_clip(&saved.path)).expect("sidecar");
        assert_eq!(sidecar.start_unix_ms, at(300));
        let marks: Vec<_> = sidecar.markers.iter().map(|m| m.t_ms).collect();
        assert_eq!(marks, [1_000, 5_200], "the user's and the one of the kill");

        let second = save(&history, at(690), at(705), clip("second.mp4")).expect("saved");
        assert_eq!(second.duration_ms, 5_000, "only the later session");
        assert!(save(&history, at(10), at(40), clip("old.mp4")).is_err());
        assert!(!clip("old.mp4").exists());
        let kept = fs::read_dir(&buffer).expect("buffer").count();
        assert!((55..=62).contains(&kept), "{kept} files");

        drop(history);
        assert!(!buffer.exists());
        assert!(!feed.push(&test_frame(0)), "the feed sees that it is off");
    }
}
