//! Clips to send: cut without loss when that fits, otherwise encoded to the size asked for.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zergvod_core::{Peaks, VideoCodec};

#[cfg(not(target_os = "windows"))]
use crate::ffmpeg as encoder;
use crate::trim::{secs_to_us, ClipInfo, CopyPlan, Sound, SourceClip};
#[cfg(target_os = "windows")]
use crate::win_transcode as encoder;
use crate::{ExportError, ExportJob, ExportResult};

/// How long the picture stops for a drawing.
pub const FREEZE_SECS: f64 = 3.0;

/// GIF files get very large after that.
pub const GIF_MAX_SECS: f64 = 15.0;

/// The part of the size limit that a file may use.
const FULL: f64 = 0.98;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareFormat {
    #[default]
    Video,
    /// The middle of the picture as 9:16.
    Vertical,
    Gif,
}

/// The picture stops here with a drawing on it.
#[derive(Debug, Clone)]
pub struct Freeze {
    /// Seconds in the recording.
    pub t: f64,
    /// As large as the picture, and transparent where nothing is drawn.
    pub png: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct ShareRequest {
    pub input: PathBuf,
    pub out_dir: PathBuf,
    /// In seconds.
    pub start: f64,
    pub end: f64,
    /// 0 for no limit.
    pub limit_mb: f64,
    /// Audio tracks to mix, by position. Empty for the first one.
    pub tracks: Vec<usize>,
    /// Becomes the name of the file. Empty for the name of the recording.
    pub label: String,
    pub format: ShareFormat,
    /// Shown on the whole clip. As large as the picture, and transparent where nothing is.
    pub stamp_png: Option<Vec<u8>>,
    pub freezes: Vec<Freeze>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareOutcome {
    pub path: PathBuf,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// What an encode has to aim at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizePlan {
    pub video_kbps: u32,
    pub audio_kbps: u32,
    /// Of the shorter side of the picture.
    pub height: u32,
    /// The most pictures per second.
    pub fps: u32,
}

/// Picture size and frame rate that look good at a bitrate.
fn picture_for(video_kbps: u32) -> (u32, u32) {
    let height = match video_kbps {
        3_000.. => 1_080,
        1_100.. => 720,
        550.. => 540,
        _ => 480,
    };
    (height, if video_kbps >= 4_500 { 60 } else { 30 })
}

/// How to get a clip of this length under a limit. `None` if it is too long for that.
pub fn plan_size(seconds: f64, limit_mb: f64, source_height: u32) -> Option<SizePlan> {
    let fit = |height: u32| match source_height {
        0 => height,
        source => height.min(source) & !1,
    };
    if limit_mb <= 0.0 {
        return Some(SizePlan {
            video_kbps: 10_000,
            audio_kbps: 160,
            height: if source_height == 0 {
                1_080
            } else {
                source_height & !1
            },
            fps: 60,
        });
    }
    let total = limit_mb * 8.0 * 1_024.0 * 0.92 / seconds.max(1.0);
    let audio_kbps = if total < 1_100.0 {
        64
    } else if limit_mb <= 10.0 {
        96
    } else {
        128
    };
    let video_kbps = (total - f64::from(audio_kbps)).clamp(0.0, 14_000.0) as u32;
    if video_kbps < 250 {
        return None;
    }
    let (height, fps) = picture_for(video_kbps);
    Some(SizePlan {
        video_kbps,
        audio_kbps,
        height: fit(height),
        fps,
    })
}

/// One encode, without the size to aim at.
#[derive(Clone, Copy)]
pub(crate) struct Encode<'a> {
    pub input: &'a Path,
    pub output: &'a Path,
    pub info: &'a ClipInfo,
    /// Where the part begins in `input`, and how long it is, in seconds.
    pub start: f64,
    pub seconds: f64,
    /// Audio tracks to mix, by position.
    pub tracks: &'a [usize],
    pub vertical: bool,
    pub stamp: Option<&'a [u8]>,
    /// Seconds from the start of the part, in order, with the picture to show.
    pub freezes: &'a [(f64, &'a [u8])],
}

/// The part of the source that is in the picture, and the size it gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Frame {
    pub crop_x: u32,
    pub crop_w: u32,
    pub width: u32,
    pub height: u32,
}

impl Frame {
    /// `short_side` is the height of a wide picture and the width of a 9:16 one.
    pub(crate) fn new(source: (u32, u32), short_side: u32, vertical: bool) -> Self {
        let (src_w, src_h) = (source.0.max(2), source.1.max(2));
        if !vertical {
            let height = short_side.max(64) & !1;
            let width = u64::from(src_w) * u64::from(height) / u64::from(src_h);
            return Self {
                crop_x: 0,
                crop_w: src_w,
                width: (width as u32).max(64) & !1,
                height,
            };
        }
        // Pictures that are already narrower keep their full width.
        let crop_w = ((src_h * 9 / 16) & !1).clamp(2, src_w);
        let width = short_side.clamp(64, 1_080) & !1;
        Self {
            crop_x: ((src_w - crop_w) / 2) & !1,
            crop_w,
            width,
            height: (width * 16 / 9) & !1,
        }
    }
}

/// Every how many pictures one is kept, and the frame rate that gives.
pub(crate) fn frame_step(source_fps: u32, most: u32) -> (u32, u32) {
    let source = source_fps.clamp(10, 240);
    // Some tolerance, so that 61 pictures per second do not become 30.
    let step = (f64::from(source) / f64::from(most) - 0.1).ceil().max(1.0) as u32;
    (step, (source / step).max(1))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct GifPlan {
    /// The most pixels it may be wide.
    pub width: u32,
    pub max_bytes: u64,
}

pub(crate) struct Gif {
    pub width: u32,
    pub height: u32,
    /// An estimate if the encoder stopped early, because the file is far too large.
    pub bytes: u64,
}

pub(crate) fn gif_size(width: u32, height: u32, most: u32) -> (u32, u32) {
    let out_w = width.clamp(64, most) & !1;
    let out_h = u64::from(height) * u64::from(out_w) / u64::from(width.max(1));
    (out_w, (out_h as u32).max(48) & !1)
}

/// Loudness of a recording, one value for every 100 ms.
pub(crate) struct LevelMeter {
    samples_per_level: u32,
    count: u32,
    power: f64,
    pub levels: Vec<f32>,
}

impl LevelMeter {
    pub(crate) fn new(samples_per_level: u32) -> Self {
        Self {
            samples_per_level,
            count: 0,
            power: 0.0,
            levels: Vec::new(),
        }
    }

    pub(crate) fn add(&mut self, pcm: &[u8]) {
        for sample in pcm.as_chunks::<2>().0 {
            let sample = f64::from(i16::from_le_bytes(*sample)) / 32_768.0;
            self.power += sample * sample;
            self.count += 1;
            if self.count == self.samples_per_level {
                let level = (self.power / f64::from(self.count)).sqrt();
                self.levels.push(level as f32);
                (self.count, self.power) = (0, 0.0);
            }
        }
    }
}

/// How loud the callers are over the whole recording: Discord, else TeamSpeak, else the first
/// track. `None` if there is nothing to hear.
pub fn measure_peaks(input: &Path, job: &ExportJob) -> ExportResult<Option<Peaks>> {
    /// Quieter than this is noise.
    const LOUD: f32 = 260.0 / 32_768.0;
    let source = SourceClip::open(input)?;
    let info = source.info();
    let names = &info.audio_track_names;
    let voice = |name: &str| names.iter().position(|n| n == name);
    let first = (!names.is_empty()).then_some(0);
    let tracks = [voice("Discord"), voice("TeamSpeak"), first];
    for track in tracks.into_iter().flatten() {
        let levels = if source.needs_copy() {
            let name = format!("zergvod-{}-{track}.tmp.mp4", std::process::id());
            let sound = TempFile(std::env::temp_dir().join(name));
            let plan = CopyPlan {
                parts: &[(0, info.duration_ms as i64 * 1_000)],
                without_video: true,
                sound: Sound::Tracks(&[track]),
                ..CopyPlan::default()
            };
            source.copy(&sound.0, plan, job)?;
            encoder::sound_levels(&sound.0, 0, info.duration_ms, job)?
        } else {
            encoder::sound_levels(input, track, info.duration_ms, job)?
        };
        if track == 0 || levels.iter().any(|&level| level > LOUD) {
            let secs = levels.len() as f64 / 10.0;
            return Ok(Peaks::from_levels(&levels, secs, &names[track]));
        }
    }
    Ok(None)
}

/// A file that is deleted when the work with it is over.
pub(crate) struct TempFile(pub PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Makes a clip to send. The result is never larger than the limit.
pub fn share(req: &ShareRequest, job: &ExportJob) -> ExportResult<ShareOutcome> {
    let source = SourceClip::open(&req.input)?;
    let info = source.info();
    let start = req.start.max(0.0);
    let end = req.end.min(info.duration_ms as f64 / 1_000.0);
    let seconds = end - start;
    if seconds.is_nan() || seconds < 1.0 {
        return Err(ExportError::Failed("Pick at least one second.".into()));
    }
    std::fs::create_dir_all(&req.out_dir)
        .map_err(|e| ExportError::Failed(format!("Cannot create the folder: {e}")))?;

    let mut name = slug(&req.label);
    if name.is_empty() {
        let stem = req.input.file_stem().unwrap_or_default();
        name = stem.to_string_lossy().into_owned();
    }
    name = format!("{name}_{}-{}", clock(start), clock(end));
    if req.format == ShareFormat::Vertical {
        name.push_str("_9x16");
    }
    // The daemon removes files with these endings if a crash leaves them behind.
    let temp = |ending: &str| TempFile(req.out_dir.join(format!("{name}{ending}")));

    if req.format == ShareFormat::Gif {
        let made = temp(".gif.tmp");
        let encode = Encode {
            input: &req.input,
            output: &made.0,
            info: &info,
            start,
            seconds: seconds.min(GIF_MAX_SECS),
            tracks: &[],
            vertical: false,
            stamp: None,
            freezes: &[],
        };
        // Reading begins at the start of a file, so a long recording is cut first.
        let part = cut_for_encode(&source, &encode, temp(".cut.mp4.tmp.mp4"), job)?;
        let encode = match &part {
            Some((file, start)) => Encode {
                input: &file.0,
                start: *start,
                ..encode
            },
            None => encode,
        };
        let gif = gif_to_fit(&encode, req.limit_mb, job)?;
        let (path, bytes) = publish(&made, &req.out_dir, &name, "gif")?;
        return Ok(ShareOutcome {
            path,
            bytes,
            width: gif.width,
            height: gif.height,
            fps: 12,
        });
    }

    let mut tracks: Vec<usize> = req.tracks.clone();
    tracks.retain(|&t| t < info.audio_track_names.len());
    tracks.sort_unstable();
    tracks.dedup();
    if tracks.is_empty() && !info.audio_track_names.is_empty() {
        tracks.push(0);
    }
    let freezes = freeze_moments(&req.freezes, start, seconds);
    let max_bytes = (req.limit_mb > 0.0).then_some(req.limit_mb * 1_024.0 * 1_024.0 * FULL);
    let fits = |bytes: u64| max_bytes.is_none_or(|max| bytes as f64 <= max);
    let made = temp(".mp4.tmp");

    let part = (source.keyframe_before(secs_to_us(start)), secs_to_us(end));
    let unchanged =
        req.format == ShareFormat::Video && req.stamp_png.is_none() && freezes.is_empty();
    // Chat apps play H.264 everywhere, and other formats only on some systems.
    let plays = max_bytes.is_none() || info.codec == VideoCodec::H264;
    let mut done = false;
    if unchanged && plays && fits(source.bytes_in(part, &tracks)) {
        let sound = match tracks.len() {
            0 | 1 => Sound::Tracks(&tracks),
            _ => mix_for_copy(&source, &info, part, &tracks, &temp, job)?,
        };
        let plan = CopyPlan {
            parts: &[part],
            sound,
            ..CopyPlan::default()
        };
        done = fits(source.copy(&made.0, plan, job)?.0.bytes_written);
    }
    if !done {
        let encoded = temp(".new.mp4.tmp.mp4");
        let encode = Encode {
            input: &req.input,
            output: &encoded.0,
            info: &info,
            start,
            seconds,
            tracks: &tracks,
            vertical: req.format == ShareFormat::Vertical,
            stamp: req.stamp_png.as_deref(),
            freezes: &freezes,
        };
        let part = cut_for_encode(&source, &encode, temp(".cut.mp4.tmp.mp4"), job)?;
        let all: Vec<usize> = (0..tracks.len()).collect();
        let encode = match &part {
            Some((file, start)) => Encode {
                input: &file.0,
                start: *start,
                tracks: &all,
                ..encode
            },
            None => encode,
        };
        encode_to_fit(&encode, &made.0, req.limit_mb, fits, job)?;
    }
    let (path, bytes) = publish(&made, &req.out_dir, &name, "mp4")?;
    let info = SourceClip::open(&path)?.info();
    Ok(ShareOutcome {
        path,
        bytes,
        width: info.width,
        height: info.height,
        fps: info.fps,
    })
}

/// A GIF has no bitrate to choose, so it gets smaller until it fits.
fn gif_to_fit(encode: &Encode, limit_mb: f64, job: &ExportJob) -> ExportResult<Gif> {
    const SMALLEST: u32 = 200;
    let mut plan = GifPlan {
        width: 480,
        max_bytes: if limit_mb > 0.0 {
            (limit_mb * 1_024.0 * 1_024.0 * FULL) as u64
        } else {
            u64::MAX
        },
    };
    loop {
        let gif = encoder::encode_gif(encode, plan, job)?;
        if gif.bytes <= plan.max_bytes {
            return Ok(gif);
        }
        if plan.width == SMALLEST {
            return Err(ExportError::Failed(format!(
                "Couldn't get it under {limit_mb} MB. Try a shorter part."
            )));
        }
        // Small pictures have more detail per pixel, so it takes a little less than the area says.
        let shrink = (plan.max_bytes as f64 / gif.bytes as f64).sqrt() * 0.92;
        plan.width = ((f64::from(gif.width) * shrink) as u32).max(SMALLEST);
    }
}

/// Encodes, looks at the real size, and tries again with less data if it is too large.
fn encode_to_fit(
    encode: &Encode,
    output: &Path,
    limit_mb: f64,
    fits: impl Fn(u64) -> bool,
    job: &ExportJob,
) -> ExportResult<()> {
    let length = encode.seconds + FREEZE_SECS * encode.freezes.len() as f64;
    let mut plan = plan_size(length, limit_mb, encode.info.height).ok_or_else(|| {
        ExportError::Failed(format!(
            "Too long for {limit_mb} MB. Shorten it or pick a bigger size."
        ))
    })?;
    if encode.vertical {
        // Upscaled, because phones expect this size.
        plan.height = picture_for(plan.video_kbps).0;
    }
    for attempt in 0..4 {
        encoder::encode_video(encode, &plan, job)?;
        // Written again by our own muxer: ready to stream, with the right colours and names.
        let made = SourceClip::open(encode.output)?;
        let bytes = made.copy(output, CopyPlan::default(), job)?.0.bytes_written;
        if fits(bytes) {
            return Ok(());
        }
        let total = f64::from(plan.video_kbps + plan.audio_kbps);
        let ratio = limit_mb * 1_024.0 * 1_024.0 * 0.88 / bytes as f64;
        plan.video_kbps = ((total * ratio) as u32)
            .saturating_sub(plan.audio_kbps)
            .max(100);
        // The encoder gave more than it was asked for, so the picture is too busy for this size.
        let (height, fps) = match attempt {
            0 => picture_for(plan.video_kbps),
            _ => (480, 30),
        };
        plan.height = plan.height.min(height);
        plan.fps = plan.fps.min(fps);
    }
    Err(ExportError::Failed(format!(
        "Couldn't get it under {limit_mb} MB. Try a shorter part."
    )))
}

/// Copies the part to encode into a file of its own, with the chosen tracks only, and says where
/// the part begins in there. `None` if the encode can use the whole file.
fn cut_for_encode(
    source: &SourceClip,
    encode: &Encode,
    file: TempFile,
    job: &ExportJob,
) -> ExportResult<Option<(TempFile, f64)>> {
    let from_us = source.keyframe_before(secs_to_us(encode.start));
    let to_us = secs_to_us(encode.start + encode.seconds);
    let total_us = encode.info.duration_ms as i64 * 1_000;
    if from_us <= 0 && to_us >= total_us - 1_000_000 && !source.needs_copy() {
        return Ok(None);
    }
    let plan = CopyPlan {
        // A little more, so that the last picture and its sound are there.
        parts: &[(from_us, to_us + 200_000)],
        sound: Sound::Tracks(encode.tracks),
        ..CopyPlan::default()
    };
    source.copy(&file.0, plan, job)?;
    Ok(Some((file, encode.start - from_us as f64 / 1e6)))
}

/// Several tracks as one, for a copy of the pictures between `part`.
fn mix_for_copy(
    source: &SourceClip,
    info: &ClipInfo,
    part: (i64, i64),
    tracks: &[usize],
    temp: &impl Fn(&str) -> TempFile,
    job: &ExportJob,
) -> ExportResult<Sound<'static>> {
    let (cut, mixed) = (temp(".cut.mp4.tmp.mp4"), temp(".mix.mp4.tmp.mp4"));
    let plan = CopyPlan {
        parts: &[part],
        without_video: true,
        sound: Sound::Tracks(tracks),
        ..CopyPlan::default()
    };
    source.copy(&cut.0, plan, job)?;
    let all: Vec<usize> = (0..tracks.len()).collect();
    let encode = Encode {
        input: &cut.0,
        output: &mixed.0,
        info,
        start: 0.0,
        seconds: (part.1 - part.0) as f64 / 1e6,
        tracks: &all,
        vertical: false,
        stamp: None,
        freezes: &[],
    };
    encoder::mix_sound(&encode, 160, job)?;
    let (config, packets) = crate::trim::read_sound(&mixed.0)?;
    Ok(Sound::New(config, packets))
}

/// Gives a finished file its name. One from an earlier export of the same part is replaced.
fn publish(made: &TempFile, dir: &Path, name: &str, ext: &str) -> ExportResult<(PathBuf, u64)> {
    let failed = |e: String| ExportError::Failed(format!("Cannot save the file: {e}"));
    let bytes = std::fs::metadata(&made.0)
        .map_err(|e| failed(e.to_string()))?
        .len();
    let mut path = dir.join(format!("{name}.{ext}"));
    // It stays if another program has it open.
    let _ = std::fs::remove_file(&path);
    if path.exists() {
        path = unique_sibling_path(dir, name, "", ext);
    }
    zergvod_core::config::atomic_rename_with_retry(&made.0, &path)
        .map_err(|e| failed(e.to_string()))?;
    Ok((path, bytes))
}

/// When the picture stops, in seconds from `start`. Two drawings on one moment give one stop.
fn freeze_moments(freezes: &[Freeze], start: f64, seconds: f64) -> Vec<(f64, &[u8])> {
    let mut moments: Vec<(f64, &[u8])> = Vec::new();
    for freeze in freezes {
        if freeze.t < start || freeze.t >= start + seconds {
            continue;
        }
        let t = (freeze.t - start).min(seconds - 0.1).max(0.05);
        if moments.iter().all(|(other, _)| (other - t).abs() >= 0.08) {
            moments.push((t, &freeze.png));
        }
    }
    moments.sort_by(|a, b| a.0.total_cmp(&b.0));
    moments
}

/// First free `<stem><suffix>.<ext>` in `parent`, numbered when the name is taken.
pub fn unique_sibling_path(parent: &Path, stem: &str, suffix: &str, ext: &str) -> PathBuf {
    let numbered = (2..1_000u32).map(|n| format!("_{n}"));
    let last = format!("_{}", std::process::id());
    std::iter::once(String::new())
        .chain(numbered)
        .map(|number| parent.join(format!("{stem}{suffix}{number}.{ext}")))
        .find(|path| !path.exists())
        .unwrap_or_else(|| parent.join(format!("{stem}{suffix}{last}.{ext}")))
}

/// Letters and digits of a title, with one `_` for what is between the words.
fn slug(label: &str) -> String {
    const MOST: usize = 42;
    let mut out = String::new();
    for c in label.trim().chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if matches!(c, ' ' | '-' | '_') && !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
        if out.chars().count() >= MOST {
            break;
        }
    }
    out.trim_matches('_').to_string()
}

/// `05m09` for a file name.
fn clock(secs: f64) -> String {
    let secs = secs.max(0.0) as u64;
    format!("{:02}m{:02}", secs / 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_the_ones_of_version_4() {
        let plan = |secs, mb| {
            let p = plan_size(secs, mb, 1_080)?;
            Some((p.video_kbps, p.audio_kbps, p.height, p.fps))
        };
        assert_eq!(plan(25.0, 10.0), Some((2_918, 96, 720, 30)));
        assert_eq!(plan(60.0, 10.0), Some((1_160, 96, 720, 30)));
        assert_eq!(plan(240.0, 10.0), Some((250, 64, 480, 30)));
        assert_eq!(plan(241.0, 10.0), None);
        assert_eq!(plan(60.0, 50.0), Some((6_152, 128, 1_080, 60)));
        assert_eq!(plan(9_000.0, 0.0), Some((10_000, 160, 1_080, 60)));
        // Never larger than the recording.
        assert_eq!(plan_size(60.0, 50.0, 719).map(|p| p.height), Some(718));
        assert_eq!(
            plan_size(0.0, 50.0, 1_440).map(|p| p.video_kbps),
            Some(14_000)
        );
    }

    #[test]
    fn names_of_shared_clips() {
        assert_eq!(
            slug("  Kill: Zoë the 2nd - big_ fight!"),
            "Kill_Zoë_the_2nd_big_fight"
        );
        assert_eq!(slug("???"), "");
        assert_eq!(slug(&"ab ".repeat(40)).chars().count(), 41);
        assert_eq!(
            (clock(309.9), clock(7_503.0)),
            ("05m09".into(), "125m03".into())
        );
    }

    #[test]
    fn drawings_stop_the_picture_once_per_moment() {
        let at = |t| Freeze { t, png: vec![] };
        let freezes = [
            at(19.0),
            at(12.0),
            at(12.05),
            at(10.0),
            at(9.9),
            at(20.0),
            at(19.99),
        ];
        let moments: Vec<f64> = freeze_moments(&freezes, 10.0, 10.0)
            .iter()
            .map(|m| (m.0 * 100.0).round() / 100.0)
            .collect();
        assert_eq!(moments, [0.05, 2.0, 9.0, 9.9]);
    }

    #[test]
    fn frames_keep_their_shape() {
        let frame = |src, short, vertical| {
            let f = Frame::new(src, short, vertical);
            (f.crop_x, f.crop_w, f.width, f.height)
        };
        assert_eq!(frame((1_920, 1_080), 720, false), (0, 1_920, 1_280, 720));
        assert_eq!(frame((3_440, 1_440), 480, false), (0, 3_440, 1_146, 480));
        assert_eq!(frame((1_920, 1_080), 1_080, true), (656, 606, 1_080, 1_920));
        assert_eq!(frame((400, 1_080), 720, true), (0, 400, 720, 1_280));
        assert_eq!(frame_step(60, 30), (2, 30));
        assert_eq!(frame_step(61, 60), (1, 61));
        assert_eq!(frame_step(144, 60), (3, 48));
        assert_eq!(frame_step(30, 60), (1, 30));
        assert_eq!(frame_step(120, 30), (4, 30));
    }
}
