use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::codec::{ConstantQuality, HdrMode, VideoCodec};
use crate::error::CoreResult;
use crate::time::unix_ms_now;

/// Current configuration schema version (corrupt configs reset directly to this).
pub const CURRENT_CONFIG_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum CaptureTargetConfig {
    /// The Albion Online window, found by its program name. Starts and stops with the game.
    #[default]
    AutoAlbion,
    PrimaryMonitor,
    Monitor {
        id: String,
    },
    Window {
        title_hint: String,
    },
    Region {
        monitor_id: String,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MicInputMode {
    /// Capture default microphone unless it shares a Bluetooth HFP endpoint with playback.
    #[default]
    AutoSafe,
    /// Capture a specific named/ID device.
    Specific(String),
    /// Disable microphone capture completely (preserves Bluetooth A2DP Hi-Fi).
    None,
}

/// Scales the automatic bitrate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoQuality {
    Balanced,
    #[default]
    High,
    Ultra,
}

impl VideoQuality {
    fn bitrate_factor(self) -> f64 {
        match self {
            Self::Balanced => 0.6,
            Self::High => 1.0,
            Self::Ultra => 1.5,
        }
    }

    /// Scores in a big Albion fight at 1080p60, where 95 of 100 looks like the game itself: 91, 94
    /// and 96 (VMAF).
    fn constant(self, codec: VideoCodec) -> ConstantQuality {
        let (quantizer, slow) = match self {
            Self::Balanced => (26, false),
            Self::High => (22, false),
            Self::Ultra => (20, true),
        };
        // HEVC scores the same two steps higher, with a third less data.
        let hevc = if codec == VideoCodec::Hevc { 2 } else { 0 };
        ConstantQuality {
            quantizer: quantizer + hevc,
            slow,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HudPosition {
    #[default]
    TopCenter,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// The first track is always the Full Mix: everything the PC plays plus the microphone. The other
/// tracks hold one source each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    pub track_game: bool,
    pub track_discord: bool,
    pub track_teamspeak: bool,
    pub track_mic: bool,
    /// Optional app/process hint (e.g. "Spotify") left out of the Full Mix (Windows).
    pub excluded_app_hint: Option<String>,
    /// Playback device to record. `None` follows the Windows default.
    pub output_device_id: Option<String>,
    pub mic_mode: MicInputMode,
    pub mic_in_mix: bool,
    pub mic_gain_db: i32,
    /// Loudness of game and system sound in the Full Mix.
    pub system_gain_db: i32,
    pub mic_gate_enabled: bool,
    /// Optional 1-click pure-Rust RNNoise (`nnnoiseless`) mic cleanup (false = strict bypass).
    pub clean_mic_rnnoise: bool,
    pub mix_limiter_enabled: bool,
    pub xlr_auto_center: bool,
    pub bitrate_kbps: u32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            track_game: true,
            track_discord: true,
            track_teamspeak: false,
            track_mic: true,
            excluded_app_hint: None,
            output_device_id: None,
            mic_mode: MicInputMode::AutoSafe,
            mic_in_mix: true,
            mic_gain_db: 0,
            system_gain_db: 0,
            mic_gate_enabled: true,
            clean_mic_rnnoise: false,
            mix_limiter_enabled: true,
            xlr_auto_center: true,
            bitrate_kbps: 192,
        }
    }
}

/// An empty text means the action has no hotkey.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub save_replay: String,
    pub toggle_record: String,
    pub add_bookmark: String,
    pub combat_modifier_tolerance: bool,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            save_replay: "Alt+F10".to_string(),
            toggle_record: "Alt+F9".to_string(),
            add_bookmark: "Alt+F8".to_string(),
            combat_modifier_tolerance: true,
        }
    }
}

/// The game server a character lives on. Each has its own killboard and market.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlbionServer {
    #[default]
    Americas,
    Europe,
    Asia,
}

impl AlbionServer {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Americas => "americas",
            Self::Europe => "europe",
            Self::Asia => "asia",
        }
    }
}

/// Everything that asks a public Albion website. Without a character name none of it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlbionConfig {
    pub player_name: String,
    pub server: AlbionServer,
    /// Kills and deaths of a session become chapters and cards.
    pub review: bool,
    /// Saves a clip of every kill and death.
    pub auto_clips: bool,
    pub silver: bool,
    pub stats: bool,
    pub battles: bool,
    pub activities: bool,
    /// Key of the chosen activity preset, for example `open` or `hellgate`.
    pub activity: String,
    /// Records a session from the moment Albion opens until it closes.
    pub auto_record: bool,
    pub webhook: bool,
    pub webhook_url: String,
    pub webhook_kills: bool,
    pub webhook_deaths: bool,
    /// Seconds before and after a kill or death in clips and highlights.
    pub clip_pre_secs: u32,
    pub clip_post_secs: u32,
}

impl Default for AlbionConfig {
    fn default() -> Self {
        Self {
            player_name: String::new(),
            server: AlbionServer::default(),
            review: true,
            auto_clips: false,
            silver: false,
            stats: false,
            battles: false,
            activities: false,
            activity: "open".to_string(),
            auto_record: false,
            webhook: false,
            webhook_url: String::new(),
            webhook_kills: true,
            webhook_deaths: true,
            clip_pre_secs: 25,
            clip_post_secs: 8,
        }
    }
}

impl AlbionConfig {
    pub fn has_player(&self) -> bool {
        !self.player_name.trim().is_empty()
    }

    /// Switched on, and there is an address to post to.
    pub fn posts_to_discord(&self) -> bool {
        self.webhook && !self.webhook_url.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    /// In units of 1,000,000,000 bytes. 0 picks a tenth of the free space, at least 20.
    pub limit_gb: u32,
    /// Days until an unstarred session goes to the Recycle Bin. 0 keeps them.
    pub session_keep_days: u32,
    /// A session stops below this much free space, in units of 1024^3 bytes.
    pub min_free_gb: u32,
    /// Recordings from before this moment are never removed automatically. It is the first start
    /// of version 5, so that an update costs nobody an old recording.
    pub keep_before_unix_ms: i64,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            limit_gb: 0,
            session_keep_days: 14,
            min_free_gb: 5,
            keep_before_unix_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub version: u32,
    /// Keeps the last minutes in memory while the capture target is there.
    pub instant_replay_enabled: bool,
    pub replay_duration_secs: u32,
    /// Upper limit. The buffer only takes what the replay length and quality need.
    pub replay_max_ram_mb: u32,
    pub video_codec: VideoCodec,
    pub fps: u32,
    pub video_quality: VideoQuality,
    /// 0 picks one that suits the picture size, frame rate and codec: see `video_kbps`.
    pub video_bitrate_kbps: u32,
    pub keyframe_interval_secs: u32,
    pub hdr_mode: HdrMode,
    pub capture_cursor: bool,
    pub capture_target: CaptureTargetConfig,
    /// Records the screen when Albion's window comes through black (exclusive fullscreen).
    pub screen_fallback: bool,
    pub show_hud_pill: bool,
    pub hud_position: HudPosition,
    pub sounds: bool,
    pub output_dir: Option<PathBuf>,
    pub storage: StorageConfig,
    pub check_updates: bool,
    pub first_run_done: bool,
    pub audio: AudioConfig,
    pub hotkeys: HotkeyConfig,
    pub albion: AlbionConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CURRENT_CONFIG_VERSION,
            instant_replay_enabled: true,
            replay_duration_secs: 120,
            replay_max_ram_mb: 1024,
            video_codec: VideoCodec::H264,
            fps: 60,
            video_quality: VideoQuality::High,
            video_bitrate_kbps: 0,
            keyframe_interval_secs: 2,
            hdr_mode: HdrMode::ToneMapSdr,
            capture_cursor: true,
            capture_target: CaptureTargetConfig::default(),
            screen_fallback: true,
            show_hud_pill: true,
            hud_position: HudPosition::default(),
            sounds: true,
            output_dir: None,
            storage: StorageConfig::default(),
            check_updates: true,
            first_run_done: false,
            audio: AudioConfig::default(),
            hotkeys: HotkeyConfig::default(),
            albion: AlbionConfig::default(),
        }
    }
}

/// Returns the user-private roaming config directory (`%APPDATA%\ZergVOD` on Windows,
/// `~/Library/Application Support/ZergVOD` on macOS, `$XDG_CONFIG_HOME/zergvod` on Linux).
pub fn default_config_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("ZergVOD");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("ZergVOD");
        }
    }
    resolve_unix_config_dir(
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .as_deref(),
    )
}

/// Resolves the Linux/Unix config directory honoring `$XDG_CONFIG_HOME/zergvod` before `$HOME/.config/zergvod`.
pub fn resolve_unix_config_dir(
    xdg_config_home: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> PathBuf {
    if let Some(xdg) = xdg_config_home.filter(|s| !s.is_empty()) {
        return PathBuf::from(xdg).join("zergvod");
    }
    home.filter(|s| !s.is_empty())
        .map(|h| PathBuf::from(h).join(".config").join("zergvod"))
        .unwrap_or_else(|| std::env::temp_dir().join("zergvod"))
}

/// Returns the user-private local app-data directory for WebView2 data & IPC discovery files
/// (`%LOCALAPPDATA%\ZergVOD` on Windows, `~/Library/Application Support/ZergVOD` on macOS,
/// `$XDG_RUNTIME_DIR/zergvod` or `$XDG_STATE_HOME/zergvod` on Linux).
pub fn default_local_data_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("ZergVOD");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("ZergVOD");
        }
    }
    if let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR") {
        return PathBuf::from(rt).join("zergvod");
    }
    if let Some(state) = std::env::var_os("XDG_STATE_HOME") {
        return PathBuf::from(state).join("zergvod");
    }
    default_config_dir()
}

/// Where stats, prices and caches live. On Linux that is not `default_local_data_dir`, which is
/// emptied at every sign-out there.
pub fn persistent_data_dir() -> PathBuf {
    if cfg!(all(unix, not(target_os = "macos"))) {
        let set = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let usual = || Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share"));
        if let Some(data) = set.filter(|dir| dir.is_absolute()).or_else(usual) {
            return data.join("zergvod");
        }
    }
    default_local_data_dir()
}

pub fn default_config_path() -> PathBuf {
    default_config_dir().join("config.json")
}

pub fn default_clips_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    #[cfg(target_os = "macos")]
    {
        home.join("Movies").join("ZergVOD")
    }
    #[cfg(not(target_os = "macos"))]
    {
        home.join("Videos").join("ZergVOD")
    }
}

/// Outcome of loading configuration from disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigLoadOutcome {
    Loaded(AppConfig),
    CreatedDefault(AppConfig),
    /// First start of version 5 on a PC that had an older ZergVOD. Its `settings.json` stays.
    MigratedFromV4(AppConfig),
    ResetFromCorrupt {
        config: AppConfig,
        reason: String,
    },
}

impl ConfigLoadOutcome {
    pub fn into_config(self) -> AppConfig {
        match self {
            Self::Loaded(c)
            | Self::CreatedDefault(c)
            | Self::MigratedFromV4(c)
            | Self::ResetFromCorrupt { config: c, .. } => c,
        }
    }
}

/// Without settings nobody knows what the user wants to keep, so everything there is stays.
fn first_config() -> AppConfig {
    let mut cfg = AppConfig::default();
    cfg.storage.keep_before_unix_ms = unix_ms_now();
    cfg
}

/// Loads `AppConfig`. Without one it takes over the settings of ZergVOD 4 next to it, and a corrupt
/// file resets cleanly to the defaults.
pub fn load_or_init_config(path: &Path) -> CoreResult<ConfigLoadOutcome> {
    if !path.exists() {
        if let Some(mut cfg) = crate::legacy::read_v4_settings(path) {
            cfg.storage.keep_before_unix_ms = unix_ms_now();
            save_config_atomic(path, &cfg)?;
            return Ok(ConfigLoadOutcome::MigratedFromV4(cfg));
        }
        let cfg = first_config();
        save_config_atomic(path, &cfg)?;
        return Ok(ConfigLoadOutcome::CreatedDefault(cfg));
    }

    let raw = fs::read_to_string(path)?;
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    match serde_json::from_str::<AppConfig>(trimmed) {
        Ok(mut cfg) => {
            if cfg.version == 0 || cfg.version > CURRENT_CONFIG_VERSION {
                warn!(
                    found_version = cfg.version,
                    current = CURRENT_CONFIG_VERSION,
                    "Unexpected config version; clamping to current schema"
                );
                cfg.version = CURRENT_CONFIG_VERSION;
            }
            sanitize_config(&mut cfg);
            Ok(ConfigLoadOutcome::Loaded(cfg))
        }
        Err(err) => {
            let backup = path.with_extension("json.bak");
            let _ = fs::copy(path, &backup);
            warn!(
                path = %path.display(),
                backup = %backup.display(),
                error = %err,
                "Config JSON corrupt; resetting cleanly to CurrentVersion"
            );
            let cfg = first_config();
            save_config_atomic(path, &cfg)?;
            Ok(ConfigLoadOutcome::ResetFromCorrupt {
                config: cfg,
                reason: err.to_string(),
            })
        }
    }
}

impl AppConfig {
    /// Video bitrate for a picture of this size: the user's own, or 20 Mbps for H.264 at 1080p60
    /// scaled to the picture (30 at 1440p60, 56 at 4K60). HEVC and AV1 look the same with a
    /// quarter less.
    pub fn video_kbps(&self, codec: VideoCodec, width: u32, height: u32) -> u32 {
        if self.video_bitrate_kbps != 0 {
            return self.video_bitrate_kbps.clamp(1_000, 120_000);
        }
        // Larger and faster pictures repeat more, so they need less per pixel.
        let size = (f64::from(width) * f64::from(height) / (1920.0 * 1080.0)).powf(0.75);
        let speed = (f64::from(self.fps) / 60.0).sqrt();
        let base = if codec == VideoCodec::H264 {
            20_000.0
        } else {
            15_000.0
        };
        let factor = self.video_quality.bitrate_factor();
        ((base * factor * size * speed) as u32).clamp(4_000, 120_000)
    }

    /// `None` if the user chose a bitrate. AV1 counts its quantizer in another way on every card.
    pub fn constant_quality(&self, codec: VideoCodec) -> Option<ConstantQuality> {
        let automatic = self.video_bitrate_kbps == 0 && codec != VideoCodec::Av1;
        automatic.then(|| self.video_quality.constant(codec))
    }
}

/// Brings every value into the range the recorder supports. For configs from disk and from the UI.
pub fn sanitize_config(cfg: &mut AppConfig) {
    cfg.fps = cfg.fps.clamp(15, 240);
    cfg.replay_duration_secs = cfg.replay_duration_secs.clamp(5, 600);
    cfg.replay_max_ram_mb = cfg.replay_max_ram_mb.clamp(32, 2048);
    if cfg.video_bitrate_kbps != 0 {
        cfg.video_bitrate_kbps = cfg.video_bitrate_kbps.clamp(1_000, 120_000);
    }
    cfg.keyframe_interval_secs = cfg.keyframe_interval_secs.clamp(1, 5);
    cfg.audio.mic_gain_db = cfg.audio.mic_gain_db.clamp(-12, 12);
    cfg.audio.system_gain_db = cfg.audio.system_gain_db.clamp(-12, 6);
    cfg.audio.bitrate_kbps = cfg.audio.bitrate_kbps.clamp(96, 320);
    cfg.albion.clip_pre_secs = cfg.albion.clip_pre_secs.clamp(1, 120);
    cfg.albion.clip_post_secs = cfg.albion.clip_post_secs.clamp(1, 60);
    let name = cfg.albion.player_name.trim();
    if name.len() != cfg.albion.player_name.len() {
        cfg.albion.player_name = name.to_string();
    }
}

/// Writes any JSON payload atomically via `<file>.tmp` + `sync_all()` + rename.
pub fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> CoreResult<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let bytes = serde_json::to_vec_pretty(value)?;
    atomic_write_bytes(path, &bytes)
}

/// Atomically renames `src` over `dst` with brief exponential backoff to survive
/// transient Windows Defender / OneDrive / Search Indexer file locks without losing data.
pub fn atomic_rename_with_retry(src: &Path, dst: &Path) -> std::io::Result<()> {
    let mut last_err = None;
    for attempt in 0..6u32 {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = Some(err);
                std::thread::sleep(std::time::Duration::from_millis(35 * (attempt as u64 + 1)));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("atomic rename failed")))
}

/// Writes raw bytes atomically via a sibling `.tmp` file, fsync, and retry-hardened rename.
pub fn atomic_write_bytes(path: &Path, data: &[u8]) -> CoreResult<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let tmp_path = tmp_path_for(path);
    {
        let mut f = File::create(&tmp_path)?;
        f.write_all(data)?;
        f.sync_all()?;
    }

    if let Err(err) = atomic_rename_with_retry(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    Ok(())
}

pub fn save_config_atomic(path: &Path, cfg: &AppConfig) -> CoreResult<()> {
    atomic_write_json(path, cfg)
}

fn tmp_path_for(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".tmp");
    PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn creates_default_config_with_instant_replay_and_h264() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("config.json");

        let outcome = load_or_init_config(&path).expect("init config");
        match outcome {
            ConfigLoadOutcome::CreatedDefault(cfg) => {
                assert_eq!(cfg.version, CURRENT_CONFIG_VERSION);
                assert!(cfg.instant_replay_enabled);
                assert_eq!(cfg.video_codec, VideoCodec::H264);
                assert_eq!(cfg.hdr_mode, HdrMode::ToneMapSdr);
            }
            other => panic!("expected CreatedDefault, got {other:?}"),
        }
        assert!(path.exists());
        assert!(!tmp_path_for(&path).exists());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_locked_new_file_never_costs_the_old_one() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        let dir = tempdir().expect("tempdir");
        let (new, old) = (dir.path().join("new.json"), dir.path().join("old.json"));
        fs::write(&new, "new").expect("new");
        fs::write(&old, "old").expect("old");
        let scanner = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&new)
            .expect("lock");
        assert!(atomic_rename_with_retry(&new, &old).is_err());
        assert_eq!(fs::read_to_string(&old).expect("still there"), "old");
        drop(scanner);
        atomic_rename_with_retry(&new, &old).expect("free again");
        assert_eq!(fs::read_to_string(&old).expect("replaced"), "new");
    }

    #[test]
    fn corrupt_json_resets_cleanly_to_current_version() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("config.json");
        fs::write(&path, "{ not valid json !!!").expect("write corrupt");

        let outcome = load_or_init_config(&path).expect("recover config");
        match outcome {
            ConfigLoadOutcome::ResetFromCorrupt { config, .. } => {
                assert_eq!(config.version, CURRENT_CONFIG_VERSION);
                assert!(config.instant_replay_enabled);
            }
            other => panic!("expected ResetFromCorrupt, got {other:?}"),
        }

        assert_eq!(
            fs::read_to_string(dir.path().join("config.json.bak")).expect("backup"),
            "{ not valid json !!!",
            "the user's settings are kept for repair"
        );

        // Subsequent load must succeed cleanly.
        let second = load_or_init_config(&path).expect("reload");
        assert!(matches!(second, ConfigLoadOutcome::Loaded(_)));
    }

    #[test]
    fn a_config_with_missing_keys_gets_the_defaults() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("config.json");
        fs::write(
            &path,
            r#"{"version":1,"capture_target":{"mode":"primary_monitor"},"fps":30,
                "albion":{"player_name":" QubitMan ","server":"asia"},"audio":{"mic_gain_db":99}}"#,
        )
        .expect("write");
        let ConfigLoadOutcome::Loaded(cfg) = load_or_init_config(&path).expect("load") else {
            panic!("expected Loaded");
        };
        assert_eq!(cfg.capture_target, CaptureTargetConfig::PrimaryMonitor);
        assert_eq!(cfg.fps, 30);
        assert_eq!(cfg.albion.player_name, "QubitMan");
        assert_eq!(cfg.albion.server, AlbionServer::Asia);
        assert!(cfg.albion.review && !cfg.albion.silver && !cfg.albion.webhook);
        assert_eq!(cfg.audio.mic_gain_db, 12);
        assert_eq!(cfg.hotkeys.add_bookmark, "Alt+F8");
    }

    #[test]
    fn automatic_bitrate_follows_size_speed_and_codec() {
        let mut cfg = AppConfig::default();
        let mbps = |cfg: &AppConfig, codec, w, h| cfg.video_kbps(codec, w, h) / 1_000;
        assert_eq!(mbps(&cfg, VideoCodec::H264, 1920, 1080), 20);
        assert_eq!(mbps(&cfg, VideoCodec::Hevc, 1920, 1080), 15);
        assert_eq!(mbps(&cfg, VideoCodec::H264, 2560, 1440), 30);
        assert_eq!(mbps(&cfg, VideoCodec::H264, 3840, 2160), 56);
        cfg.fps = 120;
        assert_eq!(mbps(&cfg, VideoCodec::H264, 1920, 1080), 28);
        cfg.fps = 60;
        cfg.video_quality = VideoQuality::Balanced;
        assert_eq!(mbps(&cfg, VideoCodec::H264, 1920, 1080), 12);
        cfg.video_quality = VideoQuality::Ultra;
        assert_eq!(mbps(&cfg, VideoCodec::H264, 1920, 1080), 30);
        cfg.video_bitrate_kbps = 8_000;
        assert_eq!(mbps(&cfg, VideoCodec::H264, 3840, 2160), 8);
    }

    #[test]
    fn honors_xdg_config_home_before_home_dot_config() {
        let xdg = resolve_unix_config_dir(
            Some(std::ffi::OsStr::new("/custom/xdg")),
            Some(std::ffi::OsStr::new("/home/alex")),
        );
        assert_eq!(xdg, PathBuf::from("/custom/xdg").join("zergvod"));

        let fallback = resolve_unix_config_dir(None, Some(std::ffi::OsStr::new("/home/alex")));
        assert_eq!(
            fallback,
            PathBuf::from("/home/alex").join(".config").join("zergvod")
        );
    }
}
