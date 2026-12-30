//! What this PC can do, and the report that users paste when something does not work.

use std::fs;
#[cfg(not(target_os = "windows"))]
use std::path::PathBuf;

use parking_lot::Mutex;
use zergvod_audio::default_backend as default_audio_backend;
use zergvod_capture::default_backend as default_capture_backend;
use zergvod_encode::{default_backend as default_encode_backend, EncoderCapability};

use crate::runtime::DaemonRuntime;

/// Recording a single app needs Windows 11 or macOS.
pub(crate) fn app_audio_supported() -> bool {
    #[cfg(target_os = "windows")]
    {
        zergvod_audio::win::wasapi::supports_process_loopback_os_build()
    }
    #[cfg(not(target_os = "windows"))]
    {
        cfg!(target_os = "macos")
    }
}

fn read_recent_log_tail(max_lines: usize) -> String {
    let log_path = {
        #[cfg(target_os = "windows")]
        {
            zergvod_core::default_local_data_dir().join("zergvod.log")
        }
        #[cfg(target_os = "macos")]
        {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("Library")
                .join("Logs")
                .join("ZergVOD")
                .join("zergvod.log")
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("state"))
                })
                .unwrap_or_else(std::env::temp_dir)
                .join("zergvod")
                .join("zergvod.log")
        }
    };
    let Ok(content) = fs::read_to_string(&log_path) else {
        return "(no log file yet)".to_string();
    };
    let lines: Vec<&str> = content.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

/// Redacts local OS usernames and session auth tokens so testers can paste diagnostics safely.
pub(crate) fn redact_diagnostics_text(input: &str) -> String {
    let mut out = input.to_string();
    for prefix in [r"C:\Users\", r"c:\users\", "/Users/", "/home/"] {
        let mut search_from = 0;
        while let Some(rel_idx) = out[search_from..].find(prefix) {
            let start = search_from + rel_idx + prefix.len();
            let sep = if prefix.contains('\\') { '\\' } else { '/' };
            let end = out[start..]
                .find(|c: char| c == sep || c.is_whitespace() || c == '"' || c == '\'')
                .map(|i| start + i)
                .unwrap_or(out.len());
            if end > start && &out[start..end] != "<user>" {
                out.replace_range(start..end, "<user>");
                search_from = start + "<user>".len();
            } else {
                search_from = end;
            }
        }
    }
    for key in ["Bearer ", "token="] {
        let mut search_from = 0;
        while let Some(rel_idx) = out[search_from..].find(key) {
            let start = search_from + rel_idx + key.len();
            let end = out[start..]
                .find(|c: char| c.is_whitespace() || c == '&' || c == '"' || c == '\'')
                .map(|i| start + i)
                .unwrap_or(out.len());
            if end > start {
                out.replace_range(start..end, "<redacted>");
                search_from = start + "<redacted>".len();
            } else {
                search_from = end;
            }
        }
    }
    out
}

/// What this PC can encode with. The check starts the graphics driver's encoders, so it is not
/// repeated once it found any: that could disturb a running recording.
pub(crate) fn video_encoders() -> Vec<EncoderCapability> {
    static FOUND: Mutex<Vec<EncoderCapability>> = Mutex::new(Vec::new());
    let mut found = FOUND.lock();
    if found.is_empty() {
        *found = default_encode_backend()
            .probe_capabilities()
            .unwrap_or_default();
    }
    found.clone()
}

pub(crate) fn diagnostics_report(runtime: &DaemonRuntime) -> String {
    let st = runtime.live_status();
    let cfg = runtime.config.lock().clone();
    let cap = default_capture_backend();
    let aud = default_audio_backend();
    let monitors = cap.enumerate_monitors().unwrap_or_default();
    let encoders = video_encoders();
    let audio_devs = aud.list_devices().unwrap_or_default();

    let mut lines = Vec::new();
    lines.push(format!(
        "ZergVOD Diagnostics v{} ({} {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    lines.push(format!(
        "State: {:?} | Active Encoder: {} | Dims: {:?}",
        st.state,
        st.encoder_name.as_deref().unwrap_or("none"),
        st.capture_dimensions
    ));
    if let Some(err) = &st.last_error {
        lines.push(format!("Last Error: {err}"));
    }
    lines.push(format!(
        "Config: codec={:?} fps={} bitrate={}kbps hdr={:?} replay={}({}s) hud={}",
        cfg.video_codec,
        cfg.fps,
        cfg.video_bitrate_kbps,
        cfg.hdr_mode,
        cfg.instant_replay_enabled,
        cfg.replay_duration_secs,
        cfg.show_hud_pill
    ));
    lines.push(format!("Monitors ({}):", monitors.len()));
    for m in monitors {
        lines.push(format!(
            "  - {} [{}x{} @ {}Hz primary={} hdr={}]",
            m.name, m.width, m.height, m.refresh_hz, m.is_primary, m.is_hdr
        ));
    }
    lines.push(format!("Encoders ({}):", encoders.len()));
    for e in encoders {
        lines.push(format!(
            "  - {:?}: {} (vendor={}, hw={}, zero_copy={})",
            e.codec, e.display_name, e.vendor, e.hardware_accelerated, e.zero_copy_gpu
        ));
    }
    lines.push(format!("Audio Devices ({}):", audio_devs.len()));
    for d in &audio_devs {
        let kind = if d.is_input { "MIC" } else { "OUT" };
        lines.push(format!(
            "  - [{kind}] {} ({}Hz, {}ch, bt={}, default={})",
            d.name, d.native_sample_rate_hz, d.native_channels, d.is_bluetooth, d.is_default
        ));
    }
    if let Some(bt_warn) = aud.bluetooth_headset_warning(&audio_devs) {
        lines.push(format!("Bluetooth Warning: {bt_warn}"));
    }
    lines.push("--- Recent Log (last 40 lines) ---".to_string());
    lines.push(read_recent_log_tail(40));

    redact_diagnostics_text(&lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_redacts_usernames_and_tokens() {
        let raw = r"path=C:\Users\Alice\Videos\ZergVOD\a.mp4 Authorization: Bearer secret123 ?token=tok999 /home/bob/zergvod";
        let clean = redact_diagnostics_text(raw);
        assert!(!clean.contains("Alice"));
        assert!(!clean.contains("secret123"));
        assert!(!clean.contains("tok999"));
        assert!(!clean.contains("bob"));
        assert!(clean.contains(r"C:\Users\<user>\Videos\ZergVOD\a.mp4"));
        assert!(clean.contains("Bearer <redacted>"));
        assert!(clean.contains("token=<redacted>"));
        assert!(clean.contains("/home/<user>/zergvod"));
    }
}
