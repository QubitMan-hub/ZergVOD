//! New versions: looks for them now and then, and installs one when the user asks for it.

use std::env;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use parking_lot::Mutex;
use serde::Serialize;
use tracing::{info, warn};
use zergvod_core::{
    check_github_release, download_verify_and_apply_update, RecorderState, DEFAULT_GITHUB_REPO,
};

use crate::runtime::DaemonRuntime;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A version that can be installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Available {
    pub version: String,
    /// Empty, `downloading`, `error: <why>` or a sentence.
    pub status: String,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Answer {
    /// `latest`, `update` or `error`.
    pub result: &'static str,
    pub version: String,
    pub notes: String,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Updates {
    available: Mutex<Option<Available>>,
}

impl Updates {
    pub fn available(&self) -> Option<Available> {
        self.available.lock().clone()
    }

    fn set_status(&self, status: impl Into<String>) {
        if let Some(available) = &mut *self.available.lock() {
            available.status = status.into();
        }
    }

    /// Asks GitHub for the newest version.
    pub fn check(&self) -> Answer {
        let report = match check_github_release(DEFAULT_GITHUB_REPO, VERSION) {
            Ok(report) => report,
            Err(err) => {
                return Answer {
                    result: "error",
                    version: String::new(),
                    notes: String::new(),
                    error: Some(err.to_string()),
                };
            }
        };
        let mut available = self.available.lock();
        if !report.update_available {
            *available = None;
            return Answer {
                result: "latest",
                version: VERSION.to_string(),
                notes: String::new(),
                error: None,
            };
        }
        // Keeps the state of a download that is running.
        if available
            .as_ref()
            .is_none_or(|known| known.version != report.latest_version)
        {
            info!(version = %report.latest_version, "A new version is out");
            *available = Some(Available {
                version: report.latest_version.clone(),
                status: String::new(),
                notes: report.notes_summary.clone(),
            });
        }
        Answer {
            result: "update",
            version: report.latest_version,
            notes: report.notes_summary,
            error: None,
        }
    }
}

/// Looks for a new version soon after the start and then every hour, while the user wants that.
pub fn check_regularly(runtime: &Arc<DaemonRuntime>) {
    let runtime = Arc::clone(runtime);
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(3));
        while !runtime.should_shutdown() {
            if runtime.config.lock().check_updates {
                if let Some(err) = runtime.updates.check().error {
                    info!(error = %err, "No answer about new versions");
                }
            }
            thread::sleep(Duration::from_secs(3_600));
        }
    });
}

/// Downloads the new version, checks its signature and starts it in place of this one.
pub fn install(runtime: &Arc<DaemonRuntime>) -> Result<(), String> {
    let status = runtime.live_status();
    if status.state == RecorderState::Recording || status.pending_saves > 0 {
        return Err("Stop the recording first, then update.".to_string());
    }
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    {
        let mut available = runtime.updates.available.lock();
        let available = available.as_mut().ok_or("There is no new version.")?;
        if available.status == "downloading" {
            return Ok(());
        }
        available.status = "downloading".to_string();
    }
    let runtime = Arc::clone(runtime);
    thread::spawn(move || {
        let pid = std::process::id().to_string();
        let args = ["--wait-pid", pid.as_str()];
        match download_verify_and_apply_update(DEFAULT_GITHUB_REPO, VERSION, &exe, &args) {
            // The new one waits until this one is gone. A recording started meanwhile is saved.
            Ok(done) if done.relaunched => runtime.shutdown(),
            Ok(done) => runtime.updates.set_status(done.note),
            Err(err) => {
                warn!(error = %err, "The update failed");
                runtime.updates.set_status(format!("error: {err}"));
            }
        }
    });
    Ok(())
}
