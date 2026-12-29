//! Everything about Albion Online: the public killboard and market prices, and what ZergVOD makes of
//! them. Nothing here touches the game, and nothing runs while no character name is set.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::Value;
use zergvod_core::time::unix_ms_now;
use zergvod_core::{AlbionConfig, Battle, ClipSidecar, Review};

pub mod activity;
pub mod analyzer;
pub mod api;
mod battles;
pub mod format;
mod prices;
mod stats;
pub mod watch;
mod weapons;
pub mod webhook;

pub use api::{Curl, Fetch, PlayerInfo};
pub use stats::{RepeatKiller, SilverTotals, StatsSummary, Tally};
pub use watch::{ClipPlan, DueEvent};

#[derive(Debug, thiserror::Error)]
pub enum AlbionError {
    #[error("Set your character name in Settings first.")]
    NoPlayerName,
    #[error("Player '{name}' was not found on {server}")]
    NotFound { name: String, server: &'static str },
    #[error("Albion killboard: {0}")]
    Network(String),
    #[error("Albion killboard didn't answer ({kind}): {message}")]
    NoAnswer { kind: &'static str, message: String },
    #[error("That is not a Discord webhook address.")]
    BadWebhook,
    #[error("webhook: {0}")]
    Webhook(String),
}

/// A kill or death as the killboard sent it.
#[derive(Debug, Clone)]
pub(crate) struct KillEvent {
    id: String,
    kill: bool,
    unix_ms: i64,
    data: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReviewOutcome {
    pub review: Review,
    pub battles: Vec<Battle>,
    /// Why fights may be missing.
    pub partial: Option<String>,
}

/// What is kept while the daemon runs, all of one character.
#[derive(Default)]
struct State {
    owner: String,
    player: Option<PlayerInfo>,
    /// The killboard only lists about the last 10 kills and deaths, so they are collected here.
    events: Vec<KillEvent>,
    done: HashSet<String>,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One per daemon: data folder, request throttle and caches.
pub struct Albion {
    fetch: Box<dyn Fetch>,
    state: Mutex<State>,
    prices: prices::Prices,
    stats: stats::Stats,
    /// Webhook messages go out one at a time.
    posting: Mutex<()>,
}

impl Albion {
    pub fn new(data_dir: PathBuf) -> Self {
        Self::with_fetch(data_dir, Box::new(Curl::default()))
    }

    pub fn with_fetch(data_dir: PathBuf, fetch: Box<dyn Fetch>) -> Self {
        Self {
            fetch,
            state: Mutex::default(),
            prices: prices::Prices::new(data_dir.join("prices.json")),
            stats: stats::Stats::new(data_dir.join("stats.json")),
            posting: Mutex::default(),
        }
    }

    /// The state of the configured character. Another character starts empty.
    fn state(&self, cfg: &AlbionConfig) -> MutexGuard<'_, State> {
        let owner = format!("{}|{}", cfg.server.as_str(), cfg.player_name.to_lowercase());
        let mut state = lock(&self.state);
        if state.owner != owner {
            *state = State {
                owner,
                ..State::default()
            };
        }
        state
    }

    pub fn lookup_player(&self, cfg: &AlbionConfig) -> Result<PlayerInfo, AlbionError> {
        if cfg.player_name.is_empty() {
            return Err(AlbionError::NoPlayerName);
        }
        if let Some(player) = self.state(cfg).player.clone() {
            return Ok(player);
        }
        let player = api::find_player(self.fetch.as_ref(), cfg.server, &cfg.player_name)
            .map_err(AlbionError::Network)?
            .ok_or_else(|| AlbionError::NotFound {
                name: cfg.player_name.clone(),
                server: cfg.server.as_str(),
            })?;
        self.state(cfg).player = Some(player.clone());
        Ok(player)
    }

    /// Newest kills and deaths; keeps those of the running session.
    pub fn poll(&self, cfg: &AlbionConfig) -> Result<(), AlbionError> {
        let player = self.lookup_player(cfg)?;
        let mut failed = Ok(());
        for (kind, kill) in [("kills", true), ("deaths", false)] {
            match api::player_events(self.fetch.as_ref(), cfg.server, &player.id, kind) {
                Ok(events) => self.keep(cfg, kill, events),
                Err(message) => failed = Err(AlbionError::NoAnswer { kind, message }),
            }
        }
        failed
    }

    fn keep(&self, cfg: &AlbionConfig, kill: bool, events: Vec<Value>) {
        let mut state = self.state(cfg);
        for data in events {
            let id = api::text(&data["EventId"]);
            let Some(unix_ms) = api::event_ms(&data) else {
                continue;
            };
            if id.is_empty() {
                continue;
            }
            let event = KillEvent {
                id,
                kill,
                unix_ms,
                data,
            };
            match state.events.iter_mut().find(|e| e.id == event.id) {
                Some(known) => *known = event,
                None => state.events.push(event),
            }
        }
    }

    fn gear_value(&self, cfg: &AlbionConfig, victim: &Value) -> f64 {
        let now = unix_ms_now() as f64 / 1_000.0;
        self.prices
            .gear_value(self.fetch.as_ref(), cfg.server, victim, now)
    }

    /// Events that need work now, oldest first; each is returned once. Stats rows are written here.
    pub fn take_due(
        &self,
        cfg: &AlbionConfig,
        now_unix_ms: i64,
        capture_since_unix_ms: i64,
    ) -> Vec<DueEvent> {
        if cfg.player_name.is_empty() {
            return Vec::new();
        }
        let sorted = {
            let mut state = self.state(cfg);
            let State { events, done, .. } = &mut *state;
            watch::sort_out(cfg, events, done, now_unix_ms, capture_since_unix_ms)
        };
        let value = |event: &KillEvent| {
            if cfg.silver {
                self.gear_value(cfg, &event.data["Victim"])
            } else {
                0.0
            }
        };
        if cfg.stats {
            for event in &sorted.earlier {
                self.stats.add(&event.data, event.kill, None, value(event));
            }
        }
        let activity = cfg.activities.then_some(cfg.activity.as_str());
        let mut due = Vec::new();
        for event in sorted.now {
            let silver = value(&event);
            if cfg.stats {
                self.stats.add(&event.data, event.kill, activity, silver);
            }
            let clip = cfg
                .auto_clips
                .then(|| watch::clip_plan(cfg, &event, silver));
            let wanted = if event.kill {
                cfg.webhook_kills
            } else {
                cfg.webhook_deaths
            };
            let post = cfg.posts_to_discord() && wanted;
            if clip.is_some() || post {
                due.push(DueEvent {
                    event_id: event.id,
                    kill: event.kill,
                    unix_ms: event.unix_ms,
                    silver,
                    clip,
                    post,
                    data: event.data,
                });
            }
        }
        due
    }

    /// The fights inside a recording. A killboard that does not answer leaves a note instead of
    /// failing; only the player search has to work.
    pub fn review(
        &self,
        cfg: &AlbionConfig,
        sidecar: &ClipSidecar,
    ) -> Result<ReviewOutcome, AlbionError> {
        let (player_id, partial) = match self.poll(cfg) {
            Ok(()) => (Some(self.lookup_player(cfg)?.id), None),
            Err(e @ AlbionError::NotFound { .. }) => (None, Some(e.to_string())),
            Err(e @ AlbionError::NoAnswer { .. }) => {
                (Some(self.lookup_player(cfg)?.id), Some(e.to_string()))
            }
            Err(e) => return Err(e),
        };
        let events = self.state(cfg).events.clone();
        let session = analyzer::Session {
            player: &cfg.player_name,
            server: cfg.server,
            player_id: player_id.as_deref(),
            start_ms: sidecar.start_unix_ms,
            duration: sidecar.duration_ms as f64 / 1_000.0,
            markers: &sidecar.markers,
            partial: partial.as_deref(),
        };
        let mut value = |victim: &Value| self.gear_value(cfg, victim);
        let value: Option<&mut dyn FnMut(&Value) -> f64> =
            if cfg.silver { Some(&mut value) } else { None };
        let review = analyzer::build(&session, &events, value);
        let battles = match session.player_id.filter(|_| cfg.battles) {
            Some(id) => battles::collect(
                self.fetch.as_ref(),
                cfg.server,
                id,
                session.start_ms,
                session.duration,
            )
            .unwrap_or_else(|e| {
                tracing::info!("battles: {e}");
                Vec::new()
            }),
            None => Vec::new(),
        };
        Ok(ReviewOutcome {
            review,
            battles,
            partial,
        })
    }

    /// Totals for the stats page, `None` while stats are off.
    pub fn stats_summary(&self, cfg: &AlbionConfig) -> Option<StatsSummary> {
        cfg.stats.then(|| self.stats.summary())
    }

    /// Posts one event. A clip of 10 MB or more is left out, so shrink it first.
    pub fn post_webhook(
        &self,
        cfg: &AlbionConfig,
        event: &DueEvent,
        clip: Option<&Path>,
    ) -> Result<(), AlbionError> {
        if cfg.player_name.is_empty() {
            return Err(AlbionError::NoPlayerName);
        }
        let url = cfg.webhook_url.trim();
        if !webhook::valid_url(url) {
            return Err(AlbionError::BadWebhook);
        }
        let payload = webhook::payload(&event.data, event.kill, event.silver)
            .map_err(|e| AlbionError::Webhook(e.to_string()))?;
        self.send(url, &payload, clip)
    }

    /// Posts a short note, so the user sees where the cards will go.
    pub fn test_webhook(&self, url: &str) -> Result<(), AlbionError> {
        let url = url.trim();
        if !webhook::valid_url(url) {
            return Err(AlbionError::BadWebhook);
        }
        self.send(url, webhook::TEST_PAYLOAD, None)
    }

    fn send(&self, url: &str, payload: &str, clip: Option<&Path>) -> Result<(), AlbionError> {
        let small =
            |path: &&Path| std::fs::metadata(path).is_ok_and(|m| m.len() < webhook::MAX_FILE_BYTES);
        let _one_at_a_time = lock(&self.posting);
        let response = self
            .fetch
            .post(url, payload, clip.filter(small))
            .map_err(|e| AlbionError::Webhook(e.to_string()))?;
        if !(200..300).contains(&response.status) {
            return Err(AlbionError::Webhook(format!("HTTP {}", response.status)));
        }
        Ok(())
    }
}

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
