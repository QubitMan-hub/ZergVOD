//! `review.md` and `review.html`. Clips and pictures are named by `Fight::clip` and `Fight::thumb`
//! and lie next to the report.

use zergvod_core::time::{local_civil, parse_iso_utc, CivilTime};
use zergvod_core::{Fight, Fighter, Review};

use crate::format::{clock, icon_url, item_name, number, url_encode};

/// Local start of the recording and its Unix time.
fn start_of(review: &Review) -> (CivilTime, i64) {
    let secs = parse_iso_utc(&review.start_utc).map_or(0, |ms| ms.div_euclid(1_000));
    (local_civil(secs), secs)
}

/// The heading of a fight: `Kill: Solo (12,345 fame)` or `Death: by Gank +5`.
fn title(fight: &Fight) -> String {
    if !fight.kill {
        let who = fight.who.strip_prefix("Killed ").unwrap_or(&fight.who);
        return format!("Death: {who}");
    }
    let last = fight.sub.rsplit(" \u{b7} ").next().unwrap_or_default();
    let fame = last.strip_suffix(" fame");
    match fame.filter(|n| n.chars().all(|c| c.is_ascii_digit() || c == ',')) {
        Some(n) => format!("Kill: {} ({n} fame)", fight.who),
        None => format!("Kill: {}", fight.who),
    }
}

pub fn markdown(name: &str, review: &Review) -> String {
    let (t, _) = start_of(review);
    let mut out = format!(
        "# {name}\n\n{} - {} - {:04}-{:02}-{:02} {:02}:{:02} - {}\n\n",
        review.player,
        review.server,
        t.year,
        t.month,
        t.day,
        t.hour,
        t.minute,
        clock(review.duration)
    );
    out.push_str(&format!(
        "**{} kills / {} deaths** - kill fame {}, fame given {}\n\n## Takeaways\n\n",
        review.kills,
        review.deaths,
        number(review.fame_won),
        number(review.fame_lost)
    ));
    for takeaway in &review.takeaways {
        out.push_str(&format!("- {takeaway}\n"));
    }
    out.push_str("\n## Fights\n\n");
    for fight in &review.fights {
        out.push_str(&format!(
            "### {} - {}\n\n> {}\n\n",
            clock(fight.t),
            title(fight),
            fight.verdict
        ));
        for note in &fight.notes {
            out.push_str(&format!("- {note}\n"));
        }
        out.push('\n');
    }
    if !review.markers.is_empty() {
        out.push_str("## Markers\n\n");
        for m in &review.markers {
            out.push_str(&format!("- {} {}\n", clock(m.t), m.label));
        }
    }
    out
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
        .replace('\u{b7}', "&#183;")
}

/// A file name as a relative link.
fn link(file: &str) -> String {
    escape(&url_encode(file, b"()+,!@=$"))
}

/// `Sun 13 Dec 2026, 07:30`
fn long_date(t: &CivilTime, unix_secs: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // The weekday of the local date: the offset to UTC is less than a day.
    let utc_day = zergvod_core::time::utc_civil(unix_secs).day;
    let mut days = unix_secs.div_euclid(86_400);
    if t.day != utc_day {
        let ahead = t.day == utc_day + 1 || (t.day == 1 && utc_day > 1);
        days += if ahead { 1 } else { -1 };
    }
    let month = MONTHS
        .get(t.month.saturating_sub(1) as usize)
        .copied()
        .unwrap_or_default();
    format!(
        "{} {} {month} {}, {:02}:{:02}",
        DAYS[days.rem_euclid(7) as usize],
        t.day,
        t.year,
        t.hour,
        t.minute
    )
}

fn gear(fighter: &Fighter) -> String {
    let mut out = String::new();
    if !fighter.icon.is_empty() {
        out.push_str(&format!(
            "<img src=\"{}\" width=32 height=32 alt=\"\" loading=lazy>",
            icon_url(&fighter.icon, 64)
        ));
    }
    out.push_str(&format!("<span>{}", escape(&fighter.name)));
    if !fighter.icon.is_empty() {
        out.push_str(&format!(", {}", escape(&item_name(&fighter.icon))));
    }
    out.push_str("</span>");
    out
}

fn fight_html(out: &mut String, fight: &Fight, video_file: &str) {
    let (class, tag) = if fight.kill {
        ("k", "Kill")
    } else {
        ("d", "Death")
    };
    let at = clock(fight.t);
    let who = escape(&fight.who);
    out.push_str(&format!(
        "<li class=fight><div class=time>{at}</div><div class=shot>"
    ));
    if let Some(thumb) = &fight.thumb {
        let target = match &fight.clip {
            Some(clip) => link(clip),
            None => format!("../{}", link(video_file)),
        };
        out.push_str(&format!(
            "<a href=\"{target}\"><img src=\"{}\" width=240 height=135 alt=\"Frame at {at}: {who}\"></a>",
            link(thumb)
        ));
    }
    out.push_str(&format!(
        "</div><div><h3><span class=\"tag {class}\">{tag}</span>{who}<span class=sub>{}</span></h3>",
        escape(&fight.sub)
    ));
    out.push_str(&format!(
        "<p class=verdict>{}</p><ul class=facts>",
        escape(&fight.verdict)
    ));
    for note in &fight.notes {
        out.push_str(&format!("<li>{}</li>", escape(note)));
    }
    out.push_str(&format!(
        "</ul><p class=gear>{}<span>vs</span>{}</p>",
        gear(&fight.me),
        gear(&fight.them)
    ));
    for line in &fight.comms {
        let (time, said) = line.split_once("  ").unwrap_or(("", line));
        out.push_str(&format!(
            "<p class=quote>{} &ldquo;{}&rdquo;</p>",
            escape(time),
            escape(said)
        ));
    }
    out.push_str("<p class=act>");
    if let Some(clip) = &fight.clip {
        out.push_str(&format!(
            "<a href=\"{}\">Watch clip</a> &nbsp;&middot;&nbsp; ",
            link(clip)
        ));
    }
    out.push_str(&format!(
        "<a href=\"https://albiononline.com/killboard/kill/{}\">Killboard</a></p></div></li>",
        url_encode(&fight.event_id, b"")
    ));
}

/// A page that works offline apart from the item pictures. `highlights` links `highlights.mp4`.
pub fn html(review: &Review, video_file: &str, highlights: bool) -> String {
    let player = escape(&review.player);
    let mut server: Vec<char> = review.server.chars().collect();
    if let Some(first) = server.first_mut() {
        *first = first.to_ascii_uppercase();
    }
    let server: String = server.into_iter().collect();
    let (t, secs) = start_of(review);
    let count = |n: u32, one: &str, many: &str| {
        if n == 1 {
            one.to_string()
        } else {
            many.to_string()
        }
    };

    let mut out = format!(
        "<!DOCTYPE html><html lang=en><head><meta charset=utf-8><meta name=viewport content=\"width=device-width,initial-scale=1\"><title>{player} - session review</title><style>{CSS}</style></head><body><header>"
    );
    out.push_str(&format!(
        "<h1>Session review</h1><p class=meta>{player} &middot; {} &middot; {} &middot; {}</p>",
        escape(&server),
        long_date(&t, secs),
        clock(review.duration)
    ));
    out.push_str(&format!(
        "<p class=score><b class=k>{}</b> {} &nbsp;&middot;&nbsp; <b class=d>{}</b> {} &nbsp;&middot;&nbsp; {} kill fame &nbsp;&middot;&nbsp; {} fame given</p>",
        review.kills,
        count(review.kills, "kill", "kills"),
        review.deaths,
        count(review.deaths, "death", "deaths"),
        number(review.fame_won),
        number(review.fame_lost)
    ));
    out.push_str(&format!(
        "<p class=links><a href=\"../{}\">Watch the full VOD</a>",
        link(video_file)
    ));
    if highlights {
        out.push_str(" &nbsp;&middot;&nbsp; <a href=\"highlights.mp4\">Highlight reel</a>");
    }
    out.push_str("</p></header><main><h2>Takeaways</h2><ul class=take>");
    for takeaway in &review.takeaways {
        out.push_str(&format!("<li>{}</li>", escape(takeaway)));
    }
    out.push_str("</ul>");
    if !review.fights.is_empty() {
        out.push_str("<h2>Fights</h2><ol class=fights>");
        for fight in &review.fights {
            fight_html(&mut out, fight, video_file);
        }
        out.push_str("</ol>");
    }
    if !review.markers.is_empty() {
        out.push_str("<h2>Markers</h2><ul class=markers>");
        for m in &review.markers {
            out.push_str(&format!(
                "<li><span class=sub>{}</span> &nbsp; {}</li>",
                clock(m.t),
                escape(&m.label)
            ));
        }
        out.push_str("</ul>");
    }
    out.push_str("</main><footer>Built by ZergVOD from the public Albion killboard. Every fight is also a chapter in the VOD.</footer></body></html>");
    out
}

const CSS: &str = r"
:root{color-scheme:dark light;--bg:#141414;--fg:#ececec;--muted:#a6a6a6;--line:#2b2b2b;--kill:#57cd80;--death:#ff7070;--link:#8cc2ff;--tag:#202020}
@media (prefers-color-scheme:light){:root{--bg:#fafafa;--fg:#1b1b1b;--muted:#5e5e5e;--line:#e4e4e4;--kill:#0f7a3f;--death:#c42b2b;--link:#0b5cbd;--tag:#efefef}}
*{box-sizing:border-box}
html{background:var(--bg);color:var(--fg);scrollbar-color:var(--line) var(--bg)}
body{margin:0 auto;max-width:960px;padding:56px 28px 72px;font:15px/1.6 'Segoe UI Variable Text','Segoe UI',system-ui,sans-serif;font-variant-numeric:tabular-nums}
::selection{background:color-mix(in srgb,var(--link) 35%,transparent)}
a{color:var(--link);text-decoration:none;text-underline-offset:3px}
a:hover{text-decoration:underline}
a:focus-visible{outline:2px solid var(--link);outline-offset:3px;border-radius:2px}
h1{font:600 30px/1.3 'Segoe UI Variable Display','Segoe UI',system-ui,sans-serif;letter-spacing:-.01em;margin:0 0 6px}
h2{font-size:17px;font-weight:600;margin:48px 0 12px}
.meta{color:var(--muted);margin:0}
.score{font-size:19px;line-height:1.5;margin:28px 0 6px}
.score b{font-weight:600}.k{color:var(--kill)}.d{color:var(--death)}
.links{margin:0;color:var(--muted)}
ul.take{margin:0;padding-left:20px;max-width:70ch}
ul.take li{margin:4px 0}
ol.fights{list-style:none;margin:0;padding:0}
.fight{display:grid;grid-template-columns:64px 240px 1fr;gap:20px;padding:22px 0;border-top:1px solid var(--line)}
.fight:last-child{border-bottom:1px solid var(--line)}
.fight>*{min-width:0}
.time{color:var(--muted);padding-top:2px}
.shot img{display:block;width:240px;aspect-ratio:16/9;object-fit:cover;border-radius:6px;background:var(--tag)}
.fight h3{font-size:16px;line-height:1.5;font-weight:600;margin:0;display:flex;gap:10px;align-items:baseline;flex-wrap:wrap}
.tag{font-size:12px;line-height:1.6;font-weight:600;letter-spacing:.02em;padding:1px 8px;border-radius:999px;background:var(--tag)}
.sub{color:var(--muted);font-weight:400;font-size:14px}
.verdict{margin:8px 0 10px;max-width:68ch}
.facts{margin:0;padding:0;list-style:none;color:var(--muted);font-size:14px;max-width:72ch}
.facts li{margin:2px 0}
.gear{display:flex;flex-wrap:wrap;align-items:center;gap:6px 8px;margin:10px 0 0;font-size:14px;color:var(--muted)}
.gear img{width:32px;height:32px;flex:none}
.gear span{overflow-wrap:anywhere}
.quote{margin:10px 0 0;padding:0;font-size:14px;color:var(--muted);font-style:italic}
.act{margin:10px 0 0;font-size:14px}
.markers{margin:0;padding:0;list-style:none}.markers li{padding:4px 0}
footer{margin-top:48px;color:var(--muted);font-size:13px}
@media (max-width:720px){body{padding:32px 18px 56px}.fight{grid-template-columns:1fr;gap:10px}.shot img{width:100%;height:auto}}
";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{golden_review, GOLDEN_START_MS};
    use zergvod_core::ReviewMarker;

    fn review() -> Review {
        let mut review = golden_review(GOLDEN_START_MS, None);
        review.fights.retain(|f| f.t == 10.0 || f.t == 100.0);
        (review.kills, review.deaths) = (1, 1);
        review.markers = vec![ReviewMarker {
            t: 12.5,
            label: "Marker 1".into(),
        }];
        review.fights[0].clip = Some("01_kill.mp4".into());
        review.fights[0].thumb = Some("01.jpg".into());
        review.fights[0].comms = vec!["00:05  go <now>".into()];
        review.fights[1].thumb = Some("02.jpg".into());
        review
    }

    #[test]
    fn markdown_as_version_4() {
        let md = markdown("Albion_x", &review());
        let (t, _) = start_of(&review());
        let date = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            t.year, t.month, t.day, t.hour, t.minute
        );
        assert!(md.starts_with(&format!(
            "# Albion_x\n\nQubitMan - asia - {date} - 10:00\n\n**1 kills / 1 deaths** - kill fame 17,855, fame given 100,000\n\n## Takeaways\n\n- "
        )), "{md}");
        assert!(md.contains("\n## Fights\n\n### 00:10 - Kill: Solo (12,345 fame)\n\n> Clean solo kill.\n\n- Victim: Solo [GUILDSolo] on T7.0 Sword at 1,400 IP\n"), "{md}");
        assert!(
            md.contains("### 01:40 - Death: by Gank +5\n\n> Ganked by 6"),
            "{md}"
        );
        assert!(md.ends_with("\n\n## Markers\n\n- 00:12 Marker 1\n"), "{md}");
    }

    #[test]
    fn html_links_and_escapes() {
        let page = html(&review(), "Albion_a b.mp4", true);
        for part in [
            "<title>QubitMan - session review</title>",
            "&middot; Asia &middot;",
            "<b class=k>1</b> kill &nbsp;",
            "<a href=\"../Albion_a%20b.mp4\">Watch the full VOD</a>",
            "<a href=\"highlights.mp4\">Highlight reel</a>",
            "<a href=\"01_kill.mp4\"><img src=\"01.jpg\"",
            "<a href=\"../Albion_a%20b.mp4\"><img src=\"02.jpg\"",
            "<span class=sub>GUILDSolo &#183; 12,345 fame</span>",
            "item/T8_2H_CLAYMORE%403.png?size=64",
            "<p class=quote>00:05 &ldquo;go &lt;now&gt;&rdquo;</p>",
            "killboard/kill/9\">Killboard</a>",
        ] {
            assert!(page.contains(part), "{part} is missing");
        }
        assert!(!page.contains(['\u{2013}', '\u{2014}']));
    }

    #[test]
    fn weekday_follows_the_local_date() {
        let t = CivilTime {
            year: 2026,
            month: 12,
            day: 13,
            hour: 7,
            minute: 30,
            second: 0,
        };
        let secs = parse_iso_utc("2026-12-13T02:00:00Z").expect("time") / 1_000;
        assert_eq!(long_date(&t, secs), "Sun 13 Dec 2026, 07:30");
    }
}
