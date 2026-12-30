//! What the window can ask for. `http` has checked the token already.

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use tracing::warn;
use zergvod_albion::{Albion, AlbionError};
use zergvod_audio::default_backend as default_audio_backend;
use zergvod_capture::default_backend as default_capture_backend;
use zergvod_core::signature::decode_base64;
use zergvod_core::{
    atomic_write_bytes, update_sidecar, AlbionConfig, AlbionServer, AppConfig, CaptureTargetConfig,
    ClipSidecar, MarkerKind, Peaks, RecorderState,
};
use zergvod_export::{
    copy_file_to_clipboard, copy_text_to_clipboard, measure_peaks, open_url,
    reveal_in_file_manager, share, trim_clip, unique_sibling_path, ExportError, ExportJob,
    ExportResult, Freeze, ShareFormat, ShareRequest,
};

use crate::actions::status_text;
use crate::desktop::{
    autostart_enabled, desktop_shortcut_exists, desktop_shortcut_supported, pick_folder,
    set_autostart, set_desktop_shortcut, suggests_install,
};
use crate::diagnostics::{app_audio_supported, diagnostics_report, video_encoders};
use crate::engine::{clip_secs, release_unused_memory};
use crate::killboard;
use crate::library::{id_of, limit_bytes, path_of};
use crate::runtime::DaemonRuntime;
use crate::saving::free_disk_bytes;
use crate::updates::{self, VERSION};

const MAX_THUMB_BYTES: usize = 512 * 1024;
const YOUTUBE_UPLOAD: &str = "https://studio.youtube.com/channel/UC/videos/upload?d=ud";

pub(crate) struct Request<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub query: HashMap<String, String>,
    pub body: Vec<u8>,
}

pub(crate) enum Reply {
    Json(Value),
    File(PathBuf),
}

/// The text is for the user.
#[derive(Debug)]
pub(crate) struct ApiError {
    pub status: u16,
    pub text: String,
}

impl ApiError {
    fn new(status: u16, text: impl Into<String>) -> Self {
        let text = text.into();
        Self { status, text }
    }
}

impl From<String> for ApiError {
    fn from(text: String) -> Self {
        Self::new(400, text)
    }
}

type Answer = Result<Reply, ApiError>;

fn ok() -> Answer {
    Ok(Reply::Json(json!({ "ok": true })))
}

fn failed(err: impl std::fmt::Display) -> ApiError {
    ApiError::new(500, err.to_string())
}

impl Request<'_> {
    fn param(&self, name: &str) -> Option<&str> {
        self.query.get(name).map(String::as_str)
    }

    fn seconds(&self, name: &str) -> Option<f64> {
        let value: f64 = self.param(name)?.parse().ok()?;
        (value.is_finite() && value >= 0.0).then_some(value)
    }

    fn json<T: DeserializeOwned>(&self) -> Result<T, ApiError> {
        serde_json::from_slice(&self.body)
            .map_err(|e| ApiError::new(400, format!("Not understood: {e}")))
    }
}

/// Making a clip to share. The window asks how far it is.
struct Export {
    number: u64,
    job: ExportJob,
    outcome: Mutex<Option<Result<Value, ExportError>>>,
}

#[derive(Default)]
struct Exports {
    count: u64,
    last: Option<Arc<Export>>,
}

pub(crate) struct Routes {
    runtime: Arc<DaemonRuntime>,
    exports: Mutex<Exports>,
    /// Recordings whose loudness is being measured.
    measuring: Mutex<HashSet<PathBuf>>,
}

impl Routes {
    pub fn new(runtime: Arc<DaemonRuntime>) -> Self {
        Self {
            runtime,
            exports: Mutex::default(),
            measuring: Mutex::default(),
        }
    }

    pub fn answer(self: &Arc<Self>, request: &Request) -> Answer {
        match (request.method, request.path) {
            ("GET", "/api/state") => Ok(Reply::Json(self.state())),
            ("GET", "/api/list") => self.list(),
            ("GET", "/api/item") => self.item(&self.video(request)?),
            ("GET", "/api/peaks") => self.peaks(self.video(request)?),
            ("GET", "/api/stats") => self.stats(),
            ("POST", "/api/star") => self.star(request),
            ("POST", "/api/meta") => self.set_texts(request),
            ("POST", "/api/draw") => self.set_drawings(request),
            ("POST", "/api/markers") => self.change_markers(request),
            ("POST", "/api/delete") => {
                self.runtime.library.remove(&self.video(request)?)?;
                ok()
            }
            ("POST", "/api/reveal") => {
                reveal_in_file_manager(&self.file(request)?).map_err(failed)?;
                ok()
            }
            ("POST", "/api/trim") => self.trim(request),
            ("POST", "/api/highlights") => self.highlights(request),
            ("POST", "/api/share") => self.share(request),
            ("GET", "/api/sharejob") => self.share_progress(request),
            ("POST", "/api/share/cancel") => {
                if let Some(export) = &self.exports.lock().last {
                    export.job.cancel();
                }
                ok()
            }
            ("POST", "/api/copyfile") => {
                copy_file_to_clipboard(&self.file(request)?).map_err(failed)?;
                ok()
            }
            ("POST", "/api/copytext") => {
                #[derive(Deserialize)]
                struct Body {
                    text: String,
                }
                copy_text_to_clipboard(&request.json::<Body>()?.text).map_err(failed)?;
                ok()
            }
            ("POST", "/api/youtube") => {
                let video = self.file(request)?;
                open_url(YOUTUBE_UPLOAD).map_err(failed)?;
                reveal_in_file_manager(&video).map_err(failed)?;
                ok()
            }
            ("POST", "/api/snapshot") => self.snapshot(request),
            ("POST", "/api/analyze") => {
                let video = self.video(request)?;
                killboard::start_review(&self.runtime, video.clone());
                Ok(Reply::Json(
                    json!({ "job": self.runtime.killboard.review_state(&video) }),
                ))
            }
            ("GET", "/thumb") => {
                let video = self.video(request)?;
                let at = request.seconds("at");
                let thumb = self.runtime.library.thumb_path(&video, at);
                let thumb = thumb.filter(|path| path.exists());
                thumb.map(Reply::File).ok_or_else(gone)
            }
            ("POST", "/api/thumb") => {
                if request.body.len() > MAX_THUMB_BYTES {
                    return Err(ApiError::new(413, "This picture is too large"));
                }
                let (video, at) = (self.video(request)?, request.seconds("at"));
                self.runtime.library.save_thumb(&video, at, &request.body)?;
                ok()
            }
            ("GET" | "HEAD", "/media") => Ok(Reply::File(self.file(request)?)),
            ("GET" | "HEAD", "/audio") => {
                let track = request.param("a").and_then(|a| a.parse().ok());
                let track = track.ok_or_else(gone)?;
                let video = self.video(request)?;
                let track = self.runtime.library.audio_track(&video, track)?;
                Ok(Reply::File(track))
            }

            ("POST", "/api/record/toggle") => self.toggle_session(),
            ("POST", "/api/replay/save") => {
                let saved = self.runtime.save_clip(None, None)?;
                Ok(Reply::Json(json!({
                    "id": id_of(&self.runtime.output_dir(), &saved.path),
                    "name": saved.file_name,
                })))
            }
            ("POST", "/api/marker") => {
                #[derive(Deserialize)]
                struct Body {
                    label: Option<String>,
                }
                let label = request.json::<Body>()?.label;
                let label = label.map(|text| clean_line(&text, MAX_TITLE));
                let label = label.filter(|text| !text.is_empty());
                self.runtime.engine().add_marker(label)?;
                ok()
            }

            ("GET", "/api/config") => Ok(Reply::Json(json!(*self.runtime.config.lock()))),
            ("POST", "/api/config") => self.change_config(request.json()?),
            ("POST", "/api/setup") => self.set_up(request),
            ("GET", "/api/targets") => Ok(Reply::Json(targets())),
            ("GET", "/api/probe") => Ok(Reply::Json(probe())),
            ("POST", "/api/screen/pick") => {
                let cfg = self.runtime.config.lock().clone();
                self.runtime.engine().pick_screen_again(&cfg)?;
                ok()
            }
            ("POST", "/api/region/select") => self.pick_region(),
            ("POST", "/api/folder/pick") => {
                let path = pick_folder(&self.runtime.output_dir())?;
                Ok(Reply::Json(json!({ "path": path })))
            }
            ("POST", "/api/hotkeys/pause") => {
                #[derive(Deserialize)]
                struct Body {
                    paused: bool,
                }
                self.runtime.reload_hotkeys(request.json::<Body>()?.paused);
                ok()
            }
            ("GET", "/api/system") => Ok(Reply::Json(system())),
            ("POST", "/api/system") => {
                #[derive(Deserialize)]
                struct Body {
                    autostart: Option<bool>,
                    shortcut: Option<bool>,
                }
                let body: Body = request.json()?;
                if let Some(on) = body.autostart {
                    set_autostart(on)?;
                }
                if let Some(on) = body.shortcut {
                    set_desktop_shortcut(on)?;
                }
                Ok(Reply::Json(system()))
            }
            ("POST", "/api/diagnostics/copy") => {
                let text = diagnostics_report(&self.runtime);
                let copied = copy_text_to_clipboard(&text).is_ok();
                Ok(Reply::Json(json!({ "copied": copied, "text": text })))
            }
            ("POST", "/api/player/check") => self.check_player(request),
            ("POST", "/api/webhook/test") => {
                #[derive(Deserialize)]
                struct Body {
                    url: String,
                }
                let url = request.json::<Body>()?.url;
                let tested = self.runtime.killboard.albion.test_webhook(&url);
                tested.map_err(|e| ApiError::new(400, e.to_string()))?;
                ok()
            }
            ("POST", "/api/checkupdate") => Ok(Reply::Json(
                serde_json::to_value(self.runtime.updates.check()).map_err(failed)?,
            )),
            ("POST", "/api/update") => {
                updates::install(&self.runtime).map_err(|text| ApiError::new(409, text))?;
                ok()
            }
            ("POST", "/api/uninstall") => self.uninstall(),
            _ => Err(ApiError::new(404, "There is nothing at this address")),
        }
    }

    /// Any file of ours below the recordings folder.
    fn file(&self, request: &Request) -> Result<PathBuf, ApiError> {
        let id = request.param("id").unwrap_or_default();
        let path = path_of(&self.runtime.output_dir(), id);
        path.filter(|path| path.is_file()).ok_or_else(gone)
    }

    fn video(&self, request: &Request) -> Result<PathBuf, ApiError> {
        let is_video = |path: &PathBuf| path.extension().is_some_and(|e| e == "mp4");
        Some(self.file(request)?).filter(is_video).ok_or_else(gone)
    }

    fn state(&self) -> Value {
        let runtime = &self.runtime;
        let (status, cfg) = (runtime.live_status(), runtime.config.lock().clone());
        let root = runtime.output_dir();
        let state = match status.state {
            RecorderState::Recording => "recording",
            RecorderState::Buffering => "buffering",
            _ if status.waiting => "waiting",
            _ if status.last_error.is_some() => "error",
            _ => "idle",
        };
        let (keys, albion) = (&cfg.hotkeys, &cfg.albion);
        let (used, from_before) = runtime.library.used_bytes(&cfg.storage, &root);
        json!({
            "v": runtime.library.version(&root),
            "select": runtime.select.lock().take(),
            "show_view": runtime.show_view.lock().take(),
            "state": state,
            "status": status_text(&status, &cfg),
            "elapsed_secs": status.elapsed_secs,
            "buffered_secs": status.ring_buffered_secs,
            "replay_secs": cfg.replay_duration_secs,
            "clip_secs": clip_secs(&cfg),
            "saving": status.pending_saves,
            "last_error": status.last_error,
            "codec_fallback": status.codec_fallback,
            // For a full HD picture, to say how large recordings get.
            "kbps": cfg.video_kbps(cfg.video_codec, 1_920, 1_080),
            "player": albion.player_name,
            "app": VERSION,
            "os": env::consts::OS,
            "first_run": !cfg.first_run_done,
            "hotkeys": {
                "clip": keys.save_replay,
                "session": keys.toggle_record,
                "marker": keys.add_bookmark,
            },
            "hotkey_conflicts": *runtime.hotkey_conflicts.lock(),
            "features": {
                "review": albion.review,
                "stats": albion.stats,
                "battles": albion.battles,
                "silver": albion.silver,
            },
            "storage": {
                "used": used,
                "from_before": from_before,
                "limit": limit_bytes(&cfg.storage, &root),
                "free": free_disk_bytes(&root),
            },
            "update": runtime.updates.available(),
        })
    }

    fn list(&self) -> Answer {
        let root = self.runtime.output_dir();
        let mut rows = self.runtime.library.rows(&root);
        for row in &mut rows {
            let video = path_of(&root, &row.id);
            row.job = video.and_then(|video| self.runtime.killboard.review_state(&video));
        }
        Ok(Reply::Json(serde_json::to_value(rows).map_err(failed)?))
    }

    fn item(&self, video: &Path) -> Answer {
        let sidecar = self.runtime.library.sidecar(video)?;
        let cfg = self.runtime.config.lock().albion.clone();
        let fps = f64::from(sidecar.fps_num) / f64::from(sidecar.fps_den.max(1));
        let stem = video.file_stem().unwrap_or_default().to_string_lossy();
        Ok(Reply::Json(json!({
            "id": id_of(&self.runtime.output_dir(), video),
            "kind": sidecar.kind,
            "name": stem,
            "title": sidecar.title,
            "note": sidecar.note,
            "star": sidecar.starred,
            "start_unix_ms": sidecar.start_unix_ms,
            "dur": sidecar.duration_ms as f64 / 1_000.0,
            "width": sidecar.width,
            "height": sidecar.height,
            "fps": fps,
            "codec": sidecar.codec,
            "chapters": sidecar.chapters(),
            "markers": markers(&sidecar),
            "tracks": sidecar.audio_track_names,
            "can_review": cfg.review && cfg.has_player(),
            "job": self.runtime.killboard.review_state(video),
            "drawings": sidecar.drawings,
            "talk": sidecar.talk,
            "battles": sidecar.battles,
            "review": sidecar.review,
        })))
    }

    /// Version 4 and other programs leave no loudness with a video, so it is measured once.
    fn peaks(self: &Arc<Self>, video: PathBuf) -> Answer {
        let sidecar = self.runtime.library.sidecar(&video)?;
        if let Some(peaks) = sidecar.peaks {
            let peaks = Some(peaks).filter(|peaks| !peaks.bars.is_empty());
            return Ok(Reply::Json(serde_json::to_value(peaks).map_err(failed)?));
        }
        if self.measuring.lock().insert(video.clone()) {
            let me = Arc::clone(self);
            thread::spawn(move || {
                static ONE: Mutex<()> = Mutex::new(());
                let _one = ONE.lock();
                let peaks = measure_peaks(&video, &ExportJob::default());
                let peaks = peaks.unwrap_or_else(|err| {
                    warn!(video = %video.display(), error = %err, "Loudness not measured");
                    None
                });
                // Empty ones say that there is nothing to show.
                let peaks: Peaks = peaks.unwrap_or_default();
                let _ = me.runtime.library.change(&video, |s| s.peaks = Some(peaks));
                me.measuring.lock().remove(&video);
            });
        }
        Ok(Reply::Json(json!({ "pending": true })))
    }

    fn stats(&self) -> Answer {
        let cfg = self.runtime.config.lock().albion.clone();
        let stats = self.runtime.killboard.albion.stats_summary(&cfg);
        Ok(Reply::Json(serde_json::to_value(stats).map_err(failed)?))
    }

    fn change(
        &self,
        video: &Path,
        change: impl FnOnce(&mut ClipSidecar),
    ) -> Result<ClipSidecar, ApiError> {
        let changed = self.runtime.library.change(video, change)?;
        self.runtime.library.changed();
        Ok(changed)
    }

    fn star(&self, request: &Request) -> Answer {
        let on = request.param("on") == Some("1");
        let changed = self.change(&self.video(request)?, |s| s.starred = on)?;
        Ok(Reply::Json(json!({ "star": changed.starred })))
    }

    fn set_texts(&self, request: &Request) -> Answer {
        #[derive(Deserialize)]
        struct Body {
            #[serde(default)]
            title: String,
            #[serde(default)]
            note: String,
        }
        let body: Body = request.json()?;
        let changed = self.change(&self.video(request)?, |s| {
            s.title = clean_line(&body.title, MAX_TITLE);
            s.note = clean_line(&body.note, MAX_NOTE);
        })?;
        Ok(Reply::Json(
            json!({ "title": changed.title, "note": changed.note }),
        ))
    }

    fn set_drawings(&self, request: &Request) -> Answer {
        let drawings: Vec<Value> = request.json()?;
        let drawings = (!drawings.is_empty()).then_some(Value::Array(drawings));
        self.change(&self.video(request)?, |s| s.drawings = drawings)?;
        ok()
    }

    /// Adds a marker at `t`, or takes away the one there.
    fn change_markers(&self, request: &Request) -> Answer {
        #[derive(Deserialize)]
        struct Body {
            t: f64,
            #[serde(default)]
            label: String,
            #[serde(default)]
            remove: bool,
        }
        let body: Body = request.json()?;
        let label = Some(clean_line(&body.label, MAX_TITLE)).filter(|text| !text.is_empty());
        let changed = self.change(&self.video(request)?, |s| {
            let t_ms = ((body.t.max(0.0) * 1_000.0) as u64).min(s.duration_ms);
            if body.remove {
                s.markers.retain(|m| m.t_ms.abs_diff(t_ms) > 1);
            } else {
                s.add_marker(t_ms, MarkerKind::Manual, label);
            }
        })?;
        Ok(Reply::Json(json!({
            "chapters": changed.chapters(),
            "markers": markers(&changed),
        })))
    }

    fn begin_export(&self) -> Result<Arc<Export>, ApiError> {
        let mut exports = self.exports.lock();
        let is_busy = |export: &Arc<Export>| export.outcome.lock().is_none();
        if exports.last.as_ref().is_some_and(is_busy) {
            let text = "Already making a clip. Wait for it to finish.";
            return Err(ApiError::new(409, text));
        }
        exports.count += 1;
        let export = Arc::new(Export {
            number: exports.count,
            job: ExportJob::default(),
            outcome: Mutex::new(None),
        });
        exports.last = Some(Arc::clone(&export));
        Ok(export)
    }

    fn end_export(&self, export: &Export, outcome: Result<Value, ExportError>) {
        *export.outcome.lock() = Some(outcome);
        self.runtime.library.changed();
        if self.runtime.live_status().state == RecorderState::Idle {
            release_unused_memory();
        }
    }

    fn trim(&self, request: &Request) -> Answer {
        #[derive(Deserialize)]
        struct Body {
            start: f64,
            end: f64,
        }
        let (video, body): (_, Body) = (self.video(request)?, request.json()?);
        self.copy_into_clips(&video, "_trim", |path, job| {
            let trimmed = trim_clip(&video, path, &[(body.start, body.end)], job)?;
            Ok(trimmed.duration_ms as f64 / 1_000.0)
        })
    }

    /// All fights of a recording one after the other, as a new clip.
    fn highlights(&self, request: &Request) -> Answer {
        let video = self.video(request)?;
        let sidecar = self.runtime.library.sidecar(&video)?;
        let cfg = self.runtime.config.lock().albion.clone();
        let length = sidecar.duration_ms as f64 / 1_000.0;
        let mut parts: Vec<(f64, f64)> = Vec::new();
        for fight in sidecar.review.iter().flat_map(|r| &r.fights) {
            let start = (fight.t - f64::from(cfg.clip_pre_secs)).max(0.0);
            let end = (fight.t + f64::from(cfg.clip_post_secs)).min(length);
            match parts.last_mut() {
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ if end - start >= 1.0 => parts.push((start, end)),
                _ => {}
            }
        }
        if parts.is_empty() {
            return Err(ApiError::new(400, "There are no fights in this recording."));
        }
        self.copy_into_clips(&video, "_highlights", |path, job| {
            let made = trim_clip(&video, path, &parts, job)?;
            let name = |s: &mut ClipSidecar| {
                s.title = match s.title.as_str() {
                    "" => "Highlights".to_string(),
                    title => format!("{title}: highlights"),
                };
            };
            update_sidecar(path, name).map_err(|e| ExportError::Failed(e.to_string()))?;
            Ok(made.duration_ms as f64 / 1_000.0)
        })
    }

    /// `copy` makes the file and answers how many seconds long it is.
    fn copy_into_clips(
        &self,
        video: &Path,
        suffix: &str,
        copy: impl FnOnce(&Path, &ExportJob) -> ExportResult<f64>,
    ) -> Answer {
        let root = self.runtime.output_dir();
        let dir = root.join("Clips");
        fs::create_dir_all(&dir).map_err(failed)?;
        let stem = video.file_stem().unwrap_or_default().to_string_lossy();
        let path = unique_sibling_path(&dir, &stem, suffix, "mp4");
        let export = self.begin_export()?;
        let outcome = copy(&path, &export.job).map(|secs| {
            json!({
                "id": id_of(&root, &path),
                "name": path.file_name().unwrap_or_default().to_string_lossy(),
                "dur": secs,
            })
        });
        let answer = match &outcome {
            Ok(made) => Ok(Reply::Json(made.clone())),
            Err(err) => Err(ApiError::new(400, err.to_string())),
        };
        self.end_export(&export, outcome);
        answer
    }

    fn share(self: &Arc<Self>, request: &Request) -> Answer {
        #[derive(Deserialize)]
        struct Picture {
            t: f64,
            png: String,
        }
        #[derive(Deserialize)]
        struct Body {
            start: f64,
            end: f64,
            #[serde(default)]
            limit_mb: f64,
            #[serde(default)]
            tracks: Vec<usize>,
            #[serde(default)]
            label: String,
            #[serde(default)]
            format: String,
            stamp: Option<String>,
            #[serde(default)]
            freezes: Vec<Picture>,
        }
        let (input, body): (_, Body) = (self.video(request)?, request.json()?);
        let mut freezes = Vec::with_capacity(body.freezes.len());
        for picture in &body.freezes {
            let png = png_of(&picture.png)?;
            freezes.push(Freeze { t: picture.t, png });
        }
        let root = self.runtime.output_dir();
        let wanted = ShareRequest {
            input,
            out_dir: root.join("Shared"),
            start: body.start,
            end: body.end,
            limit_mb: body.limit_mb.max(0.0),
            tracks: body.tracks,
            label: body.label,
            format: match body.format.as_str() {
                "vertical" => ShareFormat::Vertical,
                "gif" => ShareFormat::Gif,
                _ => ShareFormat::Video,
            },
            stamp_png: body.stamp.as_deref().map(png_of).transpose()?,
            freezes,
        };
        fs::create_dir_all(&wanted.out_dir).map_err(failed)?;
        let export = self.begin_export()?;
        let number = export.number;
        let me = Arc::clone(self);
        thread::spawn(move || {
            let made = share(&wanted, &export.job).map(|made| {
                let copied = copy_file_to_clipboard(&made.path).is_ok();
                json!({
                    "id": id_of(&root, &made.path),
                    "name": made.path.file_name().unwrap_or_default().to_string_lossy(),
                    "bytes": made.bytes,
                    "res": format!("{}p{}", made.width.min(made.height), made.fps),
                    "copied": copied,
                })
            });
            if let Err(err) = &made {
                warn!(error = %err, "No clip to share");
            }
            me.end_export(&export, made);
        });
        Ok(Reply::Json(json!({ "job": number })))
    }

    fn share_progress(&self, request: &Request) -> Answer {
        let number = request.param("job").and_then(|n| n.parse().ok());
        let export = self.exports.lock().last.clone();
        let export = export.filter(|export| Some(export.number) == number);
        let export = export.ok_or_else(gone)?;
        let outcome = export.outcome.lock();
        let mut answer = json!({
            "state": "running",
            "progress": f64::from(export.job.percent()) / 100.0,
            "error": null,
        });
        match &*outcome {
            None => {}
            Some(Ok(made)) => {
                merge(&mut answer, made.clone());
                merge(&mut answer, json!({ "state": "done", "progress": 1.0 }));
            }
            Some(Err(ExportError::Cancelled)) => answer["state"] = json!("cancelled"),
            Some(Err(err)) => {
                merge(
                    &mut answer,
                    json!({ "state": "error", "error": err.to_string() }),
                );
            }
        }
        Ok(Reply::Json(answer))
    }

    fn snapshot(&self, request: &Request) -> Answer {
        let video = self.video(request)?;
        if !request.body.starts_with(PNG_START) {
            return Err(ApiError::new(400, "This is not a PNG picture"));
        }
        let root = self.runtime.output_dir();
        let dir = root.join("Callouts");
        fs::create_dir_all(&dir).map_err(failed)?;
        let stem = video.file_stem().unwrap_or_default().to_string_lossy();
        let at = request.seconds("at").unwrap_or(0.0) as u64;
        let path = dir.join(format!("{stem}_{at}.png"));
        atomic_write_bytes(&path, &request.body).map_err(failed)?;
        Ok(Reply::Json(json!({ "id": id_of(&root, &path) })))
    }

    fn toggle_session(&self) -> Answer {
        let is_recording = self.runtime.live_status().state == RecorderState::Recording;
        let message = if is_recording {
            format!("Session saved: {}", self.runtime.stop_session()?.file_name)
        } else {
            self.runtime.start_session(None)?;
            "Session recording started".to_string()
        };
        Ok(Reply::Json(
            json!({ "recording": !is_recording, "message": message }),
        ))
    }

    fn change_config(&self, part: Value) -> Answer {
        let cfg = self.runtime.change_config(|cfg| merge_config(cfg, part))?;
        self.runtime.library.changed();
        Ok(Reply::Json(json!(cfg)))
    }

    /// The answers of the first start.
    fn set_up(&self, request: &Request) -> Answer {
        #[derive(Deserialize)]
        struct Body {
            player_name: String,
            server: AlbionServer,
            autostart: bool,
            #[serde(default)]
            install: bool,
        }
        let body: Body = request.json()?;
        self.runtime.change_config(|cfg| {
            cfg.albion.player_name = body.player_name;
            cfg.albion.server = body.server;
            cfg.first_run_done = true;
            Ok(())
        })?;
        if body.autostart != autostart_enabled() {
            set_autostart(body.autostart)?;
        }
        #[cfg(target_os = "windows")]
        if body.install {
            let installed = crate::desktop::install()?;
            if env::current_exe().is_ok_and(|exe| exe != installed) {
                std::process::Command::new(&installed)
                    .args(["--wait-pid", &std::process::id().to_string()])
                    .spawn()
                    .map_err(failed)?;
                self.shut_down_soon();
                return Ok(Reply::Json(json!({ "restarts": true })));
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = body.install;
        Ok(Reply::Json(json!({ "restarts": false })))
    }

    /// Leaves time for the answer to reach the window.
    #[cfg(target_os = "windows")]
    fn shut_down_soon(&self) {
        let runtime = Arc::clone(&self.runtime);
        thread::spawn(move || {
            thread::sleep(std::time::Duration::from_millis(300));
            runtime.shutdown();
        });
    }

    fn uninstall(&self) -> Answer {
        let status = self.runtime.live_status();
        if status.state == RecorderState::Recording || status.pending_saves > 0 {
            let text = "Wait for recording and saving to finish before uninstalling ZergVOD.";
            return Err(ApiError::new(409, text));
        }
        #[cfg(target_os = "windows")]
        {
            crate::desktop::uninstall()?;
            self.shut_down_soon();
            ok()
        }
        #[cfg(not(target_os = "windows"))]
        Err(ApiError::new(400, "Delete the ZergVOD app to remove it"))
    }

    fn pick_region(&self) -> Answer {
        let Some(region) = crate::region::select_screen_region()? else {
            return Ok(Reply::Json(json!({ "cancelled": true })));
        };
        self.runtime.change_config(|cfg| {
            cfg.capture_target = CaptureTargetConfig::Region {
                monitor_id: region.monitor_id.clone(),
                x: region.x,
                y: region.y,
                width: region.width,
                height: region.height,
            };
            Ok(())
        })?;
        Ok(Reply::Json(json!({ "cancelled": false, "region": region })))
    }

    fn check_player(&self, request: &Request) -> Answer {
        #[derive(Deserialize)]
        struct Body {
            name: String,
            server: AlbionServer,
        }
        let body: Body = request.json()?;
        let cfg = AlbionConfig {
            player_name: body.name.trim().to_string(),
            server: body.server,
            ..AlbionConfig::default()
        };
        // One of its own, because the other one forgets what it followed when the name changes.
        let albion = Albion::new(self.runtime.data_dir().to_path_buf());
        match albion.lookup_player(&cfg) {
            Ok(player) => Ok(Reply::Json(
                json!({ "found": true, "name": player.name, "guild": player.guild }),
            )),
            Err(AlbionError::NotFound { .. } | AlbionError::NoPlayerName) => {
                Ok(Reply::Json(json!({ "found": false })))
            }
            Err(err) => Err(ApiError::new(502, err.to_string())),
        }
    }
}

const MAX_TITLE: usize = 80;
const MAX_NOTE: usize = 240;
const PNG_START: &[u8] = b"\x89PNG\r\n\x1a\n";

fn gone() -> ApiError {
    ApiError::new(404, "This is gone")
}

/// One line of text, without spaces around it.
fn clean_line(text: &str, max: usize) -> String {
    let line = text.replace(['\r', '\n'], " ");
    let short: String = line.trim().chars().take(max).collect();
    short.trim_end().to_string()
}

fn png_of(data_url: &str) -> Result<Vec<u8>, ApiError> {
    data_url
        .strip_prefix("data:image/png;base64,")
        .and_then(decode_base64)
        .filter(|png| png.starts_with(PNG_START))
        .ok_or_else(|| ApiError::new(400, "This is not a PNG picture"))
}

fn markers(sidecar: &ClipSidecar) -> Vec<Value> {
    let marker = |m: &zergvod_core::TimelineMarker| json!({ "t": m.t_ms as f64 / 1_000.0, "label": m.label });
    sidecar.markers.iter().map(marker).collect()
}

/// Puts the fields of `part` over those of `base`.
fn merge(base: &mut Value, part: Value) {
    match (base, part) {
        (Value::Object(base), Value::Object(part)) => {
            for (key, value) in part {
                match base.get_mut(&key) {
                    // Its fields depend on the kind of target.
                    Some(old) if key != "capture_target" => merge(old, value),
                    _ => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, part) => *base = part,
    }
}

fn merge_config(cfg: &mut AppConfig, part: Value) -> Result<(), String> {
    let mut whole = json!(cfg);
    merge(&mut whole, part);
    *cfg = serde_json::from_value(whole).map_err(|e| format!("Not understood: {e}"))?;
    Ok(())
}

/// How ZergVOD sits in the operating system.
fn system() -> Value {
    #[cfg(target_os = "windows")]
    let installed = crate::desktop::is_installed();
    #[cfg(not(target_os = "windows"))]
    let installed = false;
    json!({
        "autostart": autostart_enabled(),
        "shortcut_supported": desktop_shortcut_supported(),
        "shortcut": desktop_shortcut_supported() && desktop_shortcut_exists(),
        "installed": installed,
        "suggests_install": suggests_install(),
        "can_install": cfg!(target_os = "windows"),
    })
}

fn monitors() -> Vec<Value> {
    let monitors = default_capture_backend().enumerate_monitors();
    let monitor = |m: &zergvod_capture::MonitorInfo| {
        json!({
            "id": m.id, "name": m.name, "width": m.width, "height": m.height,
            "refresh_hz": m.refresh_hz, "is_primary": m.is_primary, "is_hdr": m.is_hdr,
        })
    };
    monitors.unwrap_or_default().iter().map(monitor).collect()
}

fn targets() -> Value {
    let windows = default_capture_backend().enumerate_windows();
    let window = |w: &zergvod_capture::WindowInfo| {
        json!({
            "title": w.title, "process_name": w.process_name, "width": w.width, "height": w.height,
        })
    };
    let windows: Vec<Value> = windows.unwrap_or_default().iter().map(window).collect();
    json!({
        "desktop_picks_screen": zergvod_capture::desktop_picks_screen(),
        "monitors": monitors(),
        "windows": windows,
    })
}

fn probe() -> Value {
    let audio = default_audio_backend();
    let devices = audio.list_devices().unwrap_or_default();
    let windows = default_capture_backend().enumerate_windows();
    let mut seen = HashSet::new();
    let apps: Vec<String> = windows
        .unwrap_or_default()
        .into_iter()
        .map(|window| window.process_name)
        .filter(|name| !name.is_empty() && seen.insert(name.to_lowercase()))
        .collect();
    json!({
        "monitors": monitors(),
        "encoders": video_encoders(),
        "audio_devices": devices,
        "audio_apps": apps,
        "bluetooth_warning": audio.bluetooth_headset_warning(&devices),
        "app_audio_supported": app_audio_supported(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Paths;
    use tempfile::{tempdir, TempDir};
    use zergvod_core::{
        write_fast_start_mp4_to_path, BitstreamFormat, EncodedPacket, MediaKind, VideoTrackConfig,
    };

    /// A server with one recording of a second.
    fn library() -> (TempDir, Arc<Routes>, String) {
        let dir = tempdir().expect("tempdir");
        let video = dir.path().join("Sessions").join("Albion_1.mp4");
        fs::create_dir_all(video.parent().expect("parent")).expect("folder");
        let frame = |i: i64| EncodedPacket {
            track_id: 0,
            media: MediaKind::Video,
            pts_us: i * 100_000,
            dts_us: i * 100_000,
            duration_us: 100_000,
            is_keyframe: true,
            format: BitstreamFormat::AnnexB,
            data: vec![
                0, 0, 0, 1, 0x67, 0x64, 0x00, 0x29, 0xAC, 0xD9, 0, 0, 0, 1, 0x68, 0xEE, 0x3C, 0xB0,
                0, 0, 0, 1, 0x65, 0x88, 0x84, 0x21,
            ]
            .into(),
        };
        let track = VideoTrackConfig::new_h264(1920, 1080, 10, 1);
        let frames: Vec<_> = (0..10).map(frame).collect();
        write_fast_start_mp4_to_path(&video, &track, &[], &frames).expect("mux");
        let cfg = AppConfig {
            instant_replay_enabled: false,
            ..AppConfig::default()
        };
        let runtime = Arc::new(DaemonRuntime::new(cfg, Paths::below(dir.path())));
        let id = id_of(dir.path(), &video).expect("id");
        (dir, Arc::new(Routes::new(runtime)), id)
    }

    fn call(
        routes: &Arc<Routes>,
        method: &str,
        target: &str,
        body: &Value,
    ) -> Result<Value, ApiError> {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let request = Request {
            method,
            path,
            query: crate::http::parse_query(query),
            body: body.to_string().into_bytes(),
        };
        match routes.answer(&request)? {
            Reply::Json(value) => Ok(value),
            Reply::File(path) => Ok(json!(path)),
        }
    }

    #[test]
    fn titles_stars_drawings_and_markers_are_kept() {
        let (_dir, routes, id) = library();
        let call = |method: &str, target: &str, body: Value| call(&routes, method, target, &body);
        let version = call("GET", "/api/state", json!(null)).expect("state")["v"].clone();

        let texts = json!({ "title": "  First\nfight ", "note": "x".repeat(300) });
        let kept = call("POST", &format!("/api/meta?id={id}"), texts).expect("meta");
        assert_eq!(kept["title"], "First fight");
        assert_eq!(kept["note"].as_str().map(str::len), Some(240));
        call("POST", &format!("/api/star?id={id}&on=1"), json!(null)).expect("star");
        let drawings = json!([{ "t": 0.5, "shapes": [{ "k": "pen" }] }]);
        call("POST", &format!("/api/draw?id={id}"), drawings.clone()).expect("draw");
        let marked = call(
            "POST",
            &format!("/api/markers?id={id}"),
            json!({ "t": 0.4, "label": "" }),
        );
        assert_eq!(marked.expect("marker")["markers"][0]["t"], 0.4);
        let gone = json!({ "t": 0.4, "remove": true });
        let left = call("POST", &format!("/api/markers?id={id}"), gone).expect("remove");
        assert_eq!(left["markers"], json!([]));

        let item = call("GET", &format!("/api/item?id={id}"), json!(null)).expect("item");
        assert_eq!(item["title"], "First fight");
        assert_eq!(item["star"], true);
        assert_eq!(item["drawings"], drawings);
        assert_eq!(item["dur"], 1.0);
        let list = call("GET", "/api/list", json!(null)).expect("list");
        assert_eq!(list[0]["id"], json!(id));
        assert_eq!(list[0]["title"], "First fight");
        assert_eq!(list[0]["kind"], "session");
        let state = call("GET", "/api/state", json!(null)).expect("state");
        assert_ne!(state["v"], version, "the window has to load the list again");

        call("POST", &format!("/api/draw?id={id}"), json!([])).expect("clear");
        let item = call("GET", &format!("/api/item?id={id}"), json!(null)).expect("item");
        assert_eq!(item["drawings"], json!(null));
    }

    #[test]
    fn only_files_in_the_recordings_folder_can_be_asked_for() {
        let (dir, routes, id) = library();
        fs::write(dir.path().join("Sessions").join("notes.txt"), "x").expect("write");
        let status = |target: String| match call(&routes, "GET", &target, &json!(null)) {
            Ok(_) => 200,
            Err(err) => err.status,
        };
        assert_eq!(status(format!("/media?id={id}")), 200);
        assert_eq!(status("/media".into()), 404);
        assert_eq!(status("/media?id=../config.json".into()), 404);
        // `Sessions/../config.json` and a file that is no video.
        let up = "U2Vzc2lvbnMvLi4vY29uZmlnLmpzb24";
        assert_eq!(status(format!("/media?id={up}")), 404);
        let notes = id_of(dir.path(), &dir.path().join("Sessions/notes.txt")).expect("id");
        assert_eq!(status(format!("/api/item?id={notes}")), 404);
        assert_eq!(status("/api/nothing".into()), 404);
    }

    #[test]
    fn a_part_of_the_settings_leaves_the_rest_alone() {
        let (_dir, routes, _) = library();
        let post = |part: Value| call(&routes, "POST", "/api/config", &part);
        let region = json!({ "capture_target": {
            "kind": "region", "monitor_id": "m", "x": 0, "y": 0, "width": 640, "height": 360,
        }});
        let base = post(json!({ "albion": { "player_name": "Al", "stats": true } }));
        let base = base.expect("saved");
        assert_eq!(base["albion"]["player_name"], "Al");
        assert_eq!(base["albion"]["review"], true);
        let kind = base["capture_target"].clone();
        if post(region).is_ok() {
            // Nothing of the old target may be left in the new one.
            let back = post(json!({ "capture_target": kind })).expect("saved");
            assert_eq!(back["capture_target"], kind);
            assert_eq!(back["albion"]["stats"], true);
        }
        assert!(post(json!({ "fps": "many" })).is_err());
        assert_eq!(routes.runtime.config.lock().albion.player_name, "Al");
    }

    #[test]
    fn one_export_at_a_time() {
        let (_dir, routes, id) = library();
        let running = routes.begin_export().expect("free");
        let trim = json!({ "start": 0.0, "end": 0.5 });
        let target = format!("/api/trim?id={id}");
        let busy = call(&routes, "POST", &target, &trim).expect_err("busy");
        assert_eq!(busy.status, 409);
        let progress = |n| {
            call(
                &routes,
                "GET",
                &format!("/api/sharejob?job={n}"),
                &json!(null),
            )
        };
        assert_eq!(progress(1).expect("job")["state"], "running");
        routes.end_export(&running, Err(ExportError::Cancelled));
        assert_eq!(progress(1).expect("job")["state"], "cancelled");
        assert!(progress(2).is_err());

        let made = call(&routes, "POST", &target, &trim).expect("trimmed");
        assert_eq!(made["name"], "Albion_1_trim.mp4");
        let list = call(&routes, "GET", "/api/list", &json!(null)).expect("list");
        assert_eq!(list.as_array().map(Vec::len), Some(2));

        let target = format!("/api/highlights?id={id}");
        let nothing = call(&routes, "POST", &target, &json!(null)).expect_err("no fights");
        assert_eq!(nothing.status, 400);
        let video = path_of(&routes.runtime.output_dir(), &id).expect("path");
        let fight = |t| zergvod_core::Fight {
            t,
            ..Default::default()
        };
        let fought = routes.change(&video, |s| {
            s.review = Some(zergvod_core::Review {
                fights: vec![fight(0.2), fight(0.8)],
                ..Default::default()
            });
        });
        assert!(fought.is_ok());
        let made = call(&routes, "POST", &target, &json!(null)).expect("highlights");
        assert_eq!(made["name"], "Albion_1_highlights.mp4");
        assert_eq!(made["dur"], 1.0);
        let target = format!("/api/item?id={}", made["id"].as_str().unwrap_or_default());
        let item = call(&routes, "GET", &target, &json!(null)).expect("item");
        assert_eq!(item["title"], "Highlights");
        assert_eq!(item["review"]["fights"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn pictures_must_be_png() {
        let url = "data:image/png;base64,iVBORw0KGgoAAAAN";
        assert!(png_of(url).expect("png").starts_with(PNG_START));
        for wrong in ["", "iVBORw0KGgoAAAAN", "data:image/png;base64,AAAA"] {
            assert_eq!(png_of(wrong).expect_err("no png").status, 400);
        }
    }
}
