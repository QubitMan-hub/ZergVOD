//! Work around the public killboard: reviews of recordings, automatic clips, stats and the Discord
//! webhook. All of it runs on threads of its own, because an answer can take many seconds.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tracing::{info, warn};
use zergvod_albion::watch::{poll_interval_secs, ClipPlan, DueEvent};
use zergvod_albion::{analyzer, report, Albion, AlbionError};
use zergvod_core::time::unix_ms_now;
use zergvod_core::{AlbionConfig, RecorderState};
use zergvod_export::{cut_parts, share, unique_sibling_path, ExportJob, ShareRequest};

use crate::runtime::DaemonRuntime;

pub const REVIEW_RUNNING: &str = "running";
/// Discord takes files up to this size from everyone.
const WEBHOOK_LIMIT_MB: f64 = 10.0;
/// How often the watcher looks whether a clip is due or the capture ended.
const WATCH_STEP: Duration = Duration::from_secs(5);

pub struct Killboard {
    pub albion: Albion,
    /// How the last review of each recording went, for the window.
    reviews: Mutex<HashMap<PathBuf, String>>,
    watching: AtomicBool,
}

impl Killboard {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            albion: Albion::new(data_dir.to_path_buf()),
            reviews: Mutex::default(),
            watching: AtomicBool::new(false),
        }
    }

    /// `running`, `done`, `partial: <why>` or a sentence. `None` without a review since the start.
    pub fn review_state(&self, video: &Path) -> Option<String> {
        self.reviews.lock().get(video).cloned()
    }
}

/// Starts a review, if none of this recording runs already.
pub fn start_review(runtime: &Arc<DaemonRuntime>, video: PathBuf) -> bool {
    let started = begin_review(runtime, &video);
    if started {
        let runtime = Arc::clone(runtime);
        thread::spawn(move || finish_review(&runtime, &video));
    }
    started
}

fn begin_review(runtime: &DaemonRuntime, video: &Path) -> bool {
    let mut reviews = runtime.killboard.reviews.lock();
    let state = reviews.entry(video.to_path_buf()).or_default();
    let is_new = state != REVIEW_RUNNING;
    if is_new {
        *state = REVIEW_RUNNING.to_string();
    }
    is_new
}

fn finish_review(runtime: &DaemonRuntime, video: &Path) {
    let cfg = runtime.config.lock().albion.clone();
    let state = match review(runtime, &cfg, video) {
        Ok(None) => "done".to_string(),
        Ok(Some(missing)) => format!("partial: {missing}"),
        Err(why) => why,
    };
    info!(video = %video.display(), state, "Review");
    let mut reviews = runtime.killboard.reviews.lock();
    reviews.insert(video.to_path_buf(), state);
    drop(reviews);
    runtime.library.changed();
}

/// `Some` says what is missing in the review.
fn review(
    runtime: &DaemonRuntime,
    cfg: &AlbionConfig,
    video: &Path,
) -> Result<Option<String>, String> {
    let sidecar = runtime.library.sidecar(video)?;
    let outcome = runtime.killboard.albion.review(cfg, &sidecar);
    let mut outcome = outcome.map_err(|e| match e {
        AlbionError::NoPlayerName => "Set your character name in Settings first.".to_string(),
        e => format!("The review failed: {e}"),
    })?;
    // A transcript that the user made with another tool.
    if let Ok(srt) = fs::read_to_string(video.with_extension("srt")) {
        analyzer::add_transcript(&mut outcome.review, &srt);
    }
    runtime.library.change(video, |sidecar| {
        sidecar.review = Some(outcome.review);
        if cfg.battles {
            sidecar.battles = outcome.battles;
        }
    })?;
    Ok(outcome.partial)
}

/// After a session: its review, then old recordings make room.
pub fn after_session(runtime: &Arc<DaemonRuntime>, video: PathBuf) {
    let runtime = Arc::clone(runtime);
    thread::spawn(move || {
        let cfg = runtime.config.lock().clone();
        let wants_review = cfg.albion.has_player() && (cfg.albion.review || cfg.albion.battles);
        if wants_review && begin_review(&runtime, &video) {
            finish_review(&runtime, &video);
        }
        let root = runtime.output_dir();
        runtime
            .library
            .enforce_limits(&cfg.storage, &root, Some(&video));
    });
}

/// Follows the killboard while something is being captured, if a feature needs that.
pub fn watch(runtime: &Arc<DaemonRuntime>) {
    if !needs_watching(runtime) || runtime.killboard.watching.swap(true, Ordering::AcqRel) {
        return;
    }
    let runtime = Arc::clone(runtime);
    thread::spawn(move || {
        let since = unix_ms_now();
        let mut next_poll = Instant::now();
        while needs_watching(&runtime) {
            let cfg = runtime.config.lock().albion.clone();
            let every = poll_interval_secs(&cfg).unwrap_or(60);
            if Instant::now() >= next_poll {
                next_poll = Instant::now() + Duration::from_secs(every);
                if let Err(err) = runtime.killboard.albion.poll(&cfg) {
                    info!(error = %err, "Killboard");
                }
            }
            for event in runtime
                .killboard
                .albion
                .take_due(&cfg, unix_ms_now(), since)
            {
                handle(&runtime, &cfg, &event);
            }
            thread::sleep(WATCH_STEP);
        }
        runtime.killboard.watching.store(false, Ordering::Release);
        // The next capture may have begun just now.
        watch(&runtime);
    });
}

fn needs_watching(runtime: &DaemonRuntime) -> bool {
    let status = runtime.live_status();
    let captures = matches!(
        status.state,
        RecorderState::Buffering | RecorderState::Recording
    );
    captures
        && !runtime.should_shutdown()
        && poll_interval_secs(&runtime.config.lock().albion).is_some()
}

fn handle(runtime: &Arc<DaemonRuntime>, cfg: &AlbionConfig, event: &DueEvent) {
    let clip = event.clip.as_ref().and_then(|plan| {
        let saved = save_clip(runtime, cfg, event, plan);
        if let Err(err) = &saved {
            warn!(event = %event.event_id, error = %err, "No automatic clip");
        }
        saved.ok()
    });
    if !event.post {
        return;
    }
    let small = clip.as_deref().and_then(|clip| shrink(runtime, clip));
    let posted = runtime
        .killboard
        .albion
        .post_webhook(cfg, event, small.as_deref());
    match posted {
        Ok(()) => info!(event = %event.event_id, "Posted to Discord"),
        Err(err) => warn!(event = %event.event_id, error = %err, "Not posted to Discord"),
    }
    if let Some(small) = small {
        let _ = fs::remove_file(small);
    }
}

fn save_clip(
    runtime: &DaemonRuntime,
    cfg: &AlbionConfig,
    event: &DueEvent,
    plan: &ClipPlan,
) -> Result<PathBuf, String> {
    let dir = runtime.output_dir().join("Clips");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = unique_sibling_path(&dir, &plan.file_stem, "", "mp4");
    let moment = plan.to_unix_ms - i64::from(cfg.clip_post_secs) * 1_000;
    let marker = (moment.max(plan.from_unix_ms), plan.label.clone());
    let saved =
        runtime
            .engine()
            .save_past_clip(plan.from_unix_ms, plan.to_unix_ms, path, Some(marker))?;
    info!(event = %event.event_id, path = %saved.path.display(), "Automatic clip");
    Ok(saved.path)
}

/// A copy that Discord accepts, in a folder of ours. `None` posts the card without a video.
fn shrink(runtime: &DaemonRuntime, clip: &Path) -> Option<PathBuf> {
    let seconds = runtime.library.sidecar(clip).ok()?.duration_ms as f64 / 1_000.0;
    let request = ShareRequest {
        input: clip.to_path_buf(),
        out_dir: runtime.data_dir().join("cache").join("webhook"),
        end: seconds,
        limit_mb: WEBHOOK_LIMIT_MB,
        ..ShareRequest::default()
    };
    match share(&request, &ExportJob::default()) {
        Ok(made) => Some(made.path),
        Err(err) => {
            warn!(error = %err, "The clip is too big for Discord");
            None
        }
    }
}

/// Writes `review.html` and what it links into `<name>_review` next to the recording. The clips are
/// only made here, when somebody wants them: they take as much space as the fights in the video.
pub fn write_report(runtime: &DaemonRuntime, video: &Path) -> Result<PathBuf, String> {
    let library = &runtime.library;
    let sidecar = library.sidecar(video)?;
    let mut review = sidecar
        .review
        .ok_or("There is no review of this recording yet.")?;
    let cfg = runtime.config.lock().albion.clone();
    let stem = video.file_stem().unwrap_or_default().to_string_lossy();
    let dir = video.with_file_name(format!("{stem}_review"));
    fs::create_dir_all(&dir).map_err(|e| format!("Cannot write the report: {e}"))?;

    let job = ExportJob::default();
    let length = sidecar.duration_ms as f64 / 1_000.0;
    let mut parts = Vec::new();
    for (i, fight) in review.fights.iter_mut().enumerate() {
        let part = (
            (fight.t - f64::from(cfg.clip_pre_secs)).max(0.0),
            (fight.t + f64::from(cfg.clip_post_secs)).min(length),
        );
        let kind = if fight.kill { "kill" } else { "death" };
        let name = format!("{:02}_{kind}.mp4", i + 1);
        let is_cut =
            part.1 - part.0 >= 1.0 && cut_parts(video, &dir.join(&name), &[part], &job).is_ok();
        fight.clip = is_cut.then_some(name);
        if is_cut {
            parts.push(part);
        }
        let name = format!("{:02}.jpg", i + 1);
        let thumb = library.thumb_path(video, Some(fight.t));
        let has_thumb = thumb.is_some_and(|from| fs::copy(from, dir.join(&name)).is_ok());
        fight.thumb = has_thumb.then_some(name);
    }
    let highlights =
        !parts.is_empty() && cut_parts(video, &dir.join("highlights.mp4"), &parts, &job).is_ok();
    let file = video.file_name().unwrap_or_default().to_string_lossy();
    let page = dir.join("review.html");
    let write = |path: &Path, text: String| {
        fs::write(path, text).map_err(|e| format!("Cannot write the report: {e}"))
    };
    write(&dir.join("review.md"), report::markdown(&stem, &review))?;
    write(&page, report::html(&review, &file, highlights))?;
    library.changed();
    Ok(page)
}
