mod desktop;
#[cfg(any(test, not(target_os = "windows")))]
mod ffmpeg;
#[cfg(target_os = "windows")]
mod gif_enc;
#[cfg(target_os = "windows")]
mod overlay;
mod recover;
mod share;
mod trim;
#[cfg(target_os = "windows")]
mod win_transcode;

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use thiserror::Error;

pub use desktop::{
    copy_file_to_clipboard, copy_text_to_clipboard, open_file, open_url, reveal_in_file_manager,
};
pub use recover::recover_v4_session;
pub use share::{
    measure_peaks, plan_size, share, unique_sibling_path, Freeze, ShareFormat, ShareOutcome,
    ShareRequest, SizePlan, FREEZE_SECS, GIF_MAX_SECS,
};
pub use trim::{
    cut_parts, extract_audio_track, load_or_probe_sidecar, probe_mp4, read_chapters, trim_clip,
    ClipInfo, TrimmedClip,
};

#[derive(Debug, Error)]
pub enum ExportError {
    #[error("{0}")]
    Failed(String),

    #[error("Export cancelled")]
    Cancelled,
}

pub type ExportResult<T> = Result<T, ExportError>;

/// Progress and cancel flag of a running export, shared between the export and the UI.
#[derive(Debug, Default)]
pub struct ExportJob {
    percent: AtomicU32,
    cancelled: AtomicBool,
}

impl ExportJob {
    /// Clears the state left by the previous export.
    pub fn reset(&self) {
        self.percent.store(0, Ordering::Relaxed);
        self.cancelled.store(false, Ordering::Relaxed);
    }

    pub fn percent(&self) -> u32 {
        self.percent.load(Ordering::Relaxed)
    }

    pub fn set_progress(&self, done: f64, total: f64) {
        if total > 0.0 {
            let pct = (done / total * 100.0).clamp(0.0, 99.0) as u32;
            self.percent.store(pct, Ordering::Relaxed);
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn check_cancelled(&self) -> ExportResult<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(ExportError::Cancelled);
        }
        Ok(())
    }
}
