//! The public Gameinfo killboard: hosts, requests and what is read from the answers.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;
use zergvod_core::time::{parse_iso_utc, utc_civil};
use zergvod_core::{AlbionServer, Attachment, HttpResponse, Limits, NetError};

use crate::format::url_encode;

/// The network, so that tests run on recorded answers.
pub trait Fetch: Send + Sync {
    fn get(&self, url: &str) -> Result<HttpResponse, NetError>;
    /// A `multipart/form-data` post in the form Discord takes.
    fn post(
        &self,
        url: &str,
        payload_json: &str,
        file: Option<&Path>,
    ) -> Result<HttpResponse, NetError>;
    /// The wait before a request is tried again.
    fn pause(&self, wait: Duration) {
        std::thread::sleep(wait);
    }
}

/// The system `curl`, at most one request started per second.
#[derive(Debug, Default)]
pub struct Curl {
    last: Mutex<Option<Instant>>,
}

const LIMITS: Limits = Limits {
    timeout: Duration::from_secs(60),
    max_bytes: 16 * 1024 * 1024,
};

impl Curl {
    fn wait_turn(&self) {
        let mut last = crate::lock(&self.last);
        if let Some(last) = *last {
            std::thread::sleep(Duration::from_secs(1).saturating_sub(last.elapsed()));
        }
        *last = Some(Instant::now());
    }
}

impl Fetch for Curl {
    fn get(&self, url: &str) -> Result<HttpResponse, NetError> {
        self.wait_turn();
        zergvod_core::https_get(url, LIMITS)
    }

    fn post(
        &self,
        url: &str,
        payload_json: &str,
        file: Option<&Path>,
    ) -> Result<HttpResponse, NetError> {
        self.wait_turn();
        let name = file
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy());
        let file = file
            .zip(name.as_deref())
            .map(|(path, file_name)| Attachment {
                path,
                file_name,
                content_type: "video/mp4",
            });
        zergvod_core::https_post_multipart(url, payload_json, file, LIMITS)
    }
}

pub(crate) fn get_json(fetch: &dyn Fetch, url: &str) -> Result<Value, String> {
    let response = fetch.get(url).map_err(|e| e.to_string())?;
    if !(200..300).contains(&response.status) {
        return Err(format!("HTTP {}", response.status));
    }
    serde_json::from_slice(&response.body).map_err(|e| format!("unreadable answer: {e}"))
}

pub(crate) fn gameinfo(server: AlbionServer) -> &'static str {
    match server {
        AlbionServer::Americas => "https://gameinfo.albiononline.com/api/gameinfo",
        AlbionServer::Europe => "https://gameinfo-ams.albiononline.com/api/gameinfo",
        AlbionServer::Asia => "https://gameinfo-sgp.albiononline.com/api/gameinfo",
    }
}

/// Text of a field, `""` if it is missing. Numbers become text.
pub(crate) fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// Number in a field, 0 if it is missing.
pub(crate) fn num(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

pub(crate) fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// Item type a player or victim holds, `""` if nothing.
pub(crate) fn main_hand(player: &Value) -> String {
    text(&player["Equipment"]["MainHand"]["Type"])
}

pub(crate) fn event_ms(event: &Value) -> Option<i64> {
    parse_iso_utc(&text(&event["TimeStamp"]))
}

/// `2026-12-13T02:58:34.1234567Z`, always seven decimals, as `stats.json` sorts by this text.
pub(crate) fn seven_digit_utc(event: &Value) -> Option<String> {
    let stamp = text(&event["TimeStamp"]);
    let t = utc_civil(parse_iso_utc(&stamp)?.div_euclid(1_000));
    let decimals: String = stamp.split_once('.').map_or("", |(_, rest)| rest).into();
    let digits: String = decimals
        .chars()
        .take_while(char::is_ascii_digit)
        .chain("0000000".chars())
        .take(7)
        .collect();
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{digits}Z",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    ))
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerInfo {
    pub id: String,
    pub name: String,
    pub guild: String,
    pub alliance: String,
    pub kill_fame: f64,
    pub death_fame: f64,
}

/// Names can repeat (deleted or renamed characters): the exact match with the most fame is the
/// active one.
pub(crate) fn find_player(
    fetch: &dyn Fetch,
    server: AlbionServer,
    name: &str,
) -> Result<Option<PlayerInfo>, String> {
    let url = format!("{}/search?q={}", gameinfo(server), url_encode(name, b""));
    let answer = get_json(fetch, &url)?;
    let wanted = name.to_lowercase();
    let mut best: Option<PlayerInfo> = None;
    for p in list(&answer["players"]) {
        if text(&p["Name"]).to_lowercase() != wanted {
            continue;
        }
        let found = PlayerInfo {
            id: text(&p["Id"]),
            name: text(&p["Name"]),
            guild: text(&p["GuildName"]),
            alliance: text(&p["AllianceName"]),
            kill_fame: num(&p["KillFame"]),
            death_fame: num(&p["DeathFame"]),
        };
        let fame = |p: &PlayerInfo| p.kill_fame + p.death_fame;
        if best.as_ref().is_none_or(|b| fame(&found) > fame(b)) {
            best = Some(found);
        }
    }
    Ok(best.filter(|p| !p.id.is_empty()))
}

/// The newest kills or deaths, tried three times.
pub(crate) fn player_events(
    fetch: &dyn Fetch,
    server: AlbionServer,
    id: &str,
    kind: &str,
) -> Result<Vec<Value>, String> {
    let url = format!(
        "{}/players/{}/{kind}",
        gameinfo(server),
        url_encode(id, b"")
    );
    let mut attempt = 1;
    loop {
        match get_json(fetch, &url) {
            Ok(Value::Array(events)) => return Ok(events),
            Ok(_) => return Ok(Vec::new()),
            Err(e) if attempt == 3 => return Err(e),
            Err(e) => {
                tracing::info!("killboard {kind} attempt {attempt}: {e}");
                fetch.pause(Duration::from_secs(3 * attempt));
                attempt += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn event_times() {
        let at = |stamp: &str| seven_digit_utc(&json!({ "TimeStamp": stamp }));
        for (stamp, expected) in [
            ("2026-12-13T02:58:34.1234567891Z", "02:58:34.1234567"),
            ("2026-12-13T02:58:34Z", "02:58:34.0000000"),
            ("2026-12-13T02:58:34.5Z", "02:58:34.5000000"),
            ("2026-12-13T02:58:34", "02:58:34.0000000"),
            ("2026-12-13T02:58:34+02:00", "00:58:34.0000000"),
        ] {
            assert_eq!(at(stamp), Some(format!("2026-12-13T{expected}Z")));
        }
        assert_eq!(at("garbage"), None);
        assert_eq!(event_ms(&json!({})), None);
    }

    #[test]
    fn items_and_fields() {
        let victim = json!({"Name": "Someone", "Equipment":
            {"MainHand": {"Type": "T8_2H_CLAYMORE@3"}, "Head": null}});
        assert_eq!(main_hand(&victim), "T8_2H_CLAYMORE@3");
        assert_eq!(text(&victim["Equipment"]["Head"]["Type"]), "");
        assert_eq!(text(&victim["Name"]), "Someone");
        assert_eq!(num(&json!("12.5")), 12.5);
    }
}
