//! .NET tick calendar math (100 ns since 0001-01-01), proleptic Gregorian. Used by the
//! criteria parser (date literals), the printer, and the Rust evaluator.

pub const TICKS_PER_MS: i64 = 10_000;
pub const TICKS_PER_SECOND: i64 = 10_000_000;
pub const TICKS_PER_MINUTE: i64 = 600_000_000;
pub const TICKS_PER_HOUR: i64 = 36_000_000_000;
pub const TICKS_PER_DAY: i64 = 864_000_000_000;
/// `DateTime.MaxValue.Ticks`.
pub const MAX_TICKS: i64 = 3_155_378_975_999_999_999;
/// Days from 0001-01-01 to 1970-01-01.
pub const DAYS_TO_UNIX_EPOCH: i64 = 719_162;

pub fn in_range(t: i64) -> bool {
    (0..=MAX_TICKS).contains(&t)
}

/// Days since 0001-01-01 for a civil date (month 1-12, day 1-31).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    // Howard Hinnant's algorithm, days since 1970-01-01, then shifted.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468 + DAYS_TO_UNIX_EPOCH
}

/// Civil date for days since 0001-01-01.
pub fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days - DAYS_TO_UNIX_EPOCH + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
    }
}

/// (year, month, day) of an in-range tick count.
pub fn ymd(t: i64) -> Option<(i64, i64, i64)> {
    in_range(t).then(|| civil_from_days(t.div_euclid(TICKS_PER_DAY)))
}

pub fn day_of_year(t: i64) -> Option<i64> {
    let (y, _, _) = ymd(t)?;
    Some(t.div_euclid(TICKS_PER_DAY) - days_from_civil(y, 1, 1) + 1)
}

/// `AddMonths`: clamps the day to the target month's length, keeps the time of day.
pub fn add_months(t: i64, n: i64) -> Option<i64> {
    let (y, m, d) = ymd(t)?;
    if n.abs() > 120_000 {
        return None;
    }
    let total = y * 12 + (m - 1) + n;
    let (ny, nm) = (total.div_euclid(12), total.rem_euclid(12) + 1);
    let nd = d.min(days_in_month(ny, nm));
    let days = days_from_civil(ny, nm, nd);
    let r = days * TICKS_PER_DAY + t.rem_euclid(TICKS_PER_DAY);
    in_range(r).then_some(r)
}

pub fn ticks_from_parts(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64, frac7: i64) -> i64 {
    days_from_civil(y, mo, d) * TICKS_PER_DAY
        + h * TICKS_PER_HOUR
        + mi * TICKS_PER_MINUTE
        + s * TICKS_PER_SECOND
        + frac7
}

/// `yyyy-MM-dd HH:mm:ss.fffffff` (always 7 fractional digits).
pub fn format_ticks(t: i64) -> String {
    let days = t.div_euclid(TICKS_PER_DAY);
    let tod = t.rem_euclid(TICKS_PER_DAY);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02} {}", format_time(tod))
}

/// `HH:mm:ss.fffffff` for a time of day (0 to one day).
pub fn format_time(tod: i64) -> String {
    let h = tod / TICKS_PER_HOUR;
    let mi = tod % TICKS_PER_HOUR / TICKS_PER_MINUTE;
    let s = tod % TICKS_PER_MINUTE / TICKS_PER_SECOND;
    let f = tod % TICKS_PER_SECOND;
    format!("{h:02}:{mi:02}:{s:02}.{f:07}")
}

/// Parses the text between `#` marks: `2018-03-22 13:18:51.94944`, `1/1/2009`, `2018-03-22`,
/// `2024-01-28T22:00:00`, optional `AM`/`PM`. Returns ticks. A `!date!` or `!time!` wrapper is
/// handled by the caller.
pub fn parse_datetime(text: &str) -> Option<i64> {
    let text = text.trim();
    let (date_part, time_part) = match text.find([' ', 'T']) {
        Some(i) => (&text[..i], Some(text[i + 1..].trim())),
        None => (text, None),
    };
    let (y, mo, d) = parse_date(date_part)?;
    if !(1..=9999).contains(&y) || !(1..=12).contains(&mo) || d < 1 || d > days_in_month(y, mo) {
        return None;
    }
    let tod = match time_part {
        Some(t) if !t.is_empty() => parse_time(t)?,
        _ => 0,
    };
    let r = days_from_civil(y, mo, d) * TICKS_PER_DAY + tod;
    in_range(r).then_some(r)
}

fn parse_date(s: &str) -> Option<(i64, i64, i64)> {
    if s.contains('-') {
        let mut it = s.split('-');
        let (y, m, d) = (it.next()?, it.next()?, it.next()?);
        if it.next().is_some() {
            return None;
        }
        Some((y.parse().ok()?, m.parse().ok()?, d.parse().ok()?))
    } else if s.contains('/') {
        let mut it = s.split('/');
        let (m, d, y) = (it.next()?, it.next()?, it.next()?);
        if it.next().is_some() {
            return None;
        }
        Some((y.parse().ok()?, m.parse().ok()?, d.parse().ok()?))
    } else {
        None
    }
}

/// `HH:mm[:ss[.fffffff]]` with optional `AM`/`PM`. Returns ticks of day (may equal a full day
/// only for 24:00:00, which is rejected).
pub fn parse_time(s: &str) -> Option<i64> {
    let up = s.trim().to_ascii_uppercase();
    let (body, pm) = if let Some(b) = up.strip_suffix("PM") {
        (b.trim(), Some(true))
    } else if let Some(b) = up.strip_suffix("AM") {
        (b.trim(), Some(false))
    } else {
        (up.as_str(), None)
    };
    let mut parts = body.split(':');
    let mut h: i64 = parts.next()?.parse().ok()?;
    let mi: i64 = parts.next()?.parse().ok()?;
    let sec_part = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let (s_i, frac) = match sec_part {
        None => (0, 0),
        Some(sp) => match sp.split_once('.') {
            None => (sp.parse::<i64>().ok()?, 0),
            Some((si, fr)) => {
                if fr.is_empty() || fr.len() > 7 || !fr.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let padded = format!("{fr:0<7}");
                (si.parse::<i64>().ok()?, padded.parse::<i64>().ok()?)
            }
        },
    };
    if let Some(is_pm) = pm {
        if !(1..=12).contains(&h) {
            return None;
        }
        h %= 12;
        if is_pm {
            h += 12;
        }
    }
    if !(0..24).contains(&h) || !(0..60).contains(&mi) || !(0..60).contains(&s_i) {
        return None;
    }
    Some(h * TICKS_PER_HOUR + mi * TICKS_PER_MINUTE + s_i * TICKS_PER_SECOND + frac)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip_and_known_points() {
        assert_eq!(days_from_civil(1, 1, 1), 0);
        assert_eq!(days_from_civil(1970, 1, 1), DAYS_TO_UNIX_EPOCH);
        assert_eq!(civil_from_days(0), (1, 1, 1));
        assert_eq!(
            civil_from_days(days_from_civil(9999, 12, 31)),
            (9999, 12, 31)
        );
        for d in (0..3_652_059).step_by(997) {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
        // MAX_TICKS is 9999-12-31 23:59:59.9999999.
        assert_eq!(format_ticks(MAX_TICKS), "9999-12-31 23:59:59.9999999");
    }

    #[test]
    fn parses_dx_date_forms() {
        assert_eq!(
            format_ticks(parse_datetime("2018-03-22 13:18:51.94944").unwrap()),
            "2018-03-22 13:18:51.9494400"
        );
        assert_eq!(
            format_ticks(parse_datetime("1/1/2009").unwrap()),
            "2009-01-01 00:00:00.0000000"
        );
        assert_eq!(
            format_ticks(parse_datetime("2024-01-28 10:00 PM").unwrap()),
            "2024-01-28 22:00:00.0000000"
        );
        assert!(parse_datetime("2024-13-01").is_none());
        assert_eq!(
            parse_time("18:22:00"),
            Some(18 * TICKS_PER_HOUR + 22 * TICKS_PER_MINUTE)
        );
    }

    #[test]
    fn add_months_clamps_day() {
        let jan31 = parse_datetime("2020-01-31 10:00:00").unwrap();
        assert_eq!(
            format_ticks(add_months(jan31, 1).unwrap()),
            "2020-02-29 10:00:00.0000000"
        );
        assert_eq!(
            format_ticks(add_months(jan31, -2).unwrap()),
            "2019-11-30 10:00:00.0000000"
        );
    }
}
