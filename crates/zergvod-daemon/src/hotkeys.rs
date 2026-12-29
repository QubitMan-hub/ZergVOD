//! The global hotkeys: which ones are taken from other programs right now.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use tracing::warn;
use zergvod_core::RecorderState;
#[cfg(target_os = "linux")]
use zergvod_hotkey::linux::LinuxHotkeyService as HotkeyService;
#[cfg(target_os = "macos")]
use zergvod_hotkey::mac::MacHotkeyService as HotkeyService;
#[cfg(target_os = "windows")]
use zergvod_hotkey::win::WinHotkeyService as HotkeyService;
use zergvod_hotkey::{
    plan_combat_tolerant_registrations, HotkeyAction, KeyCombo, PlannedRegistration,
};

use crate::runtime::DaemonRuntime;

/// How much of the bookmark hotkey to claim. Alt+M is a common shortcut in other programs, so it is
/// only taken while it can do something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BookmarkKeys {
    None,
    /// Replay is armed: just the hotkey itself.
    HotkeyOnly,
    /// Recording: also with Shift or Ctrl held, as in a fight.
    WithVariants,
}

impl BookmarkKeys {
    fn for_state(state: RecorderState) -> Self {
        match state {
            // Setting shortcuts up again can open a permission dialog there.
            _ if cfg!(target_os = "linux") => Self::WithVariants,
            RecorderState::Recording => Self::WithVariants,
            RecorderState::Buffering => Self::HotkeyOnly,
            RecorderState::Idle | RecorderState::Error => Self::None,
        }
    }
}

fn build_hotkey_plan(
    hk: &zergvod_core::HotkeyConfig,
    bookmark: BookmarkKeys,
) -> Vec<PlannedRegistration> {
    let mut bindings = Vec::new();
    for (action, spec) in [
        (HotkeyAction::SaveReplay, &hk.save_replay),
        (HotkeyAction::ToggleRecord, &hk.toggle_record),
        (HotkeyAction::AddBookmark, &hk.add_bookmark),
    ] {
        match KeyCombo::parse(spec) {
            Ok(combo) => bindings.push((action, combo)),
            Err(err) => warn!(?action, error = %err, "Hotkey ignored"),
        }
    }
    let mut plan = plan_combat_tolerant_registrations(&bindings, hk.combat_modifier_tolerance);
    plan.retain(|r| {
        r.action != HotkeyAction::AddBookmark
            || match bookmark {
                BookmarkKeys::None => false,
                BookmarkKeys::HotkeyOnly => r.is_primary,
                BookmarkKeys::WithVariants => true,
            }
    });
    plan
}

/// Owns the registered global hotkeys and registers them again when settings or the recorder
/// state change.
pub(crate) struct HotkeyManager {
    service: Mutex<Option<HotkeyService>>,
    runtime: Arc<DaemonRuntime>,
    on_action: Arc<dyn Fn(HotkeyAction) + Send + Sync>,
    bookmark: Mutex<BookmarkKeys>,
    paused: AtomicBool,
    pause_count: AtomicU32,
}

impl HotkeyManager {
    pub(crate) fn new(
        runtime: Arc<DaemonRuntime>,
        on_action: impl Fn(HotkeyAction) + Send + Sync + 'static,
    ) -> Self {
        Self {
            service: Mutex::new(None),
            runtime,
            on_action: Arc::new(on_action),
            bookmark: Mutex::new(BookmarkKeys::for_state(RecorderState::Idle)),
            paused: AtomicBool::new(false),
            pause_count: AtomicU32::new(0),
        }
    }

    pub(crate) fn register(&self) {
        let mut service = self.service.lock();
        // The old hotkeys have to go first, or the new ones clash with them.
        *service = None;
        if self.paused.load(Ordering::SeqCst) {
            return;
        }
        let hotkeys = self.runtime.config.lock().hotkeys.clone();
        let plan = build_hotkey_plan(&hotkeys, *self.bookmark.lock());
        let on_action = Arc::clone(&self.on_action);
        *service = HotkeyService::start(plan, move |action| on_action(action)).ok();
        #[cfg(target_os = "windows")]
        {
            *self.runtime.hotkey_conflicts.lock() = service
                .as_ref()
                .map(|s| s.conflicts().to_vec())
                .unwrap_or_default();
        }
    }

    pub(crate) fn set_paused(self: &Arc<Self>, paused: bool) {
        let count = self.pause_count.fetch_add(1, Ordering::SeqCst) + 1;
        self.paused.store(paused, Ordering::SeqCst);
        self.register();
        if paused {
            // In case the window that asked for it is closed before it asks for them back.
            let me = Arc::clone(self);
            std::thread::spawn(move || {
                std::thread::sleep(HOTKEY_PAUSE_LIMIT);
                if me.pause_count.load(Ordering::SeqCst) == count {
                    me.set_paused(false);
                }
            });
        }
    }

    /// Called from the capture thread, so the work happens on another one.
    pub(crate) fn follow_state(self: &Arc<Self>, state: RecorderState) {
        let wanted = BookmarkKeys::for_state(state);
        if std::mem::replace(&mut *self.bookmark.lock(), wanted) != wanted {
            let me = Arc::clone(self);
            std::thread::spawn(move || me.register());
        }
    }
}

/// A little longer than the settings window waits for a key.
const HOTKEY_PAUSE_LIMIT: Duration = Duration::from_secs(12);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmark_key_is_only_taken_while_it_does_something() {
        let hk = zergvod_core::HotkeyConfig::default();
        let bookmarks = |keys| {
            build_hotkey_plan(&hk, keys)
                .iter()
                .filter(|r| r.action == HotkeyAction::AddBookmark)
                .count()
        };
        assert_eq!(bookmarks(BookmarkKeys::None), 0);
        assert_eq!(bookmarks(BookmarkKeys::HotkeyOnly), 1);
        assert_eq!(bookmarks(BookmarkKeys::WithVariants), 4);
        assert_eq!(build_hotkey_plan(&hk, BookmarkKeys::None).len(), 8);
    }
}
