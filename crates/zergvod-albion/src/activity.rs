//! Activity presets: how long a clip is and whether a session starts by itself.

use zergvod_core::AlbionConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Activity {
    pub key: &'static str,
    pub name: &'static str,
    /// 0 keeps the length from the settings.
    pub clip_secs: u32,
    pub auto_session: bool,
}

const fn preset(key: &'static str, name: &'static str, secs: u32, auto: bool) -> Activity {
    Activity {
        key,
        name,
        clip_secs: secs,
        auto_session: auto,
    }
}

pub const PRESETS: [Activity; 5] = [
    preset("open", "Open world", 0, false),
    preset("hellgate", "Hellgates", 60, true),
    preset("corrupted", "Corrupted dungeons", 60, true),
    preset("mists", "Mists", 120, false),
    preset("arena", "Crystal arenas", 90, true),
];

pub fn find(key: &str) -> Option<&'static Activity> {
    PRESETS.iter().find(|a| a.key == key)
}

/// The preset in use, `None` while activities are off.
fn chosen(cfg: &AlbionConfig) -> Option<&'static Activity> {
    cfg.activities.then(|| find(&cfg.activity)).flatten()
}

/// Length of a clip saved by hotkey.
pub fn clip_secs(cfg: &AlbionConfig, buffer_secs: u32) -> u32 {
    match chosen(cfg) {
        Some(a) if a.clip_secs > 0 => a.clip_secs,
        _ => buffer_secs,
    }
}

pub fn starts_session(cfg: &AlbionConfig) -> bool {
    chosen(cfg).is_some_and(|a| a.auto_session)
}

pub(crate) fn name(key: &str) -> &str {
    find(key).map_or(key, |a| a.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_apply_only_when_on() {
        let mut cfg = AlbionConfig {
            activities: true,
            activity: "hellgate".to_string(),
            ..AlbionConfig::default()
        };
        assert_eq!((clip_secs(&cfg, 120), starts_session(&cfg)), (60, true));
        cfg.activities = false;
        assert_eq!((clip_secs(&cfg, 120), starts_session(&cfg)), (120, false));
        assert_eq!((name("mists"), name("weird")), ("Mists", "weird"));
    }
}
