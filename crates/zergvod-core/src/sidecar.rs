use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codec::VideoCodec;
use crate::config::atomic_write_json;
use crate::error::CoreResult;
use crate::review::{Battle, Chapter, Peaks, Review, TalkSpan};

/// Current `.zergvod.json` sidecar schema version.
pub const CURRENT_SIDECAR_VERSION: u32 = 1;

/// What was captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CaptureModeKind {
    #[default]
    Display,
    Window,
    Region,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ClipKind {
    Session,
    #[default]
    Clip,
}

/// Kind of timeline marker dropped onto a recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MarkerKind {
    #[default]
    Manual,
    Bookmark,
}

/// Lightweight timeline marker dropped with the marker hotkey or `ZergVOD mark`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineMarker {
    pub t_ms: u64,
    pub kind: MarkerKind,
    pub label: Option<String>,
}

/// Versioned `<clip>.zergvod.json` file next to a recording. It holds everything ZergVOD knows about
/// it, so a recording moved to another folder or PC keeps its title, star, drawings and fights.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipSidecar {
    pub version: u32,
    pub clip_file: String,
    pub created_unix_ms: u64,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub codec: VideoCodec,
    pub capture_mode: CaptureModeKind,
    pub source_title: Option<String>,
    pub audio_tracks: u8,
    /// Track names in file order.
    pub audio_track_names: Vec<String>,
    pub markers: Vec<TimelineMarker>,

    #[serde(default)]
    pub kind: ClipKind,
    /// Real time of the first frame. Kills and deaths are placed with it.
    #[serde(default)]
    pub start_unix_ms: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Starred recordings are never removed to free space.
    #[serde(default)]
    pub starred: bool,
    /// Key of the activity preset that was on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    /// `None` if it was not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub talk: Option<Vec<TalkSpan>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peaks: Option<Peaks>,
    /// Drawings on the video as the player page writes them: a list of `{t, shapes}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawings: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub battles: Vec<Battle>,
}

impl ClipSidecar {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        clip_file: impl Into<String>,
        created_unix_ms: u64,
        duration_ms: u64,
        width: u32,
        height: u32,
        fps_num: u32,
        fps_den: u32,
        codec: VideoCodec,
        capture_mode: CaptureModeKind,
        source_title: Option<String>,
    ) -> Self {
        Self {
            version: CURRENT_SIDECAR_VERSION,
            clip_file: clip_file.into(),
            created_unix_ms,
            duration_ms,
            width,
            height,
            fps_num,
            fps_den,
            codec,
            capture_mode,
            source_title,
            audio_tracks: 1,
            audio_track_names: Vec::new(),
            markers: Vec::new(),
            kind: ClipKind::default(),
            start_unix_ms: (created_unix_ms as i64).saturating_sub(duration_ms as i64),
            title: String::new(),
            note: String::new(),
            starred: false,
            activity: None,
            talk: None,
            peaks: None,
            drawings: None,
            review: None,
            battles: Vec::new(),
        }
    }

    /// Adds a timeline marker while preserving chronological order.
    pub fn add_marker(&mut self, t_ms: u64, kind: MarkerKind, label: Option<String>) {
        self.markers.push(TimelineMarker { t_ms, kind, label });
        self.markers.sort_by_key(|m| m.t_ms);
    }

    /// Kills, deaths and markers in order, with a `Start` in front if the first comes later.
    pub fn chapters(&self) -> Vec<Chapter> {
        let markers = self.markers.iter().enumerate().map(|(i, m)| Chapter {
            t: m.t_ms as f64 / 1_000.0,
            title: match m.label.as_deref().map(str::trim) {
                Some(label) if !label.is_empty() => label.to_string(),
                _ => format!("Marker {}", i + 1),
            },
        });
        let fights = self.review.iter().flat_map(|r| &r.fights).map(|f| Chapter {
            t: f.t.max(0.0),
            title: f.title(),
        });
        let mut chapters: Vec<Chapter> = markers.chain(fights).collect();
        chapters.sort_by(|a, b| a.t.total_cmp(&b.t));
        if chapters.first().is_some_and(|c| c.t > 0.5) {
            let start = Chapter {
                t: 0.0,
                title: "Start".to_string(),
            };
            chapters.insert(0, start);
        }
        chapters
    }

    /// Formats the chapters into YouTube-compatible `0:00` lines.
    pub fn to_youtube_chapters(&self) -> String {
        let mut lines = Vec::new();
        for chapter in self.chapters() {
            let secs = chapter.t as u64;
            let (h, m, s) = (secs / 3_600, secs / 60 % 60, secs % 60);
            let at = if h > 0 {
                format!("{h}:{m:02}:{s:02}")
            } else {
                format!("{m}:{s:02}")
            };
            lines.push(format!("{at} {}", chapter.title));
        }
        if lines.is_empty() {
            lines.push("0:00 Start".to_string());
        }
        lines.join("\n")
    }

    /// What is known about a copy that has only these `parts` of the recording, one after the other,
    /// each from and to a millisecond.
    pub fn of_parts(&self, clip_file: impl Into<String>, parts: &[(u64, u64)]) -> Self {
        let secs = |ms: u64| ms as f64 / 1_000.0;
        // From, to, and where that is in the copy.
        let mut spans: Vec<(f64, f64, f64)> = Vec::with_capacity(parts.len());
        let mut length = 0;
        for &(start, end) in parts {
            spans.push((secs(start), secs(end), secs(length)));
            length += end.saturating_sub(start);
        }
        let place = |t: f64| {
            let span = spans.iter().find(|s| t >= s.0 && t < s.1)?;
            Some(t - span.0 + span.2)
        };
        let mut part = self.clone();
        part.clip_file = clip_file.into();
        part.kind = ClipKind::Clip;
        part.duration_ms = length;
        part.start_unix_ms += parts.first().map_or(0, |p| p.0) as i64;
        part.starred = false;
        part.peaks = None;
        part.markers.retain_mut(|m| {
            let at = place(m.t_ms as f64 / 1_000.0);
            m.t_ms = at.map_or(0, |t| (t * 1_000.0).round() as u64);
            at.is_some()
        });
        if let Some(talk) = &mut part.talk {
            let all = std::mem::take(talk);
            for &(from, to, at) in &spans {
                let inside = all.iter().filter(|s| s.1 > from && s.0 < to);
                talk.extend(inside.map(|s| {
                    let (start, end) = (s.0.max(from), s.1.min(to));
                    TalkSpan(start - from + at, end - from + at, s.2.clone())
                }));
            }
        }
        if let Some(marks) = part.drawings.as_mut().and_then(Value::as_array_mut) {
            marks.retain_mut(|mark| {
                let at = mark.get("t").and_then(Value::as_f64).and_then(place);
                if let Some(t) = at {
                    mark["t"] = Value::from(t);
                }
                at.is_some()
            });
        }
        part.drawings = part
            .drawings
            .filter(|d| d.as_array().is_some_and(|marks| !marks.is_empty()));
        if let Some(review) = &mut part.review {
            let moved = |t: &mut f64| {
                let at = place(*t);
                *t = at.unwrap_or_default();
                at.is_some()
            };
            review.fights.retain_mut(|f| moved(&mut f.t));
            review.markers.retain_mut(|m| moved(&mut m.t));
            let sum = |kill: bool, of: fn(&crate::review::Fight) -> Option<f64>| {
                let fights = review.fights.iter().filter(|f| f.kill == kill);
                fights.filter_map(of).reduce(|a, b| a + b)
            };
            review.silver_won = sum(true, |f| f.silver);
            review.silver_lost = sum(false, |f| f.silver);
            review.kills = review.fights.iter().filter(|f| f.kill).count() as u32;
            review.deaths = review.fights.len() as u32 - review.kills;
            review.duration = secs(length);
            // These sum up the whole session.
            review.fame_won = 0.0;
            review.fame_lost = 0.0;
            review.takeaways.clear();
        }
        part.review = part.review.filter(|r| !r.fights.is_empty());
        part.battles.clear();
        part
    }

    /// Saves the sidecar atomically via `.tmp` + fsync + rename.
    pub fn save_atomic(&self, path: &Path) -> CoreResult<()> {
        atomic_write_json(path, self)
    }

    /// Loads a sidecar from disk.
    pub fn load(path: &Path) -> CoreResult<Self> {
        let raw = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }
}

/// Written next to a recording while it runs: a sidecar with everything known so far. A leftover one
/// marks a recording that a crash cut off.
pub fn recording_journal_path(clip: &Path) -> PathBuf {
    clip.with_extension("recording.json")
}

/// Changes the sidecar of `clip` on disk. Titles come from the window while a review is still being
/// written by another thread, so all changes go through here, one at a time.
pub fn update_sidecar(
    clip: &Path,
    change: impl FnOnce(&mut ClipSidecar),
) -> CoreResult<ClipSidecar> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = sidecar_path_for_clip(clip);
    let mut sidecar = ClipSidecar::load(&path)?;
    change(&mut sidecar);
    sidecar.save_atomic(&path)?;
    Ok(sidecar)
}

/// Derives `<stem>.zergvod.json` alongside a recording path (e.g. `clip.mp4` -> `clip.zergvod.json`).
pub fn sidecar_path_for_clip(clip_path: &Path) -> PathBuf {
    let stem = clip_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    let file_name = format!("{stem}.zergvod.json");
    match clip_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(file_name),
        _ => PathBuf::from(file_name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::Fight;
    use tempfile::tempdir;

    #[test]
    fn sidecar_roundtrips_markers() {
        let dir = tempdir().expect("tempdir");
        let clip = dir.path().join("match_01.mp4");
        let sidecar_path = sidecar_path_for_clip(&clip);
        assert_eq!(
            sidecar_path.file_name().and_then(|n| n.to_str()),
            Some("match_01.zergvod.json")
        );

        let mut game_sc = ClipSidecar::new(
            "match_01.mp4",
            1_700_000_000_000,
            120_000,
            1920,
            1080,
            60,
            1,
            VideoCodec::H264,
            CaptureModeKind::Window,
            Some("AnyGame".into()),
        );
        game_sc.add_marker(45_000, MarkerKind::Manual, Some("Big play".into()));
        game_sc.add_marker(12_000, MarkerKind::Manual, None);
        game_sc.save_atomic(&sidecar_path).expect("save sidecar");
        let loaded = ClipSidecar::load(&sidecar_path).expect("load sidecar");
        assert_eq!(loaded.version, CURRENT_SIDECAR_VERSION);
        assert_eq!(loaded.markers.len(), 2);
        assert_eq!(loaded.markers[0].t_ms, 12_000);
        assert_eq!(
            loaded.to_youtube_chapters(),
            "0:00 Start\n0:12 Marker 1\n0:45 Big play"
        );

        let renamed = update_sidecar(&clip, |sc| sc.title = "Castle".into()).expect("update");
        assert_eq!(renamed.title, "Castle");
        let loaded = ClipSidecar::load(&sidecar_path).expect("load again");
        assert_eq!((loaded.title.as_str(), loaded.markers.len()), ("Castle", 2));
    }

    #[test]
    fn a_part_keeps_only_what_happened_in_it() {
        let mut sc = ClipSidecar::new(
            "session.mp4",
            1_700_000_100_000,
            100_000,
            1920,
            1080,
            60,
            1,
            VideoCodec::H264,
            CaptureModeKind::Window,
            None,
        );
        assert_eq!(sc.start_unix_ms, 1_700_000_000_000);
        sc.starred = true;
        sc.add_marker(5_000, MarkerKind::Manual, None);
        sc.add_marker(35_000, MarkerKind::Manual, Some("Engage".into()));
        sc.talk = Some(vec![
            TalkSpan(1.0, 2.0, "You".into()),
            TalkSpan(28.0, 33.0, "Discord".into()),
        ]);
        sc.drawings = serde_json::from_str(r#"[{"t":4,"shapes":[1]},{"t":40,"shapes":[2]}]"#).ok();
        let fight = |t: f64, kill: bool, who: &str| Fight {
            t,
            kill,
            who: who.into(),
            silver: Some(1e6),
            ..Fight::default()
        };
        sc.review = Some(Review {
            kills: 1,
            deaths: 1,
            fights: vec![fight(10.0, true, "Bob"), fight(45.0, false, "Killed by Al")],
            ..Review::default()
        });
        let titles: Vec<String> = sc.chapters().into_iter().map(|c| c.title).collect();
        assert_eq!(
            titles,
            ["Start", "Marker 1", "Kill: Bob", "Engage", "Death: by Al"]
        );

        let part = sc.of_parts("part.mp4", &[(30_000, 60_000)]);
        assert_eq!((part.duration_ms, part.starred), (30_000, false));
        assert_eq!(part.start_unix_ms, 1_700_000_030_000);
        assert_eq!(part.markers.len(), 1);
        assert_eq!(part.markers[0].t_ms, 5_000);
        assert_eq!(part.talk, Some(vec![TalkSpan(0.0, 3.0, "Discord".into())]));
        assert_eq!(
            part.drawings,
            serde_json::from_str(r#"[{"t":10.0,"shapes":[2]}]"#).ok()
        );
        let review = part.review.as_ref().expect("a death is inside");
        assert_eq!((review.kills, review.deaths), (0, 1));
        assert_eq!(review.fights[0].t, 15.0);
        assert_eq!((review.silver_won, review.silver_lost), (None, Some(1e6)));
        assert!(sc
            .of_parts("empty.mp4", &[(60_000, 70_000)])
            .review
            .is_none());

        // Highlights: both fights, one after the other.
        let both = sc.of_parts("both.mp4", &[(5_000, 15_000), (29_000, 50_000)]);
        assert_eq!(both.duration_ms, 31_000);
        assert_eq!(both.start_unix_ms, 1_700_000_005_000);
        let markers: Vec<u64> = both.markers.iter().map(|m| m.t_ms).collect();
        assert_eq!(markers, [0, 16_000]);
        assert_eq!(
            both.talk,
            Some(vec![TalkSpan(10.0, 14.0, "Discord".into())])
        );
        let review = both.review.as_ref().expect("both fights are inside");
        let fights: Vec<f64> = review.fights.iter().map(|f| f.t).collect();
        assert_eq!((fights, review.duration), (vec![5.0, 26.0], 31.0));
    }
}
