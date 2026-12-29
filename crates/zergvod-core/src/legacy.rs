//! Reads what ZergVOD 4 left on the PC: its settings, and the files next to its recordings. Nothing
//! here changes or deletes an old file, so going back to version 4 stays possible.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::codec::VideoCodec;
use crate::config::{
    sanitize_config, AlbionServer, AppConfig, HudPosition, MicInputMode, VideoQuality,
};
use crate::review::{Battle, Review, TalkSpan};
use crate::sidecar::{ClipKind, ClipSidecar, MarkerKind, TimelineMarker};
use crate::time::parse_iso_utc;

/// The settings of ZergVOD 4, which sit in the same folder as `config_path`.
pub(crate) fn read_v4_settings(config_path: &Path) -> Option<AppConfig> {
    let raw = fs::read_to_string(config_path.with_file_name("settings.json")).ok()?;
    let json: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
    json.is_object().then(|| config_from_v4(&json))
}

fn config_from_v4(json: &Value) -> AppConfig {
    let mut cfg = AppConfig::default();
    // One odd value must not cost the user all the others.
    let int = |key: &str| json.get(key).and_then(Value::as_i64);
    let small = |key: &str| int(key).and_then(|n| u32::try_from(n).ok());
    let text = |key: &str| json.get(key).and_then(Value::as_str).map(str::trim);
    let flag = |key: &str, default: bool| json.get(key).and_then(Value::as_bool).unwrap_or(default);
    let version = int("ConfigVersion").unwrap_or(0);

    // Version 11 turned the replay buffer on for everyone who had not yet had the choice.
    cfg.instant_replay_enabled = version < 11 || flag("AutoArm", true);
    if let Some(secs) = small("BufferSeconds") {
        cfg.replay_duration_secs = secs;
    }
    cfg.video_codec = match text("Codec") {
        Some("hevc") if version >= 3 => VideoCodec::Hevc,
        Some("av1") => VideoCodec::Av1,
        _ => VideoCodec::H264,
    };
    // Up to version 4 of the settings 30 was the default and nobody's choice.
    match small("Fps") {
        Some(30) if version < 5 => {}
        Some(fps) if fps > 0 => cfg.fps = fps,
        _ => {}
    }
    cfg.video_quality = match int("Quality") {
        Some(q) if q >= 23 => VideoQuality::Balanced,
        Some(q) if q <= 17 => VideoQuality::Ultra,
        _ => VideoQuality::High,
    };
    cfg.screen_fallback = version < 4 || flag("ScreenFallback", true);
    cfg.show_hud_pill = version < 9 || flag("ShowHud", true);
    cfg.hud_position = match text("HudPosition") {
        Some("top-left") => HudPosition::TopLeft,
        Some("top-right") => HudPosition::TopRight,
        Some("bottom-left") => HudPosition::BottomLeft,
        Some("bottom-right") => HudPosition::BottomRight,
        _ => HudPosition::TopCenter,
    };
    cfg.sounds = flag("ClipSound", true);
    cfg.output_dir = text("OutputDir")
        .filter(|dir| !dir.is_empty())
        .map(|dir| PathBuf::from(expand_env(dir)));
    cfg.check_updates = flag("CheckUpdates", true);
    cfg.first_run_done = version < 2 || flag("FirstRunDone", false);
    cfg.desktop_shortcut_prompt_dismissed = cfg.first_run_done;

    let storage = &mut cfg.storage;
    storage.limit_gb = small("StorageLimitGB").unwrap_or(storage.limit_gb);
    storage.session_keep_days = small("SessionKeepDays").unwrap_or(storage.session_keep_days);
    storage.min_free_gb = small("MinFreeGB").unwrap_or(storage.min_free_gb);
    storage.shrink_old_sessions = flag("ShrinkOldSessions", false);
    storage.shrink_after_days = small("ShrinkAfterDays").unwrap_or(storage.shrink_after_days);

    let audio = &mut cfg.audio;
    // Up to version 6 there was no choice, and every track was recorded.
    let track = |key: &str, default: bool| version < 7 || flag(key, default);
    audio.track_game = track("TrackGame", true);
    audio.track_discord = track("TrackDiscord", true);
    audio.track_teamspeak = track("TrackTeamSpeak", false);
    audio.track_mic = track("TrackMic", true);
    audio.output_device_id = text("OutputDeviceId")
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    audio.mic_mode = match text("MicDeviceId") {
        None | Some("") => MicInputMode::AutoSafe,
        Some(id) if id.eq_ignore_ascii_case("none") => MicInputMode::None,
        Some(id) => MicInputMode::Specific(id.to_string()),
    };
    audio.mic_in_mix = flag("MicInMix", true);
    let gain = |key: &str| int(key).filter(|_| version >= 8).unwrap_or(0) as i32;
    audio.mic_gain_db = gain("MicGainDb");
    audio.system_gain_db = gain("SystemGainDb");

    let hotkeys = &mut cfg.hotkeys;
    for (key, slot) in [
        ("HotkeySaveClip", &mut hotkeys.save_replay),
        ("HotkeyToggleSession", &mut hotkeys.toggle_record),
        ("HotkeyMarker", &mut hotkeys.add_bookmark),
    ] {
        if let Some(spec) = text(key) {
            *slot = hotkey_from_v4(spec);
        }
    }

    let albion = &mut cfg.albion;
    albion.player_name = text("PlayerName").unwrap_or_default().to_string();
    albion.server = match text("Server").map(str::to_ascii_lowercase).as_deref() {
        Some("europe") => AlbionServer::Europe,
        Some("asia") => AlbionServer::Asia,
        _ => AlbionServer::Americas,
    };
    albion.review = if version < 2 {
        flag("AnalyzeAfterSession", true) && albion.has_player()
    } else {
        flag("FeatReview", true)
    };
    albion.draw = version < 2 || flag("FeatDraw", true);
    albion.auto_clips = flag("FeatAutoClips", false);
    albion.silver = flag("FeatSilver", false);
    albion.stats = flag("FeatStats", false);
    albion.battles = flag("FeatBattles", false);
    albion.comms = flag("FeatComms", false);
    albion.activities = flag("FeatActivities", false);
    albion.webhook = flag("FeatWebhook", false);
    albion.webhook_url = text("WebhookUrl").unwrap_or_default().to_string();
    albion.webhook_kills = flag("WebhookKills", true);
    albion.webhook_deaths = flag("WebhookDeaths", true);
    if let Some(activity) = text("Activity").filter(|a| !a.is_empty()) {
        albion.activity = activity.to_string();
    }
    albion.clip_pre_secs = small("HighlightPreSeconds").unwrap_or(albion.clip_pre_secs);
    albion.clip_post_secs = small("HighlightPostSeconds").unwrap_or(albion.clip_post_secs);

    sanitize_config(&mut cfg);
    cfg
}

/// Fills in `%NAME%` parts, which ZergVOD 4 allowed in folder settings.
fn expand_env(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('%') {
        out.push_str(before);
        let Some((name, tail)) = after.split_once('%') else {
            out.push('%');
            rest = after;
            break;
        };
        match std::env::var(name) {
            Ok(value) => out.push_str(&value),
            Err(_) => out.push_str(&format!("%{name}%")),
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// ZergVOD 4 stored .NET key names, such as `Alt+D1` or `Ctrl+Next`.
fn hotkey_from_v4(spec: &str) -> String {
    if spec.is_empty() || spec.eq_ignore_ascii_case("none") {
        return String::new();
    }
    let parts: Vec<String> = spec
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|part| {
            let lower = part.to_ascii_lowercase();
            let name = match lower.as_str() {
                "control" => "Ctrl",
                "return" => "Enter",
                "next" => "PageDown",
                "prior" => "PageUp",
                "oem1" | "oemsemicolon" => ";",
                "oemplus" => "=",
                "oemcomma" => ",",
                "oemminus" => "-",
                "oemperiod" => ".",
                "oemquestion" | "oem2" => "/",
                "oemtilde" | "oem3" => "`",
                "oemopenbrackets" | "oem4" => "[",
                "oem5" | "oempipe" => "\\",
                "oem6" | "oemclosebrackets" => "]",
                "oem7" | "oemquotes" => "'",
                _ => match lower.strip_prefix('d') {
                    Some(digit) if digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit() => {
                        return digit.to_string();
                    }
                    _ => part,
                },
            };
            name.to_string()
        })
        .collect();
    parts.join("+")
}

/// Stars, titles and notes, which ZergVOD 4 kept in one file each, by name of the recording.
#[derive(Debug, Default)]
pub struct V4Stores {
    starred: HashSet<String>,
    notes: HashMap<String, (String, String)>,
}

impl V4Stores {
    pub fn load(data_dir: &Path) -> Self {
        let starred: Vec<String> = read_json(&data_dir.join("starred.json")).unwrap_or_default();
        let notes: HashMap<String, Value> =
            read_json(&data_dir.join("notes.json")).unwrap_or_default();
        let field = |v: &Value, key: &str| {
            let text = v.get(key).and_then(Value::as_str);
            text.unwrap_or_default().to_string()
        };
        Self {
            starred: starred.iter().map(|name| name.to_lowercase()).collect(),
            notes: notes
                .iter()
                .map(|(name, v)| (name.to_lowercase(), (field(v, "title"), field(v, "note"))))
                .collect(),
        }
    }
}

/// Adds everything ZergVOD 4 knew about `video` to what was read from the file itself.
pub fn add_v4_details(video: &Path, sidecar: &mut ClipSidecar, stores: &V4Stores) {
    let name = |path: &Path| {
        let name = path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    };
    let key = name(video).to_lowercase();
    sidecar.starred = stores.starred.contains(&key);
    if let Some((title, note)) = stores.notes.get(&key) {
        sidecar.title.clone_from(title);
        sidecar.note.clone_from(note);
    }
    let in_sessions = video
        .parent()
        .is_some_and(|dir| name(dir).eq_ignore_ascii_case("Sessions"));
    sidecar.kind = if in_sessions {
        ClipKind::Session
    } else {
        ClipKind::Clip
    };

    let stem = video.file_stem().unwrap_or_default().to_string_lossy();
    let sibling = |suffix: &str| video.with_file_name(format!("{stem}{suffix}"));
    if let Some(session) = read_json::<Value>(&sibling(".session.json")) {
        if let Some(start) = session.get("startUtc").and_then(Value::as_str) {
            sidecar.start_unix_ms = parse_iso_utc(start).unwrap_or(sidecar.start_unix_ms);
        }
        let markers = session.get("markers").and_then(Value::as_array);
        for marker in markers.into_iter().flatten() {
            let Some(t) = marker.get("t").and_then(Value::as_f64) else {
                continue;
            };
            sidecar.markers.push(TimelineMarker {
                t_ms: (t.max(0.0) * 1_000.0) as u64,
                kind: MarkerKind::Manual,
                label: marker
                    .get("label")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }
        sidecar.markers.sort_by_key(|m| m.t_ms);
        sidecar.talk = session
            .get("talk")
            .and_then(|talk| serde_json::from_value::<Vec<TalkSpan>>(talk.clone()).ok());
        sidecar.activity = session
            .get("activity")
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    sidecar.drawings = read_json::<Value>(&sibling(".draw.json"))
        .filter(|d| d.as_array().is_some_and(|marks| !marks.is_empty()));
    sidecar.battles = read_json::<Vec<Battle>>(&sibling(".battles.json")).unwrap_or_default();
    sidecar.review = read_json::<Review>(&sibling("_review").join("review.json"));
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{load_or_init_config, CaptureTargetConfig, ConfigLoadOutcome};
    use crate::sidecar::CaptureModeKind;
    use tempfile::tempdir;

    fn migrated(json: &str) -> AppConfig {
        let dir = tempdir().expect("tempdir");
        let old = dir.path().join("settings.json");
        fs::write(&old, json).expect("old settings");
        let path = dir.path().join("config.json");
        let ConfigLoadOutcome::MigratedFromV4(cfg) = load_or_init_config(&path).expect("load")
        else {
            panic!("expected MigratedFromV4");
        };
        assert_eq!(fs::read_to_string(&old).expect("still there"), json);
        assert!(
            matches!(load_or_init_config(&path), Ok(ConfigLoadOutcome::Loaded(again)) if again == cfg)
        );
        cfg
    }

    #[test]
    fn takes_over_every_setting_of_version_4() {
        let cfg = migrated(
            r#"{"OutputDir":"D:\\Albion","BufferSeconds":180,"Fps":30,"Quality":16,"Codec":"av1",
                "AutoArm":false,"HotkeySaveClip":"Alt+D1","HotkeyToggleSession":"None",
                "HotkeyMarker":"Ctrl+Next","MicDeviceId":"none","MicInMix":false,"MicGainDb":6,
                "SystemGainDb":-3,"TrackGame":true,"TrackDiscord":false,"TrackTeamSpeak":true,
                "TrackMic":false,"ClipSound":false,"ShowHud":false,"HudPosition":"bottom-left",
                "PlayerName":"QubitMan","Server":"asia","StorageLimitGB":200,"SessionKeepDays":0,
                "MinFreeGB":10,"ShrinkOldSessions":true,"FeatReview":false,"FeatSilver":true,
                "FeatWebhook":true,"WebhookUrl":"https://discord.com/api/webhooks/1/x",
                "WebhookDeaths":false,"Activity":"mists","FirstRunDone":true,"ConfigVersion":11}"#,
        );
        assert_eq!(cfg.capture_target, CaptureTargetConfig::AutoAlbion);
        assert_eq!(cfg.output_dir, Some(PathBuf::from("D:\\Albion")));
        assert_eq!((cfg.replay_duration_secs, cfg.fps), (180, 30));
        assert_eq!(cfg.video_quality, VideoQuality::Ultra);
        assert_eq!(cfg.video_codec, VideoCodec::Av1);
        assert!(!cfg.instant_replay_enabled && !cfg.sounds && !cfg.show_hud_pill);
        assert_eq!(cfg.hud_position, HudPosition::BottomLeft);
        assert_eq!(cfg.hotkeys.save_replay, "Alt+1");
        assert_eq!(cfg.hotkeys.toggle_record, "");
        assert_eq!(cfg.hotkeys.add_bookmark, "Ctrl+PageDown");
        let audio = &cfg.audio;
        assert_eq!(audio.mic_mode, MicInputMode::None);
        assert_eq!((audio.mic_gain_db, audio.system_gain_db), (6, -3));
        assert!(!audio.mic_in_mix && !audio.track_discord && audio.track_teamspeak);
        assert_eq!(cfg.storage.limit_gb, 200);
        assert_eq!(cfg.storage.session_keep_days, 0);
        assert!(cfg.storage.shrink_old_sessions && cfg.first_run_done);
        let albion = &cfg.albion;
        assert_eq!(albion.player_name, "QubitMan");
        assert_eq!(albion.server, AlbionServer::Asia);
        assert!(!albion.review && albion.draw && albion.silver && !albion.stats);
        assert!(albion.webhook && albion.webhook_kills && !albion.webhook_deaths);
        assert_eq!(albion.activity, "mists");
    }

    #[test]
    fn older_settings_get_the_same_upgrades_version_4_gave_them() {
        let old = migrated(
            r#"{"ConfigVersion":4,"Fps":30,"AutoArm":true,"PlayerName":"QubitMan","Codec":"hevc"}"#,
        );
        assert_eq!(old.fps, 60, "30 was the default and not a choice");
        assert_eq!(old.video_codec, VideoCodec::Hevc);
        let v6 = migrated(r#"{"ConfigVersion":6,"Fps":30,"AutoArm":false,"CheckUpdates":false}"#);
        assert_eq!(v6.fps, 30);
        assert!(v6.instant_replay_enabled && !v6.check_updates && v6.audio.track_teamspeak);
        let v7 = migrated(r#"{"ConfigVersion":7,"TrackTeamSpeak":false,"TrackMic":false}"#);
        assert!(v7.audio.track_game && !v7.audio.track_teamspeak && !v7.audio.track_mic);
        assert!(migrated(r#"{"ConfigVersion":10,"AutoArm":false}"#).instant_replay_enabled);
    }

    #[test]
    fn one_odd_value_does_not_cost_the_others() {
        let cfg = migrated(
            r#"{"ConfigVersion":11,"Fps":null,"MinFreeGB":"many","PlayerName":"QubitMan"}"#,
        );
        assert_eq!((cfg.fps, cfg.storage.min_free_gb), (60, 5));
        assert_eq!(cfg.albion.player_name, "QubitMan");

        let dir = tempdir().expect("tempdir");
        fs::write(dir.path().join("settings.json"), "{ not json").expect("write");
        let outcome = load_or_init_config(&dir.path().join("config.json")).expect("load");
        assert!(matches!(outcome, ConfigLoadOutcome::CreatedDefault(_)));
    }

    #[test]
    fn collects_everything_version_4_knew_about_a_recording() {
        let dir = tempdir().expect("tempdir");
        let data = dir.path().join("data");
        let sessions = dir.path().join("Sessions");
        fs::create_dir_all(sessions.join("Albion_x_review")).expect("dirs");
        fs::create_dir_all(&data).expect("dirs");
        let write = |path: PathBuf, text: &str| fs::write(path, text).expect("write");
        write(data.join("starred.json"), r#"["ALBION_x.mp4"]"#);
        write(
            data.join("notes.json"),
            r#"{"Albion_x.mp4":{"title":"Castle","note":"bad engage"}}"#,
        );
        write(
            sessions.join("Albion_x.session.json"),
            r#"{"video":"Albion_x.mp4","startUtc":"2026-12-14T09:53:23.4022015Z",
                "durationSeconds":12.6,"markers":[{"t":7.2332734,"label":"Marker 1"}],
                "talk":[[1.0,2.5,"Discord"]],"activity":null}"#,
        );
        write(
            sessions.join("Albion_x.draw.json"),
            r#"[{"t":1.5,"shapes":[{"k":"pen"}]}]"#,
        );
        write(
            sessions.join("Albion_x_review").join("review.json"),
            r#"{"player":"QubitMan","kills":2,"deaths":1,"fights":[]}"#,
        );
        let video = sessions.join("Albion_x.mp4");
        let mut sc = ClipSidecar::new(
            "Albion_x.mp4",
            0,
            12_600,
            1920,
            1080,
            60,
            1,
            VideoCodec::H264,
            CaptureModeKind::Window,
            None,
        );
        add_v4_details(&video, &mut sc, &V4Stores::load(&data));
        assert_eq!(sc.kind, ClipKind::Session);
        assert!(sc.starred);
        assert_eq!(
            (sc.title.as_str(), sc.note.as_str()),
            ("Castle", "bad engage")
        );
        assert_eq!(
            Some(sc.start_unix_ms),
            parse_iso_utc("2026-12-14T09:53:23.402Z")
        );
        assert_eq!(sc.markers[0].t_ms, 7_233);
        assert_eq!(sc.talk.as_ref().map(Vec::len), Some(1));
        assert!(sc.drawings.is_some() && sc.activity.is_none() && sc.battles.is_empty());
        assert_eq!(sc.review.map(|r| (r.kills, r.deaths)), Some((2, 1)));
    }
}
