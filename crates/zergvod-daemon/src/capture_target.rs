//! Turns the capture target from the settings into the screen, window or region that is there now.

use zergvod_capture::{
    find_albion_window, CaptureBackend, CaptureTarget, WindowInfo, ALBION_PROCESS,
};
use zergvod_core::{CaptureModeKind, CaptureTargetConfig};

use crate::audio_rig::GameSound;

pub(crate) struct ResolvedTarget {
    pub target: CaptureTarget,
    pub mode: CaptureModeKind,
    pub window: Option<WindowInfo>,
    /// The picture shows Albion Online.
    pub is_albion: bool,
}

impl ResolvedTarget {
    fn window(window: WindowInfo) -> Self {
        Self {
            target: CaptureTarget::WindowId(window.id),
            mode: CaptureModeKind::Window,
            is_albion: is_albion(&window),
            window: Some(window),
        }
    }

    pub(crate) fn sound(&self) -> GameSound {
        match &self.window {
            Some(window) if !self.is_albion => GameSound {
                track_name: "Game",
                process_name: window.process_name.clone(),
                pid: Some(window.pid),
            },
            albion => GameSound {
                track_name: "Albion",
                process_name: ALBION_PROCESS.to_string(),
                pid: albion.as_ref().map(|w| w.pid),
            },
        }
    }
}

fn is_albion(window: &WindowInfo) -> bool {
    let process = ALBION_PROCESS.trim_end_matches(".exe");
    let name = window.process_name.trim_end_matches(".exe");
    name.eq_ignore_ascii_case(process)
}

/// The error says what is missing.
pub(crate) fn resolve(
    backend: &dyn CaptureBackend,
    wanted: &CaptureTargetConfig,
) -> Result<ResolvedTarget, String> {
    let screen = |target, mode| ResolvedTarget {
        target,
        mode,
        window: None,
        is_albion: find_albion_window(backend).is_some(),
    };
    Ok(match wanted {
        CaptureTargetConfig::AutoAlbion => {
            // Never record the whole screen instead: it can show things meant to stay private.
            let window = find_albion_window(backend).ok_or("Albion Online is not open")?;
            ResolvedTarget {
                is_albion: true,
                ..ResolvedTarget::window(window)
            }
        }
        CaptureTargetConfig::Window { title_hint } => {
            let windows = backend.enumerate_windows().map_err(|e| e.to_string())?;
            let window = pick_window(windows, title_hint).ok_or_else(|| {
                if is_window_number(title_hint) {
                    "The captured window was closed. Pick it again in Settings.".to_string()
                } else {
                    format!("{title_hint} is not open")
                }
            })?;
            ResolvedTarget::window(window)
        }
        CaptureTargetConfig::PrimaryMonitor => {
            screen(CaptureTarget::PrimaryMonitor, CaptureModeKind::Display)
        }
        CaptureTargetConfig::Monitor { id } => screen(
            CaptureTarget::MonitorId(id.clone()),
            CaptureModeKind::Display,
        ),
        CaptureTargetConfig::Region {
            monitor_id,
            x,
            y,
            width,
            height,
        } => screen(
            CaptureTarget::Region {
                monitor_id: monitor_id.clone(),
                x: *x,
                y: *y,
                width: *width,
                height: *height,
            },
            CaptureModeKind::Region,
        ),
    })
}

/// Whether an old config stored the number of a window instead of its app or title.
pub(crate) fn is_window_number(hint: &str) -> bool {
    hint.trim().parse::<u64>().is_ok_and(|n| n > 0xFFFF)
}

/// Finds the window a saved target means: the process name, which survives restarts, or else a
/// window handle or part of a title.
pub(crate) fn pick_window(windows: Vec<WindowInfo>, hint: &str) -> Option<WindowInfo> {
    let want = hint.trim().to_lowercase();
    if want.is_empty() {
        return None;
    }
    let stem = |name: &str| name.to_lowercase().trim_end_matches(".exe").to_string();
    let tests: [&dyn Fn(&WindowInfo) -> bool; 5] = [
        &|w| w.id.to_string() == want,
        &|w| stem(&w.process_name) == stem(&want),
        &|w| w.title.to_lowercase() == want,
        &|w| w.title.to_lowercase().contains(&want),
        &|w| w.process_name.to_lowercase().contains(&want),
    ];
    let at = tests
        .iter()
        .find_map(|test| windows.iter().position(|w| w.pid != 0 && test(w)))?;
    windows.into_iter().nth(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u64, process: &str, title: &str) -> WindowInfo {
        WindowInfo {
            id,
            title: title.into(),
            process_name: process.into(),
            pid: id as u32,
            width: 800,
            height: 600,
        }
    }

    #[test]
    fn window_target_prefers_the_exact_app_and_reads_old_configs() {
        let open = || {
            vec![
                window(1, "chrome.exe", "How to beat Hades - Chrome"),
                window(2, "Hades.exe", "Hades"),
                window(3, "notepad.exe", "notes"),
            ]
        };
        let pick = |hint| pick_window(open(), hint).map(|w| w.id);
        assert_eq!(pick("Hades.exe"), Some(2));
        assert_eq!(
            pick("hades"),
            Some(2),
            "a browser tab about the game must not win"
        );
        assert_eq!(pick("3"), Some(3));
        assert_eq!(pick("beat hades"), Some(1));
        assert_eq!(pick("closed-game.exe"), None);
        assert_eq!(pick("  "), None);
    }

    #[test]
    fn albion_and_other_games_get_their_own_track_name() {
        let sound = |process| ResolvedTarget::window(window(7, process, "x")).sound();
        let albion = sound("Albion-Online.exe");
        assert_eq!((albion.track_name, albion.pid), ("Albion", Some(7)));
        let other = sound("Hades.exe");
        assert_eq!(
            (other.track_name, other.process_name.as_str()),
            ("Game", "Hades.exe")
        );
        assert_eq!(sound("Albion-Online_BE.exe").track_name, "Game");
    }
}
