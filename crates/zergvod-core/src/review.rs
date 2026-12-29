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

impl Peaks {
    /// `levels` are loudness values (RMS, 0 to 1) at an even distance over the whole recording. `None`
    /// if there is nothing to show.
    pub fn from_levels(levels: &[f32], duration_secs: f64, source: &str) -> Option<Self> {
        const BARS: usize = 160;
        /// Two spikes closer than this are one engage.
        const SPIKE_GAP_SECS: f64 = 12.0;
        const MAX_SPIKES: usize = 12;
        if levels.is_empty() || duration_secs < 2.0 {
            return None;
        }
        let count = BARS.min(levels.len());
        let mut bars: Vec<f64> = (0..count)
            .map(|i| {
                let part = &levels[i * levels.len() / count..(i + 1) * levels.len() / count];
                let power: f64 = part.iter().map(|&l| f64::from(l) * f64::from(l)).sum();
                (power / part.len() as f64).sqrt()
            })
            .collect();
        let loudest = bars.iter().copied().fold(1e-6, f64::max);
        for bar in &mut bars {
            *bar = (*bar / loudest * 1_000.0).round() / 1_000.0;
        }

        let mut spikes: Vec<Spike> = Vec::new();
        if loudest > 0.015 {
            let mut sorted = bars.clone();
            sorted.sort_by(f64::total_cmp);
            let threshold = (sorted[count / 2].max(0.08) * 1.65).clamp(0.68, 0.92);
            let is_top = |i: &usize| {
                bars[*i] >= threshold && bars[*i] >= bars[i - 1] && bars[*i] >= bars[i + 1]
            };
            let mut tops: Vec<usize> = (1..count.saturating_sub(1)).filter(is_top).collect();
            tops.sort_by(|a, b| bars[*b].total_cmp(&bars[*a]));
            for i in tops {
                let t = (i as f64 + 0.5) * duration_secs / count as f64;
                let near = |s: &Spike| (s.t - t).abs() < SPIKE_GAP_SECS;
                if spikes.len() < MAX_SPIKES && !spikes.iter().any(near) {
                    spikes.push(Spike {
                        t: (t * 10.0).round() / 10.0,
                        v: bars[i] as f32,
                    });
                }
            }
            spikes.sort_by(|a, b| a.t.total_cmp(&b.t));
        }
        Some(Self {
            source: source.to_string(),
            bars: bars.into_iter().map(|bar| bar as f32).collect(),
            spikes,
        })
    }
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

impl Fight {
    /// `Kill: Solo (12,345 fame)` or `Death: by Gank +5`.
    pub fn title(&self) -> String {
        if !self.kill {
            let who = self.who.strip_prefix("Killed ").unwrap_or(&self.who);
            return format!("Death: {who}");
        }
        let last = self.sub.rsplit(" \u{b7} ").next().unwrap_or_default();
        let fame = last.strip_suffix(" fame");
        match fame.filter(|n| n.chars().all(|c| c.is_ascii_digit() || c == ',')) {
            Some(n) => format!("Kill: {} ({n} fame)", self.who),
            None => format!("Kill: {}", self.who),
        }
    }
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

    #[test]
    fn loud_calls_become_engage_spikes() {
        // One minute at 10 values per second, with two bursts.
        let mut levels = vec![0.027_f32; 600];
        levels[145..155].fill(0.85);
        levels[445..455].fill(0.79);
        let peaks = Peaks::from_levels(&levels, 60.0, "Discord").expect("has sound");
        assert_eq!((peaks.bars.len(), peaks.source.as_str()), (160, "Discord"));
        assert_eq!(peaks.bars.iter().copied().fold(0.0, f32::max), 1.0);
        let at: Vec<f64> = peaks.spikes.iter().map(|s| s.t).collect();
        assert_eq!(at.len(), 2, "{at:?}");
        assert!((at[0] - 15.0).abs() < 1.5 && (at[1] - 45.0).abs() < 1.5);

        let quiet = Peaks::from_levels(&[0.001; 600], 60.0, "Mic").expect("bars");
        assert!(quiet.spikes.is_empty());
        assert!(Peaks::from_levels(&[], 60.0, "Mic").is_none());
    }
}
