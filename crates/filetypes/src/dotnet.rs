// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! The few .NET behaviors the ported loaders lean on: `DateTime.Parse` for the formats these
//! tools write (invariant culture), fixed-format parsing, `[Flags]` enum text, `TimeSpan.Parse`,
//! `Path.GetExtension`, and Windows-1252 decoding. Everything here is pure and clock-free.

/// Ticks from 0001-01-01 to 1970-01-01.
const EPOCH_DAYS: i64 = 719_162;
const TICKS_PER_SECOND: i64 = 10_000_000;
const TICKS_PER_DAY: i64 = 86_400 * TICKS_PER_SECOND;

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of `days_from_civil`: (year, month, day) from days since 1970-01-01.
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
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
        2 if is_leap(y) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Ticks of a wall-clock value, or `None` when a field is out of range.
pub fn ticks_of(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64, frac: i64) -> Option<i64> {
    if !(1..=9999).contains(&y) || !(1..=12).contains(&mo) || d < 1 || d > days_in_month(y, mo) {
        return None;
    }
    if !(0..24).contains(&h)
        || !(0..60).contains(&mi)
        || !(0..60).contains(&s)
        || !(0..TICKS_PER_SECOND).contains(&frac)
    {
        return None;
    }
    let days = days_from_civil(y, mo, d) + EPOCH_DAYS;
    Some(days * TICKS_PER_DAY + ((h * 60 + mi) * 60 + s) * TICKS_PER_SECOND + frac)
}

/// Year of a tick count (`DateTime.Year`).
pub fn year_of(ticks: i64) -> i64 {
    civil_from_days(ticks.div_euclid(TICKS_PER_DAY) - EPOCH_DAYS).0
}

/// A parsed time: the wall-clock ticks as written plus the offset the text carried, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parsed {
    pub ticks: i64,
    pub offset_minutes: Option<i64>,
}

impl Parsed {
    /// The wall-clock ticks as written, ignoring any offset (`DateTimeOffset.DateTime`).
    pub fn as_written(self) -> i64 {
        self.ticks
    }
}

/// Day/month order for ambiguous `a/b/yyyy` dates (D-10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DateOrder {
    #[default]
    MonthFirst,
    DayFirst,
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

struct Cur<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Cur<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn skip_ws(&mut self) {
        while self.peek().is_some_and(|c| c == b' ' || c == b'\t') {
            self.i += 1;
        }
    }
    /// 1 to `max` digits.
    fn num(&mut self, max: usize) -> Option<i64> {
        let start = self.i;
        let mut v = 0i64;
        while self.i - start < max && self.peek().is_some_and(|c| c.is_ascii_digit()) {
            v = v * 10 + i64::from(self.b[self.i] - b'0');
            self.i += 1;
        }
        (self.i > start).then_some(v)
    }
    fn done(&self) -> bool {
        self.i >= self.b.len()
    }
}

/// `H:mm[:ss[.fffffff]] [AM|PM] [zone]`; returns (h, mi, s, frac, offset).
fn parse_time_part(c: &mut Cur) -> Option<(i64, i64, i64, i64, Option<i64>)> {
    let mut h = c.num(2)?;
    if !c.eat(b':') {
        // "3 PM" style
        c.skip_ws();
        return meridian(c, h, 0, 0, 0).map(|(h, o)| (h, 0, 0, 0, o));
    }
    let mi = c.num(2)?;
    let mut s = 0;
    let mut frac = 0;
    if c.eat(b':') {
        s = c.num(2)?;
        if c.eat(b'.') {
            let start = c.i;
            let mut digits = 0;
            let mut v = 0i64;
            while c.peek().is_some_and(|x| x.is_ascii_digit()) {
                if digits < 7 {
                    v = v * 10 + i64::from(c.b[c.i] - b'0');
                    digits += 1;
                }
                c.i += 1;
            }
            if c.i == start {
                return None;
            }
            frac = v * 10i64.pow(7 - digits);
        }
    }
    c.skip_ws();
    let (h2, off) = meridian(c, h, mi, s, frac)?;
    h = h2;
    Some((h, mi, s, frac, off))
}

/// Optional AM/PM, then optional zone. Returns the 24-hour hour and the offset.
fn meridian(c: &mut Cur, h: i64, _mi: i64, _s: i64, _f: i64) -> Option<(i64, Option<i64>)> {
    let mut hour = h;
    let rest = &c.b[c.i..];
    let up = |n: usize| -> String {
        rest.iter()
            .take(n)
            .map(|b| b.to_ascii_uppercase() as char)
            .collect()
    };
    if up(2) == "AM" || up(2) == "PM" {
        if !(1..=12).contains(&h) {
            return None;
        }
        let pm = up(2) == "PM";
        hour = if pm { (h % 12) + 12 } else { h % 12 };
        c.i += 2;
        c.skip_ws();
    }
    let off = parse_zone(c)?;
    Some((hour, off))
}

/// `Z`, `+hh[:mm]`, `-hhmm`, `UTC`, `GMT`; `Some(None)` when no zone is present.
fn parse_zone(c: &mut Cur) -> Option<Option<i64>> {
    c.skip_ws();
    if c.done() {
        return Some(None);
    }
    let rest = &c.b[c.i..];
    let word: String = rest
        .iter()
        .map(|b| b.to_ascii_uppercase() as char)
        .collect();
    if word == "Z" || word == "UTC" || word == "GMT" {
        c.i = c.b.len();
        return Some(Some(0));
    }
    let sign = match c.peek() {
        Some(b'+') => 1,
        Some(b'-') => -1,
        _ => return None,
    };
    c.i += 1;
    let hh = c.num(2)?;
    let mm = if c.eat(b':') {
        c.num(2)?
    } else {
        c.num(2).unwrap_or(0)
    };
    c.skip_ws();
    if !c.done() || hh > 14 || mm > 59 {
        return None;
    }
    Some(Some(sign * (hh * 60 + mm)))
}

fn parse_iso(s: &str) -> Option<Parsed> {
    let mut c = Cur {
        b: s.as_bytes(),
        i: 0,
    };
    let y = c.num(4)?;
    if c.i != 4 || !c.eat(b'-') {
        return None;
    }
    let mo = c.num(2)?;
    if !c.eat(b'-') {
        return None;
    }
    let d = c.num(2)?;
    if c.done() {
        return Some(Parsed {
            ticks: ticks_of(y, mo, d, 0, 0, 0, 0)?,
            offset_minutes: None,
        });
    }
    if !(c.eat(b'T') || c.eat(b't') || c.eat(b' ')) {
        return None;
    }
    c.skip_ws();
    let (h, mi, sec, frac, off) = parse_time_part(&mut c)?;
    if !c.done() {
        return None;
    }
    Some(Parsed {
        ticks: ticks_of(y, mo, d, h, mi, sec, frac)?,
        offset_minutes: off,
    })
}

fn parse_slash(s: &str, order: DateOrder) -> Option<Parsed> {
    let mut c = Cur {
        b: s.as_bytes(),
        i: 0,
    };
    let a = c.num(2)?;
    if !c.eat(b'/') {
        return None;
    }
    let b = c.num(2)?;
    if !c.eat(b'/') {
        return None;
    }
    let ystart = c.i;
    let mut y = c.num(4)?;
    if c.i - ystart == 2 {
        y += if y > 29 { 1900 } else { 2000 };
    } else if c.i - ystart != 4 {
        return None;
    }
    let (mo, d) = match order {
        DateOrder::MonthFirst => (a, b),
        DateOrder::DayFirst => (b, a),
    };
    c.skip_ws();
    let (h, mi, sec, frac, off) = if c.done() {
        (0, 0, 0, 0, None)
    } else {
        // .NET allows a 'T' too
        let _ = c.eat(b'T');
        parse_time_part(&mut c)?
    };
    if !c.done() {
        return None;
    }
    Some(Parsed {
        ticks: ticks_of(y, mo, d, h, mi, sec, frac)?,
        offset_minutes: off,
    })
}

/// `Mon Apr 02 2012 00:46:02`, `Apr 2, 2012 3:04 PM`, `02 Apr 2012`.
fn parse_textual(s: &str) -> Option<Parsed> {
    let mut month = None;
    let mut day = None;
    let mut year = None;
    let mut time_str: Option<&str> = None;
    let mut rest_tokens = Vec::new();
    for tok in s
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
    {
        let low = tok.to_ascii_lowercase();
        let head = &low[..low.len().min(3)];
        if WEEKDAYS.contains(&head) && low.chars().all(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        if let Some(i) = MONTHS
            .iter()
            .position(|m| *m == head)
            .filter(|_| low.chars().all(|c| c.is_ascii_alphabetic()) && month.is_none())
        {
            month = Some(i as i64 + 1);
            continue;
        }
        if tok.contains(':') {
            if time_str.is_some() {
                return None;
            }
            time_str = Some(tok);
            continue;
        }
        if tok.bytes().all(|b| b.is_ascii_digit()) {
            let v: i64 = tok.parse().ok()?;
            if tok.len() == 4 && year.is_none() {
                year = Some(v);
            } else if day.is_none() && tok.len() <= 2 {
                day = Some(v);
            } else {
                return None;
            }
            continue;
        }
        rest_tokens.push(tok);
    }
    let (month, day, year) = (month?, day?, year?);
    let mut tail = String::new();
    if let Some(t) = time_str {
        tail.push_str(t);
    }
    for t in rest_tokens {
        tail.push(' ');
        tail.push_str(t);
    }
    let (h, mi, sec, frac, off) = if tail.is_empty() {
        (0, 0, 0, 0, None)
    } else {
        let mut c = Cur {
            b: tail.as_bytes(),
            i: 0,
        };
        let r = parse_time_part(&mut c)?;
        if !c.done() {
            return None;
        }
        r
    };
    Some(Parsed {
        ticks: ticks_of(year, month, day, h, mi, sec, frac)?,
        offset_minutes: off,
    })
}

/// `DateTime.Parse` with the invariant culture, for the formats these tools write.
pub fn parse_datetime(text: &str, order: DateOrder) -> Option<Parsed> {
    let s = text.trim();
    if s.is_empty() {
        return None;
    }
    parse_iso(s)
        .or_else(|| parse_slash(s, order))
        .or_else(|| parse_time_first(s, order))
        .or_else(|| parse_textual(s))
}

/// `10:00 AM 1/2/2020` (Sigcheck's Date column): the time first, then a slash date.
fn parse_time_first(s: &str, order: DateOrder) -> Option<Parsed> {
    let toks: Vec<&str> = s.split_whitespace().collect();
    if toks.len() < 2 || !toks[0].contains(':') || !toks[toks.len() - 1].contains('/') {
        return None;
    }
    let date = toks[toks.len() - 1];
    let time = toks[..toks.len() - 1].join(" ");
    parse_slash(&format!("{date} {time}"), order)
}

/// RECmd's `LenientDateTimeConverter` (D-10): invariant formats first, then the culture
/// matching the Mac's region.
pub fn parse_datetime_lenient(text: &str, culture: DateOrder) -> Option<Parsed> {
    parse_datetime(text, DateOrder::MonthFirst).or_else(|| parse_datetime(text, culture))
}

/// `DateTime.TryParse(text)` with the current culture. Only the numeric `a/b/yyyy` forms depend
/// on the culture's order; the ISO and textual forms read the same in every culture.
pub fn parse_datetime_current(text: &str, culture: DateOrder) -> Option<Parsed> {
    parse_datetime(text, culture)
}

/// `DateTime.TryParseExact` for patterns made of `yyyy MM dd HH mm ss` and quoted/literal text.
pub fn parse_exact(text: &str, pattern: &str) -> Option<Parsed> {
    let t = text.as_bytes();
    let p = pattern.as_bytes();
    let (mut ti, mut pi) = (0, 0);
    let (mut y, mut mo, mut d, mut h, mut mi, mut s) = (None, None, None, 0, 0, 0);
    let take = |ti: &mut usize, n: usize| -> Option<i64> {
        let slice = t.get(*ti..*ti + n)?;
        if !slice.iter().all(u8::is_ascii_digit) {
            return None;
        }
        *ti += n;
        std::str::from_utf8(slice).ok()?.parse().ok()
    };
    while pi < p.len() {
        let rest = &pattern[pi..];
        if rest.starts_with("yyyy") {
            y = Some(take(&mut ti, 4)?);
            pi += 4;
        } else if rest.starts_with("MM") {
            mo = Some(take(&mut ti, 2)?);
            pi += 2;
        } else if rest.starts_with("dd") {
            d = Some(take(&mut ti, 2)?);
            pi += 2;
        } else if rest.starts_with("HH") {
            h = take(&mut ti, 2)?;
            pi += 2;
        } else if rest.starts_with("mm") {
            mi = take(&mut ti, 2)?;
            pi += 2;
        } else if rest.starts_with("ss") {
            s = take(&mut ti, 2)?;
            pi += 2;
        } else if p[pi] == b'\'' {
            let end = rest[1..].find('\'')? + 1;
            let lit = &rest[1..end];
            if !text.get(ti..)?.starts_with(lit) {
                return None;
            }
            ti += lit.len();
            pi += end + 1;
        } else {
            if t.get(ti) != Some(&p[pi]) {
                return None;
            }
            ti += 1;
            pi += 1;
        }
    }
    if ti != t.len() {
        return None;
    }
    Some(Parsed {
        ticks: ticks_of(y?, mo?, d?, h, mi, s, 0)?,
        offset_minutes: None,
    })
}

/// `[Flags]` enum `ToString` for a value: names ascending by value joined with ", ", the
/// number when a bit has no name, and `0` when there is no zero-valued name.
pub fn flags_to_string(names: &[(&str, u64)], value: u64) -> String {
    if value == 0 {
        return names
            .iter()
            .find(|(_, v)| *v == 0)
            .map_or_else(|| "0".to_string(), |(n, _)| (*n).to_string());
    }
    let mut sorted: Vec<&(&str, u64)> = names.iter().filter(|(_, v)| *v != 0).collect();
    sorted.sort_by_key(|(_, v)| *v);
    let mut left = value;
    let mut hit = Vec::new();
    for (n, v) in sorted.iter().rev() {
        if left & v == *v {
            hit.push(*n);
            left &= !v;
        }
    }
    if left != 0 {
        return value.to_string();
    }
    hit.reverse();
    hit.join(", ")
}

/// `TimeSpan.Parse`: `[-][d.]hh:mm:ss[.fffffff]`; returns ticks.
pub fn parse_timespan(text: &str) -> Option<i64> {
    let s = text.trim();
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let mut parts: Vec<&str> = s.splitn(3, ':').collect();
    if parts.len() < 2 {
        // A bare integer is a number of days.
        let days: i64 = s.parse().ok()?;
        let t = days * 86_400 * TICKS_PER_SECOND;
        return Some(if neg { -t } else { t });
    }
    let (days, hours) = match parts[0].split_once('.') {
        Some((d, h)) => (d.parse::<i64>().ok()?, h.parse::<i64>().ok()?),
        None => (0, parts[0].parse::<i64>().ok()?),
    };
    let mins: i64 = parts[1].parse().ok()?;
    let mut secs = 0i64;
    let mut frac = 0i64;
    if parts.len() == 3 {
        let sec_part = parts.pop()?;
        let (sp, fp) = sec_part.split_once('.').unwrap_or((sec_part, ""));
        secs = sp.parse().ok()?;
        if !fp.is_empty() {
            if fp.len() > 7 || !fp.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            frac = fp.parse::<i64>().ok()? * 10i64.pow(7 - fp.len() as u32);
        }
    }
    if hours > 23 || mins > 59 || secs > 59 {
        return None;
    }
    let t =
        ((days * 24 + hours) * 60 + mins) * 60 * TICKS_PER_SECOND + secs * TICKS_PER_SECOND + frac;
    Some(if neg { -t } else { t })
}

/// The characters `NumberStyles.AllowLeadingWhite` and `AllowTrailingWhite` accept: U+0009 to
/// U+000D and the space.
fn is_net_white(c: char) -> bool {
    matches!(c, '\u{9}'..='\u{d}' | ' ')
}

/// The part of a number's text .NET reads as the number: leading white space, the number, then
/// trailing white space, then NULs only (`Number.Parsing`'s `TrailingZeros`: "42\0" and
/// "42 \0\0" parse, "42\0 " and "4\u{0}2" don't).
fn number_body(text: &str) -> &str {
    text.trim_start_matches(is_net_white)
        .trim_end_matches('\0')
        .trim_end_matches(is_net_white)
}

/// `int.TryParse(text, NumberStyles.Integer, InvariantCulture)` for any width: surrounding
/// white space (and trailing NULs), one leading sign, ASCII digits. Empty and white-space-only
/// text fails.
pub fn parse_integer_style(text: &str) -> Option<i128> {
    let t = number_body(text);
    let (neg, digits) = match t.as_bytes().first()? {
        b'+' => (false, &t[1..]),
        b'-' => (true, &t[1..]),
        _ => (false, t),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: i128 = digits.parse().ok()?;
    Some(if neg { -n } else { n })
}

/// `int.TryParse` / `int.Parse` (`NumberStyles.Integer`): [`parse_integer_style`] in range.
pub fn parse_i32_style(text: &str) -> Option<i32> {
    parse_integer_style(text).and_then(|n| i32::try_from(n).ok())
}

/// `long.TryParse` / `long.Parse` (`NumberStyles.Integer`).
pub fn parse_i64_style(text: &str) -> Option<i64> {
    parse_integer_style(text).and_then(|n| i64::try_from(n).ok())
}

/// `ulong.TryParse` / `ulong.Parse` (`NumberStyles.Integer`).
pub fn parse_u64_style(text: &str) -> Option<u64> {
    parse_integer_style(text).and_then(|n| u64::try_from(n).ok())
}

/// `double.TryParse(text, NumberStyles.Float | NumberStyles.AllowThousands, InvariantCulture)`:
/// surrounding white space (and trailing NULs), a sign, digits with `,` group separators before the decimal point
/// (a separator needs a digit before it), an optional fraction and exponent, and the symbols
/// `Infinity` and `NaN` (any case).
pub fn parse_float_style(text: &str) -> Option<f64> {
    let t = number_body(text);
    let (neg, body) = match t.as_bytes().first()? {
        b'+' => (false, &t[1..]),
        b'-' => (true, &t[1..]),
        _ => (false, t),
    };
    let sign = if neg { -1.0 } else { 1.0 };
    if body.eq_ignore_ascii_case("infinity") {
        return Some(sign * f64::INFINITY);
    }
    if body.eq_ignore_ascii_case("nan") {
        return Some(f64::NAN);
    }
    let b = body.as_bytes();
    let mut i = 0;
    let mut clean = String::new();
    let mut digits = 0;
    while i < b.len() && (b[i].is_ascii_digit() || (b[i] == b',' && digits > 0)) {
        if b[i] != b',' {
            clean.push(char::from(b[i]));
            digits += 1;
        }
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        clean.push('.');
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            clean.push(char::from(b[i]));
            digits += 1;
            i += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        clean.push('e');
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            clean.push(char::from(b[i]));
            i += 1;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            clean.push(char::from(b[i]));
            i += 1;
        }
        if i == start {
            return None;
        }
    }
    if i != b.len() {
        return None;
    }
    let v: f64 = clean.parse().ok()?;
    Some(sign * v)
}

/// `Path.GetExtension`: from the last `.` after the last separator, `""` when there is none or
/// the dot is last.
pub fn path_get_extension(path: &str) -> String {
    let start = path.rfind(['/', '\\', ':']).map_or(0, |i| i + 1);
    match path[start..].rfind('.') {
        Some(i) if start + i + 1 < path.len() => path[start + i..].to_string(),
        _ => String::new(),
    }
}

/// Windows-1252 bytes to text (the 0x80-0x9F block differs from Latin-1).
pub fn decode_cp1252(bytes: &[u8]) -> String {
    const HIGH: [char; 32] = [
        '\u{20AC}', '\u{81}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{8D}',
        '\u{017D}', '\u{8F}', '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}',
        '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}',
        '\u{9D}', '\u{017E}', '\u{0178}',
    ];
    bytes
        .iter()
        .map(|&b| match b {
            0x80..=0x9F => HIGH[usize::from(b - 0x80)],
            _ => char::from(b),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(text: &str) -> Option<Parsed> {
        parse_datetime(text, DateOrder::MonthFirst)
    }

    #[test]
    fn ticks_match_dotnet_constants() {
        assert_eq!(
            ticks_of(1970, 1, 1, 0, 0, 0, 0),
            Some(621_355_968_000_000_000)
        );
        assert_eq!(ticks_of(1, 1, 1, 0, 0, 0, 0), Some(0));
        assert_eq!(
            ticks_of(9999, 12, 31, 23, 59, 59, 9_999_999),
            Some(3_155_378_975_999_999_999)
        );
        assert_eq!(year_of(0), 1);
        assert_eq!(year_of(621_355_968_000_000_000), 1970);
    }

    #[test]
    fn number_text_accepts_trailing_nuls_after_white_space_only() {
        for ok in ["42\0", "42\0\0", "42 \0", " 42\t\0\0", "+42\0", "-0\0"] {
            assert!(parse_integer_style(ok).is_some(), "{ok:?}");
        }
        for bad in ["42\0 ", "4\u{0}2", "\0", "\u{0}42", "42\0\t", "\0\0"] {
            assert_eq!(parse_integer_style(bad), None, "{bad:?}");
        }
        assert_eq!(parse_integer_style("42\0"), Some(42));
        assert_eq!(parse_float_style("1.5\0"), Some(1.5));
        assert_eq!(parse_float_style("1e3 \0\0"), Some(1000.0));
        assert_eq!(parse_float_style("Infinity\0"), Some(f64::INFINITY));
        assert_eq!(parse_float_style("1.5\0 "), None);
        assert_eq!(parse_float_style("1\u{0}2"), None);
        // Width checks apply after the text parses.
        assert_eq!(parse_i32_style("2147483647\0"), Some(i32::MAX));
        assert_eq!(parse_i32_style("2147483648"), None);
        assert_eq!(parse_u64_style("-1"), None);
        assert_eq!(parse_i64_style(" -9223372036854775808\0"), Some(i64::MIN));
    }

    #[test]
    fn iso_forms() {
        let base = ticks_of(2024, 1, 2, 3, 4, 5, 0).unwrap();
        assert_eq!(
            t("2024-01-02 03:04:05").unwrap(),
            Parsed {
                ticks: base,
                offset_minutes: None
            }
        );
        assert_eq!(t("2024-01-02T03:04:05").unwrap().ticks, base);
        assert_eq!(t("2024-01-02T03:04:05Z").unwrap().offset_minutes, Some(0));
        let off = t("2024-01-02T03:04:05.1234567-05:00").unwrap();
        assert_eq!(off.ticks, base + 1_234_567);
        assert_eq!(off.offset_minutes, Some(-300));
        assert_eq!(off.as_written(), base + 1_234_567);
        assert_eq!(
            t("2024-01-02").unwrap().ticks,
            ticks_of(2024, 1, 2, 0, 0, 0, 0).unwrap()
        );
    }

    #[test]
    fn us_and_textual_forms() {
        assert_eq!(
            t("1/2/2024 3:04:05 PM").unwrap().ticks,
            ticks_of(2024, 1, 2, 15, 4, 5, 0).unwrap()
        );
        assert_eq!(
            t("12/31/2024 12:00:00 AM").unwrap().ticks,
            ticks_of(2024, 12, 31, 0, 0, 0, 0).unwrap()
        );
        assert_eq!(
            t("Mon Apr 02 2012 00:46:02").unwrap().ticks,
            ticks_of(2012, 4, 2, 0, 46, 2, 0).unwrap()
        );
        assert_eq!(
            t("02 Apr 2012").unwrap().ticks,
            ticks_of(2012, 4, 2, 0, 0, 0, 0).unwrap()
        );
        assert_eq!(
            t("10:00 AM 1/2/2020").unwrap().ticks,
            ticks_of(2020, 1, 2, 10, 0, 0, 0).unwrap()
        );
        assert_eq!(t("nonsense"), None);
        assert_eq!(t("2024-13-02"), None);
        assert_eq!(t(""), None);
    }

    #[test]
    fn lenient_reads_day_first_when_month_first_fails() {
        let p = parse_datetime_lenient("25/01/2024 10:00:00", DateOrder::DayFirst).unwrap();
        assert_eq!(p.ticks, ticks_of(2024, 1, 25, 10, 0, 0, 0).unwrap());
        // Invariant first: an ambiguous date reads month-first even in a day-first region.
        let amb = parse_datetime_lenient("03/04/2024", DateOrder::DayFirst).unwrap();
        assert_eq!(amb.ticks, ticks_of(2024, 3, 4, 0, 0, 0, 0).unwrap());
        let cur = parse_datetime_current("03/04/2024", DateOrder::DayFirst).unwrap();
        assert_eq!(cur.ticks, ticks_of(2024, 4, 3, 0, 0, 0, 0).unwrap());
        assert_eq!(
            parse_datetime_lenient("25/01/2024", DateOrder::MonthFirst),
            None
        );
    }

    #[test]
    fn exact_formats() {
        assert!(parse_exact("2024-01-02 03:04:05", "yyyy-MM-dd HH:mm:ss").is_some());
        assert!(parse_exact("2024-01-02 03:04", "yyyy-MM-dd HH:mm:ss").is_none());
        assert!(parse_exact("2024-01-02T03:04:05Z", "yyyy-MM-dd'T'HH:mm:ss'Z'").is_some());
        assert!(parse_exact("2024-01-02T03:04:05", "yyyy-MM-dd'T'HH:mm:ss'Z'").is_none());
        assert!(parse_exact("01/02/2024 03:04:05", "MM/dd/yyyy HH:mm:ss").is_some());
    }

    #[test]
    fn flags_text() {
        let names = [
            ("ReadOnly", 1),
            ("Hidden", 2),
            ("System", 4),
            ("Directory", 0x10),
        ];
        assert_eq!(flags_to_string(&names, 0x13), "ReadOnly, Hidden, Directory");
        assert_eq!(flags_to_string(&names, 0), "0");
        assert_eq!(flags_to_string(&names, 0x100), "256");
    }

    #[test]
    fn timespan_and_path() {
        assert_eq!(parse_timespan("00:00:01.5"), Some(15_000_000));
        assert_eq!(
            parse_timespan("1.02:03:04"),
            Some(((24 + 2) * 3600 + 3 * 60 + 4) * TICKS_PER_SECOND)
        );
        assert_eq!(parse_timespan("1"), Some(TICKS_PER_DAY));
        assert_eq!(parse_timespan("x"), None);
        assert_eq!(path_get_extension("C:\\a.b\\c"), "");
        assert_eq!(path_get_extension("c.txt"), ".txt");
        assert_eq!(path_get_extension("c."), "");
        assert_eq!(decode_cp1252(&[0x80, 0x41, 0xE9]), "\u{20AC}Aé");
    }

    #[test]
    fn number_styles_match_net() {
        assert_eq!(parse_integer_style(" +12\t"), Some(12));
        assert_eq!(parse_integer_style("-0"), Some(0));
        assert_eq!(parse_integer_style(""), None);
        assert_eq!(parse_integer_style("   "), None);
        assert_eq!(parse_integer_style("1,000"), None);
        assert_eq!(parse_integer_style("5.0"), None);
        assert_eq!(parse_integer_style("+"), None);
        assert_eq!(parse_float_style(" 1,234.5e1 "), Some(12345.0));
        assert_eq!(parse_float_style(".5"), Some(0.5));
        assert_eq!(parse_float_style("5."), Some(5.0));
        assert_eq!(parse_float_style("-Infinity"), Some(f64::NEG_INFINITY));
        assert!(parse_float_style("nan").unwrap().is_nan());
        assert_eq!(parse_float_style("inf"), None);
        assert_eq!(parse_float_style(",5"), None);
        assert_eq!(parse_float_style("1.2,3"), None);
        assert_eq!(parse_float_style("1e"), None);
        assert_eq!(parse_float_style(" "), None);
    }
}
