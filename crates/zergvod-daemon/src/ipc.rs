use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};
use zergvod_core::{
    atomic_write_json, default_local_data_dir, repair_fmp4_in_place, sidecar_path_for_clip,
    AppConfig, CaptureTargetConfig, ClipKind, ClipSidecar, RecorderState,
};
use zergvod_export::load_or_probe_sidecar;
use zergvod_hotkey::HotkeyAction;

use crate::engine::{LiveCaptureEngine, LiveEngineStatus};
use crate::saving::new_media_path;

/// Discovery file written atomically by `ZergVOD` daemon in the user-private app-data directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonEndpointInfo {
    pub port: u16,
    #[serde(default)]
    pub http_port: u16,
    pub token: String,
    pub pid: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcEnvelope {
    pub token: String,
    pub command: IpcCommand,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IpcCommand {
    Status,
    RecordStart {
        #[serde(default)]
        out_path: Option<PathBuf>,
    },
    RecordStop,
    RecordToggle {
        #[serde(default)]
        out_path: Option<PathBuf>,
    },
    SaveClip {
        #[serde(default)]
        duration_secs: Option<u32>,
        #[serde(default)]
        out_path: Option<PathBuf>,
    },
    Mark {
        #[serde(default)]
        label: Option<String>,
    },
    /// Brings the open window to the front, on its settings page or its library.
    ShowWindow {
        settings: bool,
    },
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl IpcResponse {
    pub fn ok(message: impl Into<String>, data: Option<serde_json::Value>) -> Self {
        Self {
            ok: true,
            message: message.into(),
            data,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
            data: None,
        }
    }
}

/// Registers the hotkeys from the current config again, or none while `paused`.
type HotkeyReloadHook = Arc<dyn Fn(bool) + Send + Sync>;

/// Shared runtime state owned by the ZergVOD daemon and mutated cleanly via IPC, HTTP, tray, or hotkeys.
pub struct DaemonRuntime {
    pub config: Arc<Mutex<AppConfig>>,
    /// Where clips go while the user has not chosen a folder.
    pub default_output_dir: PathBuf,
    started: Instant,
    engine: LiveCaptureEngine,
    repaired_on_startup: Mutex<u32>,
    shutdown_flag: AtomicBool,
    wake_port: AtomicU16,
    hotkey_reload_hook: Mutex<Option<HotkeyReloadHook>>,
    /// Actions whose hotkey another app uses too.
    pub hotkey_conflicts: Mutex<Vec<HotkeyAction>>,
    /// The page that the tray asked for while the window was already open. The window asks every
    /// second.
    pub show_view: Mutex<Option<&'static str>>,
}

impl DaemonRuntime {
    /// Creates a runtime sharing `config` with `LoopbackHttpServer` and wired directly to
    /// `LiveCaptureEngine`. Nothing is captured until replay is armed or a recording starts.
    pub fn new(config: Arc<Mutex<AppConfig>>, default_output_dir: PathBuf) -> Self {
        Self {
            config,
            default_output_dir,
            started: Instant::now(),
            engine: LiveCaptureEngine::default(),
            repaired_on_startup: Mutex::new(0),
            shutdown_flag: AtomicBool::new(false),
            wake_port: AtomicU16::new(0),
            hotkey_reload_hook: Mutex::new(None),
            hotkey_conflicts: Mutex::new(Vec::new()),
            show_view: Mutex::new(None),
        }
    }

    fn uptime_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    pub fn engine(&self) -> &LiveCaptureEngine {
        &self.engine
    }

    pub fn output_dir(&self) -> PathBuf {
        self.config
            .lock()
            .output_dir
            .clone()
            .unwrap_or_else(|| self.default_output_dir.clone())
    }

    fn new_path(&self, kind: ClipKind) -> Result<PathBuf, String> {
        let is_albion = self.engine.status().target_is_albion
            || matches!(
                self.config.lock().capture_target,
                CaptureTargetConfig::AutoAlbion
            );
        new_media_path(&self.output_dir(), kind, is_albion, "")
    }

    pub fn set_wake_port(&self, port: u16) {
        self.wake_port.store(port, Ordering::Release);
    }

    /// Arms Instant Replay immediately on startup when `instant_replay_enabled == true`.
    pub fn arm_if_enabled(&self) {
        let cfg = self.config.lock().clone();
        if cfg.instant_replay_enabled {
            if let Err(err) = self.engine.arm_replay(&cfg) {
                warn!(error = %err, "Initial Instant Replay auto-arm failed (retrying in the background)");
            }
        }
    }

    /// Registers a live callback invoked whenever `cfg.hotkeys` changes so global hotkeys
    /// re-register immediately without restarting ZergVOD.
    pub fn set_hotkey_reload_hook(&self, hook: HotkeyReloadHook) {
        *self.hotkey_reload_hook.lock() = Some(hook);
    }

    /// Turns the global hotkeys off (`paused`) or on. While the user picks a new hotkey, the old one
    /// must reach the settings window and not start a recording.
    pub fn reload_hotkeys(&self, paused: bool) {
        let hook = self.hotkey_reload_hook.lock().clone();
        if let Some(hook) = hook {
            hook(paused);
        }
    }

    /// Hot-reloads updated settings into the live engine and global hotkeys immediately without restart.
    pub fn apply_updated_config(&self, new_cfg: AppConfig) {
        let hotkeys_changed = {
            let mut guard = self.config.lock();
            let changed = guard.hotkeys != new_cfg.hotkeys;
            *guard = new_cfg.clone();
            changed
        };
        if hotkeys_changed {
            self.reload_hotkeys(false);
        }
        self.engine.apply_config(&new_cfg);
    }

    pub fn live_status(&self) -> LiveEngineStatus {
        self.engine.status()
    }

    /// Run at startup, before anything records: closes the recordings that a crash or power cut
    /// left open, and deletes half-written clips.
    pub fn repair_after_crash(&self) -> u32 {
        let output = self.output_dir();
        let mut repaired = 0u32;
        for folder in ["Sessions", "Clips", "Shared"] {
            for entry in fs::read_dir(output.join(folder))
                .into_iter()
                .flatten()
                .flatten()
            {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_half_written(&name) {
                    let _ = fs::remove_file(&path);
                } else if let Some(stem) = name.strip_suffix(".recording.json") {
                    let video = path.with_file_name(format!("{stem}.mp4"));
                    repaired += u32::from(repair_recording(&video, &path));
                }
            }
        }
        *self.repaired_on_startup.lock() += repaired;
        repaired
    }

    pub fn handle_command(&self, cmd: IpcCommand) -> IpcResponse {
        match cmd {
            IpcCommand::Status => {
                let st = self.live_status();
                let cfg = self.config.lock().clone();
                IpcResponse::ok(
                    "daemon online",
                    Some(serde_json::json!({
                        "state": st.state,
                        "uptime_ms": self.uptime_ms(),
                        "elapsed_secs": st.elapsed_secs,
                        "ring_buffered_secs": st.ring_buffered_secs,
                        "ring_ram_bytes": st.ring_ram_bytes,
                        "active_output_path": st.active_output_path,
                        "instant_replay_enabled": cfg.instant_replay_enabled,
                        "codec": cfg.video_codec.as_str(),
                        "encoder_name": st.encoder_name,
                        "capture_dimensions": st.capture_dimensions,
                        "markers_in_session": st.markers_in_session,
                        "repaired_on_startup": *self.repaired_on_startup.lock(),
                        "last_error": st.last_error,
                        "pid": std::process::id(),
                    })),
                )
            }
            IpcCommand::RecordStart { out_path } => self.cmd_record_start(out_path),
            IpcCommand::RecordStop => self.cmd_record_stop(),
            IpcCommand::RecordToggle { out_path } => {
                if self.live_status().state == RecorderState::Recording {
                    self.cmd_record_stop()
                } else {
                    self.cmd_record_start(out_path)
                }
            }
            IpcCommand::SaveClip {
                duration_secs,
                out_path,
            } => self.cmd_save_clip(duration_secs, out_path),
            IpcCommand::Mark { label } => match self.engine.add_marker(label) {
                Ok(m) => IpcResponse::ok("marker added", serde_json::to_value(&m).ok()),
                Err(err) => IpcResponse::err(err),
            },
            IpcCommand::ShowWindow { settings } => {
                *self.show_view.lock() = Some(if settings { "settings" } else { "library" });
                IpcResponse::ok("window shown", None)
            }
            IpcCommand::Shutdown => {
                self.engine.shutdown();
                self.shutdown_flag.store(true, Ordering::SeqCst);
                let port = self.wake_port.load(Ordering::Acquire);
                if port > 0 {
                    let _ = TcpStream::connect_timeout(
                        &SocketAddr::from(([127, 0, 0, 1], port)),
                        Duration::from_millis(100),
                    );
                }
                IpcResponse::ok("shutting down", None)
            }
        }
    }

    fn cmd_record_start(&self, out_path: Option<PathBuf>) -> IpcResponse {
        let cfg = self.config.lock().clone();
        let target_path = match out_path {
            Some(p) => p,
            None => match self.new_path(ClipKind::Session) {
                Ok(p) => p,
                Err(err) => return IpcResponse::err(err),
            },
        };

        match self.engine.start_recording(&cfg, target_path) {
            Ok(path) => IpcResponse::ok(
                "recording started",
                Some(serde_json::json!({
                    "state": RecorderState::Recording,
                    "out_path": path,
                })),
            ),
            Err(err) => IpcResponse::err(err),
        }
    }

    fn cmd_record_stop(&self) -> IpcResponse {
        let cfg = self.config.lock().clone();
        let stopped = self.engine.stop_recording(cfg.instant_replay_enabled);
        // Settings changed during the recording take effect now.
        self.engine.apply_config(&cfg);
        match stopped {
            Ok(saved) => IpcResponse::ok(
                "recording saved",
                Some(serde_json::json!({
                    "state": if cfg.instant_replay_enabled { RecorderState::Buffering } else { RecorderState::Idle },
                    "path": saved.path,
                    "file_name": saved.file_name,
                    "duration_ms": saved.duration_ms,
                    "size_bytes": saved.size_bytes,
                    "markers_recorded": saved.markers_count,
                })),
            ),
            Err(err) => IpcResponse::err(err),
        }
    }

    fn cmd_save_clip(&self, duration_secs: Option<u32>, out_path: Option<PathBuf>) -> IpcResponse {
        let target_path = match out_path {
            Some(p) => p,
            None => match self.new_path(ClipKind::Clip) {
                Ok(p) => p,
                Err(err) => return IpcResponse::err(err),
            },
        };

        match self.engine.save_replay_clip(duration_secs, target_path) {
            Ok(saved) => IpcResponse::ok(
                "replay clip saved",
                Some(serde_json::json!({
                    "path": saved.path,
                    "file_name": saved.file_name,
                    "duration_ms": saved.duration_ms,
                    "size_bytes": saved.size_bytes,
                    "markers_recorded": saved.markers_count,
                })),
            ),
            Err(err) => IpcResponse::err(err),
        }
    }

    pub fn should_shutdown(&self) -> bool {
        self.shutdown_flag.load(Ordering::SeqCst)
    }
}

/// Closes a recording that a crash cut off. Only recordings with a journal of ours are touched,
/// because a repair cuts off what it does not know. The journal becomes the sidecar.
fn repair_recording(video: &Path, journal: &Path) -> bool {
    let sidecar_path = sidecar_path_for_clip(video);
    if sidecar_path.exists() || !video.exists() {
        // Only the journal was left behind.
        let _ = fs::remove_file(journal);
        return false;
    }
    let report = match repair_fmp4_in_place(video) {
        Ok(report) => report,
        Err(err) => {
            warn!(path = %video.display(), error = %err, "Cannot repair this recording");
            return false;
        }
    };
    if report.duration_ms == 0 {
        // Cut off before the first picture was written.
        let _ = fs::remove_file(video);
        let _ = fs::remove_file(journal);
        return false;
    }
    let sidecar = ClipSidecar::load(journal).or_else(|_| load_or_probe_sidecar(video));
    let Ok(mut sidecar) = sidecar else {
        return false;
    };
    sidecar.duration_ms = report.duration_ms;
    sidecar.markers.retain(|m| m.t_ms <= report.duration_ms);
    if let Err(err) = sidecar.save_atomic(&sidecar_path) {
        warn!(path = %sidecar_path.display(), error = %err, "Cannot write the sidecar");
        return false;
    }
    let _ = fs::remove_file(journal);
    info!(
        path = %video.display(),
        truncated_bytes = report.truncated_bytes,
        duration_ms = report.duration_ms,
        "Repaired a recording that was cut off"
    );
    true
}

/// A clip or export of ours that a crash cut off.
fn is_half_written(name: &str) -> bool {
    [".mp4.tmp", ".mp4.tmp.mp4", ".gif.tmp"]
        .iter()
        .any(|end| name.ends_with(end))
}

/// User-private path for the loopback IPC discovery file (`%LOCALAPPDATA%\ZergVOD\daemon.ipc.json`
/// on Windows, `$XDG_RUNTIME_DIR/zergvod/daemon.ipc.json` or app-data dir on Unix).
pub fn default_ipc_discovery_path() -> PathBuf {
    default_local_data_dir().join("daemon.ipc.json")
}

/// Generates a cryptographically strong 256-bit hex session token from the OS CSPRNG
/// (`BCryptGenRandom` on Windows, `/dev/urandom` on Unix).
pub fn generate_session_token() -> String {
    let mut raw = [0u8; 32];
    fill_os_random(&mut raw);
    let mut out = String::with_capacity(64);
    for b in raw {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn fill_os_random(buf: &mut [u8]) {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "bcrypt")]
        extern "system" {
            fn BCryptGenRandom(
                h_algorithm: *mut core::ffi::c_void,
                pb_buffer: *mut u8,
                cb_buffer: u32,
                dw_flags: u32,
            ) -> i32;
        }
        const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status == 0 {
            return;
        }
    }

    #[cfg(unix)]
    {
        use std::io::Read;
        if let Ok(mut f) = fs::File::open("/dev/urandom") {
            if f.read_exact(buf).is_ok() {
                return;
            }
        }
    }

    // Fallback entropy mixer (only reachable if OS CSPRNG fails unexpectedly).
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for (idx, chunk) in buf.chunks_mut(8).enumerate() {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(nanos);
        h.write_u32(std::process::id());
        h.write_usize(idx);
        let word = h.finish().to_le_bytes();
        let n = chunk.len().min(8);
        chunk[..n].copy_from_slice(&word[..n]);
    }
}

/// Starts a loopback-only (`127.0.0.1:0`) authenticated JSON-line IPC server.
pub struct IpcServer {
    listener: TcpListener,
    pub endpoint: DaemonEndpointInfo,
    discovery_path: PathBuf,
    runtime: Arc<DaemonRuntime>,
}

impl IpcServer {
    pub fn bind_with_http(
        discovery_path: PathBuf,
        runtime: Arc<DaemonRuntime>,
        http_port: u16,
        shared_token: Option<String>,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        runtime.set_wake_port(port);
        let endpoint = DaemonEndpointInfo {
            port,
            http_port,
            token: shared_token.unwrap_or_else(generate_session_token),
            pid: std::process::id(),
        };
        if let Err(err) = atomic_write_json(&discovery_path, &endpoint) {
            return Err(std::io::Error::other(err.to_string()));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&discovery_path, fs::Permissions::from_mode(0o600));
        }
        Ok(Self {
            listener,
            endpoint,
            discovery_path,
            runtime,
        })
    }

    pub fn run_until_shutdown(self) -> std::io::Result<()> {
        // True event-driven blocking accept() -> 0 wakeups/sec and 0.000% CPU while idle.
        for incoming in self.listener.incoming() {
            if self.runtime.should_shutdown() {
                break;
            }
            match incoming {
                Ok(stream) => {
                    let _ = self.handle_connection(stream);
                    if self.runtime.should_shutdown() {
                        break;
                    }
                }
                Err(err) => {
                    if self.runtime.should_shutdown() {
                        break;
                    }
                    warn!(error = %err, "IPC accept error");
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        Ok(())
    }

    fn handle_connection(&self, mut stream: TcpStream) -> std::io::Result<()> {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(12)));
        let mut line = String::new();
        {
            use std::io::Read;
            let mut reader = BufReader::new((&stream).take(64 * 1024));
            reader.read_line(&mut line)?;
        }

        let response = match serde_json::from_str::<IpcEnvelope>(&line) {
            Ok(env) if constant_time_eq(env.token.as_bytes(), self.endpoint.token.as_bytes()) => {
                self.runtime.handle_command(env.command)
            }
            Ok(_) => IpcResponse::err("unauthorized: invalid IPC token"),
            Err(err) => IpcResponse::err(format!("malformed IPC request: {err}")),
        };

        let mut bytes =
            serde_json::to_vec(&response).map_err(|e| std::io::Error::other(e.to_string()))?;
        bytes.push(b'\n');
        stream.write_all(&bytes)?;
        stream.flush()?;
        Ok(())
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.discovery_path);
    }
}

/// Sends a single authenticated command to a running `zergvod-daemon` over `127.0.0.1`.
pub fn send_ipc_command(discovery_path: &Path, command: IpcCommand) -> Result<IpcResponse, String> {
    let raw = fs::read_to_string(discovery_path).map_err(|e| {
        format!(
            "ZergVOD daemon is not running (cannot read {}): {e}",
            discovery_path.display()
        )
    })?;
    let endpoint: DaemonEndpointInfo =
        serde_json::from_str(&raw).map_err(|e| format!("corrupt IPC discovery file: {e}"))?;
    send_ipc_command_to(&endpoint, command)
}

pub fn send_ipc_command_to(
    endpoint: &DaemonEndpointInfo,
    command: IpcCommand,
) -> Result<IpcResponse, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], endpoint.port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .map_err(|e| format!("failed to connect to ZergVOD daemon on {addr}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(12)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let env = IpcEnvelope {
        token: endpoint.token.clone(),
        command,
    };
    let mut payload = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
    payload.push(b'\n');
    stream.write_all(&payload).map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;

    let mut line = String::new();
    let mut reader = BufReader::new(&stream);
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| format!("invalid daemon response: {e}"))
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn startup_closes_cut_off_recordings_and_deletes_half_written_clips() {
        use crate::saving::tests::{test_frame, test_video};
        use zergvod_core::{recording_journal_path, Fmp4Writer};
        let dir = tempdir().expect("tempdir");
        let sessions = dir.path().join("Sessions");
        fs::create_dir_all(&sessions).expect("folder");
        let at = |name: &str| sessions.join(name);
        let video = at("Albion_1.mp4");
        let mut writer = Fmp4Writer::create(&video, test_video()).expect("file");
        for index in 0..60 {
            writer.push_packet(test_frame(index)).expect("push");
        }
        writer.flush_pending_gop(None).expect("flush");
        drop(writer);
        // Another program's video, and a journal whose recording was finished.
        fs::copy(&video, at("holiday.mp4")).expect("copy");
        let journal = ClipSidecar {
            start_unix_ms: 1_700_000_000_000,
            ..load_or_probe_sidecar(&video).expect("probe")
        };
        journal
            .save_atomic(&recording_journal_path(&video))
            .expect("journal");
        fs::write(at("gone.recording.json"), b"{}").expect("write");
        fs::write(at("Albion_1_part.mp4.tmp"), b"half").expect("write");

        let config = Arc::new(Mutex::new(AppConfig::default()));
        let rt = DaemonRuntime::new(config, dir.path().to_path_buf());
        assert_eq!(rt.repair_after_crash(), 1);
        let mut left: Vec<_> = fs::read_dir(&sessions)
            .expect("list")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            ["Albion_1.mp4", "Albion_1.zergvod.json", "holiday.mp4"]
        );
        let sidecar = ClipSidecar::load(&at("Albion_1.zergvod.json")).expect("sidecar");
        assert_eq!(sidecar.duration_ms, 1_000);
        assert_eq!(sidecar.start_unix_ms, 1_700_000_000_000);
        assert_eq!(rt.repair_after_crash(), 0, "only once");
    }

    #[test]
    fn ipc_enforces_token_auth_and_answers_when_nothing_is_captured() {
        let dir = tempdir().expect("tempdir");
        let disc = dir.path().join("daemon.ipc.json");
        let config = AppConfig {
            instant_replay_enabled: false,
            ..AppConfig::default()
        };
        let config = Arc::new(Mutex::new(config));
        let rt = Arc::new(DaemonRuntime::new(config, dir.path().to_path_buf()));
        let server = IpcServer::bind_with_http(disc.clone(), rt, 0, None).expect("bind ipc");
        let bad_endpoint = DaemonEndpointInfo {
            port: server.endpoint.port,
            http_port: 0,
            token: "0".repeat(64),
            pid: server.endpoint.pid,
        };

        let handle = std::thread::spawn(move || {
            let _ = server.run_until_shutdown();
        });

        // 1. Wrong token must be rejected.
        let unauth = send_ipc_command_to(&bad_endpoint, IpcCommand::Status).expect("send unauth");
        assert!(!unauth.ok);
        assert!(unauth.message.contains("unauthorized"));

        // 2. Nothing is recorded, so there is nothing to stop, mark or save.
        let status = send_ipc_command(&disc, IpcCommand::Status).expect("status");
        assert!(status.ok);
        assert_eq!(status.data.as_ref().expect("data")["state"], "idle");
        for command in [
            IpcCommand::RecordStop,
            IpcCommand::Mark { label: None },
            IpcCommand::SaveClip {
                duration_secs: None,
                out_path: None,
            },
        ] {
            assert!(!send_ipc_command(&disc, command).expect("answer").ok);
        }

        let bye = send_ipc_command(&disc, IpcCommand::Shutdown).expect("shutdown");
        assert!(bye.ok);

        handle.join().expect("ipc thread exit");
        assert!(!disc.exists());
    }
}
