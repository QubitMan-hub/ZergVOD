//! Dates without a date crate: UTC text for sidecars and the Albion API, local text for file names.

use std::time::{SystemTime, UNIX_EPOCH};

/// A calendar date and time of day, in whatever zone the caller asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CivilTime {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl CivilTime {
    /// `2026-01-31_18-05-09`, the form used in recording names.
    pub fn file_stamp(&self) -> String {
        format!(
            "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

pub fn unix_ms_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Days since 1970-01-01 of a date in the Gregorian calendar.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let year_of_era = y.rem_euclid(400);
    let month_from_march = i64::from((month + 9) % 12);
    let day_of_year = (153 * month_from_march + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

pub fn utc_civil(unix_secs: i64) -> CivilTime {
    let days = unix_secs.div_euclid(86_400) + 719_468;
    let secs = unix_secs.rem_euclid(86_400) as u32;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_from_march + 2) / 5 + 1) as u32;
    let month = ((month_from_march + 2) % 12 + 1) as u32;
    CivilTime {
        year: era * 400 + year_of_era + i64::from(month <= 2),
        month,
        day,
        hour: secs / 3_600,
        minute: secs / 60 % 60,
        second: secs % 60,
    }
}

fn unix_secs(t: &CivilTime) -> i64 {
    days_from_civil(t.year, t.month, t.day) * 86_400
        + i64::from(t.hour * 3_600 + t.minute * 60 + t.second)
}

/// `2026-12-28T06:30:25.241Z`
pub fn iso_utc(unix_ms: i64) -> String {
    let t = utc_civil(unix_ms.div_euclid(1_000));
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.year,
        t.month,
        t.day,
        t.hour,
        t.minute,
        t.second,
        unix_ms.rem_euclid(1_000)
    )
}

/// Reads `YYYY-MM-DDTHH:MM:SS` with any number of decimals and `Z`, an offset or nothing (UTC).
/// The Albion API sends nine decimals, .NET seven.
pub fn parse_iso_utc(text: &str) -> Option<i64> {
    let text = text.trim();
    let head = text.get(..19)?;
    let b = head.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b' ') {
        return None;
    }
    if b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |from: usize, to: usize| -> Option<u32> {
        let part = head.get(from..to)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let t = CivilTime {
        year: i64::from(num(0, 4)?),
        month: num(5, 7)?,
        day: num(8, 10)?,
        hour: num(11, 13)?,
        minute: num(14, 16)?,
        second: num(17, 19)?,
    };
    if !(1..=12).contains(&t.month) || !(1..=31).contains(&t.day) {
        return None;
    }
    if t.hour > 23 || t.minute > 59 || t.second > 60 {
        return None;
    }

    let mut rest = text.get(19..)?;
    let mut ms = 0i64;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        for (i, scale) in [100, 10, 1].into_iter().enumerate() {
            let digit = after_dot.as_bytes()[..digits].get(i).copied();
            ms += digit.map_or(0, |d| i64::from(d - b'0') * scale);
        }
        rest = after_dot.get(digits..)?;
    }
    let offset_secs = match rest {
        "" | "Z" | "z" => 0,
        _ => {
            let sign = match rest.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let digits: String = rest.get(1..)?.chars().filter(|c| *c != ':').collect();
            if digits.len() != 4 || !digits.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let hours: i64 = digits.get(..2)?.parse().ok()?;
            let minutes: i64 = digits.get(2..)?.parse().ok()?;
            sign * (hours * 3_600 + minutes * 60)
        }
    };
    Some((unix_secs(&t) - offset_secs) * 1_000 + ms)
}

/// Local time of a moment, with the daylight saving rule of that date.
#[cfg(target_os = "windows")]
pub fn local_civil(unix_secs: i64) -> CivilTime {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTimeW {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn SystemTimeToTzSpecificLocalTime(
            zone: *const std::ffi::c_void,
            utc: *const SystemTimeW,
            local: *mut SystemTimeW,
        ) -> i32;
    }
    let t = utc_civil(unix_secs);
    let utc = SystemTimeW {
        year: u16::try_from(t.year).unwrap_or(1970),
        month: t.month as u16,
        day: t.day as u16,
        hour: t.hour as u16,
        minute: t.minute as u16,
        second: t.second as u16,
        ..SystemTimeW::default()
    };
    let mut local = SystemTimeW::default();
    // SAFETY: both structs match the layout of SYSTEMTIME and live through the call. A null zone
    // means the zone of this PC.
    let ok = unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) };
    if ok == 0 {
        return t;
    }
    CivilTime {
        year: i64::from(local.year),
        month: u32::from(local.month),
        day: u32::from(local.day),
        hour: u32::from(local.hour),
        minute: u32::from(local.minute),
        second: u32::from(local.second),
    }
}

#[cfg(unix)]
pub fn local_civil(unix_secs: i64) -> CivilTime {
    // SAFETY: `tm` is plain data, and both pointers are valid for the call.
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    let time = unix_secs as libc::time_t;
    if unsafe { libc::localtime_r(&time, &mut t) }.is_null() {
        return utc_civil(unix_secs);
    }
    CivilTime {
        year: i64::from(t.tm_year) + 1_900,
        month: t.tm_mon as u32 + 1,
        day: t.tm_mday as u32,
        hour: t.tm_hour as u32,
        minute: t.tm_min as u32,
        second: t.tm_sec as u32,
    }
}

/// Finds the moment of a local date and time, such as the one in a recording's name.
pub fn unix_secs_from_local(local: &CivilTime) -> i64 {
    let wanted = unix_secs(local);
    // The offset depends on the answer, so try once and correct. Twice covers a clock change.
    let mut guess = wanted;
    for _ in 0..2 {
        guess += wanted - unix_secs(&local_civil(guess));
    }
    guess
}

/// Reads the `yyyy-MM-dd_HH-mm-ss` part of a recording's name.
pub fn file_stamp_in(name: &str) -> Option<CivilTime> {
    let bytes = name.as_bytes();
    for start in 0..bytes.len().saturating_sub(18) {
        let part = &bytes[start..start + 19];
        let fits = part.iter().enumerate().all(|(i, c)| match i {
            4 | 7 | 13 | 16 => *c == b'-',
            10 => *c == b'_',
            _ => c.is_ascii_digit(),
        });
        if !fits {
            continue;
        }
        let num = |from: usize, to: usize| -> u32 {
            part[from..to]
                .iter()
                .fold(0, |n, d| n * 10 + u32::from(d - b'0'))
        };
        let t = CivilTime {
            year: i64::from(num(0, 4)),
            month: num(5, 7),
            day: num(8, 10),
            hour: num(11, 13),
            minute: num(14, 16),
            second: num(17, 19),
        };
        let valid = (1..=12).contains(&t.month)
            && (1..=31).contains(&t.day)
            && t.hour < 24
            && t.minute < 60
            && t.second < 60;
        return valid.then_some(t);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_text_round_trips() {
        for ms in [0, 1_767_225_599_999, 1_798_439_425_241, 951_782_400_000] {
            assert_eq!(parse_iso_utc(&iso_utc(ms)), Some(ms), "{}", iso_utc(ms));
        }
        assert_eq!(iso_utc(1_709_208_000_000), "2024-02-29T12:00:00.000Z");
    }

    #[test]
    fn reads_the_forms_the_albion_api_and_dotnet_write() {
        let expected = parse_iso_utc("2026-12-28T06:30:25.241Z");
        assert!(expected.is_some());
        assert_eq!(parse_iso_utc("2026-12-28T06:30:25.241786500Z"), expected);
        assert_eq!(parse_iso_utc("2026-12-28T06:30:25.2417865Z"), expected);
        assert_eq!(parse_iso_utc("2026-12-28T12:00:25.241+05:30"), expected);
        assert_eq!(
            parse_iso_utc("2026-12-28T06:30:25"),
            expected.map(|ms| ms - 241)
        );
        for bad in ["", "nope", "2026-13-01T00:00:00Z", "2026-12-28T06:30:25.Z"] {
            assert_eq!(parse_iso_utc(bad), None, "{bad}");
        }
    }

    #[test]
    fn local_time_and_back() {
        for secs in [1_798_439_425, 1_782_000_000] {
            assert_eq!(unix_secs_from_local(&local_civil(secs)), secs);
        }
    }

    #[test]
    fn finds_the_date_in_a_recording_name() {
        let t = file_stamp_in("Albion_2026-12-14_15-23-23_Kill_Bob_2").expect("stamp");
        assert_eq!(t.file_stamp(), "2026-12-14_15-23-23");
        assert_eq!(file_stamp_in("holiday"), None);
        assert_eq!(file_stamp_in("Albion_2026-19-14_15-23-23"), None);
    }
}
