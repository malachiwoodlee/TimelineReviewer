//! .NET ticks (100 ns since 0001-01-01) <-> civil date text.
pub const TICKS_PER_SEC: i64 = 10_000_000;
pub const TICKS_PER_DAY: i64 = 86_400 * TICKS_PER_SEC;
/// Days from 0001-01-01 to 1970-01-01.
const UNIX_DAYS: i64 = 719_162;

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Whole days from 0001-01-01 to the given date. The generator's date arithmetic goes through
/// this, never through year-count multiplication (the M0 year-3600 bug).
pub fn days_since_year_1(y: i64, m: i64, d: i64) -> i64 {
    days_from_civil(y, m, d) + UNIX_DAYS
}

#[cfg(test)]
fn num(b: &[u8]) -> Option<i64> {
    let mut v = 0i64;
    for &c in b {
        if !c.is_ascii_digit() {
            return None;
        }
        v = v * 10 + (c - b'0') as i64;
    }
    Some(v)
}

/// Parse `yyyy-MM-dd HH:mm:ss[.fffffff]` to ticks (tests). None for empty or malformed.
#[cfg(test)]
pub fn parse_ts(s: &[u8]) -> Option<i64> {
    if s.len() < 19
        || s[4] != b'-'
        || s[7] != b'-'
        || s[10] != b' '
        || s[13] != b':'
        || s[16] != b':'
    {
        return None;
    }
    let (y, mo, d) = (num(&s[0..4])?, num(&s[5..7])?, num(&s[8..10])?);
    let (h, mi, se) = (num(&s[11..13])?, num(&s[14..16])?, num(&s[17..19])?);
    let mut frac = 0i64;
    if s.len() > 20 && s[19] == b'.' {
        let f = &s[20..s.len().min(27)];
        frac = num(f)? * 10i64.pow(7 - f.len() as u32);
    }
    Some(
        days_since_year_1(y, mo, d) * TICKS_PER_DAY
            + (h * 3600 + mi * 60 + se) * TICKS_PER_SEC
            + frac,
    )
}

/// Year of a ticks value (tests).
#[cfg(test)]
pub fn year_of(ticks: i64) -> i64 {
    civil_from_days(ticks.div_euclid(TICKS_PER_DAY) - UNIX_DAYS).0
}

/// Append `yyyy-MM-dd HH:mm:ss.fffffff` for the ticks value.
pub fn fmt_ts(ticks: i64, out: &mut String) {
    use std::fmt::Write;
    let days = ticks.div_euclid(TICKS_PER_DAY);
    let rem = ticks.rem_euclid(TICKS_PER_DAY);
    let (y, m, d) = civil_from_days(days - UNIX_DAYS);
    let secs = rem / TICKS_PER_SEC;
    let frac = rem % TICKS_PER_SEC;
    let _ = write!(
        out,
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}.{frac:07}",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        for s in [
            "2024-03-05 12:34:56.1234567",
            "0001-01-01 00:00:00.0000000",
            "1601-01-01 00:00:00.0000001",
        ] {
            let t = parse_ts(s.as_bytes()).unwrap();
            let mut o = String::new();
            fmt_ts(t, &mut o);
            assert_eq!(o, s);
        }
        assert_eq!(parse_ts(b"0001-01-01 00:00:00.0000000"), Some(0));
        assert_eq!(
            parse_ts(b"1970-01-01 00:00:00.0000000"),
            Some(621_355_968_000_000_000)
        );
        // FILETIME zero is 584,388 days after year 1.
        assert_eq!(days_since_year_1(1601, 1, 1), 584_388);
    }
}
