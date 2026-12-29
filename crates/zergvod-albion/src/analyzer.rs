//! Killboard events to a review: the fights inside a recording, a verdict and notes for each, and
//! what to take away from them.

use serde_json::Value;
use zergvod_core::time::iso_utc;
use zergvod_core::{AlbionServer, Fight, Fighter, Review, ReviewMarker, TimelineMarker};

use crate::api::{list, main_hand, num, text};
use crate::format::{clock, item_name, number, percent, silver, title_case};
use crate::KillEvent;

/// A kill this many seconds outside the video still belongs to it: the clocks of the PC and the
/// server differ a little.
const EDGE_SECS: f64 = 5.0;

pub(crate) struct Session<'a> {
    pub player: &'a str,
    pub server: AlbionServer,
    pub player_id: Option<&'a str>,
    pub start_ms: i64,
    pub duration: f64,
    pub markers: &'a [TimelineMarker],
    /// Why fights may be missing.
    pub partial: Option<&'a str>,
}

/// A fight and what the summary needs to know about it.
struct Described<'a> {
    fight: Fight,
    event: &'a Value,
    fame: f64,
    attackers: u32,
    healed: bool,
    greed: bool,
}

/// `gear_value` is `None` while silver is off.
pub(crate) fn build(
    session: &Session<'_>,
    events: &[KillEvent],
    gear_value: Option<&mut dyn FnMut(&Value) -> f64>,
) -> Review {
    let mut inside: Vec<(f64, &KillEvent)> = events
        .iter()
        .filter_map(|e| {
            let offset = (e.unix_ms - session.start_ms) as f64 / 1_000.0;
            let fits = offset >= -EDGE_SECS && offset <= session.duration + EDGE_SECS;
            fits.then(|| (offset.clamp(0.0, session.duration.max(0.0)), e))
        })
        .collect();
    inside.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut fights: Vec<Described<'_>> = Vec::new();
    for (t, event) in inside {
        let described = describe(t, event, session.player_id, &fights);
        fights.push(described);
    }

    let (mut won, mut lost) = (None::<f64>, None::<f64>);
    if let Some(gear_value) = gear_value {
        for d in &mut fights {
            let value = gear_value(&d.event["Victim"]);
            if value <= 0.0 {
                continue;
            }
            let (what, total) = if d.fight.kill {
                ("Gear destroyed", &mut won)
            } else {
                ("Gear lost", &mut lost)
            };
            *total.get_or_insert(0.0) += value;
            d.fight.silver = Some(value);
            let note = format!("{what}: {} silver (market estimate)", silver(value));
            d.fight.notes.insert(0, note);
        }
    }
    let silver_line = (won.is_some() || lost.is_some()).then(|| {
        let (won, lost) = (won.unwrap_or(0.0), lost.unwrap_or(0.0));
        format!(
            "Silver: lost {}, destroyed {} (net {}{}). Prices from the Albion Data Project.",
            silver(lost),
            silver(won),
            if won >= lost { "+" } else { "" },
            silver(won - lost)
        )
    });

    let kills = fights.iter().filter(|d| d.fight.kill).count() as u32;
    let fame = |kill: bool| -> f64 {
        let of_kind = fights.iter().filter(|d| d.fight.kill == kill);
        of_kind.map(|d| d.fame).sum()
    };
    Review {
        player: session.player.to_string(),
        server: session.server.as_str().to_string(),
        start_utc: iso_utc(session.start_ms),
        duration: session.duration,
        kills,
        deaths: fights.len() as u32 - kills,
        fame_won: fame(true),
        fame_lost: fame(false),
        silver_won: won,
        silver_lost: lost,
        takeaways: takeaways(&fights, silver_line, session.partial),
        markers: markers(session.markers),
        fights: fights.into_iter().map(|d| d.fight).collect(),
    }
}

fn markers(markers: &[TimelineMarker]) -> Vec<ReviewMarker> {
    markers
        .iter()
        .enumerate()
        .map(|(i, m)| ReviewMarker {
            t: m.t_ms as f64 / 1_000.0,
            label: match m.label.as_deref().map(str::trim) {
                Some(label) if !label.is_empty() => label.to_string(),
                _ => format!("Marker {}", i + 1),
            },
        })
        .collect()
}

/// `Name [Guild / Alliance]`
fn who(player: &Value) -> String {
    let mut out = text(&player["Name"]);
    let (guild, alliance) = (text(&player["GuildName"]), text(&player["AllianceName"]));
    if !guild.is_empty() {
        out.push_str(&format!(" [{guild}"));
        if !alliance.is_empty() {
            out.push_str(&format!(" / {alliance}"));
        }
        out.push(']');
    }
    out
}

fn fighter(player: &Value) -> Fighter {
    const SLOTS: [&str; 10] = [
        "MainHand", "OffHand", "Head", "Armor", "Shoes", "Bag", "Cape", "Mount", "Potion", "Food",
    ];
    let icon = main_hand(player);
    Fighter {
        name: text(&player["Name"]),
        weapon: if icon.is_empty() {
            String::new()
        } else {
            item_name(&icon)
        },
        ip: num(&player["AverageItemPower"]),
        gear: SLOTS
            .iter()
            .map(|slot| text(&player["Equipment"][*slot]["Type"]))
            .filter(|item| !item.is_empty())
            .collect(),
        icon,
    }
}

fn area(event: &Value) -> String {
    let area = text(&event["KillArea"]);
    if area.is_empty() {
        return String::new();
    }
    let area = title_case(&area.replace('_', " "));
    format!(", {}", area.replace("Pve", "PvE").replace("Gvg", "GvG"))
}

fn fight_size(attackers: u32) -> String {
    match attackers {
        0 | 1 => "1v1".to_string(),
        2 | 3 => format!("small-scale ({attackers})"),
        4..=10 => format!("group fight ({attackers})"),
        _ => format!("ZvZ ({attackers})"),
    }
}

/// The participant who did the most damage, the first of equals.
fn top_damage(participants: &[Value]) -> Option<&Value> {
    let mut top: Option<&Value> = None;
    for p in participants {
        if top.is_none_or(|t| num(&p["DamageDone"]) > num(&t["DamageDone"])) {
            top = Some(p);
        }
    }
    top
}

fn describe<'a>(
    t: f64,
    event: &'a KillEvent,
    player_id: Option<&str>,
    earlier: &[Described<'_>],
) -> Described<'a> {
    let data = &event.data;
    let kill = event.kill;
    let (killer, victim) = (&data["Killer"], &data["Victim"]);
    let (me, them) = if kill {
        (killer, victim)
    } else {
        (victim, killer)
    };
    let attackers = num(&data["numberOfParticipants"]).max(0.0) as u32;
    let fame = num(&data["TotalVictimKillFame"]);

    let guild = text(&them["GuildName"]);
    let fame_text = if fame > 0.0 {
        format!("{} fame", number(fame))
    } else {
        String::new()
    };
    let sub: Vec<String> = [guild, fame_text]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    let mut fight = Fight {
        t,
        kill,
        who: if kill {
            text(&victim["Name"])
        } else if attackers > 1 {
            format!("Killed by {} +{}", text(&killer["Name"]), attackers - 1)
        } else {
            format!("Killed by {}", text(&killer["Name"]))
        },
        sub: sub.join(" \u{b7} "),
        me: fighter(me),
        them: fighter(them),
        event_id: event.id.clone(),
        participants: (attackers > 0).then_some(attackers),
        ..Fight::default()
    };

    let healed = list(&data["Participants"])
        .iter()
        .any(|p| num(&p["SupportHealingDone"]) > 0.0);
    let mut greed = false;
    if kill {
        kill_notes(&mut fight, data, player_id, attackers, fame);
    } else {
        death_notes(&mut fight, data, attackers, fame);
        let recent = earlier
            .iter()
            .rev()
            .find(|d| d.fight.kill && d.fight.t < t && t - d.fight.t < 90.0);
        if let Some(recent) = recent {
            greed = true;
            fight.notes.push(format!(
                "Died {} s after your kill on {} - possible over-stay / greed.",
                number(t - recent.fight.t),
                recent.fight.who
            ));
        }
    }
    Described {
        fight,
        event: data,
        fame,
        attackers,
        healed: !kill && healed,
        greed,
    }
}

/// The notes both kinds start with: the other side, then you.
fn gear_notes(fight: &mut Fight, data: &Value, label: &str, versus: &str) {
    let (me, them) = (&fight.me, &fight.them);
    let other = &data[if fight.kill { "Victim" } else { "Killer" }];
    let gap = me.ip - them.ip;
    let sign = if gap >= 0.0 { "+" } else { "" };
    let notes = [
        format!(
            "{label} {} on {} at {} IP",
            who(other),
            item_name(&them.icon),
            number(them.ip)
        ),
        format!(
            "You: {} at {} IP ({sign}{} IP{versus})",
            item_name(&me.icon),
            number(me.ip),
            number(gap)
        ),
    ];
    fight.notes.extend(notes);
}

fn kill_notes(fight: &mut Fight, data: &Value, player_id: Option<&str>, attackers: u32, fame: f64) {
    let participants = list(&data["Participants"]);
    let total: f64 = participants.iter().map(|p| num(&p["DamageDone"])).sum();
    let ally = text(&data["Killer"]["AllianceName"]);
    if !ally.is_empty() && ally == text(&data["Victim"]["AllianceName"]) {
        let end = if fame > 0.0 { "." } else { ", so no fame." };
        fight.notes.push(format!(
            "Same alliance ({ally}) - likely an arena, duel or corrupted dungeon fight{end}"
        ));
    }
    gear_notes(fight, data, "Victim:", "");
    let group = num(&data["groupMemberCount"]) as u32;
    let group = if group > 1 {
        format!(", your group {group}")
    } else {
        String::new()
    };
    fight.notes.push(format!(
        "Fight size: {}{group}{}",
        fight_size(attackers),
        area(data)
    ));

    let mine = player_id
        .filter(|_| total > 0.0)
        .and_then(|id| participants.iter().find(|p| text(&p["Id"]) == id));
    let share = mine.map(|p| {
        let damage = num(&p["DamageDone"]);
        let share = damage / total;
        let note = format!(
            "Your damage: {} ({} of total)",
            number(damage),
            percent(share)
        );
        fight.notes.push(note);
        share
    });
    if let Some(top) = top_damage(participants) {
        if attackers > 1 && player_id != Some(text(&top["Id"]).as_str()) {
            fight.notes.push(format!(
                "Top damage: {} {}",
                text(&top["Name"]),
                number(num(&top["DamageDone"]))
            ));
        }
    }

    let pct = share.map_or_else(|| "?".to_string(), percent);
    let gap = fight.me.ip - fight.them.ip;
    fight.verdict = if attackers <= 1 && gap < -50.0 {
        format!(
            "Clean solo kill despite a {} IP deficit - strong mechanics.",
            number(-gap)
        )
    } else if attackers <= 1 {
        "Clean solo kill.".to_string()
    } else if share.is_some_and(|s| s >= 0.5) {
        format!("You carried this one: {pct} of the damage in a {attackers}-player fight.")
    } else if attackers >= 5 {
        format!("Group pick - coordinated catch; your share was {pct}.")
    } else if share.is_some_and(|s| s < 0.15) {
        format!("Mostly your team's kill ({pct} from you) - watch whether you were in range during the burst.")
    } else {
        format!("Team kill with {attackers} players, {pct} from you - check how the engage started in the 20 s before.")
    };
}

fn death_notes(fight: &mut Fight, data: &Value, attackers: u32, fame: f64) {
    let participants = list(&data["Participants"]);
    let total: f64 = participants.iter().map(|p| num(&p["DamageDone"])).sum();
    gear_notes(fight, data, "Killed by", " vs killer");
    fight.notes.push(format!(
        "Fight size: {}{}, fame given {}",
        fight_size(attackers),
        area(data),
        number(fame)
    ));
    if let Some(top) = top_damage(participants).filter(|_| total > 0.0) {
        let damage = num(&top["DamageDone"]);
        fight.notes.push(format!(
            "Most damage on you: {} {} ({})",
            text(&top["Name"]),
            number(damage),
            percent(damage / total)
        ));
    }
    let healers: Vec<String> = participants
        .iter()
        .filter(|p| num(&p["SupportHealingDone"]) > 0.0)
        .map(|p| {
            let healing = number(num(&p["SupportHealingDone"]));
            format!("{} {healing}", text(&p["Name"]))
        })
        .collect();
    if !healers.is_empty() {
        fight
            .notes
            .push(format!("They had healing: {}", healers.join(", ")));
    }

    let gap = fight.me.ip - fight.them.ip;
    fight.verdict = if attackers >= 5 {
        format!("Ganked by {attackers} - unwinnable once caught. Rewind ~30 s: look for the scout / dismount and your escape options.")
    } else if attackers >= 2 {
        let healing = if healers.is_empty() {
            ""
        } else {
            " with enemy healing"
        };
        format!("Outnumbered {attackers}v1{healing} - disengage earlier or fight near your group.")
    } else if gap < -100.0 {
        format!(
            "Lost a 1v1 down {} IP - the gear gap was a big factor.",
            number(-gap)
        )
    } else {
        format!(
            "Lost an even 1v1 vs {} - review cooldown trades in the clip.",
            item_name(&fight.them.icon)
        )
    };
}

/// The kill worth the most fame.
fn best_kill(fights: &[Described<'_>]) -> Option<String> {
    let mut best: Option<&Described<'_>> = None;
    for d in fights.iter().filter(|d| d.fight.kill && d.fame > 0.0) {
        if best.is_none_or(|b| d.fame > b.fame) {
            best = Some(d);
        }
    }
    best.map(|d| {
        let (who, fame) = (&d.fight.who, number(d.fame));
        format!("Best kill: {who} ({fame} fame at {})", clock(d.fight.t))
    })
}

/// Who took part in the most of your deaths, if in more than one.
fn nemesis(fights: &[Described<'_>]) -> Option<String> {
    let mut seen: Vec<(String, u32)> = Vec::new();
    for d in fights.iter().filter(|d| !d.fight.kill) {
        for p in list(&d.event["Participants"]) {
            let name = text(&p["Name"]);
            if name.is_empty() {
                continue;
            }
            match seen.iter_mut().find(|(known, _)| *known == name) {
                Some((_, count)) => *count += 1,
                None => seen.push((name, 1)),
            }
        }
    }
    seen.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    seen.first()
        .filter(|(_, count)| *count > 1)
        .map(|(name, count)| format!("Nemesis: {name} (involved in {count} of your deaths)"))
}

fn takeaways(
    fights: &[Described<'_>],
    silver_line: Option<String>,
    partial: Option<&str>,
) -> Vec<String> {
    let kills = fights.iter().filter(|d| d.fight.kill).count();
    let deaths = fights.len() - kills;
    let count = |of: &dyn Fn(&Described<'_>) -> bool| -> usize {
        fights.iter().filter(|d| !d.fight.kill && of(d)).count()
    };
    let ganks = count(&|d| d.attackers >= 3);
    let two_on_one = count(&|d| d.attackers == 2);
    let healed_two_on_one = count(&|d| d.attackers == 2 && d.healed);
    let healed = count(&|d| d.healed);
    let gear_loss = count(&|d| d.fight.me.ip + 100.0 < d.fight.them.ip);
    let even = count(&|d| d.attackers <= 1);
    let greed = count(&|d| d.greed);

    let mut out: Vec<String> = silver_line.into_iter().collect();
    if let Some(partial) = partial {
        out.push(format!(
            "{partial} - fights may be missing; use Review last session again later."
        ));
    }
    if fights.is_empty() {
        out.push("No killboard events in this session's time window (the killboard can lag a few minutes - re-run Analyze later).".to_string());
    }
    if ganks > 0 {
        out.push(format!("{ganks} of {deaths} deaths were to 3+ players: scouting / pathing is the biggest lever."));
    }
    if two_on_one > 0 {
        let healer = if healed_two_on_one > 0 {
            format!(" ({healed_two_on_one} with an enemy healer)")
        } else {
            String::new()
        };
        out.push(format!("{two_on_one} of {deaths} deaths were 2v1s{healer}: when a second player joins, reset or drag them back to your group instead of finishing the duel."));
    } else if healed > 0 {
        out.push(format!("{healed} death(s) came against enemy healing: kill or out-range the healer before committing."));
    }
    if gear_loss > 0 {
        out.push(format!("{gear_loss} death(s) came with a 100+ IP deficit vs the killer: pick fights you can gear-check, or upgrade the weak slots."));
    }
    if even > 0 {
        out.push(format!(
            "{even} even-numbers loss(es): watch the clips for cooldown trading and potion timing."
        ));
    }
    if greed > 0 {
        out.push(format!(
            "{greed} death(s) within 90 s of a kill: loot fast or reset after a fight."
        ));
    }
    if kills > 0 && deaths == 0 {
        out.push("Deathless session - keep doing what you're doing.".to_string());
    }
    out.extend(best_kill(fights));
    out.extend(nemesis(fights));
    out
}

/// Start in whole seconds and text of each block of an `.srt` file.
fn transcript(srt: &str) -> Vec<(f64, String)> {
    let srt = srt.replace('\r', "");
    srt.split("\n\n")
        .filter_map(|block| {
            let mut lines = block.lines();
            let timing = lines.find(|line| line.contains("-->"))?;
            let start = timing.split("-->").next()?.trim();
            let start = start.split([',', '.']).next()?;
            let mut parts = start.rsplit(':').map(|p| p.trim().parse::<u32>());
            let (s, m, h) = (parts.next()?, parts.next()?, parts.next()?);
            let at = f64::from(h.ok()?) * 3_600.0 + f64::from(m.ok()?) * 60.0 + f64::from(s.ok()?);
            let said: Vec<&str> = lines.collect();
            Some((at, said.join(" ").trim().to_string()))
        })
        .collect()
}

/// Puts what was said around each fight next to it, from a transcript the user made.
pub fn add_transcript(review: &mut Review, srt: &str) {
    let lines = transcript(srt);
    for fight in &mut review.fights {
        fight.comms = lines
            .iter()
            .filter(|(at, _)| *at >= fight.t - 20.0 && *at <= fight.t + 5.0)
            .map(|(at, said)| format!("{}  {said}", clock(*at)))
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{golden_review, GOLDEN_START_MS};

    fn lines(fight: &Fight) -> Vec<&str> {
        let mut lines = vec![fight.verdict.as_str()];
        lines.extend(fight.notes.iter().map(String::as_str));
        lines
    }

    #[test]
    fn verdicts_and_notes_match_version_4() {
        let review = golden_review(GOLDEN_START_MS, None);
        let expected = include_str!("../testdata/describe.txt");
        let mut actual = String::new();
        for fight in &review.fights {
            actual.push_str(&format!("t={} {}\n", fight.t, fight.who));
            for line in lines(fight) {
                actual.push_str(&format!("{line}\n"));
            }
        }
        assert_eq!(actual, expected.replace('\r', ""));
        assert_eq!(review.fights[0].sub, "GUILDSolo \u{b7} 12,345 fame");
        assert_eq!(review.fights[0].me.ip, 1420.4);
        assert_eq!(review.fights[0].them.weapon, "T7.0 Broadsword");
    }

    #[test]
    fn takeaways_match_version_4() {
        let review = golden_review(GOLDEN_START_MS, None);
        assert_eq!((review.kills, review.deaths), (9, 5));
        assert_eq!((review.fame_won, review.fame_lost), (17_855.0, 100_000.0));
        assert_eq!(
            review.takeaways,
            [
                "2 of 5 deaths were to 3+ players: scouting / pathing is the biggest lever.",
                "1 of 5 deaths were 2v1s (1 with an enemy healer): when a second player joins, reset or drag them back to your group instead of finishing the duel.",
                "1 death(s) came with a 100+ IP deficit vs the killer: pick fights you can gear-check, or upgrade the weak slots.",
                "2 even-numbers loss(es): watch the clips for cooldown trading and potion timing.",
                "1 death(s) within 90 s of a kill: loot fast or reset after a fight.",
                "Best kill: Solo (12,345 fame at 00:10)",
                "Nemesis: Gank (involved in 2 of your deaths)",
            ]
        );
    }

    #[test]
    fn empty_and_deathless_sessions() {
        let session = Session {
            player: "QubitMan",
            server: AlbionServer::Asia,
            player_id: None,
            start_ms: GOLDEN_START_MS,
            duration: 600.0,
            markers: &[],
            partial: None,
        };
        let empty = build(&session, &[], None);
        assert_eq!(empty.takeaways, ["No killboard events in this session's time window (the killboard can lag a few minutes - re-run Analyze later)."]);
        let kill = KillEvent {
            id: "1".into(),
            kill: true,
            unix_ms: GOLDEN_START_MS - 4_000,
            data: serde_json::json!({"Victim": {"Name": "A"}, "numberOfParticipants": 1}),
        };
        let partial = Session {
            partial: Some("Albion killboard didn't answer (deaths): HTTP 500"),
            ..session
        };
        let one = build(&partial, &[kill], None);
        assert_eq!(one.fights[0].t, 0.0);
        assert_eq!(
            one.takeaways,
            [
                "Albion killboard didn't answer (deaths): HTTP 500 - fights may be missing; use Review last session again later.",
                "Deathless session - keep doing what you're doing.",
            ]
        );
    }

    #[test]
    fn silver_goes_first() {
        let mut value = |victim: &Value| match text(&victim["Name"]).as_str() {
            "Solo" => 1_250_000.0,
            "QubitMan" => 500.0,
            _ => 0.0,
        };
        let review = golden_review(GOLDEN_START_MS, Some(&mut value));
        assert_eq!(review.silver_won, Some(1_250_000.0));
        assert_eq!(review.silver_lost, Some(2_500.0));
        assert_eq!(
            review.fights[0].notes[0],
            "Gear destroyed: 1.3M silver (market estimate)"
        );
        assert_eq!(
            review.takeaways[0],
            "Silver: lost 3k, destroyed 1.3M (net +1.2M). Prices from the Albion Data Project."
        );
    }

    #[test]
    fn comms_come_from_the_transcript() {
        let srt = "1\r\n00:00:05,500 --> 00:00:07,000\r\nengage now\r\nsecond <line>\r\n\r\n\r\n2\r\n00:01:39,000 --> 00:01:40,000\r\nBob's back\r\n\r\n3\r\n01:00:00.250 --> 01:00:01.000\r\nlate\r\n";
        assert_eq!(
            transcript(srt),
            [
                (5.0, "engage now second <line>".to_string()),
                (99.0, "Bob's back".to_string()),
                (3600.0, "late".to_string()),
            ]
        );
        let mut review = golden_review(GOLDEN_START_MS, None);
        add_transcript(&mut review, srt);
        assert_eq!(review.fights[0].comms, ["00:05  engage now second <line>"]);
    }
}
