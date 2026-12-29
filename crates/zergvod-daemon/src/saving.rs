//! Writes recordings and clips to disk, each with its sidecar.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};
use zergvod_core::time::{local_civil, unix_ms_now};
use zergvod_core::{
    recording_journal_path, sidecar_path_for_clip, write_fast_start_mp4_to_path, AudioTrackConfig,
    CaptureModeKind, ClipKind, ClipSidecar, EncodedPacket, Fmp4Writer, Peaks, ReplaySnapshot,
    TalkSpan, TimelineMarker, VideoTrackConfig,
};
use zergvod_export::unique_sibling_path;

/// Result returned when a real `.mp4` recording or replay clip has been written to disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedMediaInfo {
    pub path: PathBuf,
    pub file_name: String,
    pub duration_ms: u64,
    pub size_bytes: u64,
    pub markers_count: usize,
    pub is_clip: bool,
}

pub(crate) type SaveResult = Result<SavedMediaInfo, String>;
pub(crate) type SaveReply = mpsc::SyncSender<SaveResult>;
pub(crate) type SavedListener = Arc<dyn Fn(SavedMediaInfo) + Send + Sync>;

/// Counts the files that are still being written, and tells who wants to know when one is done.
#[derive(Clone, Default)]
pub(crate) struct Saves {
    running: Arc<AtomicUsize>,
    listener: Arc<Mutex<Option<SavedListener>>>,
}

impl Saves {
    pub(crate) fn set_listener(&self, listener: SavedListener) {
        *self.listener.lock() = Some(listener);
    }

    pub(crate) fn running(&self) -> usize {
        self.running.load(Ordering::Relaxed)
    }

    pub(crate) fn begin(&self) -> RunningSave {
        self.running.fetch_add(1, Ordering::Relaxed);
        RunningSave(self.clone())
    }
}

pub(crate) struct RunningSave(Saves);

impl RunningSave {
    pub(crate) fn done(self, result: SaveResult, reply: Option<SaveReply>) {
        let saves = self.0.clone();
        drop(self);
        let saved = result.as_ref().ok().cloned();
        if let Err(err) = &result {
            warn!(error = %err, "A file was not saved");
        }
        if let Some(reply) = reply {
            let _ = reply.send(result);
        }
        let listener = saves.listener.lock().clone();
        if let (Some(saved), Some(listener)) = (saved, listener) {
            listener(saved);
        }
    }
}

impl Drop for RunningSave {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::Relaxed);
    }
}

/// What a sidecar says about every file of one capture session.
#[derive(Debug, Clone)]
pub(crate) struct SessionInfo {
    pub fps: u32,
    pub track_names: Vec<String>,
    pub capture_mode: CaptureModeKind,
    pub target_title: Option<String>,
    /// Real time of timestamp 0.
    pub base_unix_ms: i64,
}

impl SessionInfo {
    fn sidecar(&self, path: &Path, kind: ClipKind, vcfg: &VideoTrackConfig) -> ClipSidecar {
        let mut sidecar = ClipSidecar::new(
            file_name_of(path),
            u64::try_from(unix_ms_now()).unwrap_or(0),
            0,
            vcfg.width,
            vcfg.height,
            self.fps,
            1,
            vcfg.codec,
            self.capture_mode,
            self.target_title.clone(),
        );
        sidecar.kind = kind;
        sidecar.audio_tracks = self.track_names.len() as u8;
        sidecar.audio_track_names = self.track_names.clone();
        sidecar
    }

    pub(crate) fn unix_ms_at(&self, pts_us: i64) -> i64 {
        self.base_unix_ms + pts_us / 1_000
    }
}

/// What is known about a file only when it ends.
#[derive(Default)]
pub(crate) struct Extras {
    pub peaks: Option<Peaks>,
    pub talk: Option<Vec<TalkSpan>>,
    pub activity: Option<String>,
}

impl Extras {
    fn put_into(self, sidecar: &mut ClipSidecar) {
        sidecar.peaks = self.peaks;
        sidecar.talk = self.talk;
        sidecar.activity = self.activity;
    }
}

enum FileMessage {
    Packet(EncodedPacket),
    Marker(TimelineMarker),
    Finish(Box<Ending>),
}

struct Ending {
    vcfg: VideoTrackConfig,
    extras: Extras,
    save: RunningSave,
    reply: Option<SaveReply>,
}

/// Footage that may wait in memory for a slow drive before the recording stops.
const MAX_UNWRITTEN_BYTES: usize = 256 * 1024 * 1024;

/// Writes a recording on its own thread, so a slow drive never holds up the capture.
pub(crate) struct RecordingFile {
    tx: mpsc::Sender<FileMessage>,
    unwritten: Arc<AtomicUsize>,
    error: Arc<Mutex<Option<String>>>,
}

impl RecordingFile {
    pub(crate) fn spawn(
        mut writer: Fmp4Writer,
        path: PathBuf,
        vcfg: &VideoTrackConfig,
        info: SessionInfo,
        min_free_bytes: u64,
    ) -> std::io::Result<(Self, thread::JoinHandle<()>)> {
        let (tx, rx) = mpsc::channel();
        let file = Self {
            tx,
            unwritten: Arc::default(),
            error: Arc::default(),
        };
        let (unwritten, error) = (Arc::clone(&file.unwritten), Arc::clone(&file.error));
        let mut sidecar = info.sidecar(&path, ClipKind::Session, vcfg);
        sidecar.start_unix_ms = unix_ms_now();
        let thread = thread::Builder::new()
            .name("zergvod-recording".into())
            .spawn(move || {
                let mut failed = false;
                let mut started = false;
                let mut space_checked = Instant::now();
                write_journal(&path, &sidecar);
                for message in rx {
                    match message {
                        FileMessage::Packet(packet) => {
                            unwritten.fetch_sub(packet.data.len(), Ordering::Relaxed);
                            if !started && packet.is_video_keyframe() {
                                started = true;
                                sidecar.start_unix_ms = info.unix_ms_at(packet.pts_us);
                                write_journal(&path, &sidecar);
                            }
                            // After an error the file ends there, with everything before it intact.
                            if !failed {
                                if let Err(e) = writer.push_packet(packet) {
                                    failed = true;
                                    *error.lock() = Some(format!("The drive reported: {e}"));
                                }
                            }
                            if space_checked.elapsed() >= Duration::from_secs(10) {
                                space_checked = Instant::now();
                                let free = path.parent().and_then(free_disk_bytes);
                                // Stop while there is still room to finish the file.
                                if free.is_some_and(|free| free < min_free_bytes) {
                                    *error.lock() = Some("The drive is almost full".into());
                                }
                            }
                        }
                        FileMessage::Marker(marker) => {
                            sidecar.markers.push(marker);
                            write_journal(&path, &sidecar);
                        }
                        FileMessage::Finish(end) => {
                            end.extras.put_into(&mut sidecar);
                            sidecar.codec = end.vcfg.codec;
                            end.save
                                .done(finish_recording(writer, path, sidecar), end.reply);
                            return;
                        }
                    }
                }
            })?;
        Ok((file, thread))
    }

    pub(crate) fn push(&self, packet: EncodedPacket) -> Result<(), String> {
        if let Some(e) = self.error.lock().take() {
            return Err(e);
        }
        let len = packet.data.len();
        if self.unwritten.fetch_add(len, Ordering::Relaxed) > MAX_UNWRITTEN_BYTES {
            return Err("The drive is too slow for this quality".into());
        }
        self.tx
            .send(FileMessage::Packet(packet))
            .map_err(|_| "The file writer stopped".into())
    }

    pub(crate) fn mark(&self, marker: TimelineMarker) {
        let _ = self.tx.send(FileMessage::Marker(marker));
    }

    pub(crate) fn finish(
        self,
        vcfg: VideoTrackConfig,
        extras: Extras,
        save: RunningSave,
        reply: Option<SaveReply>,
    ) {
        let _ = self.tx.send(FileMessage::Finish(Box::new(Ending {
            vcfg,
            extras,
            save,
            reply,
        })));
    }
}

fn write_journal(path: &Path, sidecar: &ClipSidecar) {
    if let Err(err) = sidecar.save_atomic(&recording_journal_path(path)) {
        warn!(error = %err, "Cannot write the recording journal");
    }
}

/// Closes the file and writes its sidecar.
fn finish_recording(writer: Fmp4Writer, path: PathBuf, mut sidecar: ClipSidecar) -> SaveResult {
    let journal = recording_journal_path(&path);
    let duration_ms = writer
        .finalize()
        .map_err(|e| format!("Cannot finish the recording: {e}"))?;
    if duration_ms == 0 {
        // Stopped before the first picture came out of the encoder.
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&journal);
        return Err("The recording was too short to save".into());
    }
    sidecar.duration_ms = duration_ms;
    if write_sidecar(&path, &sidecar) {
        let _ = fs::remove_file(&journal);
    }
    info!(path = %path.display(), duration_ms, "Finalized crash-safe recording");
    Ok(saved_info(path, &sidecar))
}

fn write_sidecar(path: &Path, sidecar: &ClipSidecar) -> bool {
    let target = sidecar_path_for_clip(path);
    let written = sidecar.save_atomic(&target);
    if let Err(err) = &written {
        warn!(path = %target.display(), error = %err, "Failed to write clip sidecar");
    }
    written.is_ok()
}

fn saved_info(path: PathBuf, sidecar: &ClipSidecar) -> SavedMediaInfo {
    SavedMediaInfo {
        file_name: file_name_of(&path),
        duration_ms: sidecar.duration_ms,
        size_bytes: fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
        markers_count: sidecar.markers.len(),
        is_clip: sidecar.kind == ClipKind::Clip,
        path,
    }
}

/// Everything a clip needs, taken from memory or from the history on disk.
pub(crate) struct ClipJob {
    pub path: PathBuf,
    pub vcfg: VideoTrackConfig,
    pub acfgs: Vec<AudioTrackConfig>,
    pub footage: ReplaySnapshot,
    pub info: SessionInfo,
    /// With their time on the timeline of the capture session.
    pub markers: Vec<(i64, TimelineMarker)>,
    pub extras: Extras,
}

pub(crate) fn save_clip(job: ClipJob) -> SaveResult {
    let mux = write_fast_start_mp4_to_path(&job.path, &job.vcfg, &job.acfgs, &job.footage.packets)
        .map_err(|e| format!("Cannot save the clip: {e}"))?;
    let start_us = job.footage.origin_pts_us;
    let end_us = start_us + (mux.duration_ms as i64) * 1_000;
    let mut sidecar = job.info.sidecar(&job.path, ClipKind::Clip, &job.vcfg);
    sidecar.duration_ms = mux.duration_ms;
    sidecar.start_unix_ms = job.info.unix_ms_at(start_us);
    sidecar.markers = job
        .markers
        .into_iter()
        .filter(|(at_us, _)| (start_us..=end_us).contains(at_us))
        .map(|(at_us, marker)| TimelineMarker {
            t_ms: ((at_us - start_us) / 1_000) as u64,
            ..marker
        })
        .collect();
    job.extras.put_into(&mut sidecar);
    write_sidecar(&job.path, &sidecar);
    info!(path = %job.path.display(), duration_ms = mux.duration_ms, "Saved a clip");
    Ok(saved_info(job.path, &sidecar))
}

pub(crate) fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Free space for this user on the drive that holds `dir`. `None` when unknown.
pub fn free_disk_bytes(dir: &Path) -> Option<u64> {
    #[cfg(target_os = "windows")]
    {
        let wide = windows::core::HSTRING::from(dir);
        let mut free = 0u64;
        unsafe {
            windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                &wide,
                Some(&mut free),
                None,
                None,
            )
            .ok()?;
        }
        Some(free)
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: statvfs fills the whole struct when it returns 0.
        let stats = unsafe {
            if libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) != 0 {
                return None;
            }
            stats.assume_init()
        };
        #[allow(clippy::unnecessary_cast)] // The types differ between systems.
        Some(stats.f_bavail as u64 * stats.f_frsize as u64)
    }
}

/// Creates the folder for this kind of file below `output_dir` if needed and returns a free,
/// readable name in it, for example `Clips\Albion_2026-01-31_18-05-09.mp4`. `ending` tells more
/// about the file and can be empty.
pub fn new_media_path(
    output_dir: &Path,
    kind: ClipKind,
    is_albion: bool,
    ending: &str,
) -> Result<PathBuf, String> {
    let dir = output_dir.join(match kind {
        ClipKind::Session => "Sessions",
        ClipKind::Clip => "Clips",
    });
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Cannot use the recordings folder {}: {e}", dir.display()))?;
    let prefix = if is_albion { "Albion" } else { "ZergVOD" };
    let stamp = local_civil(unix_ms_now() / 1_000).file_stamp();
    Ok(unique_sibling_path(
        &dir,
        &format!("{prefix}_{stamp}"),
        ending,
        "mp4",
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use zergvod_core::{BitstreamFormat, MarkerKind, MediaKind};

    pub(crate) fn test_video() -> VideoTrackConfig {
        let mut vcfg = VideoTrackConfig::new_h264(64, 64, 60, 1);
        vcfg.sps = vec![vec![0x67, 0x64, 0x00, 0x29, 0xAC]];
        vcfg.pps = vec![vec![0x68, 0xEE, 0x3C, 0xB0]];
        vcfg
    }

    pub(crate) fn test_session(base_unix_ms: i64) -> SessionInfo {
        SessionInfo {
            fps: 60,
            track_names: Vec::new(),
            capture_mode: CaptureModeKind::Display,
            target_title: None,
            base_unix_ms,
        }
    }

    pub(crate) fn test_frame(index: i64) -> EncodedPacket {
        let is_keyframe = index % 30 == 0;
        let nal = if is_keyframe { 0x65 } else { 0x41 };
        EncodedPacket {
            track_id: 0,
            media: MediaKind::Video,
            pts_us: index * 1_000_000 / 60,
            dts_us: index * 1_000_000 / 60,
            duration_us: 16_666,
            is_keyframe,
            data: vec![0, 0, 0, 1, nal, 0x88, 0x84].into(),
            format: BitstreamFormat::AnnexB,
        }
    }

    #[test]
    fn a_recording_is_written_on_its_own_thread_and_a_crash_leaves_a_journal() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("rec.mp4");
        let vcfg = test_video();
        let writer = Fmp4Writer::create_with_audio(&path, vcfg.clone(), Vec::new()).expect("file");
        let info = test_session(1_700_000_000_000);
        let (file, thread) =
            RecordingFile::spawn(writer, path.clone(), &vcfg, info, 0).expect("thread");
        // The recording begins in the middle of a capture session, at the next keyframe.
        for index in 100..180 {
            file.push(test_frame(index)).expect("push");
        }
        file.mark(TimelineMarker {
            t_ms: 500,
            kind: MarkerKind::Manual,
            label: Some("engage".into()),
        });
        let journal = recording_journal_path(&path);
        let known = || ClipSidecar::load(&journal).is_ok_and(|sc| sc.markers.len() == 1);
        let wait_until = Instant::now() + Duration::from_secs(5);
        while !known() && Instant::now() < wait_until {
            thread::sleep(Duration::from_millis(5));
        }
        let left = ClipSidecar::load(&journal).expect("journal");
        assert_eq!(left.start_unix_ms, 1_700_000_002_000);
        assert_eq!((left.kind, left.markers.len()), (ClipKind::Session, 1));

        let saves = Saves::default();
        let heard: Arc<Mutex<Vec<String>>> = Arc::default();
        let listener = Arc::clone(&heard);
        saves.set_listener(Arc::new(move |s| listener.lock().push(s.file_name)));
        let (reply, finished) = mpsc::sync_channel(1);
        let extras = Extras {
            activity: Some("zvz".into()),
            ..Extras::default()
        };
        file.finish(vcfg, extras, saves.begin(), Some(reply));
        let saved = finished.recv().expect("reply").expect("saved");
        thread.join().expect("the thread ends with the file");
        assert_eq!((saved.duration_ms, saved.is_clip), (1_000, false));
        let sidecar = ClipSidecar::load(&sidecar_path_for_clip(&path)).expect("sidecar");
        assert_eq!(sidecar.start_unix_ms, 1_700_000_002_000);
        assert_eq!(sidecar.activity.as_deref(), Some("zvz"));
        assert_eq!(sidecar.markers.len(), 1);
        assert!(!journal.exists());
        assert_eq!((saves.running(), heard.lock().len()), (0, 1));
    }

    #[test]
    fn a_recording_without_a_picture_leaves_no_empty_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("rec.mp4");
        let vcfg = test_video();
        let writer = Fmp4Writer::create_with_audio(&path, vcfg.clone(), Vec::new()).expect("file");
        let sidecar = test_session(0).sidecar(&path, ClipKind::Session, &vcfg);
        write_journal(&path, &sidecar);
        assert!(finish_recording(writer, path, sidecar).is_err());
        assert_eq!(fs::read_dir(dir.path()).expect("dir").count(), 0);
    }

    #[test]
    fn a_clip_gets_the_markers_inside_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = |at_us, label: &str| {
            let label = Some(label.to_string());
            let (t_ms, kind) = (0, MarkerKind::Manual);
            (at_us, TimelineMarker { t_ms, kind, label })
        };
        let saved = save_clip(ClipJob {
            path: dir.path().join("clip.mp4"),
            vcfg: test_video(),
            acfgs: Vec::new(),
            footage: ReplaySnapshot {
                packets: (0..60).map(test_frame).collect(),
                origin_pts_us: 10_000_000,
                video_duration_us: 1_000_000,
            },
            info: test_session(5_000),
            markers: vec![
                marker(9_000_000, "too early"),
                marker(10_250_000, "in it"),
                marker(12_000_000, "too late"),
            ],
            extras: Extras::default(),
        })
        .expect("saved");
        assert!(saved.is_clip);
        let sidecar = ClipSidecar::load(&sidecar_path_for_clip(&saved.path)).expect("sidecar");
        assert_eq!(sidecar.start_unix_ms, 15_000);
        assert_eq!(sidecar.markers.len(), 1);
        assert_eq!(sidecar.markers[0].t_ms, 250);
    }

    #[test]
    fn free_space_is_known_for_a_folder() {
        assert!(free_disk_bytes(&std::env::temp_dir()).is_some_and(|b| b > 0));
        assert_eq!(free_disk_bytes(Path::new("no:such:folder")), None);
    }

    #[test]
    fn media_files_get_readable_unique_names_and_a_bad_folder_is_an_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let out = dir.path().join("new");
        let path = |ending| new_media_path(&out, ClipKind::Clip, true, ending).expect("path");
        let first = path("_Kill_Someone");
        assert_eq!(first.parent(), Some(out.join("Clips").as_path()));
        let name = file_name_of(&first);
        assert!(name.starts_with("Albion_20"), "{name}");
        assert_eq!(
            name.len(),
            "Albion_2026-01-31_18-05-09_Kill_Someone.mp4".len()
        );
        fs::write(&first, b"x").expect("write");
        assert_ne!(path("_Kill_Someone"), first);
        let session = new_media_path(&out, ClipKind::Session, false, "").expect("path");
        assert!(file_name_of(&session).starts_with("ZergVOD_20"));
        // A file is in the way of the folder.
        assert!(new_media_path(&first, ClipKind::Clip, true, "").is_err());
    }
}
