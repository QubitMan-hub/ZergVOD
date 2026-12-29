//! Recorded answers instead of the network, and the fights ZergVOD 4 was checked against.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use zergvod_core::time::iso_utc;
use zergvod_core::{AlbionServer, HttpResponse, NetError, Review};

use crate::analyzer::{build, Session};
use crate::api::Fetch;
use crate::KillEvent;

/// 2026-12-13 02:00:00 UTC
pub const GOLDEN_START_MS: i64 = 1797127200000;

#[derive(Clone, Default)]
pub struct FakeFetch {
    answers: Vec<(&'static str, String)>,
    requests: Arc<Mutex<Vec<String>>>,
    files: Arc<Mutex<Vec<Option<PathBuf>>>>,
}

impl FakeFetch {
    /// Every address holding `part` gets `body`. Others get 404.
    pub fn answer(mut self, part: &'static str, body: &Value) -> Self {
        self.answers.push((part, body.to_string()));
        self
    }

    pub fn requests(&self) -> Vec<String> {
        crate::lock(&self.requests).clone()
    }

    pub fn files(&self) -> Vec<Option<PathBuf>> {
        crate::lock(&self.files).clone()
    }
}

impl Fetch for FakeFetch {
    fn get(&self, url: &str) -> Result<HttpResponse, NetError> {
        crate::lock(&self.requests).push(url.to_string());
        let found = self.answers.iter().find(|(part, _)| url.contains(part));
        Ok(HttpResponse {
            status: if found.is_some() { 200 } else { 404 },
            body: found.map_or_else(Vec::new, |(_, body)| body.clone().into_bytes()),
        })
    }

    fn post(
        &self,
        url: &str,
        _payload_json: &str,
        file: Option<&Path>,
    ) -> Result<HttpResponse, NetError> {
        crate::lock(&self.files).push(file.map(Path::to_path_buf));
        self.get(url)
    }

    fn pause(&self, _wait: Duration) {}
}

fn player(name: &str, weapon: &str, ip: f64) -> Value {
    let mut equipment = json!({});
    if !weapon.is_empty() {
        equipment["MainHand"] = json!({ "Type": weapon });
    }
    json!({"Name": name, "GuildName": format!("GUILD{name}"), "AverageItemPower": ip,
        "Equipment": equipment})
}

fn me(ip: f64) -> Value {
    json!({"Id": "ME", "Name": "QubitMan", "GuildName": "VERMIN", "AllianceName": "ZORN",
        "AverageItemPower": ip, "Equipment": {"MainHand": {"Type": "T8_2H_CLAYMORE@3"}}})
}

fn mine(damage: u32) -> Value {
    json!({"Id": "ME", "Name": "QubitMan", "DamageDone": damage})
}

fn other(name: &str, damage: u32) -> Value {
    json!({"Id": name, "Name": name, "DamageDone": damage})
}

struct Fight {
    id: u32,
    at: i64,
    attackers: u32,
    group: u32,
    fame: u32,
    area: &'static str,
    participants: Vec<Value>,
}

fn event(fight: Fight, killer: Value, victim: Value) -> Value {
    json!({"EventId": fight.id, "TimeStamp": iso_utc(GOLDEN_START_MS + fight.at * 1_000),
        "numberOfParticipants": fight.attackers, "groupMemberCount": fight.group,
        "TotalVictimKillFame": fight.fame, "KillArea": fight.area,
        "Participants": fight.participants, "Killer": killer, "Victim": victim})
}

/// `(kill, event)` of the fights behind version 4's golden output.
pub fn golden_events() -> Vec<(bool, Value)> {
    let fight = |id, at, attackers, group, fame, area, participants| Fight {
        id,
        at,
        attackers,
        group,
        fame,
        area,
        participants,
    };
    let kill = |f: Fight, victim: Value| (true, event(f, me(1420.4), victim));
    let sword = |name: &str| player(name, "T7_MAIN_SWORD", 1400.0);
    let ally = |name: &str, weapon: &str| {
        let mut p = player(name, weapon, 1400.0);
        p["GuildName"] = json!("VERMIN");
        p["AllianceName"] = json!("ZORN");
        p
    };
    let healer = json!({"Id": "h", "Name": "Healy", "DamageDone": 100,
        "SupportHealingDone": 1234.5});
    let death = |f: Fight, name: &str, ip: f64| {
        (false, event(f, player(name, "T8_2H_BOW", ip), me(1420.4)))
    };
    let mut deficit = kill(
        fight(2, 20, 1, 1, 500, "OPEN_WORLD", vec![mine(3000)]),
        sword("Deficit"),
    );
    deficit.1["Killer"] = me(1200.0);
    vec![
        kill(
            fight(1, 10, 1, 1, 12345, "OPEN_WORLD", vec![mine(3000)]),
            sword("Solo"),
        ),
        deficit,
        kill(
            fight(
                3,
                30,
                3,
                5,
                1000,
                "MISTS",
                vec![mine(600), other("Ally", 400)],
            ),
            sword("Carry"),
        ),
        kill(
            fight(4, 40, 6, 20, 1000, "", vec![mine(300), other("Ally", 700)]),
            sword("Pick"),
        ),
        kill(
            fight(
                5,
                50,
                3,
                1,
                1000,
                "HELLGATE_PVE",
                vec![mine(100), other("Ally", 900)],
            ),
            sword("Mostly"),
        ),
        kill(
            fight(
                6,
                60,
                3,
                1,
                1000,
                "GVG_SEASON",
                vec![mine(300), other("Ally", 700)],
            ),
            sword("Team"),
        ),
        kill(
            fight(7, 70, 3, 1, 1000, "", vec![other("Ally", 700)]),
            sword("NoMe"),
        ),
        kill(
            fight(8, 80, 1, 1, 0, "", vec![mine(300)]),
            ally("Duelist", ""),
        ),
        kill(
            fight(81, 81, 15, 1, 10, "", vec![mine(300)]),
            ally("Duelist2", "T4_MAIN_SWORD"),
        ),
        death(
            fight(
                9,
                100,
                6,
                6,
                25000,
                "OPEN_WORLD",
                vec![other("Gank", 900), healer.clone()],
            ),
            "Gank",
            1500.0,
        ),
        death(
            fight(
                10,
                200,
                2,
                2,
                25000,
                "OPEN_WORLD",
                vec![other("Duo", 900), healer],
            ),
            "Duo",
            1450.0,
        ),
        death(
            fight(11, 300, 1, 1, 25000, "", vec![other("Geared", 900)]),
            "Geared",
            1600.0,
        ),
        death(fight(12, 400, 1, 1, 25000, "", vec![]), "Even", 1400.0),
        death(
            fight(
                13,
                500,
                3,
                1,
                0,
                "",
                vec![other("Three", 900), other("Gank", 100)],
            ),
            "Three",
            1400.0,
        ),
    ]
}

pub fn golden_review(start_ms: i64, gear_value: Option<&mut dyn FnMut(&Value) -> f64>) -> Review {
    let events: Vec<KillEvent> = golden_events()
        .into_iter()
        .map(|(kill, data)| KillEvent {
            id: crate::api::text(&data["EventId"]),
            kill,
            unix_ms: crate::api::event_ms(&data).unwrap_or_default(),
            data,
        })
        .collect();
    let session = Session {
        player: "QubitMan",
        server: AlbionServer::Asia,
        player_id: Some("ME"),
        start_ms,
        duration: 600.0,
        markers: &[],
        partial: None,
    };
    build(&session, &events, gear_value)
}
