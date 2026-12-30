pub mod clock;
pub mod codec;
pub mod config;
pub mod error;
pub mod fmp4;
pub mod legacy;
#[cfg(target_os = "windows")]
pub mod media_parts;
pub mod mp4;
pub mod net;
pub mod packet;
pub mod review;
pub mod ring;
pub mod sidecar;
pub mod signature;
pub mod state;
pub mod time;
pub mod updater;

pub use clock::shared_monotonic_us;
pub use codec::{
    AudioCodec, AudioTrackConfig, ColorSpace, ConstantQuality, HdrMode, PixelFormat, VideoCodec,
    VideoTrackConfig, FULL_MIX_TRACK_NAME,
};
pub use config::{
    atomic_write_bytes, atomic_write_json, default_clips_dir, default_config_dir,
    default_config_path, default_local_data_dir, load_or_init_config, persistent_data_dir,
    resolve_unix_config_dir, sanitize_config, save_config_atomic, AlbionConfig, AlbionServer,
    AppConfig, AudioConfig, CaptureTargetConfig, ConfigLoadOutcome, HotkeyConfig, HudPosition,
    MicInputMode, StorageConfig, VideoQuality, CURRENT_CONFIG_VERSION,
};
pub use error::{CoreError, CoreResult};
pub use fmp4::{repair_fmp4_in_place, Fmp4RepairReport, Fmp4Writer};
#[cfg(target_os = "windows")]
pub use media_parts::check_media_parts;
pub use mp4::{
    chapters_in_moov, inspect_mp4, save_mp4, split_annex_b_nals, write_fast_start_mp4,
    write_fast_start_mp4_to_path, FilePart, Mp4Content, Mp4Inspection, MuxReport, SourceFile,
};
pub use net::{https_get, https_post_multipart, Attachment, HttpResponse, Limits, NetError};
pub use packet::{BitstreamFormat, EncodedPacket, MediaKind};
pub use review::{
    Battle, BattleDeath, BattleSide, Chapter, Fight, Fighter, Peaks, Review, ReviewMarker, Spike,
    TalkSpan,
};
pub use ring::{EncodedPacketRing, ReplaySnapshot, RingStats};
pub use sidecar::{
    recording_journal_path, sidecar_path_for_clip, update_sidecar, CaptureModeKind, ClipKind,
    ClipSidecar, MarkerKind, TimelineMarker, CURRENT_SIDECAR_VERSION,
};
pub use state::RecorderState;
pub use updater::{
    atomic_swap_binary_with_rollback, can_in_place_swap_asset, check_github_release,
    cleanup_stale_old_binary, download_verify_and_apply_update, evaluate_release,
    expected_asset_name, is_newer_version, lookup_sha256_in_manifest, parse_semver,
    resolve_macos_dmg_staging_dir, resolve_update_swap_target, sha256_file_hex, verify_sha256_file,
    AppliedUpdateReport, GitHubRelease, ReleaseAsset, Sha256, UpdateCheckReport, UpdateError,
    UpdateResult, DEFAULT_GITHUB_REPO, SHA256SUMS_ASSET_NAME,
};
