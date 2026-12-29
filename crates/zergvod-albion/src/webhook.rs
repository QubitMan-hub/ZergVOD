//! The card ZergVOD posts to a Discord channel. The webhook address is a password: it is never
//! logged.

use serde::Serialize;
use serde_json::Value;

use crate::api::{main_hand, num, seven_digit_utc, text};
use crate::format::{icon_url, item_name, number, silver};

/// Discord takes no larger files.
pub(crate) const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;

pub(crate) const TEST_PAYLOAD: &str = r#"{"username":"ZergVOD","content":"ZergVOD is connected. Kill and death cards will show up here."}"#;

/// Whether `url` is a Discord webhook.
pub fn valid_url(url: &str) -> bool {
    const HOSTS: [&str; 4] = [
        "discord.com",
        "discordapp.com",
        "ptb.discord.com",
        "canary.discord.com",
    ];
    let parts = url
        .trim()
        .strip_prefix("https://")
        .and_then(|rest| rest.split_once("/api/webhooks/"));
    let Some((host, rest)) = parts else {
        return false;
    };
    let Some((id, token)) = rest.split_once('/') else {
        return false;
    };
    HOSTS.contains(&host)
        && !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_digit())
        && !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[derive(Serialize)]
struct Field {
    name: &'static str,
    value: String,
    inline: bool,
}

#[derive(Serialize)]
struct Footer {
    text: &'static str,
}

#[derive(Serialize)]
struct Thumbnail {
    url: String,
}

#[derive(Serialize)]
struct Embed {
    title: String,
    url: String,
    color: u32,
    timestamp: String,
    fields: Vec<Field>,
    footer: Footer,
    #[serde(skip_serializing_if = "Option::is_none")]
    thumbnail: Option<Thumbnail>,
}

#[derive(Serialize)]
struct Card {
    username: &'static str,
    embeds: [Embed; 1],
}

fn line(player: &Value) -> String {
    let guild = text(&player["GuildName"]);
    let guild = if guild.is_empty() {
        guild
    } else {
        format!(" [{guild}]")
    };
    format!(
        "{}{guild}\n{} \u{b7} {} IP",
        text(&player["Name"]),
        item_name(&main_hand(player)),
        num(&player["AverageItemPower"]).round_ties_even()
    )
}

pub(crate) fn payload(event: &Value, kill: bool, value: f64) -> Result<String, serde_json::Error> {
    let (killer, victim) = (&event["Killer"], &event["Victim"]);
    let field = |name, value, inline| Field {
        name,
        value,
        inline,
    };
    let mut fields = vec![
        field("Killer", line(killer), true),
        field("Victim", line(victim), true),
        field("Fame", number(num(&event["TotalVictimKillFame"])), true),
    ];
    if value > 0.0 {
        let worth = format!("{} silver (Albion Data Project prices)", silver(value));
        fields.push(field("Gear value", worth, false));
    }
    let name = text(&victim["Name"]);
    let weapon = main_hand(victim);
    let embed = Embed {
        title: if kill {
            format!("Kill: {name}")
        } else {
            format!("Death: {name} killed by {}", text(&killer["Name"]))
        },
        url: format!(
            "https://albiononline.com/killboard/kill/{}",
            text(&event["EventId"])
        ),
        color: if kill { 0x003F_B950 } else { 0x00E5_534B },
        timestamp: seven_digit_utc(event).unwrap_or_default(),
        fields,
        footer: Footer {
            text: "ZergVOD \u{b7} data from the public Albion killboard",
        },
        thumbnail: (!weapon.is_empty()).then(|| Thumbnail {
            url: icon_url(&weapon, 128),
        }),
    };
    serde_json::to_string(&Card {
        username: "ZergVOD",
        embeds: [embed],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_only_discord_webhooks() {
        for good in [
            "https://discord.com/api/webhooks/123456789/abc_DEF-123",
            "https://ptb.discord.com/api/webhooks/123/a-b_c",
            "https://canary.discord.com/api/webhooks/1/a",
            "https://discordapp.com/api/webhooks/1/a",
            "https://discord.com/api/webhooks/1/a\n",
        ] {
            assert!(valid_url(good), "{good}");
        }
        for bad in [
            "https://example.com/api/webhooks/1/a",
            "http://discord.com/api/webhooks/1/a",
            "https://discord.com/api/webhooks/1/a/",
            "https://discord.com/api/webhooks/1/a?wait=true",
            "https://discord.com/api/v10/webhooks/1/a",
            "null",
        ] {
            assert!(!valid_url(bad), "{bad}");
        }
    }

    #[test]
    fn card_is_what_version_4_posted() {
        let event = json!({
            "EventId": 123, "TimeStamp": "2026-12-13T02:58:34.123456789Z",
            "TotalVictimKillFame": 123456,
            "Killer": {"Name": "QubitMan", "GuildName": "VERMIN", "AverageItemPower": 1420.4,
                "Equipment": {"MainHand": {"Type": "T8_2H_CLAYMORE@3"}}},
            "Victim": {"Name": "Someone", "AverageItemPower": 1300,
                "Equipment": {"MainHand": {"Type": "T8_2H_BOW@1"}}}
        });
        assert_eq!(
            payload(&event, true, 1_234_567.0).expect("json"),
            r#"{"username":"ZergVOD","embeds":[{"title":"Kill: Someone","url":"https://albiononline.com/killboard/kill/123","color":4176208,"timestamp":"2026-12-13T02:58:34.1234567Z","fields":[{"name":"Killer","value":"QubitMan [VERMIN]\nT8.3 Claymore · 1420 IP","inline":true},{"name":"Victim","value":"Someone\nT8.1 Bow · 1300 IP","inline":true},{"name":"Fame","value":"123,456","inline":true},{"name":"Gear value","value":"1.2M silver (Albion Data Project prices)","inline":false}],"footer":{"text":"ZergVOD · data from the public Albion killboard"},"thumbnail":{"url":"https://render.albiononline.com/v1/item/T8_2H_BOW%401.png?size=128"}}]}"#
        );
        let death = payload(&event, false, 0.0).expect("json");
        assert!(death.contains(r#""title":"Death: Someone killed by QubitMan""#));
        assert!(death.contains(r#""color":15029067"#) && !death.contains("Gear value"));
    }
}
