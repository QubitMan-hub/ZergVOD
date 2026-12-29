//! `stats.json`, one row per kill or death, in the format of ZergVOD 4, and the totals shown from it.

use std::fmt;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use zergvod_core::atomic_write_bytes;

use crate::api::{main_hand, num, seven_digit_utc, text};
use crate::format::item_name;
use crate::prices::json_number;
use crate::weapons::known_as;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Row {
    utc: String,
    kill: bool,
    mine: String,
    #[serde(serialize_with = "whole")]
    my_ip: f64,
    foe: String,
    #[serde(serialize_with = "whole")]
    foe_ip: f64,
    foe_name: String,
    #[serde(serialize_with = "whole")]
    size: f64,
    activity: Option<String>,
    #[serde(serialize_with = "whole")]
    silver: f64,
}

fn whole<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    json_number(*value).serialize(serializer)
}

/// Rows by event id, in the order they were added.
#[derive(Default)]
struct Rows(Vec<(String, Row)>);

impl Serialize for Rows {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (id, row) in &self.0 {
            map.serialize_entry(id, row)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Rows {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct InOrder;
        impl<'de> Visitor<'de> for InOrder {
            type Value = Rows;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("rows by event id")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Rows, A::Error> {
                let mut rows = Vec::new();
                while let Some((id, value)) = map.next_entry::<String, Value>()? {
                    if let Ok(row) = serde_json::from_value(value) {
                        rows.push((id, row));
                    }
                }
                Ok(Rows(rows))
            }
        }
        deserializer.deserialize_map(InOrder)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tally {
    pub label: String,
    pub kills: usize,
    pub deaths: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepeatKiller {
    pub label: String,
    pub deaths: usize,
    pub weapon: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SilverTotals {
    pub lost: f64,
    pub destroyed: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsSummary {
    pub total: usize,
    pub kills: usize,
    pub deaths: usize,
    pub since: Option<String>,
    pub by_foe_weapon: Vec<Tally>,
    pub by_gear: Vec<Tally>,
    pub by_size: Vec<Tally>,
    pub repeat_killers: Vec<RepeatKiller>,
    pub by_build: Vec<Tally>,
    pub by_activity: Vec<Tally>,
    pub silver: Option<SilverTotals>,
}

pub(crate) struct Stats {
    path: PathBuf,
    lock: Mutex<()>,
}

impl Stats {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    fn load(&self) -> Rows {
        let Ok(json) = std::fs::read_to_string(&self.path) else {
            return Rows::default();
        };
        serde_json::from_str(json.trim_start_matches('\u{feff}')).unwrap_or_else(|e| {
            // Kept aside, because the next row would write over it.
            tracing::warn!("stats.json is unreadable: {e}");
            if let Err(e) = std::fs::rename(&self.path, self.path.with_extension("json.bad")) {
                tracing::warn!("could not keep the unreadable stats.json: {e}");
            }
            Rows::default()
        })
    }

    /// Adds one event. An event that is already there is left as it is.
    pub fn add(&self, event: &Value, kill: bool, activity: Option<&str>, silver: f64) {
        let id = text(&event["EventId"]);
        let Some(utc) = seven_digit_utc(event) else {
            return;
        };
        if id.is_empty() {
            return;
        }
        let _guard = crate::lock(&self.lock);
        let mut rows = self.load();
        if rows.0.iter().any(|(known, _)| *known == id) {
            return;
        }
        let (killer, victim) = (&event["Killer"], &event["Victim"]);
        let (me, foe) = if kill {
            (killer, victim)
        } else {
            (victim, killer)
        };
        let attackers = num(&event["numberOfParticipants"]).trunc().max(1.0);
        let group = (num(&event["groupMemberCount"]).trunc() - 1.0).max(0.0);
        let row = Row {
            utc,
            kill,
            mine: item_name(&main_hand(me)),
            my_ip: num(&me["AverageItemPower"]).round_ties_even(),
            foe: item_name(&main_hand(foe)),
            foe_ip: num(&foe["AverageItemPower"]).round_ties_even(),
            foe_name: text(&foe["Name"]),
            size: attackers + group,
            activity: activity.map(str::to_string),
            silver: silver.round_ties_even(),
        };
        rows.0.push((id, row));
        let saved = serde_json::to_vec(&rows)
            .map_err(|e| e.to_string())
            .and_then(|json| atomic_write_bytes(&self.path, &json).map_err(|e| e.to_string()));
        if let Err(e) = saved {
            tracing::warn!("could not save stats: {e}");
        }
    }

    pub fn summary(&self) -> StatsSummary {
        let mut rows: Vec<Row> = {
            let _guard = crate::lock(&self.lock);
            self.load().0.into_iter().map(|(_, row)| row).collect()
        };
        rows.sort_by(|a, b| a.utc.cmp(&b.utc));
        summarize(&rows)
    }
}

/// Groups in the order their first row appears. Rows without a key are left out.
fn group<'a, K: PartialEq>(
    rows: impl Iterator<Item = &'a Row>,
    key: impl Fn(&Row) -> Option<K>,
) -> Vec<(K, Vec<&'a Row>)> {
    let mut groups: Vec<(K, Vec<&Row>)> = Vec::new();
    for row in rows {
        let Some(key) = key(row) else { continue };
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, members)) => members.push(row),
            None => groups.push((key, vec![row])),
        }
    }
    groups
}

fn tally(label: &str, rows: &[&Row]) -> Tally {
    let kills = rows.iter().filter(|r| r.kill).count();
    Tally {
        label: label.to_string(),
        kills,
        deaths: rows.len() - kills,
    }
}

/// Groups with fixed labels, shown in the order of the labels.
fn buckets(rows: &[Row], labels: &[&str], of: impl Fn(&Row) -> Option<usize>) -> Vec<Tally> {
    let mut groups = group(rows.iter(), of);
    groups.sort_by_key(|(bucket, _)| *bucket);
    groups
        .iter()
        .map(|(bucket, members)| tally(labels[*bucket], members))
        .collect()
}

fn tallies(rows: &[Row], key: impl Fn(&Row) -> Option<String>) -> Vec<Tally> {
    group(rows.iter(), key)
        .iter()
        .map(|(label, members)| tally(label, members))
        .collect()
}

/// The weapon in `T8.3 Bloodletter`, whatever its tier: what matters is what it does.
fn weapon(name: &str) -> Option<String> {
    let bare = match name.split_once(' ') {
        Some((tier, rest)) if tier.starts_with('T') && tier.contains('.') => rest,
        _ => name,
    };
    (!bare.is_empty() && bare != "-").then(|| known_as(bare))
}

fn summarize(rows: &[Row]) -> StatsSummary {
    let kills = rows.iter().filter(|r| r.kill).count();

    let mut by_foe_weapon = tallies(rows, |r| weapon(&r.foe));
    by_foe_weapon.sort_by(|a, b| b.deaths.cmp(&a.deaths).then(a.kills.cmp(&b.kills)));
    by_foe_weapon.truncate(10);

    let gear_labels = [
        "They had 100+ more item power",
        "Within 100 item power",
        "You had 100+ more item power",
    ];
    let by_gear = buckets(rows, &gear_labels, |r| {
        let diff = r.my_ip - r.foe_ip;
        (r.my_ip > 0.0 && r.foe_ip > 0.0).then_some(if diff <= -100.0 {
            0
        } else if diff >= 100.0 {
            2
        } else {
            1
        })
    });
    let size_labels = [
        "1v1 and duos",
        "Small groups (3-5)",
        "Medium fights (6-20)",
        "Big fights (20+)",
    ];
    let by_size = buckets(rows, &size_labels, |r| {
        Some(match r.size {
            n if n <= 2.0 => 0,
            n if n <= 5.0 => 1,
            n if n <= 20.0 => 2,
            _ => 3,
        })
    });

    let deaths = rows.iter().filter(|r| !r.kill);
    let mut repeat_killers: Vec<RepeatKiller> = group(deaths, |r| {
        (!r.foe_name.is_empty()).then(|| r.foe_name.clone())
    })
    .into_iter()
    .filter(|(_, members)| members.len() >= 2)
    .map(|(label, members)| RepeatKiller {
        label,
        deaths: members.len(),
        weapon: members
            .last()
            .map_or_else(String::new, |r| weapon(&r.foe).unwrap_or_default()),
    })
    .collect();
    repeat_killers.sort_by_key(|k| std::cmp::Reverse(k.deaths));
    repeat_killers.truncate(8);

    let mut by_build = tallies(rows, |r| weapon(&r.mine));
    by_build.sort_by_key(|t| std::cmp::Reverse(t.kills + t.deaths));
    by_build.truncate(10);

    let by_activity = tallies(rows, |r| {
        let key = r.activity.as_deref().filter(|a| !a.is_empty());
        key.map(|a| crate::activity::name(a).to_string())
    });

    let total_silver = |kill: bool| -> f64 {
        rows.iter()
            .filter(|r| r.kill == kill)
            .map(|r| r.silver)
            .sum()
    };
    let (lost, destroyed) = (total_silver(false), total_silver(true));
    StatsSummary {
        total: rows.len(),
        kills,
        deaths: rows.len() - kills,
        since: rows.first().map(|r| r.utc.clone()),
        by_foe_weapon,
        by_gear,
        by_size,
        repeat_killers,
        by_build,
        by_activity,
        silver: (lost + destroyed > 0.0).then_some(SilverTotals { lost, destroyed }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::golden_events;

    #[test]
    fn writes_and_sums_up_like_version_4() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("stats.json");
        let stats = Stats::new(path.clone());
        for (i, (kill, event)) in golden_events().iter().enumerate() {
            let activity = match (i < 5, *kill) {
                (true, _) => Some("hellgate"),
                (false, true) => Some("weird"),
                _ => None,
            };
            let silver = if i < 5 { 1_234_567.5 } else { 0.0 };
            stats.add(event, *kill, activity, silver);
            stats.add(event, *kill, None, 1.0);
        }
        let file = std::fs::read_to_string(&path).expect("stats.json");
        assert!(file.starts_with(
            r#"{"1":{"utc":"2026-12-13T02:00:10.0000000Z","kill":true,"mine":"T8.3 Claymore","myIp":1420,"foe":"T7.0 Broadsword","foeIp":1400,"foeName":"Solo","size":1,"activity":"hellgate","silver":1234568},"2":"#
        ), "{file}");
        assert!(file.ends_with(
            r#""13":{"utc":"2026-12-13T02:08:20.0000000Z","kill":false,"mine":"T8.3 Claymore","myIp":1420,"foe":"T8.0 Bow","foeIp":1400,"foeName":"Three","size":3,"activity":null,"silver":0}}"#
        ), "{file}");

        let expected = r#"{"total":14,"kills":9,"deaths":5,"since":"2026-12-13T02:00:10.0000000Z","byFoeWeapon":[{"label":"Bow","kills":0,"deaths":5},{"label":"Broadsword","kills":8,"deaths":0}],"byGear":[{"label":"They had 100+ more item power","kills":1,"deaths":1},{"label":"Within 100 item power","kills":8,"deaths":4}],"bySize":[{"label":"1v1 and duos","kills":3,"deaths":2},{"label":"Small groups (3-5)","kills":3,"deaths":2},{"label":"Medium fights (6-20)","kills":2,"deaths":1},{"label":"Big fights (20+)","kills":1,"deaths":0}],"repeatKillers":[],"byBuild":[{"label":"Claymore","kills":9,"deaths":5}],"byActivity":[{"label":"Hellgates","kills":5,"deaths":0},{"label":"weird","kills":4,"deaths":0}],"silver":{"lost":0.0,"destroyed":6172840.0}}"#;
        let summary = serde_json::to_string(&stats.summary()).expect("json");
        assert_eq!(summary, expected);
    }

    #[test]
    fn keeps_an_unreadable_file_aside_and_names_repeat_killers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("stats.json");
        std::fs::write(&path, "{ broken").expect("file");
        let stats = Stats::new(path.clone());
        assert_eq!(stats.summary().total, 0);
        assert!(path.with_extension("json.bad").exists());

        let old = r#"{"1":{"utc":"b","kill":false,"foe":"T8.0 Rapier Morgana","foeName":"Al","activity":null},
                      "2":{"utc":"a","kill":false,"foe":"T4.0 Broadsword","foeName":"Al","myIp":1.5e3}}"#;
        std::fs::write(&path, old).expect("file");
        let killers = stats.summary().repeat_killers;
        assert_eq!(
            (killers[0].deaths, killers[0].weapon.as_str()),
            (2, "Bloodletter")
        );
    }
}
