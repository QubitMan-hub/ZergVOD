//! Official battle reports of the player's guild that overlap a recording.

use serde_json::Value;
use zergvod_core::{AlbionServer, Battle, BattleDeath, BattleSide};

use crate::api::{event_ms, gameinfo, get_json, list, main_hand, num, text, Fetch};
use crate::format::{item_name, url_encode};

fn tenth(seconds: f64) -> f64 {
    (seconds * 10.0).round_ties_even() / 10.0
}

/// The largest `count` sides by kills. `mine` marks the player's guild.
fn sides(value: &Value, count: usize, mine: Option<&str>) -> Vec<BattleSide> {
    let mut sides: Vec<BattleSide> = value
        .as_object()
        .into_iter()
        .flat_map(|sides| sides.values())
        .map(|s| BattleSide {
            name: text(&s["name"]),
            alliance: mine.map_or_else(String::new, |_| text(&s["alliance"])),
            kills: num(&s["kills"]),
            deaths: num(&s["deaths"]),
            mine: mine.is_some_and(|id| text(&s["id"]) == id),
        })
        .collect();
    sides.sort_by(|a, b| b.kills.total_cmp(&a.kills));
    sides.truncate(count);
    sides
}

/// Deaths of the guild in one battle, from at most 200 events.
fn guild_deaths(
    fetch: &dyn Fetch,
    server: AlbionServer,
    battle: &str,
    guild: &str,
    start_ms: i64,
) -> Result<Vec<BattleDeath>, String> {
    let mut deaths = Vec::new();
    for offset in (0..200).step_by(50) {
        let url = format!(
            "{}/events/battle/{}?offset={offset}&limit=50",
            gameinfo(server),
            url_encode(battle, b"")
        );
        let answer = get_json(fetch, &url)?;
        let events = list(&answer);
        for event in events {
            let victim = &event["Victim"];
            if text(&victim["GuildId"]) != guild {
                continue;
            }
            let Some(at) = event_ms(event) else { continue };
            deaths.push(BattleDeath {
                t: tenth((at - start_ms) as f64 / 1_000.0),
                name: text(&victim["Name"]),
                by: text(&event["Killer"]["Name"]),
                by_guild: text(&event["Killer"]["GuildName"]),
                weapon: item_name(&main_hand(victim)),
                event_id: text(&event["EventId"]),
            });
        }
        if events.len() < 50 {
            break;
        }
    }
    deaths.sort_by(|a, b| a.t.total_cmp(&b.t));
    Ok(deaths)
}

/// Empty if the player has no guild.
pub(crate) fn collect(
    fetch: &dyn Fetch,
    server: AlbionServer,
    player_id: &str,
    start_ms: i64,
    duration_secs: f64,
) -> Result<Vec<Battle>, String> {
    let url = format!(
        "{}/players/{}",
        gameinfo(server),
        url_encode(player_id, b"")
    );
    let guild = text(&get_json(fetch, &url)?["GuildId"]);
    if guild.is_empty() {
        tracing::info!("battles: no guild");
        return Ok(Vec::new());
    }
    let url = format!(
        "{}/battles?range=week&offset=0&limit=20&sort=recent&guildId={}",
        gameinfo(server),
        url_encode(&guild, b"")
    );
    let end_ms = start_ms + (duration_secs * 1_000.0) as i64;
    let at = |v: &Value| zergvod_core::time::parse_iso_utc(&text(v));
    let mut battles = Vec::new();
    for b in list(&get_json(fetch, &url)?) {
        let (Some(from), Some(to)) = (at(&b["startTime"]), at(&b["endTime"])) else {
            continue;
        };
        if to < start_ms || from > end_ms {
            continue;
        }
        let id = text(&b["id"]);
        battles.push(Battle {
            t: tenth((from - start_ms) as f64 / 1_000.0),
            end: tenth((to - start_ms) as f64 / 1_000.0),
            kills: num(&b["totalKills"]),
            fame: num(&b["totalFame"]),
            players: b["players"].as_object().map_or(0, |p| p.len() as u32),
            guilds: sides(&b["guilds"], 8, Some(&guild)),
            alliances: sides(&b["alliances"], 6, None),
            deaths: guild_deaths(fetch, server, &id, &guild, start_ms)?,
            id,
        });
    }
    Ok(battles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::FakeFetch;
    use serde_json::json;

    #[test]
    fn keeps_overlapping_battles_and_guild_deaths() {
        let start = 1_799_978_400_000;
        let iso = |offset: i64| zergvod_core::time::iso_utc(start + offset * 1_000);
        let battle = |id: u32, from: i64, to: i64| {
            json!({"id": id, "startTime": iso(from), "endTime": iso(to), "totalKills": 40,
                "totalFame": 5000, "players": {"a": {}, "b": {}},
                "guilds": {"g1": {"id": "G", "name": "Us", "alliance": "A", "kills": 3, "deaths": 1},
                           "g2": {"id": "H", "name": "Them", "kills": 9, "deaths": 2}},
                "alliances": {"x": {"name": "A", "kills": 3, "deaths": 1}}})
        };
        let death = |id: u32, guild: &str, at: i64| {
            json!({"EventId": id, "TimeStamp": iso(at), "Killer": {"Name": "Y", "GuildName": "Them"},
                "Victim": {"Name": "X", "GuildId": guild}})
        };
        let fetch = FakeFetch::default()
            .answer("/players/P", &json!({"GuildId": "G"}))
            .answer(
                "/battles?",
                &json!([
                    battle(9, -12, 300),
                    battle(8, -900, -1),
                    battle(7, 601, 700)
                ]),
            )
            .answer(
                "/events/battle/9",
                &json!([death(2, "G", 20), death(3, "H", 5), death(1, "G", 10)]),
            );
        let found = collect(&fetch, AlbionServer::Asia, "P", start, 600.0).expect("battles");
        assert_eq!(found.len(), 1);
        let b = &found[0];
        assert_eq!(
            (b.id.as_str(), b.t, b.end, b.players),
            ("9", -12.0, 300.0, 2)
        );
        assert_eq!(
            (b.guilds[0].name.as_str(), b.guilds[1].mine),
            ("Them", true)
        );
        let deaths: Vec<&str> = b.deaths.iter().map(|d| d.event_id.as_str()).collect();
        assert_eq!(deaths, ["1", "2"]);
        assert_eq!(b.deaths[0].weapon, "-");
    }
}
