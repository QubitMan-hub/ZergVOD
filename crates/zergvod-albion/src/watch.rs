//! Which new kills and deaths need a clip, a stats row or a webhook message.

use std::collections::HashSet;

use serde_json::Value;
use zergvod_core::time::local_civil;
use zergvod_core::AlbionConfig;

use crate::api::text;
use crate::format::silver;
use crate::KillEvent;

/// A clip is cut this long after its end has passed, so that it is in the replay buffer.
const SETTLE_MS: i64 = 2_000;

/// Seconds between two looks at the killboard, `None` if nothing needs them.
pub fn poll_interval_secs(cfg: &AlbionConfig) -> Option<u64> {
    if cfg.player_name.is_empty() {
        None
    } else if cfg.auto_clips || cfg.posts_to_discord() || cfg.stats {
        Some(60)
    } else {
        cfg.review.then_some(240)
    }
}

/// The part of the recording to save for one event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipPlan {
    pub from_unix_ms: i64,
    pub to_unix_ms: i64,
    /// File name without `.mp4`.
    pub file_stem: String,
    /// Chapter title inside the clip, at `clip_post_secs` before its end.
    pub label: String,
}

/// A kill or death that needs work now.
#[derive(Debug, Clone, PartialEq)]
pub struct DueEvent {
    pub event_id: String,
    pub kill: bool,
    pub unix_ms: i64,
    /// Value of the victim's gear, 0 if unknown or off.
    pub silver: f64,
    pub clip: Option<ClipPlan>,
    /// Post it to the webhook.
    pub post: bool,
    pub(crate) data: Value,
}

pub(crate) struct Sorted {
    /// From before the recording: only counted in the stats.
    pub earlier: Vec<KillEvent>,
    pub now: Vec<KillEvent>,
}

/// Takes the events that are due, oldest first, and notes them in `done`.
pub(crate) fn sort_out(
    cfg: &AlbionConfig,
    events: &[KillEvent],
    done: &mut HashSet<String>,
    now_ms: i64,
    since_ms: i64,
) -> Sorted {
    let mut new: Vec<&KillEvent> = events.iter().filter(|e| !done.contains(&e.id)).collect();
    new.sort_by_key(|e| e.unix_ms);
    let mut sorted = Sorted {
        earlier: Vec::new(),
        now: Vec::new(),
    };
    let tail_ms = i64::from(cfg.clip_post_secs) * 1_000 + SETTLE_MS;
    for event in new {
        let earlier = event.unix_ms < since_ms;
        if !earlier && cfg.auto_clips && now_ms < event.unix_ms + tail_ms {
            continue;
        }
        done.insert(event.id.clone());
        if earlier {
            sorted.earlier.push(event.clone());
        } else {
            sorted.now.push(event.clone());
        }
    }
    sorted
}

pub(crate) fn clip_plan(cfg: &AlbionConfig, event: &KillEvent, value: f64) -> ClipPlan {
    let other = if event.kill { "Victim" } else { "Killer" };
    let who = text(&event.data[other]["Name"]);
    let mut label = if event.kill {
        format!("Kill: {who}")
    } else {
        format!("Death: by {who}")
    };
    if value > 0.0 {
        let amount = if event.kill {
            format!("+{}", silver(value))
        } else {
            silver(-value)
        };
        label.push_str(&format!(" \u{b7} {amount} silver"));
    }
    let kind = if event.kill { "Kill" } else { "Death" };
    let safe: String = who
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    let stamp = local_civil(event.unix_ms.div_euclid(1_000)).file_stamp();
    ClipPlan {
        from_unix_ms: event.unix_ms - i64::from(cfg.clip_pre_secs) * 1_000,
        to_unix_ms: event.unix_ms + i64::from(cfg.clip_post_secs) * 1_000,
        file_stem: format!("Albion_{stamp}_{kind}_{safe}"),
        label,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(id: &str, kill: bool, unix_ms: i64) -> KillEvent {
        KillEvent {
            id: id.into(),
            kill,
            unix_ms,
            data: json!({"Victim": {"Name": "Bo b!"}, "Killer": {"Name": "Al_1"}}),
        }
    }

    #[test]
    fn waits_for_the_clip_and_returns_each_event_once() {
        let cfg = AlbionConfig {
            player_name: "Q".into(),
            auto_clips: true,
            ..AlbionConfig::default()
        };
        let events = [
            event("late", true, 200_000),
            event("old", false, 50_000),
            event("new", true, 150_000),
        ];
        let mut done = HashSet::new();
        let ids = |e: &[KillEvent]| e.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        let first = sort_out(&cfg, &events, &mut done, 205_000, 100_000);
        assert_eq!(ids(&first.earlier), ["old"]);
        assert_eq!(ids(&first.now), ["new"]);
        let second = sort_out(&cfg, &events, &mut done, 210_000, 100_000);
        assert!(second.earlier.is_empty());
        assert_eq!(ids(&second.now), ["late"]);
        assert!(sort_out(&cfg, &events, &mut done, 999_000, 100_000)
            .now
            .is_empty());
    }

    #[test]
    fn names_and_labels_of_clips() {
        let cfg = AlbionConfig::default();
        let kill = clip_plan(&cfg, &event("1", true, 1_000_000), 1_200_000.0);
        assert_eq!((kill.from_unix_ms, kill.to_unix_ms), (975_000, 1_008_000));
        assert_eq!(kill.label, "Kill: Bo b! \u{b7} +1.2M silver");
        assert!(
            kill.file_stem.starts_with("Albion_1970-01-") && kill.file_stem.ends_with("_Kill_Bob")
        );
        let death = clip_plan(&cfg, &event("2", false, 1_000_000), 1_200_000.0);
        assert_eq!(death.label, "Death: by Al_1 \u{b7} \u{2212}1.2M silver");
        assert!(death.file_stem.ends_with("_Death_Al_1"));
    }

    #[test]
    fn polls_only_when_needed() {
        let mut cfg = AlbionConfig::default();
        assert_eq!(poll_interval_secs(&cfg), None);
        cfg.player_name = "Q".into();
        assert_eq!(poll_interval_secs(&cfg), Some(240));
        cfg.stats = true;
        assert_eq!(poll_interval_secs(&cfg), Some(60));
    }
}
