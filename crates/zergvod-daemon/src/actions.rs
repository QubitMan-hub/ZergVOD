//! What a hotkey or the tray does, and how the user hears about it: the pill on the screen, a sound
//! and a notification.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tracing::warn;
use zergvod_albion::activity::{self, PRESETS};
use zergvod_capture::{default_backend, find_albion_window};
use zergvod_core::{AppConfig, CaptureTargetConfig, RecorderState};
use zergvod_hotkey::HotkeyAction;

use crate::engine::{clip_secs, LiveEngineStatus};
use crate::hotkeys::HotkeyManager;
#[cfg(target_os = "linux")]
use crate::hud::linux::FloatingHud;
#[cfg(target_os = "macos")]
use crate::hud::mac::FloatingHud;
#[cfg(target_os = "windows")]
use crate::hud::win::FloatingHud;
use crate::hud::{HudDot, HudMode};
use crate::icons::TrayVisualState;
use crate::killboard;
use crate::runner::show_ui;
use crate::runtime::{DaemonRuntime, News};
use crate::saving::SavedMediaInfo;
use crate::sounds::Sound;
#[cfg(target_os = "linux")]
use crate::tray::linux::NativeTray;
#[cfg(target_os = "macos")]
use crate::tray::mac::NativeTray;
#[cfg(target_os = "windows")]
use crate::tray::win::NativeTray;
use crate::tray::{TrayAction, TrayStatus};

pub struct Shell {
    runtime: Arc<DaemonRuntime>,
    hud: FloatingHud,
    tray: OnceLock<NativeTray>,
    hotkeys: OnceLock<Arc<HotkeyManager>>,
    /// One action after the other, so two quick presses start and stop a recording.
    acting: Mutex<()>,
    last_clip: Mutex<Option<Instant>>,
    /// The last problem and the last note, so each is told once.
    told: Mutex<(Option<String>, Option<String>)>,
    /// What a click on the last notification opens.
    news_video: Mutex<Option<PathBuf>>,
    /// A session was started for the game that is open now.
    session_started: AtomicBool,
}

impl Shell {
    /// Puts up the tray icon and takes the hotkeys. All of it goes away with the returned value.
    pub fn start(runtime: Arc<DaemonRuntime>) -> Arc<Self> {
        let shell = Arc::new(Self {
            hud: FloatingHud::start(),
            tray: OnceLock::new(),
            hotkeys: OnceLock::new(),
            acting: Mutex::new(()),
            last_clip: Mutex::new(None),
            told: Mutex::default(),
            news_video: Mutex::new(None),
            session_started: AtomicBool::new(false),
            runtime: Arc::clone(&runtime),
        });
        let status = tray_status(&runtime.live_status(), &runtime.config.lock().clone());
        let me = Arc::downgrade(&shell);
        let on_tray = with(&me, Self::on_tray);
        let _ = shell.tray.set(NativeTray::start(status, on_tray));

        let hotkeys = HotkeyManager::new(Arc::clone(&runtime), with(&me, Self::on_hotkey));
        let hotkeys = Arc::new(hotkeys);
        hotkeys.register();
        let for_reload = Arc::downgrade(&hotkeys);
        let _ = shell.hotkeys.set(hotkeys);
        runtime.set_hotkey_reload_hook(Arc::new(move |paused| {
            if let Some(hotkeys) = for_reload.upgrade() {
                hotkeys.set_paused(paused);
            }
        }));
        runtime.set_news_hook(Arc::new(with(&me, Self::on_news)));
        let engine = runtime.engine();
        engine.set_state_listener(Arc::new(with(&me, Self::on_state)));
        engine.set_saved_listener(Arc::new(with(&me, Self::on_saved)));
        shell.tell_conflicts();
        shell
    }

    fn flash(&self, text: impl Into<String>, dot: HudDot, ms: u32) {
        // Where the pill cannot be kept out of the picture, it would end up in the recording.
        if self.runtime.config.lock().show_hud_pill && self.hud.is_excluded_from_capture() {
            let text = text.into();
            self.hud.set_mode(HudMode::Flash { text, dot, ms });
        }
    }

    fn play(&self, sound: Sound) {
        if self.runtime.config.lock().sounds {
            sound.play();
        }
    }

    fn tell(&self, text: impl Into<String>, is_error: bool) {
        self.runtime.tell(News {
            text: text.into(),
            is_error,
            video: None,
        });
    }

    fn on_news(&self, news: News) {
        *self.news_video.lock() = news.video;
        if let Some(tray) = self.tray.get() {
            tray.notify(short_text(&news.text, 250), news.is_error);
        }
    }

    fn tell_conflicts(&self) {
        let conflicts = self.runtime.hotkey_conflicts.lock().clone();
        if conflicts.is_empty() {
            return;
        }
        let keys = self.runtime.config.lock().hotkeys.clone();
        let names: Vec<&str> = conflicts
            .iter()
            .map(|action| match action {
                HotkeyAction::SaveReplay => keys.save_replay.as_str(),
                HotkeyAction::ToggleRecord => keys.toggle_record.as_str(),
                HotkeyAction::AddBookmark => keys.add_bookmark.as_str(),
            })
            .collect();
        let names = names.join(", ");
        self.tell(
            format!("Another app uses this hotkey too: {names}. Pick another one in Settings."),
            true,
        );
    }

    fn on_hotkey(&self, action: HotkeyAction) {
        let _one = self.acting.lock();
        match action {
            HotkeyAction::SaveReplay => self.save_clip(),
            HotkeyAction::ToggleRecord => self.toggle_session(),
            HotkeyAction::AddBookmark => self.add_marker(),
        }
    }

    fn save_clip(&self) {
        // Keys repeat and people press twice.
        const TWICE: Duration = Duration::from_millis(500);
        let last = self.last_clip.lock().replace(Instant::now());
        if last.is_some_and(|at| at.elapsed() < TWICE) {
            return;
        }
        let status = self.runtime.live_status();
        if !captures(&status) {
            return self.explain_no_clip(&status);
        }
        self.play(Sound::Clip);
        self.flash("Saving clip...", HudDot::Gold, 5_000);
        // `on_saved` tells about a clip that is there.
        if let Err(err) = self.runtime.save_clip(None, None) {
            self.play(Sound::Stop);
            self.flash("Clip failed", HudDot::Amber, 2_600);
            self.tell(err, true);
        }
    }

    fn explain_no_clip(&self, status: &LiveEngineStatus) {
        let cfg = self.runtime.config.lock().clone();
        let (clip, session) = (&cfg.hotkeys.save_replay, &cfg.hotkeys.toggle_record);
        let last = time_text(cfg.replay_duration_secs);
        if !cfg.instant_replay_enabled {
            self.play(Sound::Stop);
            let text = format!("Not recording - press {session} first");
            self.flash(text, HudDot::Amber, 3_500);
            self.tell(
                format!(
                    "Not recording yet. Press {session} to start, then {clip} saves the last \
                     {last}. To clip any time without pressing {session}, turn on \"Always keep \
                     the last {last}\" in Settings."
                ),
                true,
            );
        } else if status.waiting && cfg.capture_target == CaptureTargetConfig::AutoAlbion {
            self.play(Sound::Stop);
            self.flash("Open Albion first to clip", HudDot::Amber, 3_500);
            self.tell(
                format!("Albion isn't open yet, so nothing is kept. {clip} works once it is."),
                true,
            );
        } else if let Some(problem) = &status.last_error {
            self.play(Sound::Stop);
            self.flash("Clip failed", HudDot::Amber, 2_600);
            self.tell(problem.as_str(), true);
        } else {
            self.play(Sound::Marker);
            let text = format!("Starting up - press {clip} in a moment");
            self.flash(text, HudDot::Amber, 2_800);
        }
    }

    fn toggle_session(&self) {
        let status = self.runtime.live_status();
        if status.state == RecorderState::Recording {
            self.play(Sound::Stop);
            self.flash("Saving...", HudDot::Amber, 6_000);
            if let Err(err) = self.runtime.stop_session() {
                self.recording_failed(err);
            }
            return;
        }
        let cfg = self.runtime.config.lock().clone();
        let needs_albion = cfg!(windows) && cfg.capture_target == CaptureTargetConfig::AutoAlbion;
        if needs_albion && !captures(&status) && find_albion_window(&*default_backend()).is_none() {
            return self.flash("Open Albion to record", HudDot::Amber, 2_000);
        }
        self.play(Sound::Start);
        self.flash("Starting...", HudDot::Red, 4_000);
        match self.runtime.start_session(None) {
            Ok(_) => {
                self.flash("Recording", HudDot::Red, 1_300);
                let (clip, session) = (&cfg.hotkeys.save_replay, &cfg.hotkeys.toggle_record);
                self.tell(
                    format!("Recording. {clip} saves a clip, {session} stops."),
                    false,
                );
            }
            Err(err) => self.recording_failed(err),
        }
    }

    fn recording_failed(&self, err: String) {
        self.play(Sound::Stop);
        self.flash("Rec failed", HudDot::Amber, 2_500);
        self.tell(err, true);
    }

    fn add_marker(&self) {
        if !captures(&self.runtime.live_status()) {
            return self.flash("Not recording", HudDot::Amber, 1_600);
        }
        match self.runtime.engine().add_marker(None) {
            Ok(_) => {
                self.play(Sound::Marker);
                self.flash("Marker", HudDot::Gold, 1_400);
            }
            Err(err) => warn!(error = %err, "No marker"),
        }
    }

    fn on_tray(&self, action: TrayAction) {
        match action {
            TrayAction::SaveReplay => self.on_hotkey(HotkeyAction::SaveReplay),
            TrayAction::ToggleRecord => self.on_hotkey(HotkeyAction::ToggleRecord),
            TrayAction::DropBookmark => self.on_hotkey(HotkeyAction::AddBookmark),
            TrayAction::OpenLibrary => show_ui(&self.runtime, "library"),
            TrayAction::OpenSettings => show_ui(&self.runtime, "settings"),
            TrayAction::OpenNews => {
                if let Some(video) = self.news_video.lock().take() {
                    self.runtime.select_video(&video);
                    show_ui(&self.runtime, "library");
                }
            }
            TrayAction::ChooseActivity(index) => self.choose_activity(index),
            TrayAction::ToggleReplay => {
                let changed = self.runtime.change_config(|cfg| {
                    cfg.instant_replay_enabled = !cfg.instant_replay_enabled;
                    Ok(())
                });
                if let Err(err) = changed {
                    self.tell(err, true);
                }
            }
            TrayAction::CheckUpdates => self.check_updates(),
            TrayAction::Quit => self.runtime.shutdown(),
        }
    }

    fn choose_activity(&self, index: usize) {
        let Some(preset) = PRESETS.get(index) else {
            return;
        };
        let changed = self.runtime.change_config(|cfg| {
            cfg.albion.activities = true;
            cfg.albion.activity = preset.key.to_string();
            Ok(())
        });
        let cfg = match changed {
            Ok(cfg) => cfg,
            Err(err) => return self.tell(err, true),
        };
        let status = self.runtime.live_status();
        if wants_session(&status, &cfg) && self.runtime.start_session(None).is_ok() {
            self.session_started.store(true, Ordering::Relaxed);
            self.tell(format!("{}: recording the session", preset.name), false);
        } else {
            let length = time_text(clip_secs(&cfg));
            self.tell(format!("{}: clips are {length}", preset.name), false);
        }
    }

    fn check_updates(&self) {
        let answer = self.runtime.updates.check();
        match (answer.result, answer.error) {
            ("update", _) => {
                let version = answer.version;
                self.tell(
                    format!("ZergVOD {version} is available. Update it in Recordings."),
                    false,
                );
                show_ui(&self.runtime, "library");
            }
            (_, Some(err)) => self.tell(format!("Couldn't check for updates: {err}"), true),
            _ => self.tell(
                format!("ZergVOD {} is already up to date.", answer.version),
                false,
            ),
        }
    }

    /// Runs on the capture thread, every second during a recording.
    fn on_state(&self, status: LiveEngineStatus) {
        let cfg = self.runtime.config.lock().clone();
        if let Some(hotkeys) = self.hotkeys.get() {
            hotkeys.follow_state(status.state);
        }
        if let Some(tray) = self.tray.get() {
            tray.set_status(tray_status(&status, &cfg));
        }
        self.hud.set_position(cfg.hud_position);
        let shows_time = status.state == RecorderState::Recording
            && cfg.show_hud_pill
            && self.hud.is_excluded_from_capture();
        self.hud.set_mode(if shows_time {
            HudMode::Recording {
                elapsed_secs: status.elapsed_secs,
            }
        } else {
            HudMode::Hidden
        });

        let problem = status.last_error.clone().filter(|_| !status.waiting);
        let (new_problem, new_note) = {
            let mut told = self.told.lock();
            let new_problem = problem.clone().filter(|_| told.0 != problem);
            told.0 = problem;
            let new_note = status.note.clone().filter(|_| told.1 != status.note);
            // Told again only when it is another one.
            if new_note.is_some() {
                told.1.clone_from(&new_note);
            }
            (new_problem, new_note)
        };
        if let Some(problem) = new_problem {
            self.tell(problem, true);
        }
        if let Some(note) = new_note {
            self.tell(note, false);
        }
        self.follow_game(&status, &cfg);
    }

    /// Records a session from the moment the game is there, if the user wants that.
    fn follow_game(&self, status: &LiveEngineStatus, cfg: &AppConfig) {
        if !captures(status) || !status.target_is_albion {
            self.session_started.store(false, Ordering::Relaxed);
        } else if status.state == RecorderState::Recording {
            self.session_started.store(true, Ordering::Relaxed);
        } else if wants_session(status, cfg) && !self.session_started.swap(true, Ordering::Relaxed)
        {
            let runtime = Arc::clone(&self.runtime);
            // Starting waits for the capture thread, which is this one.
            thread::spawn(move || {
                if let Err(err) = runtime.start_session(None) {
                    warn!(error = %err, "The session did not start by itself");
                }
            });
        }
        if captures(status) {
            killboard::watch(&self.runtime);
        }
    }

    fn on_saved(&self, saved: SavedMediaInfo) {
        self.runtime.library.changed();
        let (short, text) = if saved.is_clip {
            ("Clip saved", "Clip saved - click to watch".to_string())
        } else {
            ("Saved", format!("Session saved: {}", saved.file_name))
        };
        self.flash(short, HudDot::Green, 2_200);
        self.runtime.tell(News {
            text,
            is_error: false,
            video: Some(saved.path.clone()),
        });
        if !saved.is_clip {
            killboard::after_session(&self.runtime, saved.path);
        }
    }
}

/// A callback that does nothing once the shell is gone.
fn with<T: 'static>(
    shell: &Weak<Shell>,
    call: fn(&Shell, T),
) -> impl Fn(T) + Send + Sync + 'static {
    let shell = Weak::clone(shell);
    move |value| {
        if let Some(shell) = shell.upgrade() {
            call(&shell, value);
        }
    }
}

fn captures(status: &LiveEngineStatus) -> bool {
    matches!(
        status.state,
        RecorderState::Buffering | RecorderState::Recording
    )
}

/// Whether a session should begin by itself right now.
fn wants_session(status: &LiveEngineStatus, cfg: &AppConfig) -> bool {
    status.state == RecorderState::Buffering
        && status.target_is_albion
        && (cfg.albion.auto_record || activity::starts_session(&cfg.albion))
}

/// `2 minutes` or `90 seconds`.
pub fn time_text(secs: u32) -> String {
    match secs {
        60 => "1 minute".to_string(),
        secs if secs > 0 && secs % 60 == 0 => format!("{} minutes", secs / 60),
        secs => format!("{secs} seconds"),
    }
}

/// One line about what ZergVOD does now, for the tray menu and the window.
pub fn status_text(status: &LiveEngineStatus, cfg: &AppConfig) -> String {
    let encoder = match status.encoder_name.as_deref() {
        Some(name) => encoder_text(name),
        None => "starting",
    };
    match status.state {
        RecorderState::Recording => format!("Recording session  ·  {encoder}"),
        RecorderState::Buffering => {
            let last = time_text(cfg.replay_duration_secs);
            format!("Keeping the last {last}  ·  {encoder}")
        }
        RecorderState::Idle if !cfg.instant_replay_enabled => {
            format!("Ready. Press {} to record", cfg.hotkeys.toggle_record)
        }
        RecorderState::Idle | RecorderState::Error => match &status.last_error {
            Some(problem) if !is_waiting_for_albion(status, cfg) => short_text(problem, 100),
            _ if is_waiting_for_albion(status, cfg) => "Waiting for Albion".to_string(),
            _ => "Starting".to_string(),
        },
    }
}

/// Windows names them "Intel® Quick Sync Video H.264 Encoder MFT" and the like.
fn encoder_text(name: &str) -> &str {
    const SHORT: [(&str, &str); 4] = [
        ("Quick Sync", "Intel graphics"),
        ("NVIDIA", "NVIDIA graphics"),
        ("NVENC", "NVIDIA graphics"),
        ("AMD", "AMD graphics"),
    ];
    let short = SHORT.iter().find(|(part, _)| name.contains(part));
    short.map_or(name, |(_, text)| text)
}

fn is_waiting_for_albion(status: &LiveEngineStatus, cfg: &AppConfig) -> bool {
    status.waiting && cfg.capture_target == CaptureTargetConfig::AutoAlbion
}

fn tray_status(status: &LiveEngineStatus, cfg: &AppConfig) -> TrayStatus {
    let last = time_text(cfg.replay_duration_secs);
    let (visual, tooltip) = match status.state {
        RecorderState::Recording => (TrayVisualState::Recording, "recording".to_string()),
        RecorderState::Buffering => (TrayVisualState::Armed, format!("keeping the last {last}")),
        _ if !cfg.instant_replay_enabled => (
            TrayVisualState::Idle,
            format!("press {} to record", cfg.hotkeys.toggle_record),
        ),
        _ if is_waiting_for_albion(status, cfg) => {
            (TrayVisualState::Idle, "waiting for Albion".to_string())
        }
        _ => (TrayVisualState::Idle, status_text(status, cfg)),
    };
    let chosen = || PRESETS.iter().position(|a| a.key == cfg.albion.activity);
    TrayStatus {
        visual,
        tooltip: format!("ZergVOD - {tooltip}"),
        status: status_text(status, cfg),
        captures: captures(status),
        replay_on: cfg.instant_replay_enabled,
        replay_label: format!("Always keep the last {last}"),
        activity: cfg.albion.activities.then(|| chosen().unwrap_or(0)),
        hotkeys: cfg.hotkeys.clone(),
    }
}

/// The first `max` characters, cut at the end of a word.
fn short_text(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max).collect();
    let end = head.rfind(' ').unwrap_or(head.len());
    format!("{}...", &head[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_messages_are_cut_at_a_word() {
        assert_eq!(short_text("Clip saved", 64), "Clip saved");
        assert_eq!(
            short_text("The drive is almost full", 15),
            "The drive is..."
        );
        assert_eq!(short_text("Übergrößenträger", 4), "Über...");
    }

    #[test]
    fn times_read_like_words() {
        let texts = [30, 60, 90, 120, 600].map(time_text);
        assert_eq!(
            texts,
            [
                "30 seconds",
                "1 minute",
                "90 seconds",
                "2 minutes",
                "10 minutes"
            ]
        );
    }

    #[test]
    fn the_status_says_what_happens_and_what_to_do() {
        let mut cfg = AppConfig {
            capture_target: CaptureTargetConfig::AutoAlbion,
            instant_replay_enabled: true,
            replay_duration_secs: 120,
            ..AppConfig::default()
        };
        let mut status = LiveEngineStatus {
            waiting: true,
            last_error: Some("Albion Online is not open".into()),
            ..LiveEngineStatus::default()
        };
        let tray = tray_status(&status, &cfg);
        assert_eq!(tray.status, "Waiting for Albion");
        assert_eq!(tray.tooltip, "ZergVOD - waiting for Albion");
        assert!(!tray.captures);
        cfg.capture_target = CaptureTargetConfig::PrimaryMonitor;
        assert_eq!(status_text(&status, &cfg), "Albion Online is not open");

        status = LiveEngineStatus {
            state: RecorderState::Buffering,
            encoder_name: Some("NVENC".into()),
            target_is_albion: true,
            ..LiveEngineStatus::default()
        };
        let tray = tray_status(&status, &cfg);
        assert_eq!(
            tray.status,
            "Keeping the last 2 minutes  ·  NVIDIA graphics"
        );
        assert_eq!(tray.visual, TrayVisualState::Armed);
        assert_eq!(tray.activity, None);
        assert!(!wants_session(&status, &cfg));
        cfg.albion.activities = true;
        cfg.albion.activity = "hellgate".into();
        assert_eq!(tray_status(&status, &cfg).activity, Some(1));
        assert!(wants_session(&status, &cfg));
        status.target_is_albion = false;
        assert!(!wants_session(&status, &cfg));

        cfg.instant_replay_enabled = false;
        let idle = LiveEngineStatus::default();
        let ready = format!("Ready. Press {} to record", cfg.hotkeys.toggle_record);
        assert_eq!(status_text(&idle, &cfg), ready);
    }
}
