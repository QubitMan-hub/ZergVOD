//! Numbers, times and item names, written the way ZergVOD 4 wrote them.

use crate::weapons::weapon_name;

/// `value` with `decimals` places, halves rounded away from zero after 15 significant digits (what
/// .NET did). No sign: the callers decide what a negative number looks like.
fn magnitude(value: f64, decimals: u32) -> String {
    let text = format!("{:.14e}", value.abs());
    let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let digits: u128 = mantissa.replace('.', "").parse().unwrap_or(0);
    let shift = exponent.parse::<i64>().unwrap_or(0) - 14 + i64::from(decimals);
    let power = 10u128.checked_pow(u32::try_from(shift.unsigned_abs()).unwrap_or(u32::MAX));
    let scaled = match power {
        Some(power) if shift >= 0 => digits.saturating_mul(power),
        Some(power) => (digits + power / 2) / power,
        None => 0,
    };
    let unit = 10u128.pow(decimals);
    if decimals == 0 {
        scaled.to_string()
    } else {
        let width = decimals as usize;
        format!("{}.{:0width$}", scaled / unit, scaled % unit)
    }
}

/// A whole number with comma groups, `-1,235`.
pub fn number(value: f64) -> String {
    let digits = magnitude(value, 0);
    let mut out = String::new();
    if value < 0.0 && digits != "0" {
        out.push('-');
    }
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A share from 0 to 1 as `13%`.
pub fn percent(share: f64) -> String {
    format!("{}%", magnitude(share * 100.0, 0))
}

/// Silver in short: `1.2M`, `13k`, `999`, with a real minus sign.
pub fn silver(value: f64) -> String {
    let sign = if value < 0.0 { "\u{2212}" } else { "" };
    let a = value.abs();
    if a >= 1e6 {
        format!("{sign}{}M", magnitude(a / 1e6, 1))
    } else if a >= 1e3 {
        format!("{sign}{}k", magnitude(a / 1e3, 0))
    } else {
        format!("{sign}{}", magnitude(a, 0))
    }
}

/// `mm:ss`, or `h:mm:ss` from one hour on.
pub fn clock(seconds: f64) -> String {
    let secs = (seconds.max(0.0) * 1_000.0).round() as u64 / 1_000;
    let (h, m, s) = (secs / 3_600 % 24, secs / 60 % 60, secs % 60);
    if secs >= 3_600 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// First letter of every word in upper case. Digits neither start nor end a word.
pub(crate) fn title_case(text: &str) -> String {
    let mut at_start = true;
    let mut out = String::new();
    for c in text.to_lowercase().chars() {
        if c.is_alphabetic() && at_start {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        if c.is_alphabetic() {
            at_start = false;
        } else if !c.is_ascii_digit() {
            at_start = true;
        }
    }
    out
}

/// `T8_MAIN_RAPIER_MORGANA@3` as `T8.3 Bloodletter`. Without a name in the game it is written out,
/// unknown forms pass through, and nothing is `-`.
pub fn item_name(item: &str) -> String {
    if item.is_empty() {
        return "-".to_string();
    }
    let parsed = item.strip_prefix('T').and_then(|rest| {
        let tier = rest.chars().next().filter(char::is_ascii_digit)?;
        Some((tier, rest.get(1..)?.strip_prefix('_')?))
    });
    let Some((tier, rest)) = parsed else {
        return item.to_string();
    };
    let (body, enchant) = match rest.as_bytes() {
        [.., b'@', level] if level.is_ascii_digit() => {
            (&rest[..rest.len() - 2], char::from(*level))
        }
        _ => (rest, '0'),
    };
    let name = weapon_name(body).map_or_else(|| written_out(body), str::to_string);
    format!("T{tier}.{enchant} {name}")
}

/// `MAIN_RAPIER_MORGANA` as `Rapier Morgana`, the way ZergVOD 4 named everything.
pub(crate) fn written_out(body: &str) -> String {
    const PREFIXES: [&str; 9] = [
        "2H_",
        "MAIN_",
        "OFF_",
        "HEAD_",
        "ARMOR_",
        "SHOES_",
        "CAPEITEM_",
        "BAG",
        "MOUNT_",
    ];
    let body = PREFIXES
        .iter()
        .find_map(|prefix| body.strip_prefix(prefix))
        .unwrap_or(body);
    title_case(&body.replace('_', " "))
}

/// Percent-encodes everything that is not plainly allowed in an address, and `keep`.
pub(crate) fn url_encode(text: &str, keep: &[u8]) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || keep.contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The game's own picture of an item.
pub(crate) fn icon_url(item: &str, size: u32) -> String {
    let item = url_encode(item, b"");
    format!("https://render.albiononline.com/v1/item/{item}.png?size={size}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silver_as_version_4() {
        let cases = [
            (0.0, "0"),
            (0.4, "0"),
            (0.5, "1"),
            (999.4, "999"),
            (999.6, "1000"),
            (1000.0, "1k"),
            (1499.0, "1k"),
            (1500.0, "2k"),
            (2500.0, "3k"),
            (999_499.0, "999k"),
            (999_500.0, "1000k"),
            (1_000_000.0, "1.0M"),
            (1_049_999.0, "1.0M"),
            (1_050_000.0, "1.1M"),
            (1_150_000.0, "1.2M"),
            (1_250_000.0, "1.3M"),
            (12_345_678.0, "12.3M"),
            (1e9, "1000.0M"),
            (-1.0, "\u{2212}1"),
            (-0.4, "\u{2212}0"),
            (-1_234_567.0, "\u{2212}1.2M"),
            (-12_500.0, "\u{2212}13k"),
        ];
        for (value, expected) in cases {
            assert_eq!(silver(value), expected, "{value}");
        }
    }

    #[test]
    fn numbers_percent_and_clock() {
        let cases = [
            (0.0, "0"),
            (0.5, "1"),
            (1.5, "2"),
            (2.5, "3"),
            (-0.4, "0"),
            (-0.5, "-1"),
            (999.5, "1,000"),
            (1234.5, "1,235"),
            (1_234_567.0, "1,234,567"),
            (-1234.5, "-1,235"),
        ];
        for (value, expected) in cases {
            assert_eq!(number(value), expected, "{value}");
        }
        let shares = [
            (0.125, "13%"),
            (0.005, "1%"),
            (0.145, "15%"),
            (0.155, "16%"),
            (0.494_999_9, "49%"),
            (0.995, "100%"),
        ];
        for (share, expected) in shares {
            assert_eq!(percent(share), expected, "{share}");
        }
        let times = [
            (-5.0, "00:00"),
            (59.9994, "00:59"),
            (59.9996, "01:00"),
            (3599.4, "59:59"),
            (3600.0, "1:00:00"),
            (3661.5, "1:01:01"),
            (86_399.0, "23:59:59"),
            (90_000.0, "1:00:00"),
        ];
        for (seconds, expected) in times {
            assert_eq!(clock(seconds), expected, "{seconds}");
        }
    }

    #[test]
    fn item_names() {
        let cases = [
            ("T8_2H_CLAYMORE@3", "T8.3 Claymore"),
            ("T4_MAIN_SWORD", "T4.0 Broadsword"),
            ("T6_MAIN_RAPIER_MORGANA@2", "T6.2 Bloodletter"),
            ("T6_OFF_SHIELD", "T6.0 Shield"),
            ("T5_BAG", "T5.0 "),
            ("T5_BAG_INSIGHT@1", "T5.1  Insight"),
            ("T4_CAPEITEM_FW_MARTLOCK@2", "T4.2 Fw Martlock"),
            ("T8_CAPE", "T8.0 Cape"),
            ("T8_MOUNT_HORSE", "T8.0 Horse"),
            ("T7_2H_BOW_KEEPER@4", "T7.4 Bow of Badon"),
            ("T6_2H_TOOL_PICK", "T6.0 Tool Pick"),
            ("UNIQUE_HIDEOUT", "UNIQUE_HIDEOUT"),
            ("T10_MAIN_SWORD", "T10_MAIN_SWORD"),
            ("", "-"),
            ("T8_HEAD_PLATE_SET1", "T8.0 Plate Set1"),
            ("T5_2H_DUALSWORD@10", "T5.0 Dualsword@10"),
            ("T5_2H_DUALSWORD@0", "T5.0 Dual Swords"),
            ("t8_main_sword", "t8_main_sword"),
            ("T4_1H_TOOL", "T4.0 1H Tool"),
            ("T4_X1ABC", "T4.0 X1abc"),
            ("T4_", "T4.0 "),
            ("T4_MAIN_MAIN_SWORD", "T4.0 Main Sword"),
            ("T4_POTION_HEAL@1", "T4.1 Potion Heal"),
        ];
        for (item, expected) in cases {
            assert_eq!(item_name(item), expected, "{item}");
        }
    }
}
