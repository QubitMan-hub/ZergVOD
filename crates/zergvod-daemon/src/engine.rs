//! Live zero-copy capture, hardware encode, multi-track audio, in-RAM replay ring, and
//! crash-safe fMP4 recording engine owned by `DaemonRuntime`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};
use zergvod_albion::activity;
use zergvod_audio::default_backend as default_audio_backend;
use zergvod_capture::{
    default_backend as default_capture_backend, desktop_picks_screen, find_albion_window,
    looks_black, window_fills_screen, CaptureError, CaptureSessionConfig, CaptureTarget,
    CapturedFrame,
};
use zergvod_core::time::unix_ms_now;
use zergvod_core::{
    default_local_data_dir, shared_monotonic_us, AppConfig, CaptureModeKind, CaptureTargetConfig,
    ClipKind, EncodedPacket, EncodedPacketRing, Fmp4Writer, HdrMode, MarkerKind, MediaKind,
    RecorderState, TimelineMarker, VideoCodec,
};
use zergvod_encode::{default_backend as default_encode_backend, VideoEncoderConfig};

use crate::audio_rig::{audio_bitrate_kbps, AudioRig};
use crate::capture_target::{is_window_number, resolve};
use crate::history::{Feed, Footage, History, PastClip};
use crate::saving::{
    free_disk_bytes, new_media_path, save_clip, ClipJob, Extras, RecordingFile, SaveReply,
    SavedMediaInfo, Saves, SessionInfo,
};

/// Live engine telemetry exposed to `/api/status`, IPC `status`, Tray, and HUD.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveEngineStatus {
    pub state: RecorderState,
    pub elapsed_secs: u64,
    pub ring_buffered_secs: f64,
    pub ring_ram_bytes: usize,
    pub active_output_path: Option<String>,
    pub markers_in_session: usize,
    pub last_error: Option<String>,
    pub encoder_name: Option<String>,
    /// The chosen codec, when this PC could not encode it and ZergVOD records H.264 instead.
    #[serde(default)]
    pub codec_fallback: Option<VideoCodec>,
    pub capture_dimensions: Option<(u32, u32)>,
    /// Ready, but the game or window to record is not open. `last_error` says which one.
    #[serde(default)]
    pub waiting: bool,
    /// The picture shows Albion Online.
    #[serde(default)]
    pub target_is_albion: bool,
    /// Something the user should know, though everything works.
    #[serde(default)]
    pub note: Option<String>,
    /// Clips and recordings that are still being written.
    #[serde(default)]
    pub pending_saves: usize,
    /// When the running recording began.
    #[serde(default)]
    pub session_start_unix_ms: Option<i64>,
}

impl Default for LiveEngineStatus {
    fn default() -> Self {
        Self {
            state: RecorderState::Idle,
            elapsed_secs: 0,
            ring_buffered_secs: 0.0,
            ring_ram_bytes: 0,
            active_output_path: None,
            markers_in_session: 0,
            last_error: None,
            encoder_name: None,
            codec_fallback: None,
            capture_dimensions: None,
            waiting: false,
            target_is_albion: false,
            note: None,
            pending_saves: 0,
            session_start_unix_ms: None,
        }
    }
}

enum EngineCommand {
    StartRecording {
        out_path: PathBuf,
        reply: mpsc::SyncSender<Result<PathBuf, String>>,
    },
    StopRecording {
        reply: mpsc::SyncSender<Result<SavedMediaInfo, String>>,
    },
    SaveReplay {
        duration_secs: Option<u32>,
        out_path: PathBuf,
        reply: mpsc::SyncSender<Result<SavedMediaInfo, String>>,
    },
    AddMarker {
        label: Option<String>,
        reply: mpsc::SyncSender<TimelineMarker>,
    },
    StopWorker,
}

struct WorkerHandle {
    tx: mpsc::Sender<EngineCommand>,
    stop_flag: Arc<AtomicBool>,
    join: JoinHandle<()>,
    config_fingerprint: String,
}

type StateListener = Arc<dyn Fn(LiveEngineStatus) + Send + Sync>;

/// Manages the lifecycle of ZergVOD's live capture/encode/audio worker thread.
///
/// - When `Idle` (neither armed nor recording), zero worker threads exist -> `0.000%` CPU.
/// - When `Buffering` (Instant Replay armed), frames flow GPU -> HW encoder -> RAM ring (0 bytes disk I/O).
/// - When `Recording`, encoded video + audio packets stream directly into crash-safe `Fmp4Writer`
///   (and also into the RAM ring if replay is enabled).
/// - When capture breaks while replay is on (driver reset, display change, window closed), the
///   worker waits a moment and starts again by itself.
#[derive(Default)]
pub struct LiveCaptureEngine {
    status: Arc<Mutex<LiveEngineStatus>>,
    worker: Mutex<Option<WorkerHandle>>,
    /// Held for a whole start or stop, so two callers can never start two workers.
    lifecycle: Mutex<()>,
    shutting_down: AtomicBool,
    /// Whether Instant Replay is on. The user can switch it in the middle of a recording.
    replay_on: Arc<AtomicBool>,
    /// Settings that take effect at once, also in the middle of a recording.
    live: Arc<Mutex<LiveSettings>>,
    /// The game window whose picture comes out black. Its screen is captured instead.
    black_window: Arc<AtomicU64>,
    saves: Saves,
    history: Arc<Mutex<Option<History>>>,
    state_listener: Mutex<Option<StateListener>>,
}

#[derive(Debug, Clone, Default)]
struct LiveSettings {
    activity: Option<String>,
    comms: bool,
    screen_fallback: bool,
    min_free_bytes: u64,
}

impl LiveSettings {
    fn from_config(cfg: &AppConfig) -> Self {
        Self {
            activity: cfg
                .albion
                .activities
                .then(|| cfg.albion.activity.clone())
                .filter(|key| !key.is_empty()),
            comms: cfg.albion.comms,
            screen_fallback: cfg.screen_fallback,
            min_free_bytes: min_free_bytes(cfg),
        }
    }
}

fn min_free_bytes(cfg: &AppConfig) -> u64 {
    u64::from(cfg.storage.min_free_gb) * 1024 * 1024 * 1024
}

impl LiveCaptureEngine {
    pub fn set_state_listener(&self, listener: Arc<dyn Fn(LiveEngineStatus) + Send + Sync>) {
        *self.state_listener.lock() = Some(listener);
    }

    /// Called for every recording and clip that is complete on disk, also when a recording ended by
    /// itself.
    pub fn set_saved_listener(&self, listener: Arc<dyn Fn(SavedMediaInfo) + Send + Sync>) {
        self.saves.set_listener(listener);
    }

    pub fn status(&self) -> LiveEngineStatus {
        let mut status = self.status.lock().clone();
        status.pending_saves = self.saves.running();
        status
    }

    fn emit_status(&self) {
        let snap = self.status();
        if let Some(cb) = self.state_listener.lock().clone() {
            cb(snap);
        }
    }

    /// Sends one command to the worker and waits for its answer.
    fn ask<T>(
        &self,
        timeout_secs: u64,
        command: impl FnOnce(mpsc::SyncSender<T>) -> EngineCommand,
    ) -> Result<T, String> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        {
            let guard = self.worker.lock();
            let Some(handle) = guard.as_ref() else {
                return Err(REPLAY_OFF.to_string());
            };
            handle
                .tx
                .send(command(reply_tx))
                .map_err(|_| "The capture engine has stopped".to_string())?;
        }
        reply_rx
            .recv_timeout(Duration::from_secs(timeout_secs))
            .map_err(|_| "The capture engine did not answer".to_string())
    }

    /// Ensures the capture/encode/audio worker is running for `config` (arms the RAM replay ring).
    pub fn arm_replay(&self, config: &AppConfig) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock();
        self.ensure_worker_started(config)
    }

    /// Starts a live crash-safe fMP4 recording to `out_path` (auto-starting capture if idle).
    pub fn start_recording(
        &self,
        config: &AppConfig,
        out_path: PathBuf,
    ) -> Result<PathBuf, String> {
        let _lifecycle = self.lifecycle.lock();
        if self.status.lock().state == RecorderState::Recording {
            return Err("A recording is running already".to_string());
        }
        if let Some(free) = out_path.parent().and_then(free_disk_bytes) {
            if free < min_free_bytes(config).max(MIN_FREE_TO_START_BYTES) {
                return Err(format!(
                    "The drive is almost full, {:.1} GB left. Free some space or lower the limit in Settings.",
                    free as f64 / f64::from(1 << 30)
                ));
            }
        }
        self.ensure_worker_started(config)?;
        // Longer than a normal start, because a broken capture restarts first.
        let res = self
            .ask(12, |reply| EngineCommand::StartRecording {
                out_path,
                reply,
            })
            .and_then(|r| r);
        if res.is_err() && !config.instant_replay_enabled {
            // Nothing to keep running for.
            let error = self.status.lock().last_error.clone();
            self.stop_worker();
            self.status.lock().last_error = error;
        }
        self.emit_status();
        res
    }

    /// Stops the active recording, finalizes the fMP4 + `.zergvod.json` sidecar, and returns to
    /// `Buffering` (if `instant_replay_enabled`) or `Idle` (0% CPU).
    pub fn stop_recording(&self, keep_replay_armed: bool) -> Result<SavedMediaInfo, String> {
        let _lifecycle = self.lifecycle.lock();
        self.stop_recording_locked(keep_replay_armed)
    }

    fn stop_recording_locked(&self, keep_replay_armed: bool) -> Result<SavedMediaInfo, String> {
        if self.status.lock().state != RecorderState::Recording {
            return Err("No recording is running".to_string());
        }
        let res = self.ask(10, |reply| EngineCommand::StopRecording { reply })?;
        if !keep_replay_armed {
            self.stop_worker();
        }
        self.emit_status();
        res
    }

    /// Saves a keyframe-aligned Instant Replay clip straight from the RAM ring to `out_path`.
    /// Returns `Err` if no keyframes are buffered yet (never fakes a successful save).
    pub fn save_replay_clip(
        &self,
        duration_secs: Option<u32>,
        out_path: PathBuf,
    ) -> Result<SavedMediaInfo, String> {
        if self.running_fingerprint().is_none() {
            // With replay on, the reason is why the capture ended.
            let reason = self.status.lock().last_error.clone();
            let reason = reason.filter(|_| self.replay_on.load(Ordering::Relaxed));
            return Err(reason.unwrap_or_else(|| REPLAY_OFF.to_string()));
        }
        let res = self.ask(10, |reply| EngineCommand::SaveReplay {
            duration_secs,
            out_path,
            reply,
        })?;
        self.emit_status();
        res
    }

    /// Drops an `Alt+M` timeline bookmark into the active recording or replay buffer timeline.
    pub fn add_marker(&self, label: Option<String>) -> Result<TimelineMarker, String> {
        self.ask(2, |reply| EngineCommand::AddMarker { label, reply })
    }

    /// Starts over, so that the desktop asks again which screen or window to record.
    pub fn pick_screen_again(&self, config: &AppConfig) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock();
        if self.status.lock().state == RecorderState::Recording {
            return Err("Stop the recording first".to_string());
        }
        self.stop_worker();
        zergvod_capture::forget_picked_screen();
        if config.instant_replay_enabled {
            self.ensure_worker_started(config)?;
        }
        self.emit_status();
        Ok(())
    }

    /// Saves footage of a past moment, with a mark at one time in it. Works only while automatic
    /// clips are on.
    pub fn save_past_clip(
        &self,
        from_unix_ms: i64,
        to_unix_ms: i64,
        path: PathBuf,
        marker: Option<(i64, String)>,
    ) -> Result<SavedMediaInfo, String> {
        let (reply, answer) = mpsc::sync_channel(1);
        {
            let history = self.history.lock();
            let history = history.as_ref().ok_or("Automatic clips are off")?;
            history.save(PastClip {
                from_unix_ms,
                to_unix_ms,
                path,
                marker,
                activity: self.live.lock().activity.clone(),
                save: self.saves.begin(),
                reply,
            });
        }
        answer
            .recv_timeout(Duration::from_secs(60))
            .map_err(|_| "The capture engine did not answer".to_string())?
    }

    /// Settings that a running capture follows without a restart.
    fn follow_settings(&self, config: &AppConfig) {
        *self.live.lock() = LiveSettings::from_config(config);
        let wanted =
            config.instant_replay_enabled && config.albion.auto_clips && config.albion.has_player();
        let mut history = self.history.lock();
        if !wanted {
            *history = None;
        } else if history.is_none() && !self.shutting_down.load(Ordering::Relaxed) {
            let dir = default_local_data_dir().join("buffer");
            match History::start(dir, min_free_bytes(config)) {
                Ok(started) => *history = Some(started),
                Err(err) => warn!(error = %err, "Automatic clips cannot keep any footage"),
            }
        }
    }

    /// Hot-reloads configuration immediately without restarting the daemon.
    pub fn apply_config(&self, config: &AppConfig) {
        let _lifecycle = self.lifecycle.lock();
        self.follow_settings(config);
        self.replay_on
            .store(config.instant_replay_enabled, Ordering::Relaxed);
        if self.status.lock().state == RecorderState::Recording {
            // Never interrupt an in-flight recording. The caller applies the config again when it
            // stops. Live HUD/tray state (e.g. `show_hud_pill`) still updates now.
            self.emit_status();
            return;
        }
        if !config.instant_replay_enabled {
            self.stop_worker();
            self.emit_status();
            return;
        }
        let needs_restart = self
            .running_fingerprint()
            .is_none_or(|fp| fp != config_capture_fingerprint(config));
        if needs_restart {
            self.stop_worker();
            if let Err(err) = self.ensure_worker_started(config) {
                warn!(error = %err, "Failed to re-arm capture engine after config change");
            }
        }
        // Always emit status so non-restart settings like `show_hud_pill` apply live immediately.
        self.emit_status();
    }

    /// Cleanly finalizes any active recording and stops the worker thread on daemon shutdown.
    pub fn shutdown(&self) {
        // Ends a start that is still waiting for the OS, so quitting never hangs on it.
        self.shutting_down.store(true, Ordering::SeqCst);
        let _lifecycle = self.lifecycle.lock();
        let _ = self.stop_recording_locked(false);
        self.stop_worker();
        *self.history.lock() = None;
        self.emit_status();
    }

    /// Config fingerprint of the live worker, or `None` if there is none.
    fn running_fingerprint(&self) -> Option<String> {
        let guard = self.worker.lock();
        let handle = guard.as_ref()?;
        (!handle.join.is_finished()).then(|| handle.config_fingerprint.clone())
    }

    /// Callers hold `lifecycle`.
    fn stop_worker(&self) {
        let taken = self.worker.lock().take();
        if let Some(handle) = taken {
            handle.stop_flag.store(true, Ordering::SeqCst);
            let _ = handle.tx.send(EngineCommand::StopWorker);
            // A graphics driver that hangs must not hang ZergVOD too.
            let deadline = Instant::now() + STOP_TIMEOUT;
            while !handle.join.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(2));
            }
            if handle.join.is_finished() {
                let _ = handle.join.join();
            } else {
                warn!("The capture engine did not stop");
            }
        }
        *self.status.lock() = LiveEngineStatus::default();
    }

    /// Callers hold `lifecycle`.
    fn ensure_worker_started(&self, config: &AppConfig) -> Result<(), String> {
        self.replay_on
            .store(config.instant_replay_enabled, Ordering::Relaxed);
        if self.running_fingerprint().is_some() {
            return Ok(());
        }
        self.follow_settings(config);
        if self.shutting_down.load(Ordering::Relaxed) {
            return Err("ZergVOD is shutting down".to_string());
        }

        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), String>>(1);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let ctx = WorkerContext {
            cfg: config.clone(),
            stop_flag: Arc::clone(&stop_flag),
            replay_on: Arc::clone(&self.replay_on),
            status: Arc::clone(&self.status),
            state_listener: self.state_listener.lock().clone(),
            live: Arc::clone(&self.live),
            black_window: Arc::clone(&self.black_window),
            saves: self.saves.clone(),
            history: Arc::clone(&self.history),
            writers: Mutex::default(),
        };
        let join = thread::Builder::new()
            .name("zergvod-capture-engine".into())
            .spawn(move || {
                capture_engine_worker(&ctx, &cmd_rx, init_tx);
                // Quitting must not cut off a file that is still being written.
                for writer in ctx.writers.into_inner() {
                    let _ = writer.join();
                }
                release_unused_memory();
            })
            .map_err(|e| format!("failed to spawn capture engine thread: {e}"))?;

        // Picking a screen in the desktop's own dialog takes the user longer. Waits in short slices,
        // so that ZergVOD can still quit.
        let init_timeout = Duration::from_secs(if desktop_picks_screen() { 90 } else { 8 });
        let deadline = Instant::now() + init_timeout;
        let started = loop {
            match init_rx.recv_timeout(Duration::from_millis(200)) {
                Ok(res) => break res,
                Err(mpsc::RecvTimeoutError::Timeout)
                    if !self.shutting_down.load(Ordering::Relaxed) && Instant::now() < deadline => {
                }
                Err(_) if self.shutting_down.load(Ordering::Relaxed) => {
                    // Do not wait for a desktop portal call that is still open. The worker exits by
                    // itself when the call returns, and publishes nothing by then.
                    stop_flag.store(true, Ordering::SeqCst);
                    return Err("ZergVOD is shutting down".to_string());
                }
                Err(_) => {
                    let err = "Screen capture takes long to start".to_string();
                    {
                        let mut st = self.status.lock();
                        if let Ok(res) = init_rx.try_recv() {
                            break res;
                        }
                        drop(init_rx);
                        st.state = RecorderState::Error;
                        st.last_error = Some(err.clone());
                    }
                    // With replay on, the worker goes on: a PC that just booted can be this slow.
                    if config.instant_replay_enabled {
                        break Err(err);
                    }
                    stop_flag.store(true, Ordering::SeqCst);
                    self.emit_status();
                    return Err(err);
                }
            }
        };
        if started.is_err() && !config.instant_replay_enabled {
            // Nothing to retry. The worker is on its way out, and must not look alive to the next
            // start.
            let _ = join.join();
            self.emit_status();
            return started;
        }
        // Kept after a failed start too: with replay on, the worker keeps trying.
        *self.worker.lock() = Some(WorkerHandle {
            tx: cmd_tx,
            stop_flag,
            join,
            config_fingerprint: config_capture_fingerprint(config),
        });
        self.emit_status();
        started
    }
}

impl Drop for LiveCaptureEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// What the worker thread shares with the engine that started it.
struct WorkerContext {
    cfg: AppConfig,
    stop_flag: Arc<AtomicBool>,
    replay_on: Arc<AtomicBool>,
    status: Arc<Mutex<LiveEngineStatus>>,
    state_listener: Option<StateListener>,
    live: Arc<Mutex<LiveSettings>>,
    black_window: Arc<AtomicU64>,
    saves: Saves,
    history: Arc<Mutex<Option<History>>>,
    /// Threads that still write a file. The worker waits for them before it ends.
    writers: Mutex<Vec<thread::JoinHandle<()>>>,
}

impl WorkerContext {
    fn add_writer(&self, writer: thread::JoinHandle<()>) {
        let mut writers = self.writers.lock();
        writers.retain(|w| !w.is_finished());
        writers.push(writer);
    }

    fn stopping(&self) -> bool {
        self.stop_flag.load(Ordering::Relaxed)
    }

    /// Changes the shared status. A worker that was told to stop, or given up on, stays silent.
    fn update_status(&self, change: impl FnOnce(&mut LiveEngineStatus)) {
        if !self.stopping() {
            change(&mut self.status.lock());
        }
    }

    fn notify(&self) {
        if self.stopping() {
            return;
        }
        let mut snap = self.status.lock().clone();
        snap.pending_saves = self.saves.running();
        if let Some(cb) = &self.state_listener {
            cb(snap);
        }
    }
}

/// Why a capture session could not go on.
enum SessionEnd {
    /// The engine asked for it.
    Stopped,
    /// The chosen window is not open. Not a fault, just wait for it.
    WaitingForWindow(String),
    /// The user does not want to share the screen. Wait until they start a recording.
    Declined(String),
    /// Start again at once: the window grew, or its screen has to be captured instead.
    Restart,
    Failed(String),
}

impl SessionEnd {
    fn from_capture(what: &str, err: &CaptureError) -> Self {
        match err {
            CaptureError::Declined(reason) => Self::Declined(reason.clone()),
            _ => Self::Failed(format!("{what}: {err}")),
        }
    }
}

struct StartRequest {
    out_path: PathBuf,
    /// Nobody waits when a recording goes on after a restart of the capture.
    reply: Option<mpsc::SyncSender<Result<PathBuf, String>>>,
}

impl StartRequest {
    fn answer(self, result: Result<PathBuf, String>) {
        if let Some(reply) = self.reply {
            let _ = reply.send(result);
        }
    }
}

/// Graphics drivers keep their memory after the last device is gone. Give it back once, so an idle
/// ZergVOD is small again.
pub(crate) fn release_unused_memory() {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// Restarts the timers that turn the screen off and put the PC to sleep, as a key press does. A
/// recording must go on when nobody touches the PC. Nothing to undo when it ends.
/// shortcut: Windows only, macOS and Linux need their own call.
fn keep_pc_awake() {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::System::Power::{
            SetThreadExecutionState, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
        };
        let _ = SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
    }
}

/// Runs capture sessions until told to stop. With replay on, a session that breaks is started
/// again after a short wait.
fn capture_engine_worker(
    ctx: &WorkerContext,
    cmd_rx: &mpsc::Receiver<EngineCommand>,
    init_tx: mpsc::SyncSender<Result<(), String>>,
) {
    let mut init_tx = Some(init_tx);
    let mut pending: Option<StartRequest> = None;
    let mut failures = 0u32;
    loop {
        let session_start = Instant::now();
        let end = run_capture_session(ctx, cmd_rx, &mut init_tx, &mut pending);
        let declined = matches!(end, SessionEnd::Declined(_));
        let waiting = matches!(end, SessionEnd::WaitingForWindow(_));
        let (state, reason) = match end {
            SessionEnd::Stopped => return,
            SessionEnd::Restart => continue,
            SessionEnd::WaitingForWindow(reason) | SessionEnd::Declined(reason) => {
                (RecorderState::Idle, reason)
            }
            SessionEnd::Failed(reason) => (RecorderState::Error, reason),
        };
        if let Some(req) = pending.take() {
            req.answer(Err(reason.clone()));
        }

        // Tell the user once, not on every retry.
        let is_news = {
            let st = ctx.status.lock();
            st.state != state || st.last_error.as_ref() != Some(&reason)
        };
        if is_news {
            warn!(reason = %reason, "Capture is not running");
            release_unused_memory();
            ctx.update_status(|st| {
                *st = LiveEngineStatus {
                    state,
                    waiting,
                    last_error: Some(reason.clone()),
                    ..Default::default()
                };
            });
        }
        // The number of a closed window never comes back, except for another window.
        let gone = declined
            || matches!(&ctx.cfg.capture_target,
            CaptureTargetConfig::Window { title_hint } if is_window_number(title_hint));
        let goes_on = ctx.replay_on.load(Ordering::Relaxed) && !gone;
        // A failed first start is reported by the caller that waits for it. Waiting for the game is
        // not a failure.
        let heard = init_tx.take().is_some_and(|tx| {
            let started = waiting && goes_on;
            tx.send(if started { Ok(()) } else { Err(reason.clone()) })
                .is_ok()
        });
        if is_news && !heard {
            ctx.notify();
        }
        if !goes_on {
            return;
        }

        if session_start.elapsed() > Duration::from_secs(60) {
            failures = 0;
        }
        let delay = if state == RecorderState::Idle {
            Duration::from_secs(3)
        } else {
            retry_delay(failures)
        };
        failures = failures.saturating_add(1);

        // Blocks without using the CPU. A command that needs capture ends the wait early.
        let retry_at = Instant::now() + delay;
        while !ctx.stopping() {
            match cmd_rx.recv_timeout(retry_at.saturating_duration_since(Instant::now())) {
                Ok(EngineCommand::StartRecording { out_path, reply }) => {
                    let reply = Some(reply);
                    pending = Some(StartRequest { out_path, reply });
                    break;
                }
                Ok(EngineCommand::SaveReplay { reply, .. }) => {
                    let _ = reply.send(Err(reason.clone()));
                }
                Ok(EngineCommand::StopRecording { reply }) => {
                    let _ = reply.send(Err("No recording is running".into()));
                }
                // Dropping the reply channel tells the caller that no bookmark was set.
                Ok(EngineCommand::AddMarker { .. }) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Ok(EngineCommand::StopWorker) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
        if ctx.stopping() {
            return;
        }
    }
}

/// Long enough to write the rest of a recording to a slow drive.
const STOP_TIMEOUT: Duration = Duration::from_secs(20);

const MIN_FREE_TO_START_BYTES: u64 = 500 * 1024 * 1024;
const MIN_FREE_WHILE_RECORDING_BYTES: u64 = 200 * 1024 * 1024;

const REPLAY_OFF: &str = "Nothing is being recorded";

/// Wait before the next restart: quick at first, then every 30 seconds.
fn retry_delay(failures: u32) -> Duration {
    Duration::from_secs(match failures {
        0 => 1,
        1 => 2,
        2 => 5,
        3 => 10,
        _ => 30,
    })
}

struct ActiveRecordingSession {
    path: PathBuf,
    file: RecordingFile,
    started_at: Instant,
    /// Time of its first picture.
    first_pts_us: Option<i64>,
    markers_count: usize,
    last_hud_tick_sec: u64,
    /// Set when the user stops: time of the last frame that belongs to the file.
    stopping: Option<(i64, SaveReply)>,
}

/// Where encoded packets go: the replay ring, the file while recording, and the history for automatic
/// clips.
struct PacketSink {
    ring: EncodedPacketRing,
    replay_on: Arc<AtomicBool>,
    last_video_pts_us: i64,
    rec: Option<ActiveRecordingSession>,
    history: Option<Feed>,
    /// First write error of the current recording.
    write_error: Option<String>,
}

impl PacketSink {
    fn push(&mut self, packets: Vec<EncodedPacket>) {
        // Clips can also be saved out of a recording.
        let fills_ring = self.replay_on.load(Ordering::Relaxed) || self.rec.is_some();
        if !fills_ring {
            self.ring.clear();
        }
        for p in packets {
            if p.media == MediaKind::Video {
                self.last_video_pts_us = p.pts_us;
            }
            if let Some(rec) = self.rec.as_mut().filter(|_| self.write_error.is_none()) {
                if rec.first_pts_us.is_none() && p.is_video_keyframe() {
                    rec.first_pts_us = Some(p.pts_us);
                }
                self.write_error = rec.file.push(p.clone()).err();
            }
            if self.history.as_mut().is_some_and(|feed| !feed.push(&p)) {
                self.history = None;
            }
            if fills_ring {
                self.ring.push(p);
            }
        }
    }
}

/// Whether the encoder is fast enough to make up for a stall.
struct Pace {
    frame_period: Duration,
    /// Recent average.
    encode_time: Duration,
}

impl Pace {
    fn add(&mut self, encode_time: Duration) {
        // One long stall says little about the speed, so it counts as two frames at most.
        self.encode_time = (self.encode_time * 7 + encode_time.min(self.frame_period * 2)) / 8;
    }

    /// After a stall up to half a second is filled with repeated frames, so the video has no hole.
    /// An encoder that is always too slow would only fall behind the sound. It skips frames.
    fn max_frames_behind(&self) -> u32 {
        if self.encode_time * 4 < self.frame_period * 3 {
            (500 / self.frame_period.as_millis().max(1)) as u32
        } else {
            4
        }
    }
}

const SCREEN_MODE_NOTE: &str = "Albion is in exclusive fullscreen, so ZergVOD is recording the screen. Other windows are blacked out when you alt-tab.";
const BLACK_PICTURE_NOTE: &str = "The picture is black in exclusive fullscreen. Turn on \"Record the screen in exclusive fullscreen\" in Settings, or use Windowed Fullscreen.";

/// How many looks in a row, one every second, must find a black picture.
const BLACK_CHECKS: u32 = 10;

/// Looks at the captured window once a second.
#[derive(Default)]
struct PictureWatch {
    seconds: u64,
    /// Looks that are left until the picture counts as black. Zero when the question is settled.
    black_checks: u32,
    last_size: (u32, u32),
    small_checks: u32,
}

impl PictureWatch {
    /// A splash screen or launcher comes first and the game window later. True once the new size
    /// has settled.
    fn has_grown(&mut self, from: (u32, u32), frame: &CapturedFrame) -> bool {
        let size = (frame.width, frame.height);
        let settled = std::mem::replace(&mut self.last_size, size) == size;
        let clearly = |new: u32, old: u32| u64::from(new) * 10 > u64::from(old) * 11;
        settled && (clearly(size.0, from.0) || clearly(size.1, from.1))
    }

    fn stays_black(&mut self, is_black: impl FnOnce() -> bool) -> bool {
        if self.black_checks == 0 {
            return false;
        }
        if !is_black() {
            // It has a picture, so there is nothing left to look for.
            self.black_checks = 0;
            return false;
        }
        self.black_checks -= 1;
        self.black_checks == 0
    }

    fn left_full_screen(&mut self, fills_screen: bool) -> bool {
        self.small_checks = if fills_screen {
            0
        } else {
            self.small_checks + 1
        };
        self.small_checks >= 3
    }
}

/// Time of a frame, without the drift that adding up a rounded frame length gives.
fn frame_pts_us(frame_idx: u64, fps: u32) -> i64 {
    (frame_idx * 1_000_000 / u64::from(fps)) as i64
}

/// Seconds of a clip that is saved by hotkey.
pub fn clip_secs(cfg: &AppConfig) -> u32 {
    activity::clip_secs(&cfg.albion, cfg.replay_duration_secs)
}

/// Seconds that stay in memory. A preset can need more than the setting says.
fn ring_secs(cfg: &AppConfig) -> u32 {
    cfg.replay_duration_secs.max(clip_secs(cfg)).clamp(5, 600)
}

/// Memory for the whole replay length at the chosen quality, up to the user's limit.
fn replay_ring_mb(cfg: &AppConfig, video_kbps: u32, audio_tracks: usize) -> u32 {
    let kbps = u64::from(video_kbps) + u64::from(audio_bitrate_kbps(cfg)) * audio_tracks as u64;
    // The ring keeps 5 extra seconds. Encoders overshoot their bitrate by up to a fifth.
    let secs = u64::from(ring_secs(cfg)) + 5;
    let needed_mb = kbps * secs * 6 / 5 / 8 / 1024 + 8;
    u32::try_from(needed_mb)
        .unwrap_or(u32::MAX)
        .min(cfg.replay_max_ram_mb)
}

/// One run of capture, from opening the screen or window until it ends.
fn run_capture_session(
    ctx: &WorkerContext,
    cmd_rx: &mpsc::Receiver<EngineCommand>,
    init_tx: &mut Option<mpsc::SyncSender<Result<(), String>>>,
    pending: &mut Option<StartRequest>,
) -> SessionEnd {
    let cfg = &ctx.cfg;
    let cap_backend = default_capture_backend();
    let enc_backend = default_encode_backend();
    let aud_backend = default_audio_backend();

    let wanted = if desktop_picks_screen() {
        &CaptureTargetConfig::PrimaryMonitor
    } else {
        &cfg.capture_target
    };
    let resolved = match resolve(&*cap_backend, wanted) {
        Ok(t) => t,
        Err(reason) => return SessionEnd::WaitingForWindow(reason),
    };
    let sound = resolved.sound();
    let capture_mode = resolved.mode;
    let mut is_albion = resolved.is_albion;
    let window_id = resolved.window.as_ref().map(|w| w.id);
    #[allow(unused_mut)]
    let mut target = resolved.target;
    let mut screen_mode = false;
    #[cfg(target_os = "windows")]
    if let Some(id) = window_id.filter(|id| ctx.black_window.load(Ordering::Relaxed) == *id) {
        target = CaptureTarget::ScreenOfWindow(id);
        screen_mode = true;
    }
    let fps = cfg.fps.clamp(15, 240);

    let mut stream = match cap_backend.start(CaptureSessionConfig {
        target,
        fps,
        capture_cursor: cfg.capture_cursor,
        hdr_mode: cfg.hdr_mode,
    }) {
        Ok(s) => s,
        Err(err) => return SessionEnd::from_capture("Screen capture failed to start", &err),
    };
    let (width, height) = stream.dimensions();

    // Grab the initial compositor frame (up to 2s) to warm up the hardware encoder.
    let mut latest_frame: CapturedFrame = match stream.next_frame(2000) {
        Ok(f) => f,
        Err(err) => {
            stream.stop();
            return SessionEnd::from_capture("No picture from the screen", &err);
        }
    };
    latest_frame.pts_us = 0;

    // Falls back to H.264 if the GPU has no HEVC/AV1 encoder, or its driver fails on first use.
    let start_encoder = |codec: VideoCodec| -> Result<_, String> {
        let mut enc = enc_backend
            .create_encoder(VideoEncoderConfig {
                width,
                height,
                fps_num: fps,
                fps_den: 1,
                codec,
                bitrate_bps: cfg.video_kbps(codec, width, height) * 1_000,
                keyframe_interval_secs: cfg.keyframe_interval_secs.clamp(1, 5),
                // Windows looks at every frame. Elsewhere the clip gets its colours here, and must
                // not say HDR when the screen is not.
                hdr_mode: if cfg!(windows) || latest_frame.color_space.is_hdr() {
                    cfg.hdr_mode
                } else {
                    HdrMode::ToneMapSdr
                },
            })
            .map_err(|e| e.to_string())?;
        let packets = enc.encode(&latest_frame, true).map_err(|e| e.to_string())?;
        Ok((enc, packets))
    };
    let started = start_encoder(cfg.video_codec).or_else(|err| {
        if cfg.video_codec == VideoCodec::H264 {
            return Err(err);
        }
        warn!(codec = ?cfg.video_codec, error = %err, "Requested codec unavailable; falling back to H.264");
        start_encoder(VideoCodec::H264)
    });
    let (mut encoder, warmup_packets) = match started {
        Ok(v) => v,
        Err(err) => {
            stream.stop();
            return SessionEnd::Failed(format!("Video encoder failed to start: {err}"));
        }
    };
    let encoder_name = encoder.capability().display_name.clone();
    let codec_fallback = (encoder.capability().codec != cfg.video_codec).then_some(cfg.video_codec);

    let mut audio = AudioRig::start(cfg, &*cap_backend, &*aud_backend, sound);
    audio.discard_backlog();
    let track_names = audio.track_names();

    if ctx.stopping() {
        stream.stop();
        return SessionEnd::Stopped;
    }

    let mut sink = PacketSink {
        ring: EncodedPacketRing::new(
            ring_secs(cfg),
            // H.264 needs the most, and the encoder may have fallen back to it.
            replay_ring_mb(
                cfg,
                cfg.video_kbps(VideoCodec::H264, width, height),
                track_names.len(),
            ),
        ),
        replay_on: Arc::clone(&ctx.replay_on),
        last_video_pts_us: 0,
        rec: None,
        history: None,
        write_error: None,
    };
    sink.push(warmup_packets);

    let mut note = audio
        .failed_to_exclude()
        .map(|app| format!("{app} cannot be left out of the sound on this version of Windows."));
    if screen_mode {
        note = Some(SCREEN_MODE_NOTE.to_string());
    }

    let mut heard = false;
    ctx.update_status(|st| {
        // In one step, so a start that is given up right now cannot overwrite this status.
        heard = init_tx.take().is_some_and(|tx| tx.send(Ok(())).is_ok());
        *st = LiveEngineStatus {
            state: RecorderState::Buffering,
            encoder_name: Some(encoder_name.clone()),
            codec_fallback,
            capture_dimensions: Some((width, height)),
            target_is_albion: is_albion,
            note: note.clone(),
            ..Default::default()
        };
    });
    // After a restart, or a start that took long, nobody is waiting: tell the tray.
    if !heard {
        ctx.notify();
    }
    info!(
        encoder = %encoder_name,
        width,
        height,
        fps,
        audio_tracks = ?track_names,
        "Live capture engine armed"
    );

    let frame_period = Duration::from_nanos(1_000_000_000 / u64::from(fps));
    let frame_period_us = (1_000_000i64 / i64::from(fps)).max(1);
    let keyframe_interval_frames =
        u64::from(fps) * u64::from(cfg.keyframe_interval_secs.clamp(1, 5));
    let mut frame_idx: u64 = 1;
    let mut next_keyframe = keyframe_interval_frames;
    let mut last_video_pts_us: i64 = 0;
    // Starting an encoder can take over a second. That time is not part of the video.
    let base_pts_us = shared_monotonic_us();
    let mut next_tick = Instant::now() + frame_period;
    let mut pace = Pace {
        frame_period,
        encode_time: Duration::ZERO,
    };
    let mut force_next_keyframe = false;
    let mut replay_markers: Vec<(i64, TimelineMarker)> = Vec::new();
    let mut last_stats_sync = Instant::now();
    let mut resume = false;
    let mut consecutive_encode_errs: u32 = 0;

    let session_info = SessionInfo {
        fps,
        track_names,
        capture_mode,
        target_title: resolved.window.map(|w| w.title),
        base_unix_ms: unix_ms_now() - (shared_monotonic_us() - base_pts_us) / 1_000,
    };
    let mut watch = PictureWatch {
        black_checks: if screen_mode { 0 } else { BLACK_CHECKS },
        ..PictureWatch::default()
    };
    let extras = |audio: &AudioRig, from_us: i64, to_us: i64| {
        let live = ctx.live.lock().clone();
        Extras {
            peaks: audio.peaks(from_us, to_us),
            talk: live.comms.then(|| audio.talk(from_us, to_us)),
            activity: live.activity,
        }
    };

    let end = 'session: loop {
        // 1. Process any pending control commands without blocking the frame cadence.
        loop {
            let cmd = match pending.take() {
                Some(request) => Err(request),
                None => match cmd_rx.try_recv() {
                    Ok(EngineCommand::StartRecording { out_path, reply }) => Err(StartRequest {
                        out_path,
                        reply: Some(reply),
                    }),
                    Ok(cmd) => Ok(cmd),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => break 'session SessionEnd::Stopped,
                },
            };
            let cmd = match cmd {
                Ok(cmd) => cmd,
                Err(request) => {
                    if sink.rec.is_some() {
                        request.answer(Err("recording already in progress".into()));
                        continue;
                    }
                    let vcfg = encoder.track_config();
                    let min_free = ctx.live.lock().min_free_bytes;
                    let path = request.out_path.clone();
                    let file =
                        Fmp4Writer::create_with_audio(&path, vcfg.clone(), audio.track_configs())
                            .map_err(|e| format!("Cannot write to the recordings folder: {e}"))
                            .and_then(|writer| {
                                RecordingFile::spawn(
                                    writer,
                                    path.clone(),
                                    &vcfg,
                                    session_info.clone(),
                                    min_free.max(MIN_FREE_WHILE_RECORDING_BYTES),
                                )
                                .map_err(|e| format!("Cannot record: {e}"))
                            });
                    match file {
                        Ok((file, writer)) => {
                            ctx.add_writer(writer);
                            force_next_keyframe = true;
                            sink.write_error = None;
                            sink.rec = Some(ActiveRecordingSession {
                                path: path.clone(),
                                file,
                                started_at: Instant::now(),
                                first_pts_us: None,
                                markers_count: 0,
                                last_hud_tick_sec: 0,
                                stopping: None,
                            });
                            ctx.update_status(|st| {
                                st.state = RecorderState::Recording;
                                st.elapsed_secs = 0;
                                st.active_output_path = Some(path.display().to_string());
                                st.markers_in_session = 0;
                                st.last_error = None;
                                st.session_start_unix_ms = Some(unix_ms_now());
                            });
                            request.answer(Ok(path));
                        }
                        Err(e) => request.answer(Err(e)),
                    }
                    continue;
                }
            };
            match cmd {
                EngineCommand::StopWorker => break 'session SessionEnd::Stopped,
                // Handled above.
                EngineCommand::StartRecording { .. } => {}
                EngineCommand::StopRecording { reply } => match &mut sink.rec {
                    // The encoder still holds the last few frames. The file is closed below.
                    Some(rec) => rec.stopping = Some((last_video_pts_us, reply)),
                    None => {
                        let _ = reply.send(Err("No recording is running".into()));
                    }
                },
                EngineCommand::SaveReplay {
                    duration_secs,
                    out_path,
                    reply,
                } => {
                    let snap = match sink.ring.snapshot_replay(duration_secs) {
                        Ok(s) => s,
                        Err(e) => {
                            let _ = reply.send(Err(format!("There is nothing to save yet: {e}")));
                            continue;
                        }
                    };
                    let job = ClipJob {
                        path: out_path,
                        vcfg: encoder.track_config(),
                        acfgs: audio.track_configs(),
                        extras: extras(&audio, snap.origin_pts_us, sink.last_video_pts_us),
                        footage: snap,
                        info: session_info.clone(),
                        markers: replay_markers.clone(),
                    };
                    let save = ctx.saves.begin();
                    // On its own thread, so a slow drive never holds up the capture.
                    let spawn_res = thread::Builder::new()
                        .name("zergvod-replay-mux".into())
                        .spawn(move || save.done(save_clip(job), Some(reply)));
                    // The reply channel went into the closure, so the caller gets an error too.
                    match spawn_res {
                        Ok(writer) => ctx.add_writer(writer),
                        Err(e) => warn!(error = %e, "Failed to spawn replay mux worker thread"),
                    }
                }
                EngineCommand::AddMarker { label, reply } => {
                    let abs_us = (shared_monotonic_us() - base_pts_us).max(0);
                    let mut marker = TimelineMarker {
                        t_ms: (abs_us / 1_000) as u64,
                        kind: MarkerKind::Manual,
                        label,
                    };
                    if let Some(rec) = &mut sink.rec {
                        let start_us = rec.first_pts_us.unwrap_or(abs_us);
                        marker.t_ms = ((abs_us - start_us).max(0) / 1_000) as u64;
                        rec.file.mark(marker.clone());
                        rec.markers_count += 1;
                        let count = rec.markers_count;
                        ctx.update_status(|st| st.markers_in_session = count);
                    }
                    if let Some(feed) = &sink.history {
                        feed.mark(abs_us, marker.clone());
                    }
                    replay_markers.push((abs_us, marker.clone()));
                    if replay_markers.len() > 256 {
                        replay_markers.drain(..128);
                    }
                    let _ = reply.send(marker);
                }
            }
        }
        if ctx.stopping() {
            break SessionEnd::Stopped;
        }

        // 2. Pace cleanly to target FPS while pulling the latest compositor frame.
        let wait = next_tick.saturating_duration_since(Instant::now());
        let wait_ms = if wait.is_zero() {
            0
        } else {
            (wait.as_millis() as u32).clamp(1, 20)
        };
        match stream.next_frame(wait_ms) {
            Ok(f) => latest_frame = f,
            Err(CaptureError::Timeout) => {}
            Err(err) => {
                info!(error = %err, "Capture stream ended");
                break if capture_mode == CaptureModeKind::Window {
                    SessionEnd::WaitingForWindow(if is_albion {
                        "Albion Online was closed".into()
                    } else {
                        "The captured window was closed".into()
                    })
                } else {
                    SessionEnd::from_capture("The display changed", &err)
                };
            }
        }

        let now = Instant::now();
        if now < next_tick {
            continue;
        }
        next_tick += frame_period;

        // 3. Encode zero-copy GPU frame on strictly monotonic CFR-locked timestamps
        // (avoids Windows 1-15ms thread::sleep wakeup jitter AND prevents wall-clock re-anchors
        // under heavy CPU/GPU spikes from ever stepping PTS/DTS backwards).
        let nominal_pts_us = frame_pts_us(frame_idx, fps);
        let wall_pts_us = (shared_monotonic_us() - base_pts_us).max(0);
        if wall_pts_us - last_video_pts_us > MAX_CLOCK_JUMP_US {
            // The PC slept. Start fresh instead of filling hours with silence and a frozen frame.
            break SessionEnd::Failed("Capture was paused while the PC was asleep".into());
        }
        let max_behind_us = frame_period_us * i64::from(pace.max_frames_behind());
        let mut rel_pts_us = if wall_pts_us > nominal_pts_us + max_behind_us {
            // The PC could not keep up. Skip ahead, but stay on whole frames.
            next_tick = now + frame_period;
            frame_idx = (wall_pts_us as u64 * u64::from(fps) / 1_000_000).max(frame_idx);
            frame_pts_us(frame_idx, fps)
        } else {
            nominal_pts_us
        };
        if rel_pts_us <= last_video_pts_us {
            rel_pts_us = last_video_pts_us + frame_period_us;
        }
        last_video_pts_us = rel_pts_us;
        latest_frame.pts_us = rel_pts_us;
        let force_kf = force_next_keyframe || frame_idx >= next_keyframe;
        force_next_keyframe = false;
        if force_kf {
            next_keyframe = frame_idx + keyframe_interval_frames;
        }
        frame_idx = frame_idx.saturating_add(1);

        let encode_started = Instant::now();
        let encoded = encoder.encode(&latest_frame, force_kf);
        pace.add(encode_started.elapsed());
        match encoded {
            Ok(packets) => {
                consecutive_encode_errs = 0;
                sink.push(packets);
            }
            Err(err) => {
                // A recording starts at the next keyframe, so a lost one is asked for again.
                force_next_keyframe |= force_kf;
                consecutive_encode_errs += 1;
                if consecutive_encode_errs == 1 {
                    warn!(error = %err, "Video encode error");
                }
                // A driver reset or update never heals by itself. Rebuild device and encoder.
                if consecutive_encode_errs >= 10 {
                    break SessionEnd::Failed(format!("The video encoder stopped working: {err}"));
                }
            }
        }

        // 4. Drain multi-track audio, encode exact-tick AAC-LC, feed fMP4 + RAM ring.
        sink.push(audio.pump(base_pts_us, rel_pts_us));

        let last_out = sink.last_video_pts_us;
        let all_out = |r: &mut ActiveRecordingSession| {
            r.stopping.as_ref().is_some_and(|(end, _)| last_out >= *end)
        };
        if let Some(rec) = sink.rec.take_if(all_out) {
            ctx.update_status(|st| {
                st.state = RecorderState::Buffering;
                st.elapsed_secs = 0;
                st.active_output_path = None;
                st.markers_in_session = 0;
                st.last_error = None;
                st.session_start_unix_ms = None;
            });
            let extras = extras(&audio, rec.first_pts_us.unwrap_or(0), last_out);
            let reply = rec.stopping.map(|(_, reply)| reply);
            rec.file
                .finish(encoder.track_config(), extras, ctx.saves.begin(), reply);
        }

        // If disk became full (ENOSPC) or inaccessible mid-recording, cleanly finalize all
        // prior intact GOPs, stop the recording, and notify Tray/HUD/UI immediately.
        if let Some(io_err) = sink.write_error.take() {
            if let Some(rec) = sink.rec.take() {
                warn!(
                    path = %rec.path.display(),
                    error = %io_err,
                    "Disk write failed mid-recording; finalizing intact footage and stopping cleanly"
                );
                let extras = extras(&audio, rec.first_pts_us.unwrap_or(0), last_out);
                let reply = rec.stopping.map(|(_, reply)| reply);
                rec.file
                    .finish(encoder.track_config(), extras, ctx.saves.begin(), reply);
                let reason = format!("{io_err}. The recording was stopped and saved.");
                if !ctx.replay_on.load(Ordering::Relaxed) {
                    break SessionEnd::Failed(reason);
                }
                // Replay lives in memory, so it goes on.
                ctx.update_status(|st| {
                    st.state = RecorderState::Buffering;
                    st.elapsed_secs = 0;
                    st.active_output_path = None;
                    st.markers_in_session = 0;
                    st.last_error = Some(reason);
                    st.session_start_unix_ms = None;
                });
                ctx.notify();
            }
        }

        // 5. Tick HUD elapsed recording timer every second & refresh RAM ring telemetry.
        let elapsed_secs = sink.rec.as_ref().map(|r| r.started_at.elapsed().as_secs());
        let hud_tick = match (&mut sink.rec, elapsed_secs) {
            (Some(rec), Some(secs)) if secs != rec.last_hud_tick_sec => {
                rec.last_hud_tick_sec = secs;
                true
            }
            _ => false,
        };
        if hud_tick || last_stats_sync.elapsed() >= Duration::from_secs(1) {
            last_stats_sync = Instant::now();
            let rstats = sink.ring.stats();
            ctx.update_status(|st| {
                st.elapsed_secs = elapsed_secs.unwrap_or(0);
                st.ring_buffered_secs = rstats.duration_us as f64 / 1_000_000.0;
                st.ring_ram_bytes = rstats.byte_len;
            });

            // Loudness is kept for the recording and for the longest clip.
            let clip_us = i64::from(ring_secs(cfg) + 10) * 1_000_000;
            let rec_from = sink.rec.as_ref().map(|r| r.first_pts_us.unwrap_or(0));
            audio.forget_before((rel_pts_us - clip_us).min(rec_from.unwrap_or(i64::MAX)));

            // The formats are complete once the first picture came out of the encoder.
            if sink.history.is_none() && sink.last_video_pts_us > 0 {
                sink.history = ctx.history.lock().as_ref().map(|history| {
                    history.feed(Footage {
                        vcfg: encoder.track_config(),
                        acfgs: audio.track_configs(),
                        info: session_info.clone(),
                    })
                });
            }

            watch.seconds += 1;
            if window_id.is_none() && cfg!(windows) && watch.seconds.is_multiple_of(5) {
                is_albion = find_albion_window(&*cap_backend).is_some();
                ctx.update_status(|st| st.target_is_albion = is_albion);
            }
            let recording = sink.rec.is_some();
            let has_grown = watch.has_grown((width, height), &latest_frame);
            match window_id {
                Some(_) if has_grown && !recording => {
                    info!(
                        width,
                        height, "The window grew. Starting again at its new size"
                    );
                    break SessionEnd::Restart;
                }
                Some(id) if screen_mode => {
                    if watch.left_full_screen(window_fills_screen(id)) && !recording {
                        ctx.black_window.store(0, Ordering::Relaxed);
                        break SessionEnd::Restart;
                    }
                }
                Some(id)
                    if watch
                        .stays_black(|| window_fills_screen(id) && looks_black(&latest_frame)) =>
                {
                    if ctx.live.lock().screen_fallback {
                        ctx.black_window.store(id, Ordering::Relaxed);
                        resume = sink.rec.as_ref().is_some_and(|r| r.stopping.is_none());
                        break SessionEnd::Restart;
                    }
                    ctx.update_status(|st| st.note = Some(BLACK_PICTURE_NOTE.to_string()));
                    ctx.notify();
                }
                _ => {}
            }
        }
        if hud_tick {
            ctx.notify();
            if sink
                .rec
                .as_ref()
                .is_some_and(|r| r.last_hud_tick_sec % 10 == 0)
            {
                keep_pc_awake();
            }
        }
    };

    // Finalize any in-flight recording so zero footage is ever lost, however the session ended.
    let mut saved = false;
    if sink.rec.is_some() {
        if let Ok(tail) = encoder.flush() {
            sink.push(tail);
        }
        sink.push(audio.flush());
        if let Some(rec) = sink.rec.take() {
            let (reply, finished) = mpsc::sync_channel(1);
            let extras = extras(
                &audio,
                rec.first_pts_us.unwrap_or(0),
                sink.last_video_pts_us,
            );
            let save = ctx.saves.begin();
            rec.file
                .finish(encoder.track_config(), extras, save, Some(reply));
            if resume {
                // Goes on in a second file.
                let dir = rec.path.parent().and_then(|dir| dir.parent());
                let next = dir.map(|dir| new_media_path(dir, ClipKind::Session, is_albion, ""));
                if let Some(Ok(out_path)) = next {
                    let reply = None;
                    *pending = Some(StartRequest { out_path, reply });
                }
            }
            let result = finished.recv();
            match &result {
                Ok(Ok(_)) => saved = true,
                err => warn!(error = ?err, "Could not finish the recording"),
            }
            if let (Some((_, stop_reply)), Ok(result)) = (rec.stopping, result) {
                let _ = stop_reply.send(result);
            }
        }
    } else {
        let _ = encoder.flush();
    }
    stream.stop();

    let note = |reason: String| {
        if saved {
            format!("{reason}. The recording up to then was saved.")
        } else {
            reason
        }
    };
    match end {
        SessionEnd::Stopped | SessionEnd::Restart => end,
        SessionEnd::WaitingForWindow(reason) => SessionEnd::WaitingForWindow(note(reason)),
        SessionEnd::Declined(reason) => SessionEnd::Declined(note(reason)),
        SessionEnd::Failed(reason) => SessionEnd::Failed(note(reason)),
    }
}

fn config_capture_fingerprint(cfg: &AppConfig) -> String {
    serde_json::json!({
        "replay": cfg.instant_replay_enabled,
        "target": cfg.capture_target,
        "codec": cfg.video_codec,
        "fps": cfg.fps,
        "bitrate": cfg.video_bitrate_kbps,
        "gop": cfg.keyframe_interval_secs,
        "hdr": cfg.hdr_mode,
        "cursor": cfg.capture_cursor,
        "replay_secs": ring_secs(cfg),
        "replay_ram": cfg.replay_max_ram_mb,
        "audio": cfg.audio,
    })
    .to_string()
}

/// A larger jump of the clock between two frames means the PC was asleep.
const MAX_CLOCK_JUMP_US: i64 = 10_000_000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_black_only_after_ten_looks_and_grows_only_once_settled() {
        let watch = || PictureWatch {
            black_checks: BLACK_CHECKS,
            ..PictureWatch::default()
        };
        let mut black = watch();
        let answers: Vec<bool> = (0..12).map(|_| black.stays_black(|| true)).collect();
        assert_eq!(answers.iter().position(|a| *a), Some(9));
        assert_eq!(answers.iter().filter(|a| **a).count(), 1);
        let mut loading = watch();
        assert!((0..30).all(|i| !loading.stays_black(|| i != 9)));

        let frame = |width, height| CapturedFrame {
            width,
            height,
            pixel_format: zergvod_core::PixelFormat::Bgra8Unorm,
            color_space: zergvod_core::ColorSpace::SdrRec709,
            pts_us: 0,
            surface: zergvod_capture::FrameSurface::CpuBgra8 {
                data: Vec::new().into(),
                stride: 0,
            },
        };
        let mut size = watch();
        let mut grown = |w, h| size.has_grown((800, 600), &frame(w, h));
        assert!(!grown(800, 600) && !grown(860, 640) && !grown(860, 640));
        assert!(!grown(1920, 1080), "still changing");
        assert!(grown(1920, 1080));
        assert!(!grown(400, 300) && !grown(400, 300));

        let mut screen = watch();
        let mut left = |fills| screen.left_full_screen(fills);
        assert!(!left(false) && !left(false) && !left(true));
        assert!(!left(false) && !left(false) && left(false));
    }

    /// A window that never opens lets the worker run without a screen or GPU.
    fn config_waiting_for_a_window() -> AppConfig {
        AppConfig {
            capture_target: CaptureTargetConfig::Window {
                title_hint: "no-such-window-zergvod-test.exe".into(),
            },
            ..AppConfig::default()
        }
    }

    #[test]
    fn a_missing_window_never_records_the_screen_and_replay_keeps_waiting() {
        let engine = LiveCaptureEngine::default();
        let cfg = config_waiting_for_a_window();
        assert!(engine.arm_replay(&cfg).is_ok(), "waiting is no failure");
        let st = engine.status();
        assert_eq!(st.state, RecorderState::Idle);
        assert!(st.waiting && !st.target_is_albion);
        assert!(st.last_error.is_some());
        assert!(engine.running_fingerprint().is_some(), "still waiting");

        let out = std::env::temp_dir().join("zergvod-must-not-exist.mp4");
        assert!(engine.start_recording(&cfg, out.clone()).is_err());
        assert!(engine.save_replay_clip(None, out.clone()).is_err());
        assert!(engine.add_marker(None).is_err());
        assert!(!out.exists());

        let off = AppConfig {
            instant_replay_enabled: false,
            ..cfg
        };
        engine.apply_config(&off);
        assert!(engine.running_fingerprint().is_none());
        assert!(engine.start_recording(&off, out).is_err());
        assert!(
            engine.running_fingerprint().is_none(),
            "nothing to wait for"
        );
    }

    #[test]
    fn starting_twice_at_once_leaves_no_second_worker_behind() {
        let engine = LiveCaptureEngine::default();
        let cfg = config_waiting_for_a_window();
        thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    let _ = engine.arm_replay(&cfg);
                });
            }
        });
        engine.shutdown();
        // A lost worker would report its missing window again on its next try, 2 seconds later.
        thread::sleep(Duration::from_millis(2_300));
        assert!(engine.status().last_error.is_none());
    }

    #[test]
    fn the_replay_memory_is_empty_while_nothing_needs_it() {
        let mut sink = PacketSink {
            ring: EncodedPacketRing::new(5, 32),
            replay_on: Arc::default(),
            last_video_pts_us: 0,
            rec: None,
            history: None,
            write_error: None,
        };
        // Switched in the middle of the recording.
        let mut kept = |replay_on| {
            sink.replay_on.store(replay_on, Ordering::Relaxed);
            sink.push(vec![EncodedPacket {
                track_id: 0,
                media: MediaKind::Video,
                pts_us: 7,
                dts_us: 7,
                duration_us: 16_666,
                is_keyframe: true,
                data: vec![0; 100].into(),
                format: zergvod_core::BitstreamFormat::AnnexB,
            }]);
            assert_eq!(sink.last_video_pts_us, 7);
            sink.ring.stats().byte_len
        };
        assert_eq!(kept(false), 0);
        assert!(kept(true) > 0);
        assert_eq!(
            kept(false),
            0,
            "an old part must not end up in a later clip"
        );
    }

    #[test]
    fn replay_memory_covers_the_chosen_length_and_quality() {
        let mut cfg = AppConfig::default();
        let seconds = |cfg: &AppConfig| {
            let kbps = cfg.video_kbps(VideoCodec::H264, 1920, 1080);
            u64::from(replay_ring_mb(cfg, kbps, 3)) * 8 * 1024 / u64::from(kbps + 192 * 3)
        };
        assert!(seconds(&cfg) >= 125, "two minutes at the default quality");
        cfg.video_bitrate_kbps = 40_000;
        assert!(seconds(&cfg) >= 125, "two minutes at 40 Mbps");
        cfg.replay_max_ram_mb = 200;
        assert_eq!(
            replay_ring_mb(&cfg, 40_000, 3),
            200,
            "the user's limit wins"
        );
    }

    #[test]
    fn a_stall_is_filled_but_a_slow_encoder_skips() {
        let mut pace = Pace {
            frame_period: Duration::from_micros(16_666),
            encode_time: Duration::ZERO,
        };
        let mut after = |millis: u64, times| {
            for _ in 0..times {
                pace.add(Duration::from_millis(millis));
            }
            pace.max_frames_behind()
        };
        assert_eq!(after(3, 60), 31);
        assert_eq!(after(400, 1), 31, "one long stall");
        assert_eq!(after(18, 60), 4, "too slow for 60 fps");
        assert_eq!(after(3, 60), 31, "fast again");
    }

    #[test]
    fn frame_times_do_not_drift_over_a_long_recording() {
        assert_eq!(frame_pts_us(60 * 3_600, 60), 3_600_000_000);
        assert_eq!(frame_pts_us(1, 60), 16_666);
        assert_eq!(frame_pts_us(120 * 7, 120), 7_000_000);
    }
}
