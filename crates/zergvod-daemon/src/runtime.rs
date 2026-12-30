//! What the parts of a running ZergVOD share, and everything they can ask it to do.

use std::fs::{self, File};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tracing::{info, warn};
use zergvod_core::time::unix_ms_now;
use zergvod_core::{
    default_clips_dir, default_config_path, persistent_data_dir, repair_fmp4_in_place,
    sanitize_config, save_config_atomic, sidecar_path_for_clip, AppConfig, CaptureTargetConfig,
    ClipKind, ClipSidecar, RecorderState, FULL_MIX_TRACK_NAME,
};
use zergvod_export::{load_or_probe_sidecar, recover_v4_session, ExportJob};
use zergvod_hotkey::HotkeyAction;

use crate::engine::{clip_secs, LiveCaptureEngine, LiveEngineStatus};
use crate::ipc::{IpcCommand, IpcResponse};
use crate::killboard::{self, Killboard};
use crate::library::{id_of, recycle, Library};
use crate::saving::{new_media_path, SavedMediaInfo};
use crate::updates::Updates;

/// The folders and files of one ZergVOD.
#[derive(Debug, Clone)]
pub struct Paths {
    /// Where recordings go while the user has not chosen a folder.
    pub recordings: PathBuf,
    pub data: PathBuf,
    pub config: PathBuf,
}

impl Paths {
    pub fn of_user() -> Self {
        #[cfg(target_os = "windows")]
        let recordings = {
            use windows::Win32::UI::Shell::FOLDERID_Videos;
            crate::desktop::win::known_folder(&FOLDERID_Videos)
                .map_or_else(default_clips_dir, |dir| dir.join("ZergVOD"))
        };
        #[cfg(not(target_os = "windows"))]
        let recordings = default_clips_dir();
        Self {
            recordings,
            data: persistent_data_dir(),
            config: default_config_path(),
        }
    }

    #[cfg(test)]
    pub(crate) fn below(dir: &Path) -> Self {
        Self {
            recordings: dir.to_path_buf(),
            data: dir.join("data"),
            config: dir.join("config.json"),
        }
    }
}

/// Something to tell the user, also when no window is open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct News {
    pub text: String,
    pub is_error: bool,
    /// Shown when the user clicks it.
    pub video: Option<PathBuf>,
}

type NewsHook = Arc<dyn Fn(News) + Send + Sync>;
/// Registers the hotkeys from the current config again, or none while `paused`.
type HotkeyReloadHook = Arc<dyn Fn(bool) + Send + Sync>;

pub struct DaemonRuntime {
    pub config: Mutex<AppConfig>,
    paths: Paths,
    pub library: Library,
    pub killboard: Killboard,
    pub updates: Updates,
    engine: LiveCaptureEngine,
    started: Instant,
    repaired_on_startup: Mutex<u32>,
    changing_config: Mutex<()>,
    shutdown_flag: AtomicBool,
    wake_port: AtomicU16,
    hotkey_reload_hook: Mutex<Option<HotkeyReloadHook>>,
    news_hook: Mutex<Option<NewsHook>>,
    /// Actions whose hotkey another app uses too.
    pub hotkey_conflicts: Mutex<Vec<HotkeyAction>>,
    /// The page that the tray asked for while the window was already open. The window asks every
    /// second.
    pub show_view: Mutex<Option<&'static str>>,
    /// The recording that the window selects next.
    pub select: Mutex<Option<String>>,
}

impl DaemonRuntime {
    /// Nothing is captured until replay is armed or a recording starts.
    pub fn new(config: AppConfig, paths: Paths) -> Self {
        Self {
            config: Mutex::new(config),
            library: Library::new(paths.data.clone()),
            killboard: Killboard::new(&paths.data),
            updates: Updates::default(),
            paths,
            engine: LiveCaptureEngine::default(),
            started: Instant::now(),
            repaired_on_startup: Mutex::new(0),
            changing_config: Mutex::new(()),
            shutdown_flag: AtomicBool::new(false),
            wake_port: AtomicU16::new(0),
            hotkey_reload_hook: Mutex::new(None),
            news_hook: Mutex::new(None),
            hotkey_conflicts: Mutex::default(),
            show_view: Mutex::new(None),
            select: Mutex::new(None),
        }
    }

    pub fn engine(&self) -> &LiveCaptureEngine {
        &self.engine
    }

    pub fn live_status(&self) -> LiveEngineStatus {
        self.engine.status()
    }

    pub fn data_dir(&self) -> &Path {
        &self.paths.data
    }

    pub fn output_dir(&self) -> PathBuf {
        let chosen = self.config.lock().output_dir.clone();
        chosen.unwrap_or_else(|| self.paths.recordings.clone())
    }

    pub fn set_wake_port(&self, port: u16) {
        self.wake_port.store(port, Ordering::Release);
    }

    pub fn set_news_hook(&self, hook: NewsHook) {
        *self.news_hook.lock() = Some(hook);
    }

    pub fn tell(&self, news: News) {
        info!(text = %news.text, is_error = news.is_error, "Told the user");
        let hook = self.news_hook.lock().clone();
        if let Some(hook) = hook {
            hook(news);
        }
    }

    /// The window shows this recording next.
    pub fn select_video(&self, video: &Path) {
        *self.select.lock() = id_of(&self.output_dir(), video);
    }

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

    /// Checks, saves and applies changed settings. A running recording goes on as it is.
    pub fn change_config(
        self: &Arc<Self>,
        change: impl FnOnce(&mut AppConfig) -> Result<(), String>,
    ) -> Result<AppConfig, String> {
        let _one = self.changing_config.lock();
        let old = self.config.lock().clone();
        let mut new = old.clone();
        change(&mut new)?;
        sanitize_config(&mut new);
        check_changed_settings(&old, &new)?;
        save_config_atomic(&self.paths.config, &new)
            .map_err(|e| format!("Cannot save the settings: {e}"))?;
        *self.config.lock() = new.clone();
        if old.hotkeys != new.hotkeys {
            self.reload_hotkeys(false);
        }
        if old.output_dir != new.output_dir {
            self.library.changed();
        }
        self.engine.apply_config(&new);
        killboard::watch(self);
        Ok(new)
    }

    /// Begins to keep the last minutes in memory, if the user wants that.
    pub fn arm_if_enabled(&self) {
        let cfg = self.config.lock().clone();
        if cfg.instant_replay_enabled {
            if let Err(err) = self.engine.arm_replay(&cfg) {
                warn!(error = %err, "Capture did not start. It tries again in the background");
            }
        }
    }

    fn new_path(&self, kind: ClipKind) -> Result<PathBuf, String> {
        let is_albion = self.engine.status().target_is_albion
            || self.config.lock().capture_target == CaptureTargetConfig::AutoAlbion;
        new_media_path(&self.output_dir(), kind, is_albion, "")
    }

    pub fn start_session(&self, path: Option<PathBuf>) -> Result<PathBuf, String> {
        let path = path.map_or_else(|| self.new_path(ClipKind::Session), Ok)?;
        let cfg = self.config.lock().clone();
        self.engine.start_recording(&cfg, path)
    }

    pub fn stop_session(&self) -> Result<SavedMediaInfo, String> {
        let cfg = self.config.lock().clone();
        let saved = self.engine.stop_recording(cfg.instant_replay_enabled);
        // Settings changed during the recording take effect now.
        self.engine.apply_config(&cfg);
        saved
    }

    pub fn save_clip(
        &self,
        secs: Option<u32>,
        path: Option<PathBuf>,
    ) -> Result<SavedMediaInfo, String> {
        let path = path.map_or_else(|| self.new_path(ClipKind::Clip), Ok)?;
        let secs = secs.unwrap_or_else(|| clip_secs(&self.config.lock()));
        self.engine.save_replay_clip(Some(secs), path)
    }

    pub fn shutdown(&self) {
        self.engine.shutdown();
        self.shutdown_flag.store(true, Ordering::SeqCst);
        let port = self.wake_port.load(Ordering::Acquire);
        if port > 0 {
            let _ = TcpStream::connect_timeout(
                &SocketAddr::from(([127, 0, 0, 1], port)),
                Duration::from_millis(100),
            );
        }
    }

    pub fn should_shutdown(&self) -> bool {
        self.shutdown_flag.load(Ordering::SeqCst)
    }

    pub fn handle_command(&self, cmd: IpcCommand) -> IpcResponse {
        let saved = |message: &str, saved: SavedMediaInfo| {
            IpcResponse::ok(message, serde_json::to_value(&saved).ok())
        };
        let done = match cmd {
            IpcCommand::Status => Ok(IpcResponse::ok("running", Some(self.status_json()))),
            IpcCommand::RecordStart { out_path } => self.start_session(out_path).map(|path| {
                IpcResponse::ok("recording", Some(serde_json::json!({ "path": path })))
            }),
            IpcCommand::RecordStop => self.stop_session().map(|s| saved("saved", s)),
            IpcCommand::RecordToggle { out_path } => {
                return self.handle_command(
                    if self.live_status().state == RecorderState::Recording {
                        IpcCommand::RecordStop
                    } else {
                        IpcCommand::RecordStart { out_path }
                    },
                );
            }
            IpcCommand::SaveClip {
                duration_secs,
                out_path,
            } => self
                .save_clip(duration_secs, out_path)
                .map(|s| saved("saved", s)),
            IpcCommand::Mark { label } => self
                .engine
                .add_marker(label)
                .map(|m| IpcResponse::ok("marker added", serde_json::to_value(&m).ok())),
            IpcCommand::ShowWindow { settings } => {
                *self.show_view.lock() = Some(if settings { "settings" } else { "library" });
                Ok(IpcResponse::ok("window shown", None))
            }
            IpcCommand::Shutdown => {
                self.shutdown();
                Ok(IpcResponse::ok("shutting down", None))
            }
        };
        done.unwrap_or_else(IpcResponse::err)
    }

    fn status_json(&self) -> serde_json::Value {
        let st = self.live_status();
        let cfg = self.config.lock().clone();
        serde_json::json!({
            "state": st.state,
            "waiting": st.waiting,
            "uptime_ms": self.started.elapsed().as_millis() as u64,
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
        })
    }

    /// Run at startup, before anything records: closes the recordings that a crash or power cut
    /// left open, and deletes half-written clips.
    pub fn repair_after_crash(&self) -> u32 {
        let output = self.output_dir();
        let mut repaired = 0u32;
        for folder in ["Sessions", "Clips", "Shared"] {
            for entry in entries(&output.join(folder)) {
                let name = file_name(&entry);
                if is_half_written(&name) {
                    let _ = fs::remove_file(&entry);
                } else if let Some(stem) = name.strip_suffix(".recording.json") {
                    let video = entry.with_file_name(format!("{stem}.mp4"));
                    repaired += u32::from(repair_recording(&video, &entry));
                }
            }
        }
        *self.repaired_on_startup.lock() += repaired;
        repaired
    }

    /// Makes videos of recordings that a crash of version 4 left behind in pieces. The pieces go to
    /// the Recycle Bin once their video is there.
    pub fn recover_v4_recordings(&self) {
        let sessions = self.output_dir().join("Sessions");
        let audio = self.config.lock().audio.clone();
        let mut names = vec![FULL_MIX_TRACK_NAME];
        for (on, name) in [
            (audio.track_game, "Albion"),
            (audio.track_discord, "Discord"),
            (audio.track_teamspeak, "TeamSpeak"),
            (audio.track_mic, "Mic"),
        ] {
            if on {
                names.push(name);
            }
        }
        for parts in entries(&sessions) {
            if !file_name(&parts).starts_with(".parts_") || !parts.is_dir() {
                continue;
            }
            let has_footage = entries(&parts).iter().any(|p| {
                let name = file_name(p);
                name.ends_with(".ts") || name == "building.mp4"
            });
            if !has_footage {
                let _ = recycle(&parts);
                continue;
            }
            match recover_v4_session(&parts, &sessions, &names, &ExportJob::default()) {
                Ok(videos) if !videos.is_empty() => {
                    for video in &videos {
                        let _ = self.library.change(video, |sidecar| {
                            sidecar.created_unix_ms = u64::try_from(unix_ms_now()).unwrap_or(0);
                        });
                        self.tell(News {
                            text: format!(
                                "Recovered a session that was interrupted: {}",
                                file_name(video)
                            ),
                            video: Some(video.clone()),
                            ..News::default()
                        });
                    }
                    let _ = recycle(&parts);
                }
                Ok(_) => warn!(parts = %parts.display(), "No footage in these parts"),
                Err(err) => {
                    warn!(parts = %parts.display(), error = %err, "Cannot recover this session");
                }
            }
        }
    }

    /// Runs as long as ZergVOD does: every ten minutes old recordings make room for new ones.
    pub fn keep_house(self: &Arc<Self>) {
        const EVERY: Duration = Duration::from_secs(600);
        let runtime = Arc::clone(self);
        thread::spawn(move || {
            runtime.recover_v4_recordings();
            while !runtime.should_shutdown() {
                let cfg = runtime.config.lock().storage.clone();
                runtime
                    .library
                    .enforce_limits(&cfg, &runtime.output_dir(), None);
                thread::sleep(EVERY);
            }
        });
    }
}

/// Refuses settings that would only fail later, during a recording. The text is for the user.
fn check_changed_settings(old: &AppConfig, new: &AppConfig) -> Result<(), String> {
    if new.hotkeys != old.hotkeys {
        let hk = &new.hotkeys;
        zergvod_hotkey::check_hotkeys([&hk.save_replay, &hk.toggle_record, &hk.add_bookmark])?;
    }
    // The address can come after the switch.
    let url = &new.albion.webhook_url;
    let new_url = !url.is_empty() && *url != old.albion.webhook_url;
    if new_url && !zergvod_albion::webhook::valid_url(url) {
        return Err(
            "That is not a Discord webhook address. Copy it from the channel settings in Discord."
                .to_string(),
        );
    }
    match &new.output_dir {
        Some(dir) if new.output_dir != old.output_dir => {
            if !dir.is_absolute() {
                return Err("Enter the full path of the recordings folder".to_string());
            }
            let probe = dir.join(".zergvod-write-test");
            fs::create_dir_all(dir)
                .and_then(|()| File::create(&probe).map(drop))
                .map_err(|e| format!("Cannot save recordings in this folder: {e}"))?;
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        _ => Ok(()),
    }
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).collect()
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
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

        let rt = DaemonRuntime::new(AppConfig::default(), Paths::below(dir.path()));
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
    fn settings_that_cannot_work_are_refused() {
        let dir = tempdir().expect("tempdir");
        let old = AppConfig::default();
        let with_dir = |d: PathBuf| AppConfig {
            output_dir: Some(d),
            ..AppConfig::default()
        };
        let good = dir.path().join("new").join("clips");
        assert_eq!(
            check_changed_settings(&old, &with_dir(good.clone())),
            Ok(())
        );
        assert_eq!(fs::read_dir(&good).expect("created").count(), 0);
        assert!(check_changed_settings(&old, &with_dir("clips".into())).is_err());
        let file = dir.path().join("file");
        fs::write(&file, b"x").expect("write");
        assert!(check_changed_settings(&old, &with_dir(file.clone())).is_err());
        // An unplugged drive must not block other changes.
        assert!(check_changed_settings(&with_dir(file.clone()), &with_dir(file)).is_ok());

        let mut twice = AppConfig::default();
        twice.hotkeys.add_bookmark = twice.hotkeys.toggle_record.clone();
        assert!(check_changed_settings(&old, &twice).is_err());
        assert!(check_changed_settings(&twice, &twice).is_ok());

        let mut webhook = AppConfig::default();
        webhook.albion.webhook = true;
        assert!(check_changed_settings(&old, &webhook).is_ok());
        webhook.albion.webhook_url = "https://example.com/api/webhooks/1/a".into();
        assert!(check_changed_settings(&old, &webhook).is_err());
        webhook.albion.webhook_url = "https://discord.com/api/webhooks/123/abc".into();
        assert!(check_changed_settings(&old, &webhook).is_ok());
    }

    #[test]
    fn changed_settings_are_kept_on_disk_or_not_at_all() {
        let dir = tempdir().expect("tempdir");
        let off = AppConfig {
            instant_replay_enabled: false,
            ..AppConfig::default()
        };
        let rt = Arc::new(DaemonRuntime::new(off, Paths::below(dir.path())));
        let changed = rt.change_config(|cfg| {
            cfg.albion.player_name = "  Al ".into();
            Ok(())
        });
        assert_eq!(changed.expect("saved").albion.player_name, "Al");
        let on_disk = fs::read_to_string(dir.path().join("config.json")).expect("file");
        assert!(on_disk.contains("\"Al\""));
        rt.change_config(|cfg| {
            cfg.output_dir = Some("relative".into());
            Ok(())
        })
        .expect_err("refused");
        assert_eq!(rt.output_dir(), dir.path());
    }
}
