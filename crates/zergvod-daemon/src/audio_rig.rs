//! All sound of one capture session: opens the sources, keeps every track on the video clock, mixes
//! the Full Mix, and measures who is loud when.

use std::collections::VecDeque;

use tracing::warn;
use zergvod_audio::{
    AudioBackend, AudioCaptureStream, AudioEncoder, AudioSourceSpec, SoftKneeLimiter,
    TARGET_SAMPLE_RATE,
};
use zergvod_capture::CaptureBackend;
use zergvod_core::{AppConfig, AudioTrackConfig, EncodedPacket, MicInputMode, Peaks, TalkSpan};
use zergvod_export::share::FULL_MIX_TRACK_NAME;

use crate::capture_target::pick_window;

/// The game whose sound gets its own track.
pub(crate) struct GameSound {
    pub track_name: &'static str,
    pub process_name: String,
    pub pid: Option<u32>,
}

struct Track {
    stream: Box<dyn AudioCaptureStream>,
    /// `None` for a source that is only heard in the Full Mix.
    encoder: Option<Box<dyn AudioEncoder>>,
    name: &'static str,
    gain: f32,
    limiter: Option<SoftKneeLimiter>,
    /// Samples handled so far. This alone decides where the next sample lands on the timeline.
    frames: i64,
    in_mix: bool,
    meter: Meter,
}

/// The "Full Mix" track: everything the viewer should hear, in one track that every player plays.
struct FullMix {
    encoder: Box<dyn AudioEncoder>,
    limiter: SoftKneeLimiter,
    /// Sum of the sources from `start_frame` on, stereo interleaved.
    pending: Vec<f32>,
    start_frame: i64,
    meter: Meter,
}

impl FullMix {
    fn add(&mut self, at_frame: i64, stereo: &[f32]) {
        let base = ((at_frame - self.start_frame).max(0) * 2) as usize;
        if self.pending.len() < base + stereo.len() {
            self.pending.resize(base + stereo.len(), 0.0);
        }
        for (dst, s) in self.pending[base..].iter_mut().zip(stereo) {
            *dst += s;
        }
    }

    /// Takes the part that every source has reached. `ready_to` is the slowest one.
    fn take_ready(&mut self, ready_to: i64) -> Option<(i64, Vec<f32>)> {
        let n = ((ready_to - self.start_frame).max(0) * 2) as usize;
        let n = n.min(self.pending.len());
        if n == 0 {
            return None;
        }
        let mut out: Vec<f32> = self.pending.drain(..n).collect();
        self.limiter.process_in_place(&mut out);
        self.meter.add(&out);
        let at = self.start_frame;
        self.start_frame += (n / 2) as i64;
        Some((at, out))
    }
}

/// Loudness of a track over time. Levels only, never what is said.
#[derive(Default)]
struct Meter {
    frames: i64,
    block_power: f64,
    level_power: f64,
    /// One value for every 100 ms, the first one at `first_level * 100 ms`.
    levels: VecDeque<f32>,
    first_level: i64,
    /// Start and end of loud stretches, in samples.
    loud: Vec<(i64, i64)>,
}

impl Meter {
    const BLOCK: i64 = TARGET_SAMPLE_RATE as i64 / 100;
    const LEVEL: i64 = TARGET_SAMPLE_RATE as i64 / 10;
    /// About -42 dBFS.
    const LOUD: f64 = 260.0 / 32_768.0;
    /// Shorter pauses do not end a stretch.
    const HOLD: i64 = Self::BLOCK * 40;
    const SHORTEST: i64 = Self::BLOCK * 25;

    fn add(&mut self, stereo: &[f32]) {
        for frame in stereo.as_chunks::<2>().0 {
            let (l, r) = (f64::from(frame[0]), f64::from(frame[1]));
            self.block_power += l * l + r * r;
            self.frames += 1;
            if self.frames % Self::BLOCK == 0 {
                self.end_block();
            }
        }
    }

    fn end_block(&mut self) {
        let rms = (self.block_power / (Self::BLOCK * 2) as f64).sqrt();
        if rms > Self::LOUD {
            match self.loud.last_mut() {
                Some(last) if self.frames - Self::BLOCK - last.1 <= Self::HOLD => {
                    last.1 = self.frames;
                }
                _ => self.loud.push((self.frames - Self::BLOCK, self.frames)),
            }
        }
        self.level_power += self.block_power;
        self.block_power = 0.0;
        if self.frames % Self::LEVEL == 0 {
            let rms = (self.level_power / (Self::LEVEL * 2) as f64).sqrt();
            self.levels.push_back(rms as f32);
            self.level_power = 0.0;
        }
    }

    /// Silence where nothing was measured yet.
    fn levels(&self, from: i64, to: i64) -> Vec<f32> {
        let skip = (from / Self::LEVEL - self.first_level).max(0) as usize;
        let count = ((to - from) / Self::LEVEL).max(0) as usize;
        let known = self.levels.iter().skip(skip).take(count).copied();
        let silence = std::iter::repeat(0.0);
        known.chain(silence).take(count).collect()
    }

    fn talk(&self, from: i64, to: i64, who: &str) -> impl Iterator<Item = TalkSpan> {
        let secs = |frames: i64| (frames as f64 / 480.0).round() / 100.0;
        let spans: Vec<TalkSpan> = self
            .loud
            .iter()
            .filter(|(start, end)| end - start >= Self::SHORTEST && *end > from && *start < to)
            .map(|(start, end)| {
                TalkSpan(
                    secs(start.max(&from) - from),
                    secs(end.min(&to) - from),
                    who.to_string(),
                )
            })
            .collect();
        spans.into_iter()
    }

    fn forget_before(&mut self, frame: i64) {
        while self.first_level < frame / Self::LEVEL && self.levels.pop_front().is_some() {
            self.first_level += 1;
        }
        self.loud.retain(|(_, end)| *end >= frame);
    }
}

/// All audio of one capture session.
pub(crate) struct AudioRig {
    tracks: Vec<Track>,
    mix: Option<FullMix>,
    excluded_app: Option<String>,
}

impl AudioRig {
    pub(crate) fn start(
        cfg: &AppConfig,
        cap_backend: &dyn CaptureBackend,
        aud_backend: &dyn AudioBackend,
        game: GameSound,
    ) -> Self {
        let audio = &cfg.audio;
        let mut rig = Self {
            tracks: Vec::new(),
            mix: None,
            excluded_app: None,
        };

        // Everything the PC plays, only for the mix.
        let excluded = app_hint(cap_backend, audio.excluded_app_hint.as_deref());
        let without_app = excluded.and_then(|(app, pid)| {
            let stream = app_loopback_spec(&app, pid, false).and_then(|spec| {
                let stream = aud_backend.start_capture(spec, false, false, false);
                stream
                    .inspect_err(|err| warn!(error = %err, "Cannot leave an app out of the sound"))
                    .ok()
            });
            rig.excluded_app = Some(app);
            stream
        });
        let everything = without_app.or_else(|| {
            let spec = system_source(audio.output_device_id.as_deref());
            let stream = aud_backend.start_capture(spec, false, false, false);
            stream
                .inspect_err(|err| warn!(error = %err, "System audio failed to start"))
                .ok()
        });
        if let Some(stream) = everything {
            rig.tracks.push(Track {
                stream,
                encoder: None,
                name: "System",
                gain: db_to_gain(audio.system_gain_db),
                limiter: None,
                frames: 0,
                in_mix: true,
                meter: Meter::default(),
            });
        }

        // Track 1 is the mix. Players show the tracks in this order.
        let mut next_track_id = 2u8;
        let mut encoder = |name: &str, kbps: u32| {
            let id = next_track_id;
            next_track_id += 1;
            aud_backend
                .create_aac_encoder(id, name, TARGET_SAMPLE_RATE, kbps * 1_000)
                .inspect_err(|err| warn!(track = name, error = %err, "Audio encoder failed"))
                .ok()
        };
        let apps = [
            (
                audio.track_game,
                game.track_name,
                game.process_name.as_str(),
                GAME_KBPS,
            ),
            (audio.track_discord, "Discord", "Discord*.exe", VOICE_KBPS),
            (
                audio.track_teamspeak,
                "TeamSpeak",
                "ts3client_win64.exe;TeamSpeak.exe",
                VOICE_KBPS,
            ),
        ];
        for (wanted, name, process, kbps) in apps {
            let pid = game.pid.filter(|_| name == game.track_name);
            let Some(spec) = wanted
                .then_some(process)
                .and_then(|process| isolated_source(cap_backend, process, pid))
            else {
                continue;
            };
            let stream = match aud_backend.start_capture(spec, false, false, false) {
                Ok(stream) => stream,
                Err(err) => {
                    warn!(track = name, error = %err, "This app gets no track of its own");
                    continue;
                }
            };
            if let Some(encoder) = encoder(name, kbps) {
                rig.tracks.push(Track {
                    stream,
                    encoder: Some(encoder),
                    name,
                    gain: 1.0,
                    limiter: audio.mix_limiter_enabled.then(SoftKneeLimiter::default),
                    frames: 0,
                    in_mix: false,
                    meter: Meter::default(),
                });
            }
        }

        let mic = (audio.track_mic || audio.mic_in_mix).then_some(&audio.mic_mode);
        if let Some(spec) = mic.and_then(|mode| mic_source(mode, aud_backend)) {
            match aud_backend.start_capture(
                spec,
                audio.xlr_auto_center,
                audio.mic_gate_enabled,
                audio.clean_mic_rnnoise,
            ) {
                Ok(stream) => rig.tracks.push(Track {
                    stream,
                    encoder: audio
                        .track_mic
                        .then(|| encoder("Mic", VOICE_KBPS))
                        .flatten(),
                    name: "Mic",
                    gain: db_to_gain(audio.mic_gain_db),
                    limiter: (audio.mic_gain_db > 0).then(SoftKneeLimiter::default),
                    frames: 0,
                    in_mix: audio.mic_in_mix,
                    meter: Meter::default(),
                }),
                Err(err) => warn!(error = %err, "Microphone failed to start"),
            }
        }

        if rig.tracks.iter().any(|t| t.in_mix) {
            match aud_backend.create_aac_encoder(
                1,
                FULL_MIX_TRACK_NAME,
                TARGET_SAMPLE_RATE,
                audio_bitrate_kbps(cfg) * 1_000,
            ) {
                Ok(encoder) => {
                    rig.mix = Some(FullMix {
                        encoder,
                        limiter: SoftKneeLimiter::default(),
                        pending: Vec::new(),
                        start_frame: 0,
                        meter: Meter::default(),
                    });
                }
                Err(err) => warn!(error = %err, "Full Mix encoder failed to start"),
            }
        }
        rig
    }

    pub(crate) fn track_names(&self) -> Vec<String> {
        let mix = self.mix.iter().map(|_| FULL_MIX_TRACK_NAME.to_string());
        let own = self.tracks.iter().filter(|t| t.encoder.is_some());
        mix.chain(own.map(|t| t.name.to_string())).collect()
    }

    pub(crate) fn track_configs(&self) -> Vec<AudioTrackConfig> {
        let mix = self.mix.iter().map(|m| m.encoder.track_config());
        let own = self.tracks.iter().filter_map(|t| t.encoder.as_ref());
        mix.chain(own.map(|e| e.track_config())).collect()
    }

    /// The app that is in the Full Mix although the user wanted it out.
    pub(crate) fn failed_to_exclude(&self) -> Option<&str> {
        let base = self.tracks.first().filter(|t| t.name == "System")?;
        let app = self.excluded_app.as_deref()?;
        base.stream.records_all_apps().then_some(app)
    }

    /// Encodes everything captured since the last call and keeps each track on the video clock.
    pub(crate) fn pump(&mut self, base_pts_us: i64, video_pts_us: i64) -> Vec<EncodedPacket> {
        let mut out = Vec::new();
        // Large enough for one silent video frame at 15 fps.
        static SILENCE: [f32; 4096 * 2] = [0.0; 4096 * 2];
        let Self { tracks, mix, .. } = self;
        for track in tracks.iter_mut() {
            for mut chunk in track.stream.drain_packets() {
                if track.gain != 1.0 {
                    for sample in &mut chunk.stereo_f32 {
                        *sample *= track.gain;
                    }
                }
                if let Some(limiter) = &mut track.limiter {
                    limiter.process_in_place(&mut chunk.stereo_f32);
                }
                let chunk_pts = (chunk.pts_us - base_pts_us).max(0);
                // Fill any gap (silence, device reconnect) with exact silence, so the samples in
                // the MP4 stay on the video timeline.
                let mut pad = compute_audio_gap_pad_frames(
                    frames_to_us(track.frames),
                    chunk_pts,
                    TARGET_SAMPLE_RATE,
                );
                while pad > 0 {
                    let take = pad.min(SILENCE.len() / 2);
                    track.encode(&SILENCE[..take * 2], mix, &mut out);
                    pad -= take;
                }
                let skip = align_chunk_to_clock(
                    frames_to_us(track.frames),
                    chunk_pts,
                    &mut chunk.stereo_f32,
                );
                track.encode(&chunk.stereo_f32[skip * 2..], mix, &mut out);
            }
            // Loopback devices send nothing while nothing plays. Fill in silence, but only after
            // >= 120 ms, so late Bluetooth/Sonar/WASAPI bursts never get false silence.
            let step = (TARGET_SAMPLE_RATE / 60) as usize;
            let mut fills = 0;
            while fills < 64
                && should_inject_silence(
                    frames_to_us(track.frames),
                    video_pts_us,
                    frames_to_us(step as i64),
                    AUDIO_SILENCE_GRACE_US,
                )
            {
                track.encode(&SILENCE[..step * 2], mix, &mut out);
                fills += 1;
            }
        }
        if let Some(mix) = mix {
            let slowest = tracks.iter().filter(|t| t.in_mix).map(|t| t.frames).min();
            if let Some((at, pcm)) = mix.take_ready(slowest.unwrap_or(0)) {
                if let Ok(packets) = mix.encoder.encode_stereo_f32(&pcm, frames_to_us(at)) {
                    out.extend(packets);
                }
            }
        }
        out
    }

    /// Loudness bars and engage spikes of a part, from the voice chat if someone spoke there.
    pub(crate) fn peaks(&self, from_us: i64, to_us: i64) -> Option<Peaks> {
        let (from, to) = (us_to_frames(from_us), us_to_frames(to_us));
        let voice = |name: &str| {
            let track = self.tracks.iter().find(|t| t.name == name)?;
            let levels = track.meter.levels(from, to);
            let spoke = levels.iter().any(|l| f64::from(*l) > Meter::LOUD);
            spoke.then_some((track.name, levels))
        };
        let mix = || {
            Some((
                FULL_MIX_TRACK_NAME,
                self.mix.as_ref()?.meter.levels(from, to),
            ))
        };
        let (source, levels) = voice("Discord")
            .or_else(|| voice("TeamSpeak"))
            .or_else(mix)?;
        Peaks::from_levels(&levels, (to_us - from_us) as f64 / 1e6, source)
    }

    /// Who talked when in a part, in seconds from its start.
    pub(crate) fn talk(&self, from_us: i64, to_us: i64) -> Vec<TalkSpan> {
        let (from, to) = (us_to_frames(from_us), us_to_frames(to_us));
        let mut spans: Vec<TalkSpan> = [
            ("Discord", "Discord"),
            ("TeamSpeak", "TeamSpeak"),
            ("Mic", "You"),
        ]
        .into_iter()
        .filter_map(|(name, who)| {
            let track = self.tracks.iter().find(|t| t.name == name)?;
            Some(track.meter.talk(from, to, who))
        })
        .flatten()
        .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        spans
    }

    /// Drops loudness values that no recording or clip can need any more.
    pub(crate) fn forget_before(&mut self, us: i64) {
        let frame = us_to_frames(us);
        let meters = self.tracks.iter_mut().map(|t| &mut t.meter);
        for meter in meters.chain(self.mix.iter_mut().map(|m| &mut m.meter)) {
            meter.forget_before(frame);
        }
    }

    /// Throws away what was captured while the video encoder was starting.
    pub(crate) fn discard_backlog(&mut self) {
        for t in &mut self.tracks {
            let _ = t.stream.drain_packets();
        }
    }

    pub(crate) fn flush(&mut self) -> Vec<EncodedPacket> {
        let mix = self.mix.iter_mut().map(|m| &mut m.encoder);
        let own = self.tracks.iter_mut().filter_map(|t| t.encoder.as_mut());
        mix.chain(own)
            .filter_map(|encoder| encoder.flush().ok())
            .flatten()
            .collect()
    }
}

impl Drop for AudioRig {
    fn drop(&mut self) {
        for t in &mut self.tracks {
            t.stream.stop();
        }
    }
}

impl Track {
    fn encode(&mut self, stereo: &[f32], mix: &mut Option<FullMix>, out: &mut Vec<EncodedPacket>) {
        if stereo.is_empty() {
            return;
        }
        if let Some(mix) = mix.as_mut().filter(|_| self.in_mix) {
            mix.add(self.frames, stereo);
        }
        if let Some(encoder) = &mut self.encoder {
            if let Ok(packets) = encoder.encode_stereo_f32(stereo, frames_to_us(self.frames)) {
                out.extend(packets);
            }
        }
        self.meter.add(stereo);
        self.frames += (stereo.len() / 2) as i64;
    }
}

const GAME_KBPS: u32 = 128;
/// Voices need less, and 96 is the lowest rate that every AAC encoder takes.
const VOICE_KBPS: u32 = 96;

fn db_to_gain(db: i32) -> f32 {
    10f32.powf(db as f32 / 20.0)
}

fn us_to_frames(us: i64) -> i64 {
    us * i64::from(TARGET_SAMPLE_RATE) / 1_000_000
}

#[cfg(target_os = "windows")]
fn system_source(device: Option<&str>) -> AudioSourceSpec {
    match device {
        Some(id) => AudioSourceSpec::OutputDevice(id.to_string()),
        None => AudioSourceSpec::SystemLoopback,
    }
}

#[cfg(not(target_os = "windows"))]
fn system_source(_device: Option<&str>) -> AudioSourceSpec {
    AudioSourceSpec::SystemLoopback
}

/// The sound of one app. `process` can hold several names, see `AudioSourceSpec::AppLoopback`.
#[cfg(target_os = "windows")]
fn isolated_source(
    _cap_backend: &dyn CaptureBackend,
    process: &str,
    _pid: Option<u32>,
) -> Option<AudioSourceSpec> {
    app_loopback_spec(process, None, true)
}

/// Here the app has to run already.
#[cfg(not(target_os = "windows"))]
fn isolated_source(
    cap_backend: &dyn CaptureBackend,
    process: &str,
    pid: Option<u32>,
) -> Option<AudioSourceSpec> {
    let name = process.split(['*', '.', ';']).next();
    let pid = pid.or_else(|| app_hint(cap_backend, name)?.1);
    app_loopback_spec(process, pid, true)
}

fn mic_source(mode: &MicInputMode, aud_backend: &dyn AudioBackend) -> Option<AudioSourceSpec> {
    match mode {
        MicInputMode::None => None,
        MicInputMode::Specific(id) => Some(AudioSourceSpec::MicDevice(id.clone())),
        MicInputMode::AutoSafe => {
            let devices = aud_backend.list_devices().unwrap_or_default();
            if aud_backend.bluetooth_headset_warning(&devices).is_some() {
                warn!("Skipping default Bluetooth mic under AutoSafe to preserve Hi-Fi A2DP audio");
                return None;
            }
            #[cfg(target_os = "windows")]
            let has_mic = zergvod_audio::win::wasapi::has_active_mic_endpoint();
            #[cfg(not(target_os = "windows"))]
            let has_mic = true;
            has_mic.then_some(AudioSourceSpec::DefaultMic)
        }
    }
}

/// Resolves the app a user picked to its process name, plus its process id if it runs right now.
fn app_hint(cap_backend: &dyn CaptureBackend, hint: Option<&str>) -> Option<(String, Option<u32>)> {
    let hint = hint.map(str::trim).filter(|h| !h.is_empty())?;
    let windows = cap_backend.enumerate_windows().unwrap_or_default();
    Some(match pick_window(windows, hint) {
        Some(w) if !w.process_name.is_empty() => (w.process_name, Some(w.pid)),
        Some(w) => (w.title, Some(w.pid)),
        None => (hint.to_string(), None),
    })
}

/// On Windows the audio thread follows the app by name, so it may start later or restart.
#[cfg(target_os = "windows")]
fn app_loopback_spec(app: &str, _pid: Option<u32>, include: bool) -> Option<AudioSourceSpec> {
    Some(AudioSourceSpec::AppLoopback {
        process_name: app.to_string(),
        include,
    })
}

/// Leaving one app out only works on Windows.
#[cfg(not(target_os = "windows"))]
fn app_loopback_spec(_app: &str, pid: Option<u32>, include: bool) -> Option<AudioSourceSpec> {
    pid.filter(|_| include)
        .map(|pid| AudioSourceSpec::ProcessLoopback {
            pid,
            include_tree: true,
        })
}

pub(crate) fn audio_bitrate_kbps(cfg: &AppConfig) -> u32 {
    cfg.audio.bitrate_kbps.clamp(96, 320)
}

fn frames_to_us(frames: i64) -> i64 {
    frames * 1_000_000 / i64::from(TARGET_SAMPLE_RATE)
}

/// Keeps a track from drifting off the clock over a long recording. Returns how many frames to
/// skip at the start of the chunk.
///
/// Sound cards run slightly fast or slow. One sample more or less per chunk is inaudible and
/// corrects far more than any real device drifts. A chunk that lies fully or partly in the past
/// (it arrived after silence was filled in) is cut.
fn align_chunk_to_clock(cursor_us: i64, chunk_pts_us: i64, stereo: &mut Vec<f32>) -> usize {
    const TOLERANCE_US: i64 = 1_000;
    let frames = stereo.len() / 2;
    let ahead_us = cursor_us - chunk_pts_us;
    if ahead_us > AUDIO_GAP_PAD_THRESHOLD_US {
        return ((ahead_us * i64::from(TARGET_SAMPLE_RATE) / 1_000_000) as usize).min(frames);
    }
    if ahead_us > TOLERANCE_US && frames > 1 {
        stereo.truncate((frames - 1) * 2);
    } else if ahead_us < -TOLERANCE_US && frames > 0 {
        stereo.extend_from_within((frames - 1) * 2..);
    }
    0
}

/// Minimum silence hysteresis gap (120 ms) before injecting synthetic silence into a loopback
/// track so 20-80 ms Bluetooth / Sonar / WASAPI bursts never cause audible clicks or A/V drift.
pub(crate) const AUDIO_SILENCE_GRACE_US: i64 = 120_000;

/// Minimum gap (> 1 AAC-LC frame = 1024 / 48000s = 21.333 ms) before padding exact silent PCM
/// samples ahead of resuming audio so contiguous AAC sample packing never accumulates A/V drift.
pub(crate) const AUDIO_GAP_PAD_THRESHOLD_US: i64 = 21_333;

/// Computes how many stereo PCM frames of silence must be padded before an audio chunk at
/// `chunk_pts_us` when the track's encoded cursor is at `pts_cursor_us`.
pub(crate) fn compute_audio_gap_pad_frames(
    pts_cursor_us: i64,
    chunk_pts_us: i64,
    sample_rate: u32,
) -> usize {
    let gap_us = chunk_pts_us.saturating_sub(pts_cursor_us);
    if gap_us <= AUDIO_GAP_PAD_THRESHOLD_US {
        return 0;
    }
    let sr = u64::from(sample_rate.max(8_000));
    let frames = ((gap_us as u64).saturating_mul(sr) + 500_000) / 1_000_000;
    // Cap at 5 seconds per burst to protect against clock anomalies while closing normal gaps.
    frames.min(sr * 5) as usize
}

/// Returns `true` only when an audio track trails the shared monotonic video clock by at least
/// `sil_dur_us + grace_us`.
pub(crate) fn should_inject_silence(
    pts_cursor_us: i64,
    rel_pts_us: i64,
    sil_dur_us: i64,
    grace_us: i64,
) -> bool {
    pts_cursor_us
        .saturating_add(sil_dur_us)
        .saturating_add(grace_us)
        <= rel_pts_us
}

#[cfg(test)]
mod tests {
    use super::*;
    use zergvod_audio::AudioPacketPcm;

    struct NoAudio;
    impl AudioEncoder for NoAudio {
        fn track_config(&self) -> AudioTrackConfig {
            AudioTrackConfig::new_aac(1, "none", TARGET_SAMPLE_RATE, 2)
        }
        fn encode_stereo_f32(
            &mut self,
            _: &[f32],
            _: i64,
        ) -> zergvod_audio::AudioResult<Vec<EncodedPacket>> {
            Ok(Vec::new())
        }
        fn flush(&mut self) -> zergvod_audio::AudioResult<Vec<EncodedPacket>> {
            Ok(Vec::new())
        }
    }

    struct FakeStream(Vec<AudioPacketPcm>);
    impl AudioCaptureStream for FakeStream {
        fn drain_packets(&mut self) -> Vec<AudioPacketPcm> {
            std::mem::take(&mut self.0)
        }
        fn stop(&mut self) {}
    }

    #[test]
    fn full_mix_waits_for_the_slowest_track_and_adds_by_position() {
        let mut mix = FullMix {
            encoder: Box::new(NoAudio),
            limiter: SoftKneeLimiter::default(),
            pending: Vec::new(),
            start_frame: 0,
            meter: Meter::default(),
        };
        mix.add(0, &[0.1; 8]);
        assert!(mix.take_ready(0).is_none());
        mix.add(2, &[0.2; 8]);
        let (at, pcm) = mix.take_ready(4).expect("first part");
        assert_eq!((at, pcm.len()), (0, 8));
        assert!((pcm[0] - 0.1).abs() < 0.01 && (pcm[7] - 0.3).abs() < 0.02);
        let (at, pcm) = mix.take_ready(6).expect("second part");
        assert_eq!((at, pcm.len()), (4, 4));
        assert!((pcm[0] - 0.2).abs() < 0.01);
    }

    fn track(name: &'static str, in_mix: bool, own: bool, chunks: Vec<AudioPacketPcm>) -> Track {
        Track {
            stream: Box::new(FakeStream(chunks)),
            encoder: own.then(|| Box::new(NoAudio) as Box<dyn AudioEncoder>),
            name,
            gain: 1.0,
            limiter: None,
            frames: 0,
            in_mix,
            meter: Meter::default(),
        }
    }

    fn tone(level: f32, at_ms: i64, ms: usize) -> AudioPacketPcm {
        AudioPacketPcm {
            pts_us: at_ms * 1_000,
            sample_rate: TARGET_SAMPLE_RATE,
            stereo_f32: vec![level; ms * 48 * 2],
        }
    }

    #[test]
    fn the_mix_hears_the_pc_and_the_mic_but_no_app_twice() {
        let mut rig = AudioRig {
            tracks: vec![
                track("System", true, false, vec![tone(0.2, 0, 2_000)]),
                track("Discord", false, true, vec![tone(0.1, 500, 1_000)]),
                track(
                    "Mic",
                    true,
                    true,
                    vec![tone(0.1, 0, 100), tone(0.1, 1_000, 1_000)],
                ),
            ],
            mix: Some(FullMix {
                encoder: Box::new(NoAudio),
                limiter: SoftKneeLimiter::default(),
                pending: Vec::new(),
                start_frame: 0,
                meter: Meter::default(),
            }),
            excluded_app: None,
        };
        rig.pump(0, 2_000_000);
        assert_eq!(rig.track_names(), ["Full Mix", "Discord", "Mic"]);
        let mix = rig.mix.as_ref().expect("mix").meter.levels(0, 96_000);
        assert_eq!(mix.len(), 20);
        assert!((mix[5] - 0.2).abs() < 0.01, "only the PC: {}", mix[5]);
        assert!((mix[15] - 0.3).abs() < 0.02, "PC and mic: {}", mix[15]);

        // 100 ms on the mic is a cough, not talk.
        let talk = rig.talk(0, 2_000_000);
        assert_eq!(
            talk,
            [
                TalkSpan(0.5, 1.5, "Discord".into()),
                TalkSpan(1.0, 2.0, "You".into())
            ]
        );
        assert_eq!(
            rig.talk(1_200_000, 2_000_000)[0],
            TalkSpan(0.0, 0.3, "Discord".into())
        );
        let peaks = rig.peaks(0, 2_000_000).expect("sound");
        assert_eq!((peaks.source.as_str(), peaks.bars.len()), ("Discord", 20));

        rig.forget_before(1_600_000);
        assert_eq!(rig.talk(0, 2_000_000).len(), 1);
        let peaks = rig.peaks(1_600_000, 2_000_000);
        assert!(peaks.is_none(), "too short for bars");
    }

    #[test]
    fn audio_is_nudged_back_to_the_clock_and_late_chunks_are_cut() {
        let chunk = vec![0.5f32; 480 * 2];
        let run = |cursor, pts| {
            let mut c = chunk.clone();
            let skip = align_chunk_to_clock(cursor, pts, &mut c);
            (skip, c.len() / 2)
        };
        assert_eq!(run(100_000, 100_500), (0, 480), "in step");
        assert_eq!(run(100_000, 105_000), (0, 481), "a little behind");
        assert_eq!(run(105_000, 100_000), (0, 479), "a little ahead");
        assert_eq!(run(150_000, 100_000), (480, 480), "fully in the past");
        assert_eq!(align_chunk_to_clock(0, 0, &mut Vec::new()), 0);
    }

    #[test]
    fn silence_injection_hysteresis_ignores_bluetooth_and_wasapi_jitter() {
        let sil_dur = 16_667;
        // 20 ms and 80 ms WASAPI / Bluetooth bursts MUST NOT trigger synthetic silence injection.
        assert!(!should_inject_silence(
            0,
            20_000,
            sil_dur,
            AUDIO_SILENCE_GRACE_US
        ));
        assert!(!should_inject_silence(
            0,
            80_000,
            sil_dur,
            AUDIO_SILENCE_GRACE_US
        ));
        assert!(!should_inject_silence(
            0,
            120_000,
            sil_dur,
            AUDIO_SILENCE_GRACE_US
        ));
        assert!(!should_inject_silence(
            0,
            sil_dur + AUDIO_SILENCE_GRACE_US - 1,
            sil_dur,
            AUDIO_SILENCE_GRACE_US
        ));
        // Once true silence exceeds sil_dur + 120 ms grace, synthetic silence fills the gap.
        assert!(should_inject_silence(
            0,
            sil_dur + AUDIO_SILENCE_GRACE_US,
            sil_dur,
            AUDIO_SILENCE_GRACE_US
        ));
    }

    #[test]
    fn audio_gap_padding_eliminates_120ms_desync_on_silence_resume() {
        // Normal 10-20 ms WASAPI packet cadence needs zero padding.
        assert_eq!(compute_audio_gap_pad_frames(100_000, 120_000, 48_000), 0);
        // After 120 ms silence hysteresis, resuming audio pads exact 5760 frames (120 ms at 48 kHz).
        assert_eq!(
            compute_audio_gap_pad_frames(1_000_000, 1_120_000, 48_000),
            5760
        );
        // Overlapping or backwards PTS never panics or underflows.
        assert_eq!(compute_audio_gap_pad_frames(200_000, 150_000, 48_000), 0);
    }
}
