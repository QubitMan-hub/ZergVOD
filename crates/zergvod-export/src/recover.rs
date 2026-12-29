//! Recordings that ZergVOD 4 left behind in a crash: a folder with MPEG-TS parts.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use bytes::Bytes;
use serde::Deserialize;
use zergvod_core::{
    sidecar_path_for_clip, split_annex_b_nals, time, AudioTrackConfig, BitstreamFormat, ClipKind,
    EncodedPacket, Fmp4Writer, MarkerKind, MediaKind, VideoCodec, VideoTrackConfig,
};

use crate::share::{unique_sibling_path, TempFile};
use crate::trim::{load_or_probe_sidecar, CopyPlan, SourceClip};
use crate::{ExportError, ExportJob, ExportResult};

const TS_PACKET: usize = 188;
/// FFmpeg moves the time stamps in its MPEG-TS files by this much.
const TS_DELAY_US: i64 = 1_400_000;

/// `state.json` in the folder.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct State {
    /// The time stamps in the parts count from here.
    armed_utc: String,
    session_start_utc: String,
    markers: Vec<StateMarker>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct StateMarker {
    utc: String,
    label: Option<String>,
}

/// Makes videos of what a crash left behind, and returns where they are. `parts_dir` is only read.
///
/// `track_names` are the audio tracks the recorder was set to. They are used if their number is
/// right, because the parts do not say what they contain.
pub fn recover_v4_session(
    parts_dir: &Path,
    out_dir: &Path,
    track_names: &[&str],
    job: &ExportJob,
) -> ExportResult<Vec<PathBuf>> {
    let read = |e: std::io::Error| ExportError::Failed(format!("Cannot read the parts: {e}"));
    let mut parts: Vec<PathBuf> = std::fs::read_dir(parts_dir)
        .map_err(read)?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with("part_") && name.ends_with(".ts")
        })
        .collect();
    parts.sort();
    let state: State = std::fs::read(parts_dir.join("state.json"))
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default();

    let mut made = Vec::new();
    // Version 4 deleted the parts one by one while it joined them, so this file has the first ones.
    let joined = parts_dir.join("building.mp4");
    if joined.metadata().is_ok_and(|m| m.len() >= 4_096) {
        let start = time::parse_iso_utc(&state.session_start_utc);
        match copy_joined(&joined, out_dir, start, &state, track_names, job) {
            Ok(path) => made.push(path),
            Err(ExportError::Cancelled) => return Err(ExportError::Cancelled),
            // It broke off before the first picture was complete.
            Err(_) if !parts.is_empty() => {}
            Err(e) => return Err(e),
        }
    }
    if !parts.is_empty() {
        made.push(join_parts(&parts, out_dir, &state, track_names, job)?);
    }
    if made.is_empty() {
        return Err(ExportError::Failed(
            "There is no video in the folder".into(),
        ));
    }
    Ok(made)
}

fn copy_joined(
    joined: &Path,
    out_dir: &Path,
    start_unix_ms: Option<i64>,
    state: &State,
    track_names: &[&str],
    job: &ExportJob,
) -> ExportResult<PathBuf> {
    let mut source = SourceClip::open(joined)?;
    source.drop_unfinished();
    if source.info().duration_ms < 500 {
        return Err(ExportError::Failed("The joined video is empty".into()));
    }
    let temp = TempFile(out_dir.join("recovered-joined.mp4.tmp"));
    source.copy(&temp.0, CopyPlan::default(), job)?;
    let start = start_unix_ms.unwrap_or_else(|| written_at(joined));
    publish(&temp, out_dir, start, state, track_names)
}

fn written_at(path: &Path) -> i64 {
    let time = path.metadata().and_then(|m| m.modified()).ok();
    time.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_millis() as i64)
}

/// Gives a finished video its name and its sidecar.
fn publish(
    temp: &TempFile,
    out_dir: &Path,
    start_unix_ms: i64,
    state: &State,
    track_names: &[&str],
) -> ExportResult<PathBuf> {
    let stamp = time::local_civil(start_unix_ms.div_euclid(1_000)).file_stamp();
    let path = unique_sibling_path(out_dir, &format!("Albion_{stamp}"), "", "mp4");
    zergvod_core::config::atomic_rename_with_retry(&temp.0, &path)
        .map_err(|e| ExportError::Failed(format!("Cannot save the video: {e}")))?;
    let mut sidecar = load_or_probe_sidecar(&path)?;
    sidecar.kind = ClipKind::Session;
    sidecar.start_unix_ms = start_unix_ms;
    sidecar.audio_track_names = name_tracks(sidecar.audio_track_names.len(), track_names);
    for marker in &state.markers {
        let at = time::parse_iso_utc(&marker.utc).map(|utc| utc - start_unix_ms);
        if let Some(t_ms @ 0..) = at.filter(|&at| at < sidecar.duration_ms as i64) {
            sidecar.add_marker(t_ms as u64, MarkerKind::Bookmark, marker.label.clone());
        }
    }
    sidecar
        .save_atomic(&sidecar_path_for_clip(&path))
        .map_err(|e| ExportError::Failed(format!("Cannot save the sidecar: {e}")))?;
    Ok(path)
}

fn name_tracks(count: usize, names: &[&str]) -> Vec<String> {
    (0..count)
        .map(|i| match i {
            _ if names.len() == count => names[i].to_string(),
            0 => "Full Mix".to_string(),
            _ => format!("Track {}", i + 1),
        })
        .collect()
}

fn join_parts(
    parts: &[PathBuf],
    out_dir: &Path,
    state: &State,
    track_names: &[&str],
    job: &ExportJob,
) -> ExportResult<PathBuf> {
    // The header has to be written first. In the parts it may come late: the ones from the start
    // are gone when the session began in the middle of a capture.
    let mut video = None;
    let mut formats: BTreeMap<u16, Option<(u32, u16)>> = BTreeMap::new();
    for part in parts {
        read_part(part, |frame| {
            job.check_cancelled()?;
            match frame.kind {
                Kind::Video(codec) if video.is_none() => video = video_config(codec, &frame.data),
                Kind::Video(_) => {}
                Kind::Audio => {
                    let format = adts_frames(&frame.data)
                        .next()
                        .map(|f| (f.rate, f.channels));
                    let known = formats.entry(frame.pid).or_default();
                    *known = known.or(format);
                }
            }
            Ok(())
        })?;
        if video.is_some() {
            break;
        }
    }
    let video = video.ok_or_else(|| ExportError::Failed("The parts have no video".into()))?;
    let codec = video.codec;
    let names = name_tracks(formats.len(), track_names);
    let audio: Vec<(u16, AudioTrackConfig)> = formats
        .into_iter()
        .zip(names)
        .zip(1u8..)
        .map(|(((pid, format), name), id)| {
            let (rate, channels) = format.unwrap_or((48_000, 2));
            (pid, AudioTrackConfig::new_aac(id, name, rate, channels))
        })
        .collect();

    let temp = TempFile(out_dir.join("recovered-session.mp4.tmp"));
    let failed = |e: zergvod_core::CoreError| ExportError::Failed(format!("Cannot save: {e}"));
    let tracks = audio.iter().map(|(_, config)| config.clone()).collect();
    let mut writer = Fmp4Writer::create_with_audio(&temp.0, video, tracks).map_err(failed)?;
    let mut sound: BTreeMap<u16, SoundTrack> = audio
        .iter()
        .map(|(pid, config)| (*pid, SoundTrack::new(config)))
        .collect();
    let mut first_us = None;
    for (i, part) in parts.iter().enumerate() {
        read_part(part, |frame| {
            job.check_cancelled()?;
            if frame.kind == Kind::Audio {
                if let Some(track) = sound.get_mut(&frame.pid) {
                    for packet in track.packets(&frame) {
                        writer.push_packet(packet).map_err(failed)?;
                    }
                }
                return Ok(());
            }
            let is_keyframe = split_annex_b_nals(&frame.data)
                .iter()
                .any(|nal| matches!(nal_kind(codec, nal), Some(Nal::Keyframe)));
            if is_keyframe && first_us.is_none() {
                first_us = Some(frame.pts_us);
                for track in sound.values_mut() {
                    track.next_us.get_or_insert(frame.pts_us);
                }
            }
            writer
                .push_packet(EncodedPacket {
                    track_id: 0,
                    media: MediaKind::Video,
                    pts_us: frame.pts_us,
                    dts_us: frame.dts_us,
                    duration_us: 16_667,
                    is_keyframe,
                    format: BitstreamFormat::AnnexB,
                    data: Bytes::from(frame.data),
                })
                .map_err(failed)
        })?;
        job.set_progress(i as f64 + 1.0, parts.len() as f64);
    }
    let first_us =
        first_us.ok_or_else(|| ExportError::Failed("The parts have no whole picture".into()))?;
    writer.finalize().map_err(failed)?;
    let start_unix_ms = match time::parse_iso_utc(&state.armed_utc) {
        Some(armed) => armed + (first_us - TS_DELAY_US) / 1_000,
        None => written_at(&parts[0]),
    };
    publish(&temp, out_dir, start_unix_ms, state, track_names)
}

/// Makes one audio track gapless, because the MP4 file has no room for gaps.
struct SoundTrack {
    track_id: u8,
    rate: i64,
    channels: u16,
    /// Where the sound so far ends.
    next_us: Option<i64>,
}

impl SoundTrack {
    fn new(config: &AudioTrackConfig) -> Self {
        Self {
            track_id: config.track_id,
            rate: i64::from(config.sample_rate.max(8_000)),
            channels: config.channels,
            next_us: None,
        }
    }

    fn packets(&mut self, frame: &Frame) -> Vec<EncodedPacket> {
        let length_us = 1_024 * 1_000_000 / self.rate;
        let mut packets = Vec::new();
        let mut pts_us = frame.pts_us;
        for adts in adts_frames(&frame.data) {
            let mut next = self.next_us.unwrap_or(pts_us);
            // Longer than a minute is no gap but a new clock.
            while pts_us - next > length_us && pts_us - next < 60_000_000 {
                let silence: &[u8] = match self.channels {
                    1 => &[0x00, 0xC8, 0x00, 0x80, 0x23, 0x80],
                    _ => &[0x21, 0x00, 0x49, 0x90, 0x02, 0x19, 0x00, 0x23, 0x80],
                };
                packets.push(self.packet(next, length_us, silence));
                next += length_us;
            }
            if next - pts_us <= length_us {
                packets.push(self.packet(next, length_us, adts.data));
                // Follows the source again, so that rounding does not add up.
                next = if (next - pts_us).abs() < length_us {
                    pts_us
                } else {
                    next
                } + length_us;
            }
            self.next_us = Some(next);
            pts_us += length_us;
        }
        packets
    }

    fn packet(&self, pts_us: i64, length_us: i64, data: &[u8]) -> EncodedPacket {
        EncodedPacket {
            track_id: self.track_id,
            media: MediaKind::Audio,
            pts_us,
            dts_us: pts_us,
            duration_us: length_us as u32,
            is_keyframe: true,
            format: BitstreamFormat::Raw,
            data: Bytes::copy_from_slice(data),
        }
    }
}

struct Adts<'a> {
    rate: u32,
    channels: u16,
    data: &'a [u8],
}

/// The AAC frames in a packet, without their headers.
fn adts_frames(mut data: &[u8]) -> impl Iterator<Item = Adts<'_>> {
    const RATES: [u32; 8] = [
        96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050,
    ];
    std::iter::from_fn(move || {
        let head = data.first_chunk::<7>()?;
        if head[0] != 0xFF || head[1] & 0xF6 != 0xF0 {
            return None;
        }
        let header = if head[1] & 1 == 1 { 7 } else { 9 };
        let len =
            usize::from(head[3] & 3) << 11 | usize::from(head[4]) << 3 | usize::from(head[5] >> 5);
        let frame = data.get(header..len)?;
        data = &data[len..];
        Some(Adts {
            rate: *RATES.get(usize::from(head[2] >> 2 & 0xF))?,
            channels: u16::from(head[2] & 1) << 2 | u16::from(head[3] >> 6),
            data: frame,
        })
    })
}

enum Nal {
    Vps,
    Sps,
    Pps,
    Keyframe,
}

fn nal_kind(codec: VideoCodec, nal: &[u8]) -> Option<Nal> {
    let first = *nal.first()?;
    match codec {
        VideoCodec::Hevc => match first >> 1 & 0x3F {
            32 => Some(Nal::Vps),
            33 => Some(Nal::Sps),
            34 => Some(Nal::Pps),
            16..=21 => Some(Nal::Keyframe),
            _ => None,
        },
        _ => match first & 0x1F {
            7 => Some(Nal::Sps),
            8 => Some(Nal::Pps),
            5 => Some(Nal::Keyframe),
            _ => None,
        },
    }
}

/// The format of the video, if this picture comes with it.
fn video_config(codec: VideoCodec, picture: &[u8]) -> Option<VideoTrackConfig> {
    let mut config = VideoTrackConfig::new_h264(0, 0, 60, 1);
    config.codec = codec;
    for nal in split_annex_b_nals(picture) {
        let list = match nal_kind(codec, nal) {
            Some(Nal::Vps) => &mut config.vps,
            Some(Nal::Sps) => &mut config.sps,
            Some(Nal::Pps) => &mut config.pps,
            _ => continue,
        };
        if list.is_empty() {
            list.push(nal.to_vec());
        }
    }
    config.pps.first()?;
    (config.width, config.height) = picture_size(codec, config.sps.first()?)?;
    Some(config)
}

/// Width and height from a sequence parameter set.
fn picture_size(codec: VideoCodec, sps: &[u8]) -> Option<(u32, u32)> {
    let mut bits = Bits::new(sps);
    if codec == VideoCodec::Hevc {
        bits.skip(16 + 4)?;
        let sub_layers = bits.take(3)?;
        bits.skip(1 + 88 + 8)?;
        let flags: Vec<(u32, u32)> = (0..sub_layers)
            .map(|_| Some((bits.take(1)?, bits.take(1)?)))
            .collect::<Option<_>>()?;
        if sub_layers > 0 {
            bits.skip(2 * (8 - sub_layers))?;
        }
        for (profile, level) in flags {
            bits.skip(88 * profile + 8 * level)?;
        }
        bits.golomb()?;
        let chroma = bits.golomb()?;
        if chroma == 3 {
            bits.skip(1)?;
        }
        let (width, height) = (bits.golomb()?, bits.golomb()?);
        if bits.take(1)? == 0 {
            return Some((width, height));
        }
        let [left, right, top, bottom] = bits.four()?;
        let (x, y) = (
            if chroma == 3 { 1 } else { 2 },
            if chroma == 1 { 2 } else { 1 },
        );
        return Some((
            width.checked_sub(x * (left + right))?,
            height.checked_sub(y * (top + bottom))?,
        ));
    }
    bits.skip(8)?;
    let profile = bits.take(8)?;
    bits.skip(16)?;
    bits.golomb()?;
    let mut chroma = 1;
    if [100, 110, 122, 244, 44, 83, 86, 118, 128].contains(&profile) {
        chroma = bits.golomb()?;
        if chroma == 3 {
            bits.skip(1)?;
        }
        bits.golomb()?;
        bits.golomb()?;
        bits.skip(1)?;
        if bits.take(1)? == 1 {
            // Scaling lists, which none of the encoders writes.
            return None;
        }
    }
    bits.golomb()?;
    match bits.golomb()? {
        0 => {
            bits.golomb()?;
        }
        1 => return None,
        _ => {}
    }
    bits.golomb()?;
    bits.skip(1)?;
    let width = (bits.golomb()? + 1) * 16;
    let height_units = bits.golomb()? + 1;
    let frames_only = bits.take(1)?;
    if frames_only == 0 {
        bits.skip(1)?;
    }
    let height = height_units * 16 * (2 - frames_only);
    bits.skip(1)?;
    if bits.take(1)? == 0 {
        return Some((width, height));
    }
    let [left, right, top, bottom] = bits.four()?;
    let x = if chroma == 1 || chroma == 2 { 2 } else { 1 };
    let y = if chroma == 1 { 2 } else { 1 } * (2 - frames_only);
    Some((
        width.checked_sub(x * (left + right))?,
        height.checked_sub(y * (top + bottom))?,
    ))
}

/// Reads bits from a NAL unit.
struct Bits {
    data: Vec<u8>,
    at: usize,
}

impl Bits {
    fn new(nal: &[u8]) -> Self {
        // Without the bytes that keep start codes out of the data.
        let mut data = Vec::with_capacity(nal.len());
        for &byte in nal {
            if byte == 3 && data.ends_with(&[0, 0]) {
                continue;
            }
            data.push(byte);
        }
        Self { data, at: 0 }
    }

    fn skip(&mut self, count: u32) -> Option<()> {
        self.at += count as usize;
        (self.at <= self.data.len() * 8).then_some(())
    }

    fn take(&mut self, count: u32) -> Option<u32> {
        let mut value = 0;
        for _ in 0..count {
            let byte = self.data.get(self.at / 8)?;
            value = value << 1 | u32::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Some(value)
    }

    fn golomb(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.take(1)? == 0 {
            zeros += 1;
            if zeros > 20 {
                return None;
            }
        }
        Some((1 << zeros) - 1 + self.take(zeros)?)
    }

    fn four(&mut self) -> Option<[u32; 4]> {
        Some([
            self.golomb()?,
            self.golomb()?,
            self.golomb()?,
            self.golomb()?,
        ])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Video(VideoCodec),
    Audio,
}

/// One picture, or some sound.
struct Frame {
    pid: u16,
    kind: Kind,
    pts_us: i64,
    dts_us: i64,
    data: Vec<u8>,
}

/// Calls `take` for everything in an MPEG-TS file.
fn read_part(path: &Path, mut take: impl FnMut(Frame) -> ExportResult<()>) -> ExportResult<()> {
    let failed = |e: std::io::Error| ExportError::Failed(format!("Cannot read a part: {e}"));
    let mut file = BufReader::with_capacity(TS_PACKET * 4_096, File::open(path).map_err(failed)?);
    let mut packet = [0u8; TS_PACKET];
    let mut table_pid = None;
    let mut open: BTreeMap<u16, (Kind, Vec<u8>)> = BTreeMap::new();
    loop {
        match file.read_exact(&mut packet) {
            Ok(()) => {}
            // A crash may cut the last packet short.
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(failed(e)),
        }
        if packet[0] != 0x47 {
            // Damaged from here on.
            break;
        }
        let begins = packet[1] & 0x40 != 0;
        let pid = u16::from(packet[1] & 0x1F) << 8 | u16::from(packet[2]);
        let skip = match packet[3] >> 4 & 3 {
            1 => 4,
            3 => 5 + usize::from(packet[4]),
            _ => continue,
        };
        let Some(payload) = packet.get(skip..) else {
            continue;
        };
        if pid == 0 {
            // Program 0 would be the network table, which FFmpeg does not write.
            let entry = section(payload, begins).and_then(|s| s.get(8..12));
            let pid = entry.map(|e| u16::from(e[2] & 0x1F) << 8 | u16::from(e[3]));
            table_pid = table_pid.or(pid);
        } else if Some(pid) == table_pid {
            for (pid, kind) in section(payload, begins).map(streams).unwrap_or_default() {
                open.entry(pid).or_insert((kind, Vec::new()));
            }
        } else if let Some((kind, data)) = open.get_mut(&pid) {
            if begins && !data.is_empty() {
                if let Some(frame) = frame_from(pid, *kind, std::mem::take(data)) {
                    take(frame)?;
                }
            }
            if begins || !data.is_empty() {
                data.extend_from_slice(payload);
            }
        }
    }
    for (pid, (kind, data)) in open {
        if let Some(frame) = frame_from(pid, kind, data) {
            take(frame)?;
        }
    }
    Ok(())
}

/// A table that fits into one packet, as FFmpeg writes them, without its checksum.
fn section(payload: &[u8], begins: bool) -> Option<&[u8]> {
    if !begins {
        return None;
    }
    let table = payload.get(1 + usize::from(*payload.first()?)..)?;
    let len = usize::from(table.get(1)? & 0x0F) << 8 | usize::from(*table.get(2)?);
    table.get(..(3 + len).checked_sub(4)?)
}

/// The streams in a program table.
fn streams(table: &[u8]) -> Vec<(u16, Kind)> {
    let word = |at: usize| Some(u16::from(*table.get(at)?) << 8 | u16::from(*table.get(at + 1)?));
    let mut found = Vec::new();
    let mut at = 12 + usize::from(word(10).unwrap_or(0) & 0x0FFF);
    while let (Some(kind), Some(pid), Some(info)) = (table.get(at), word(at + 1), word(at + 3)) {
        let kind = match kind {
            0x1B => Some(Kind::Video(VideoCodec::H264)),
            0x24 => Some(Kind::Video(VideoCodec::Hevc)),
            0x0F => Some(Kind::Audio),
            _ => None,
        };
        found.extend(kind.map(|kind| (pid & 0x1FFF, kind)));
        at += 5 + usize::from(info & 0x0FFF);
    }
    found
}

/// Takes the header off a packet of the elementary stream.
fn frame_from(pid: u16, kind: Kind, mut data: Vec<u8>) -> Option<Frame> {
    let head = data.first_chunk::<9>()?;
    if head[..3] != [0, 0, 1] {
        return None;
    }
    let (flags, header) = (head[7], 9 + usize::from(head[8]));
    let time = |at: usize| {
        let b: [u8; 5] = data.get(at..at + 5)?.try_into().ok()?;
        let ticks = i64::from(b[0] >> 1 & 7) << 30
            | i64::from(b[1]) << 22
            | i64::from(b[2] >> 1) << 15
            | i64::from(b[3]) << 7
            | i64::from(b[4] >> 1);
        Some(ticks * 100 / 9)
    };
    if flags & 0x80 == 0 || data.len() <= header {
        return None;
    }
    let pts_us = time(9)?;
    let dts_us = if flags & 0x40 != 0 { time(14)? } else { pts_us };
    data.drain(..header);
    Some(Frame {
        pid,
        kind,
        pts_us,
        dts_us,
        data,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zergvod_core::ClipSidecar;

    #[test]
    fn picture_sizes_come_from_the_stream() {
        // 1920x1080 with cropping, as x264 and Quick Sync write it.
        let sps = [
            0x67, 0x64, 0x00, 0x28, 0xAC, 0xD9, 0x40, 0x78, 0x02, 0x27, 0xE5, 0xC0, 0x44, 0x00,
            0x00, 0x03, 0x00, 0x04, 0x00, 0x00, 0x03, 0x00, 0xF0, 0x3C, 0x60, 0xC6, 0x58,
        ];
        assert_eq!(picture_size(VideoCodec::H264, &sps), Some((1_920, 1_080)));
        assert_eq!(picture_size(VideoCodec::H264, &sps[..6]), None);
        // 1920x1080 from x265.
        let hevc = [
            0x42, 0x01, 0x01, 0x01, 0x60, 0x00, 0x00, 0x03, 0x00, 0x90, 0x00, 0x00, 0x03, 0x00,
            0x00, 0x03, 0x00, 0x78, 0xA0, 0x03, 0xC0, 0x80, 0x10, 0xE5, 0x96, 0x56, 0x69, 0x24,
            0xCA, 0xE0, 0x10,
        ];
        assert_eq!(picture_size(VideoCodec::Hevc, &hevc), Some((1_920, 1_080)));
    }

    #[test]
    fn gaps_in_the_sound_are_filled_and_repeats_are_dropped() {
        let config = AudioTrackConfig::new_aac(3, "Discord", 48_000, 1);
        let mut track = SoundTrack::new(&config);
        // One AAC frame of 9 bytes, mono at 48 kHz, with its header.
        let adts = [0xFF, 0xF1, 0x4C, 0x40, 0x01, 0x3F, 0xFC, 7, 8];
        let mut add = |ms: i64| {
            let frame = Frame {
                pid: 0x103,
                kind: Kind::Audio,
                pts_us: ms * 1_000,
                dts_us: ms * 1_000,
                data: adts.repeat(2),
            };
            let packets = track.packets(&frame);
            let own = packets.iter().filter(|p| p.data[..] == [7, 8]).count();
            (packets.len(), own)
        };
        assert_eq!(add(1_000), (2, 2));
        assert_eq!(add(1_043), (2, 2));
        // 100 ms are missing: five packets, filled with four of silence.
        assert_eq!(add(1_186), (6, 2));
        assert_eq!(add(1_143), (0, 0));
        assert_eq!(add(1_229), (2, 2));
    }

    /// Makes a session of version 4 with FFmpeg, without the parameter sets at its start.
    #[test]
    fn a_session_of_version_4_is_joined() {
        let dir = tempfile::tempdir().expect("tempdir");
        let parts = dir.path().join(".parts_20261228_120025_x");
        std::fs::create_dir(&parts).expect("folder");
        let made = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("testsrc=size=320x180:rate=30:duration=9")
            .args(["-f", "lavfi", "-i", "sine=duration=9:sample_rate=48000"])
            .args(["-map", "0:v", "-map", "1:a", "-map", "1:a"])
            .args([
                "-c:v", "libx264", "-g", "30", "-bf", "0", "-pix_fmt", "yuv420p",
            ])
            .args([
                "-c:a",
                "aac",
                "-ac",
                "1",
                "-f",
                "segment",
                "-segment_time",
                "3",
            ])
            .args(["-segment_format", "mpegts"])
            .arg(parts.join("part_%06d.ts"))
            .status();
        // Only the computer of a developer has it.
        if !made.is_ok_and(|status| status.success()) {
            return;
        }
        std::fs::remove_file(parts.join("part_000000.ts")).expect("first part");
        let state = r#"{"armedUtc":"2026-12-28T06:29:52.5000000Z",
            "sessionStartUtc":"2026-12-28T06:29:55.0000000Z",
            "markers":[{"utc":"2026-12-28T06:29:57.5000000Z","label":"Marker 1"}]}"#;
        std::fs::write(parts.join("state.json"), state).expect("state");
        // A crash cuts the last part off in the middle of a packet.
        let last = parts.join("part_000002.ts");
        let bytes = std::fs::read(&last).expect("last part");
        std::fs::write(&last, &bytes[..bytes.len() - 1_000]).expect("cut");

        let out = dir.path().join("Sessions");
        let names = ["Full Mix", "Albion"];
        let job = ExportJob::default();
        let made = recover_v4_session(&parts, &out, &names, &job).expect("recovered");
        assert_eq!(made.len(), 1);
        let sidecar = ClipSidecar::load(&sidecar_path_for_clip(&made[0])).expect("sidecar");
        assert_eq!((sidecar.width, sidecar.height), (320, 180));
        assert_eq!(sidecar.audio_track_names, names);
        assert!(
            (5_700..=6_100).contains(&sidecar.duration_ms),
            "{sidecar:?}"
        );
        // The first part had three seconds.
        let start = time::parse_iso_utc("2026-12-28T06:29:55.5Z").expect("time");
        assert!(
            (sidecar.start_unix_ms - start).abs() < 100,
            "{}",
            sidecar.start_unix_ms
        );
        assert!((1_900..=2_100).contains(&sidecar.markers[0].t_ms));
        assert_eq!(std::fs::read_dir(&parts).expect("parts").count(), 3);
        assert_eq!(std::fs::read_dir(&out).expect("out").count(), 2);
    }

    /// Set `ZERGVOD_TEST_PARTS` to a copy of a real folder.
    #[test]
    #[ignore = "needs a real session"]
    fn a_real_session_is_joined() {
        let parts = PathBuf::from(std::env::var("ZERGVOD_TEST_PARTS").expect("folder"));
        let out = PathBuf::from(std::env::var("ZERGVOD_TEST_OUT").expect("folder"));
        let made = recover_v4_session(&parts, &out, &[], &ExportJob::default()).expect("video");
        println!("{made:?}");
    }
}
