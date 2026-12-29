//! What ZergVOD knows about the fights in a recording. The field names are those ZergVOD 4 wrote to
//! `review.json`, `battles.json` and `session.json`, so old files read into the same types.

use serde::{Deserialize, Deserializer, Serialize};

/// Old files write `null` where text or a list is missing.
fn or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// One stretch of someone talking: start and end in seconds, and who (`Discord`, `TeamSpeak` or
/// `You`). Levels only, never words.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TalkSpan(pub f64, pub f64, pub String);

/// A moment in the video with a title.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Chapter {
    pub t: f64,
    #[serde(deserialize_with = "or_default")]
    pub title: String,
}

/// Loudness over the whole recording for the timeline, with the moments a caller got loud.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Peaks {
    /// Name of the audio track that was measured.
    #[serde(deserialize_with = "or_default")]
    pub source: String,
    /// 0 to 1, evenly spread over the recording.
    pub bars: Vec<f32>,
    pub spikes: Vec<Spike>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Spike {
    pub t: f64,
    pub v: f32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Review {
    #[serde(deserialize_with = "or_default")]
    pub player: String,
    #[serde(deserialize_with = "or_default")]
    pub server: String,
    #[serde(deserialize_with = "or_default")]
    pub start_utc: String,
    pub duration: f64,
    pub kills: u32,
    pub deaths: u32,
    pub fame_won: f64,
    pub fame_lost: f64,
    /// Market value of the gear in silver, if prices are on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub silver_won: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub silver_lost: Option<f64>,
    #[serde(deserialize_with = "or_default")]
    pub takeaways: Vec<String>,
    #[serde(deserialize_with = "or_default")]
    pub fights: Vec<Fight>,
    #[serde(deserialize_with = "or_default")]
    pub markers: Vec<ReviewMarker>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewMarker {
    pub t: f64,
    #[serde(deserialize_with = "or_default")]
    pub label: String,
}

/// One kill or death of the player.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Fight {
    /// Seconds from the start of the video.
    pub t: f64,
    pub kill: bool,
    /// The victim, or `Killed by <name>`.
    #[serde(deserialize_with = "or_default")]
    pub who: String,
    #[serde(deserialize_with = "or_default")]
    pub sub: String,
    #[serde(deserialize_with = "or_default")]
    pub verdict: String,
    #[serde(deserialize_with = "or_default")]
    pub notes: Vec<String>,
    /// File names in the review folder.
    pub clip: Option<String>,
    pub thumb: Option<String>,
    #[serde(deserialize_with = "or_default")]
    pub me: Fighter,
    #[serde(deserialize_with = "or_default")]
    pub them: Fighter,
    #[serde(deserialize_with = "or_default")]
    pub event_id: String,
    /// How many players took part.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub participants: Option<u32>,
    /// Market value of the victim's gear in silver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub silver: Option<f64>,
    #[serde(deserialize_with = "or_default")]
    pub comms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Fighter {
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    #[serde(deserialize_with = "or_default")]
    pub weapon: String,
    /// Item type of the main hand, for its picture.
    #[serde(deserialize_with = "or_default")]
    pub icon: String,
    pub ip: f64,
    /// Item types of everything worn, main hand first.
    #[serde(deserialize_with = "or_default", skip_serializing_if = "Vec::is_empty")]
    pub gear: Vec<String>,
}

/// An official battle report that overlaps the recording.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Battle {
    #[serde(deserialize_with = "or_default")]
    pub id: String,
    /// Seconds from the start of the video. A battle may begin before it.
    pub t: f64,
    pub end: f64,
    pub kills: f64,
    pub fame: f64,
    pub players: u32,
    #[serde(deserialize_with = "or_default")]
    pub guilds: Vec<BattleSide>,
    #[serde(deserialize_with = "or_default")]
    pub alliances: Vec<BattleSide>,
    #[serde(deserialize_with = "or_default")]
    pub deaths: Vec<BattleDeath>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BattleSide {
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    #[serde(
        deserialize_with = "or_default",
        skip_serializing_if = "String::is_empty"
    )]
    pub alliance: String,
    pub kills: f64,
    pub deaths: f64,
    pub mine: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BattleDeath {
    pub t: f64,
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    #[serde(deserialize_with = "or_default")]
    pub by: String,
    #[serde(deserialize_with = "or_default")]
    pub by_guild: String,
    #[serde(deserialize_with = "or_default")]
    pub weapon: String,
    #[serde(deserialize_with = "or_default")]
    pub event_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_version_4_wrote() {
        let review: Review = serde_json::from_str(
            r#"{"player":"QubitMan","server":"asia","startUtc":"2026-12-14T09:53:23.4022015Z",
                "duration":12.6,"fameWon":12345,"fameLost":0,"kills":1,"deaths":0,
                "takeaways":["Best kill: Bob"],"markers":[{"t":7.2,"label":"Marker 1"}],
                "fights":[{"t":5.5,"kill":true,"who":"Bob","sub":"Gank \u00b7 1 fame","verdict":null,
                "notes":null,"clip":"01_kill.mp4","thumb":null,"me":null,
                "them":{"name":"Bob","weapon":"T8.3 Claymore","icon":"T8_2H_CLAYMORE@3","ip":1450},
                "eventId":"123","comms":[]}]}"#,
        )
        .expect("old review");
        assert_eq!(review.kills, 1);
        assert_eq!(review.fights[0].them.weapon, "T8.3 Claymore");
        assert_eq!(review.fights[0].event_id, "123");
        assert!(review.fights[0].verdict.is_empty());

        let battles: Vec<Battle> = serde_json::from_str(
            r#"[{"id":"9","t":-12.5,"end":300.1,"kills":40,"fame":5e6,"players":120,
                "guilds":[{"name":"Us","alliance":"A","kills":30,"deaths":10,"mine":true}],
                "alliances":[{"name":"A","kills":30,"deaths":10}],
                "deaths":[{"t":10,"name":"X","by":"Y","byGuild":"Them","weapon":"-","eventId":"7"}]}]"#,
        )
        .expect("old battles");
        assert!(battles[0].guilds[0].mine);
        assert_eq!(battles[0].deaths[0].by_guild, "Them");
        let talk: Vec<TalkSpan> = serde_json::from_str(r#"[[1.2,3.4,"You"]]"#).expect("talk");
        assert_eq!(talk[0], TalkSpan(1.2, 3.4, "You".into()));
    }
}
