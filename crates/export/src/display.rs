//! Display text for typed cells (SPEC §3.4.3) and the .NET-style date-time format (Z-01).
//! CSV writes this text; XLSX writes it for timestamps and durations (D-14).

use timeline_reviewer_core::Value;
use timeline_reviewer_core::numfmt::{self, Culture};
use timeline_reviewer_core::wintz;

/// Default display format (Z-01): what TLE's settings defaults sets in TLE.
pub const DEFAULT_DATE_TIME_FORMAT: &str = "yyyy-MM-dd HH:mm:ss";

const TICKS_PER_SECOND: i64 = 10_000_000;
const TICKS_PER_DAY: i64 = 864_000_000_000;
/// `DateTime.MaxValue.Ticks`.
const MAX_DATE_TICKS: i64 = 3_155_378_975_999_999_999;
/// Days from 0001-01-01 to 1970-01-01.
const DAYS_TO_UNIX_EPOCH: i64 = 719_162;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Lit(String),
    Year(usize),
    Month(usize),
    Day(usize),
    Hour24(usize),
    Hour12(usize),
    Minute(usize),
    Second(usize),
    /// `f` run: fixed digits.
    Frac(usize),
    /// `F` run: trailing zeros trimmed.
    FracTrim(usize),
    Meridiem(usize),
    /// `g` run: era name (any run length).
    Era,
    /// `z` run: UTC offset, hours only / two digits / `+hh:mm`.
    Zone(usize),
    /// `K`: time-zone info; empty for Unspecified, `Z` for Utc, `+hh:mm` for Local.
    Kind,
}

/// .NET `DateTimeKind`: what `z`, `zz`, `zzz`, and `K` show for a value. The loaders decide
/// it per column (SPEC 3.5.5: as-written timestamps are Unspecified, converted ones Utc).
///
/// The offsets come from `core::wintz`, the .NET algorithms over the Windows zone rules for the
/// Local zone (a thread pin, the shell's setting, or the Mac's zone mapped to its Windows zone),
/// so export agrees with the loaders. Nothing here reads the host's tz database.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DateKind {
    /// `z` is the local offset (D-5 stand-in: this Mac's zone), `K` is empty. A wall time in a
    /// spring-forward gap or a repeated fall-back hour takes the standard offset.
    #[default]
    Unspecified,
    /// `z` is `+00:00`, `K` is `Z`.
    Utc,
    /// `z` and `K` are the local offset. A wall time in a repeated fall-back hour takes the
    /// standard offset.
    Local,
    /// Local, and the wall time is the daylight copy of a repeated hour (`DateTime`'s ambiguous
    /// bit): `z` and `K` show the daylight offset.
    /// A loader reports it per cell (`Row::kinds`), never per column.
    LocalAmbiguousDst,
}

impl From<wintz::Kind> for DateKind {
    fn from(k: wintz::Kind) -> Self {
        match k {
            wintz::Kind::Unspecified => DateKind::Unspecified,
            wintz::Kind::Utc => DateKind::Utc,
            wintz::Kind::Local => DateKind::Local,
            wintz::Kind::LocalAmbiguousDst => DateKind::LocalAmbiguousDst,
        }
    }
}

impl DateKind {
    fn wintz_kind(self) -> wintz::Kind {
        match self {
            DateKind::Unspecified => wintz::Kind::Unspecified,
            DateKind::Utc => wintz::Kind::Utc,
            DateKind::Local => wintz::Kind::Local,
            DateKind::LocalAmbiguousDst => wintz::Kind::LocalAmbiguousDst,
        }
    }
}

/// Where `z` and `K` get their offset.
#[derive(Clone, Copy)]
enum OffsetSource {
    /// `TimeZoneInfo.Local`, through `core::wintz`.
    Local,
    /// A caller-supplied offset in minutes.
    Fixed(i32),
}

/// A compiled .NET custom date-time format string (`yyyy MM dd HH hh mm ss f…fffffff F…FFFFFFF
/// tt MMM ddd g z zz zzz K %c \c 'lit'`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DateTimeFormat {
    tokens: Vec<Token>,
}

impl DateTimeFormat {
    pub fn parse(fmt: &str) -> Self {
        let chars: Vec<char> = fmt.chars().collect();
        let mut tokens = Vec::new();
        let mut lit = String::new();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let run = chars[i..].iter().take_while(|&&d| d == c).count();
            let tok = match c {
                'y' => Some(Token::Year(run)),
                'M' => Some(Token::Month(run)),
                'd' => Some(Token::Day(run)),
                'H' => Some(Token::Hour24(run)),
                'h' => Some(Token::Hour12(run)),
                'm' => Some(Token::Minute(run)),
                's' => Some(Token::Second(run)),
                'f' => Some(Token::Frac(run.min(7))),
                'F' => Some(Token::FracTrim(run.min(7))),
                't' => Some(Token::Meridiem(run)),
                'g' => Some(Token::Era),
                'z' => Some(Token::Zone(run)),
                'K' => Some(Token::Kind),
                _ => None,
            };
            if let Some(t) = tok {
                if !lit.is_empty() {
                    tokens.push(Token::Lit(std::mem::take(&mut lit)));
                }
                tokens.push(t);
                i += run;
                continue;
            }
            match c {
                '\'' | '"' => {
                    // Quoted literal up to the matching quote.
                    i += 1;
                    while i < chars.len() && chars[i] != c {
                        lit.push(chars[i]);
                        i += 1;
                    }
                    i += 1;
                }
                '\\' => {
                    if let Some(&n) = chars.get(i + 1) {
                        lit.push(n);
                    }
                    i += 2;
                }
                '%' => {
                    // `%c` formats `c` as a one-character custom format, so `%d` is the day
                    // number and `%%` or a trailing `%` is an error in .NET; here it stays a
                    // literal `%`.
                    match chars.get(i + 1) {
                        Some(&n) if n != '%' => {
                            if let Some(t) = single_token(n) {
                                if !lit.is_empty() {
                                    tokens.push(Token::Lit(std::mem::take(&mut lit)));
                                }
                                tokens.push(t);
                            } else {
                                lit.push(n);
                            }
                            i += 2;
                        }
                        _ => {
                            lit.push('%');
                            i += 1;
                        }
                    }
                }
                _ => {
                    lit.push(c);
                    i += 1;
                }
            }
        }
        if !lit.is_empty() {
            tokens.push(Token::Lit(lit));
        }
        Self { tokens }
    }

    /// Formats ticks as an Unspecified-kind date (the .NET default): `K` is empty and `z`
    /// shows this Mac's local offset. Values outside 0001-01-01..=9999-12-31 can't be a
    /// calendar date, so they show as the raw decimal tick count rather than a wrong date.
    pub fn format(&self, ticks: i64) -> String {
        self.format_kind(ticks, DateKind::Unspecified)
    }

    /// Formats ticks as a date of the given kind: Utc shows `+00:00` and `Z`; Local and
    /// Unspecified show the local offset at that wall time (`TimeZoneInfo.Local` on Windows
    /// rules, `core::wintz`), and `K` is the offset for Local and empty for Unspecified.
    pub fn format_kind(&self, ticks: i64, kind: DateKind) -> String {
        self.format_inner(ticks, OffsetSource::Local, kind)
    }

    /// Formats ticks as a Local-kind date at a given `offset_minutes` from UTC.
    pub fn format_with_offset(&self, ticks: i64, offset_minutes: i32) -> String {
        self.format_inner(ticks, OffsetSource::Fixed(offset_minutes), DateKind::Local)
    }

    /// Like [`format_kind`](Self::format_kind) with the local offset supplied by the caller
    /// (so tests and callers with their own zone data don't depend on the Local zone). Utc
    /// ignores `offset_minutes`.
    pub fn format_kind_with_offset(
        &self,
        ticks: i64,
        kind: DateKind,
        offset_minutes: i32,
    ) -> String {
        self.format_inner(ticks, OffsetSource::Fixed(offset_minutes), kind)
    }

    fn format_inner(&self, ticks: i64, src: OffsetSource, kind: DateKind) -> String {
        let mut out = String::with_capacity(32);
        self.format_into(&mut out, ticks, src, kind);
        out
    }

    /// [`format_kind`](Self::format_kind) appended to `out`: the search and page paths format
    /// millions of cells and reuse one buffer instead of allocating a string per cell.
    pub fn format_kind_into(&self, out: &mut String, ticks: i64, kind: DateKind) {
        self.format_into(out, ticks, OffsetSource::Local, kind);
    }

    fn format_into(&self, out: &mut String, ticks: i64, src: OffsetSource, kind: DateKind) {
        if !(0..=MAX_DATE_TICKS).contains(&ticks) {
            out.push_str(&ticks.to_string());
            return;
        }
        let start = out.len();
        let days = ticks / TICKS_PER_DAY;
        let tod = ticks % TICKS_PER_DAY;
        let (year, month, day) = civil_from_days(days - DAYS_TO_UNIX_EPOCH);
        let dow = ((days + 1) % 7) as usize; // 0001-01-01 was a Monday
        let secs = tod / TICKS_PER_SECOND;
        let frac = (tod % TICKS_PER_SECOND) as u32;
        let (hour, minute, second) = (secs / 3600, (secs / 60) % 60, secs % 60);
        let zone = wintz::local();
        let dt = wintz::DateTime::new(ticks, kind.wintz_kind());
        // `FormatCustomized` starts time-only and clears that at the first d, M or y token
        // (DateTimeFormat.cs:570, 614, 659); `z` of a 0001-01-01 value uses it.
        let mut time_only = true;
        for t in &self.tokens {
            if matches!(t, Token::Day(_) | Token::Month(_) | Token::Year(_)) {
                time_only = false;
            }
            match *t {
                Token::Lit(ref s) => out.push_str(s),
                Token::Year(n) => match n {
                    1 => push_padded(out, year % 100, 1),
                    2 => push_padded(out, year % 100, 2),
                    n => push_padded(out, year, n),
                },
                Token::Month(n) => match n {
                    1 => push_padded(out, i64::from(month), 1),
                    2 => push_padded(out, i64::from(month), 2),
                    3 => out.push_str(&MONTHS[month as usize - 1][..3]),
                    _ => out.push_str(MONTHS[month as usize - 1]),
                },
                Token::Day(n) => match n {
                    1 => push_padded(out, i64::from(day), 1),
                    2 => push_padded(out, i64::from(day), 2),
                    3 => out.push_str(&DAYS[dow][..3]),
                    _ => out.push_str(DAYS[dow]),
                },
                Token::Hour24(n) => push_num(out, hour, n),
                Token::Hour12(n) => {
                    let h = match hour % 12 {
                        0 => 12,
                        h => h,
                    };
                    push_num(out, h, n);
                }
                Token::Minute(n) => push_num(out, minute, n),
                Token::Second(n) => push_num(out, second, n),
                Token::Frac(n) => {
                    let digits = frac_digits(frac);
                    let s = std::str::from_utf8(&digits).unwrap_or("0000000");
                    out.push_str(&s[..n]);
                }
                Token::FracTrim(n) => {
                    let digits = frac_digits(frac);
                    let s = std::str::from_utf8(&digits).unwrap_or("0000000");
                    let t = s[..n].trim_end_matches('0');
                    if t.is_empty() {
                        if out.len() > start && out.ends_with('.') {
                            out.pop();
                        }
                    } else {
                        out.push_str(t);
                    }
                }
                Token::Meridiem(n) => {
                    let am = hour < 12;
                    if n == 1 {
                        out.push(if am { 'A' } else { 'P' });
                    } else {
                        out.push_str(if am { "AM" } else { "PM" });
                    }
                }
                Token::Era => out.push_str("A.D."),
                Token::Zone(n) => match src {
                    OffsetSource::Local => out.push_str(&zone.format_offset_z(dt, n, time_only)),
                    OffsetSource::Fixed(m) => {
                        let offset = if kind == DateKind::Utc { 0 } else { m };
                        let sign = if offset < 0 { '-' } else { '+' };
                        let (h, mm) = (offset.unsigned_abs() / 60, offset.unsigned_abs() % 60);
                        match n {
                            1 => out.push_str(&format!("{sign}{h}")),
                            2 => out.push_str(&format!("{sign}{h:02}")),
                            _ => out.push_str(&format!("{sign}{h:02}:{mm:02}")),
                        }
                    }
                },
                Token::Kind => match src {
                    OffsetSource::Local => out.push_str(&zone.format_k(dt)),
                    OffsetSource::Fixed(m) => match kind {
                        DateKind::Unspecified => {}
                        DateKind::Utc => out.push('Z'),
                        DateKind::Local | DateKind::LocalAmbiguousDst => {
                            let sign = if m < 0 { '-' } else { '+' };
                            let (h, mm) = (m.unsigned_abs() / 60, m.unsigned_abs() % 60);
                            out.push_str(&format!("{sign}{h:02}:{mm:02}"));
                        }
                    },
                },
            }
        }
    }
}

/// The token for a one-character format after `%`.
fn single_token(c: char) -> Option<Token> {
    Some(match c {
        'y' => Token::Year(1),
        'M' => Token::Month(1),
        'd' => Token::Day(1),
        'H' => Token::Hour24(1),
        'h' => Token::Hour12(1),
        'm' => Token::Minute(1),
        's' => Token::Second(1),
        'f' => Token::Frac(1),
        'F' => Token::FracTrim(1),
        't' => Token::Meridiem(1),
        'g' => Token::Era,
        'z' => Token::Zone(1),
        'K' => Token::Kind,
        _ => return None,
    })
}

/// Ticks of 1899-12-30, Excel's day zero (serial 0).
const EXCEL_EPOCH_TICKS: i64 = 693_593 * TICKS_PER_DAY;
/// Excel serials below 61 (1900-03-01) are skewed by its 1900 leap-year bug; those dates stay text.
const EXCEL_MIN_SERIAL: i64 = 61;

/// Excel serial day number for `ticks`, cut to whole milliseconds (Excel's limit, E-03), or
/// `None` before 1900-03-01 or past 9999-12-31, which stay text.
pub fn excel_serial(ticks: i64) -> Option<f64> {
    if !(0..=MAX_DATE_TICKS).contains(&ticks) {
        return None;
    }
    let ms = (ticks - EXCEL_EPOCH_TICKS).div_euclid(10_000);
    let serial = ms as f64 / 86_400_000.0;
    (serial >= EXCEL_MIN_SERIAL as f64).then_some(serial)
}

impl DateTimeFormat {
    /// The Excel number format with the same look, or `None` when Excel can't show it: more
    /// than 3 fraction digits, trimmed fractions, era, zone, ambiguous `m`, 12-hour clock
    /// without a meridiem, and the like. Those dates export as display text instead.
    pub fn excel_number_format(&self) -> Option<String> {
        let is_hour = |t: Option<&Token>| matches!(t, Some(Token::Hour24(_) | Token::Hour12(_)));
        let has_meridiem = self.tokens.iter().any(|t| matches!(t, Token::Meridiem(_)));
        let has12 = self.tokens.iter().any(|t| matches!(t, Token::Hour12(_)));
        let has24 = self.tokens.iter().any(|t| matches!(t, Token::Hour24(_)));
        if has_meridiem != has12 || (has12 && has24) {
            return None;
        }
        let mut out = String::new();
        for (i, t) in self.tokens.iter().enumerate() {
            // Neighbours, looking past one literal, decide whether Excel reads `m` as minutes.
            let prev = match i.checked_sub(1).map(|j| &self.tokens[j]) {
                Some(Token::Lit(_)) => i.checked_sub(2).map(|j| &self.tokens[j]),
                other => other,
            };
            let next = match self.tokens.get(i + 1) {
                Some(Token::Lit(_)) => self.tokens.get(i + 2),
                other => other,
            };
            let near_time = is_hour(prev) || matches!(next, Some(Token::Second(_)));
            match t {
                Token::Lit(l) => {
                    for c in l.chars() {
                        match c {
                            '"' => return None,
                            ' ' | '-' | '/' | ':' | '.' | ',' | '(' | ')' => out.push(c),
                            c => {
                                out.push('"');
                                out.push(c);
                                out.push('"');
                            }
                        }
                    }
                }
                Token::Year(2) => out.push_str("yy"),
                Token::Year(3 | 4) => out.push_str("yyyy"),
                Token::Month(n) if !near_time => {
                    out.push_str(match n {
                        1 => "m",
                        2 => "mm",
                        3 => "mmm",
                        _ => "mmmm",
                    });
                }
                Token::Day(n) => out.push_str(match n {
                    1 => "d",
                    2 => "dd",
                    3 => "ddd",
                    _ => "dddd",
                }),
                Token::Hour24(n) | Token::Hour12(n) => {
                    out.push_str(if *n >= 2 { "hh" } else { "h" })
                }
                Token::Minute(n) if near_time => out.push_str(if *n >= 2 { "mm" } else { "m" }),
                Token::Second(n) => out.push_str(if *n >= 2 { "ss" } else { "s" }),
                // Excel only reads `.000` as fractional seconds straight after the seconds
                // field and a `.`; anywhere else it is a literal, so the date stays text.
                Token::Frac(n)
                    if *n <= 3
                        && i >= 2
                        && matches!(&self.tokens[i - 1], Token::Lit(l) if l == ".")
                        && matches!(self.tokens[i - 2], Token::Second(_)) =>
                {
                    out.extend(std::iter::repeat_n('0', *n));
                }
                Token::Meridiem(1) => out.push_str("A/P"),
                Token::Meridiem(_) => out.push_str("AM/PM"),
                _ => return None,
            }
        }
        (!out.is_empty()).then_some(out)
    }
}

impl Default for DateTimeFormat {
    fn default() -> Self {
        Self::parse(DEFAULT_DATE_TIME_FORMAT)
    }
}

fn push_num(out: &mut String, v: i64, width: usize) {
    push_padded(out, v, if width >= 2 { 2 } else { 1 });
}

/// `v` in decimal, zero-padded to at least `width` digits, without allocating (`{v:0width$}` for
/// a non-negative `v`; a date field never is negative).
fn push_padded(out: &mut String, v: i64, width: usize) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    let mut n = v.unsigned_abs();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if v < 0 {
        out.push('-');
    }
    for _ in (buf.len() - i)..width {
        out.push('0');
    }
    out.push_str(std::str::from_utf8(&buf[i..]).unwrap_or("0"));
}

/// The seven digits of a tick fraction, zero-padded (`{frac:07}`).
fn frac_digits(frac: u32) -> [u8; 7] {
    let mut d = [b'0'; 7];
    let mut n = frac;
    for slot in d.iter_mut().rev() {
        *slot = b'0' + (n % 10) as u8;
        n /= 10;
    }
    d
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian (Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// TimeSpan text `[-][d.]hh:mm:ss[.fffffff]` (the .NET "c" format).
pub fn format_duration(ticks: i64) -> String {
    let neg = ticks < 0;
    let t = ticks.unsigned_abs();
    let tps = TICKS_PER_SECOND as u64;
    let days = t / (TICKS_PER_DAY as u64);
    let rem = t % (TICKS_PER_DAY as u64);
    let secs = rem / tps;
    let frac = rem % tps;
    let mut s = String::new();
    if neg {
        s.push('-');
    }
    if days > 0 {
        s.push_str(&format!("{days}."));
    }
    s.push_str(&format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    ));
    if frac > 0 {
        s.push_str(&format!(".{frac:07}"));
    }
    s
}

/// `double.ToString` with the invariant culture (see [`timeline_reviewer_core::numfmt`]):
/// `Infinity`, `-Infinity`, `NaN`.
pub fn format_double(v: f64) -> String {
    numfmt::format_double(v, Culture::Invariant)
}

/// `double.ToString` with the current culture, which the grid and export display use:
/// `∞`, `-∞`, `NaN`.
pub fn format_double_current(v: f64) -> String {
    numfmt::format_double(v, Culture::Current)
}

/// Display text of one cell (null is blank, D-1; bool is `True`/`False`, Q13 default). Dates
/// are Unspecified kind; see [`display_text_kind`].
pub fn display_text(v: &Value, fmt: &DateTimeFormat) -> String {
    display_text_kind(v, fmt, DateKind::Unspecified)
}

/// [`display_text`] for a column whose timestamps have the given kind.
pub fn display_text_kind(v: &Value, fmt: &DateTimeFormat, kind: DateKind) -> String {
    match v {
        Value::Null => String::new(),
        Value::Text(s) => s.clone(),
        Value::Int64(i) => i.to_string(),
        Value::UInt64(u) => u.to_string(),
        Value::Double(d) => format_double_current(*d),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Ticks(t) => fmt.format_kind(t.0, kind),
        Value::Duration(d) => format_duration(*d),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_format_is_z01() {
        assert_eq!(DEFAULT_DATE_TIME_FORMAT, "yyyy-MM-dd HH:mm:ss");
        let f = DateTimeFormat::default();
        // 2021-03-04 05:06:07.1234567
        let ticks = 637_504_311_671_234_567;
        assert_eq!(f.format(ticks), "2021-03-04 05:06:07");
        assert_eq!(f.format(0), "0001-01-01 00:00:00");
        assert_eq!(f.format(MAX_DATE_TICKS), "9999-12-31 23:59:59");
        let seven = DateTimeFormat::parse("yyyy-MM-dd HH:mm:ss.fffffff");
        assert_eq!(seven.format(ticks), "2021-03-04 05:06:07.1234567");
    }

    #[test]
    fn filetime_zero_year_1601() {
        // 1601-01-01 = 504,911,232,000,000,000 ticks.
        assert_eq!(
            DateTimeFormat::default().format(504_911_232_000_000_000),
            "1601-01-01 00:00:00"
        );
    }

    #[test]
    fn tokens() {
        let f = DateTimeFormat::parse("ddd MMM d, yy h:mm:ss.FFF tt 'x'");
        // 2021-03-04 17:06:07.1200000 is a Thursday.
        assert_eq!(
            f.format(637_504_743_671_200_000),
            "Thu Mar 4, 21 5:06:07.12 PM x"
        );
        let g = DateTimeFormat::parse("HH:mm:ss.FFF");
        assert_eq!(g.format(637_504_743_670_000_000), "17:06:07");
    }

    #[test]
    fn percent_k_z_g_tokens() {
        let t = 637_504_743_671_234_567; // 2021-03-04 17:06:07.1234567
        assert_eq!(DateTimeFormat::parse("%d").format(t), "4");
        assert_eq!(DateTimeFormat::parse("%dd").format(t), "44");
        assert_eq!(DateTimeFormat::parse("%H%m").format(t), "176");
        assert_eq!(DateTimeFormat::parse("%x").format(t), "x");
        assert_eq!(DateTimeFormat::parse("d%").format(t), "4%");
        assert_eq!(DateTimeFormat::parse("d%%").format(t), "4%%");
        assert_eq!(DateTimeFormat::parse("HH K|").format(t), "17 |");
        let f = DateTimeFormat::parse("z|zz|zzz|zzzz|K");
        // Kind decides K and z (no process-zone dependence: the offset is supplied here).
        let k = |kind, off| f.format_kind_with_offset(t, kind, off);
        assert_eq!(k(DateKind::Unspecified, -480), "-8|-08|-08:00|-08:00|");
        assert_eq!(k(DateKind::Unspecified, 330), "+5|+05|+05:30|+05:30|");
        assert_eq!(k(DateKind::Utc, -480), "+0|+00|+00:00|+00:00|Z");
        assert_eq!(k(DateKind::Local, -480), "-8|-08|-08:00|-08:00|-08:00");
        assert_eq!(k(DateKind::Local, 330), "+5|+05|+05:30|+05:30|+05:30");
        assert_eq!(f.format_with_offset(t, 330), k(DateKind::Local, 330));
        assert_eq!(DateTimeFormat::parse("g").format(t), "A.D.");
        assert_eq!(DateTimeFormat::parse("gg yyyy").format(t), "A.D. 2021");
        assert_eq!(DateTimeFormat::parse("ggg").format(t), "A.D.");
    }

    #[test]
    fn excel_formats_and_serials() {
        let x = |s: &str| DateTimeFormat::parse(s).excel_number_format();
        assert_eq!(
            x("yyyy-MM-dd HH:mm:ss").as_deref(),
            Some("yyyy-mm-dd hh:mm:ss")
        );
        assert_eq!(
            x("MMM d, yy h:mm tt").as_deref(),
            Some("mmm d, yy h:mm AM/PM")
        );
        assert_eq!(x("HH:mm:ss.fff").as_deref(), Some("hh:mm:ss.000"));
        assert_eq!(x("HH:mm:ss.f").as_deref(), Some("hh:mm:ss.0"));
        // Fractions not directly after `ss` and `.` stay text (B-5).
        assert_eq!(x("HH:mm:ss fff"), None);
        assert_eq!(x("HH:mm:ss,fff"), None);
        assert_eq!(x("HH:mm:ss:fff"), None);
        assert_eq!(x("HH:mm:ss. fff"), None);
        assert_eq!(x("fff HH:mm:ss"), None);
        assert_eq!(x("HH:mm.fff"), None);
        assert_eq!(x("HH:mm:ss'x'.fff"), None);
        assert_eq!(x("yyyy-MM-dd HH:mm:ss.fffffff"), None);
        assert_eq!(x("HH:mm:ss.FFF"), None);
        assert_eq!(x("h:mm"), None, "12-hour clock needs a meridiem");
        assert_eq!(x("yyyy z"), None);
        assert_eq!(x("yyyy 'at' HH").as_deref(), Some("yyyy \"a\"\"t\" hh"));
        // 2021-03-04 05:06:07.123 -> 44259 + time of day.
        let t = 637_504_311_671_234_567;
        let s = excel_serial(t).unwrap();
        assert_eq!(s.floor(), 44_259.0);
        assert!((s.fract() * 86_400.0 - (5.0 * 3600.0 + 6.0 * 60.0 + 7.123)).abs() < 1e-3);
        assert_eq!(excel_serial(0), None);
        assert_eq!(
            excel_serial(504_911_232_000_000_000),
            None,
            "1601 stays text"
        );
        assert!(excel_serial(MAX_DATE_TICKS).is_some());
    }

    #[test]
    fn doubles_match_dotnet() {
        let d = format_double;
        assert_eq!(d(0.0), "0");
        assert_eq!(d(-0.0), "-0");
        assert_eq!(d(1.0), "1");
        assert_eq!(d(-1.5), "-1.5");
        assert_eq!(d(0.1), "0.1");
        assert_eq!(d(100.0), "100");
        assert_eq!(d(123_456.789), "123456.789");
        assert_eq!(d(1e14), "100000000000000");
        assert_eq!(d(123_456_789_012_345.0), "123456789012345");
        assert_eq!(d(1e15), "1000000000000000");
        assert_eq!(d(1.5e15), "1500000000000000");
        assert_eq!(d(9_007_199_254_740_992.0), "9007199254740992");
        assert_eq!(d(1.2345678901234568e17), "1.2345678901234568E+17");
        assert_eq!(d(1e300), "1E+300");
        assert_eq!(d(-1e300), "-1E+300");
        assert_eq!(d(0.0001), "0.0001");
        assert_eq!(d(0.00012345), "0.00012345");
        assert_eq!(d(0.00001), "1E-05");
        assert_eq!(d(1e-7), "1E-07");
        assert_eq!(d(1.5e-7), "1.5E-07");
        assert_eq!(d(1e-300), "1E-300");
        assert_eq!(d(f64::MAX), "1.7976931348623157E+308");
        assert_eq!(d(f64::MIN_POSITIVE), "2.2250738585072014E-308");
        assert_eq!(d(5e-324), "5E-324");
        assert_eq!(d(f64::EPSILON), "2.220446049250313E-16");
        assert_eq!(d(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(d(f64::NAN), "NaN");
        assert_eq!(d(f64::INFINITY), "Infinity");
        assert_eq!(d(f64::NEG_INFINITY), "-Infinity");
    }

    /// The switch to E notation (Number.Formatting.Common.cs `FormatGeneral`: scientific when
    /// scale > max(digits, 17) or scale < -3). Expected strings are written out by hand.
    #[test]
    fn doubles_switch_to_scientific_like_dotnet_core() {
        let cases: &[(f64, &str)] = &[
            // Lower boundary: 0.0001 (scale -3) is positional, 0.00001 (scale -4) is not.
            (1e-3, "0.001"),
            (1e-4, "0.0001"),
            (1.5e-4, "0.00015"),
            (9.99e-5, "9.99E-05"),
            (1e-5, "1E-05"),
            (1.2e-5, "1.2E-05"),
            (1.23456789e-5, "1.23456789E-05"),
            (1e-6, "1E-06"),
            (-1e-5, "-1E-05"),
            (-1e-4, "-0.0001"),
            (123_456.789e-10, "1.23456789E-05"),
            // Upper boundary: scale 17 is positional, scale 18 is scientific.
            (1e15, "1000000000000000"),
            (-1e15, "-1000000000000000"),
            (1.5e15, "1500000000000000"),
            (9_007_199_254_740_992.0, "9007199254740992"),
            (1e16, "10000000000000000"),
            (1.2345678901234567e16, "12345678901234568"),
            (9.999999999999998e16, "99999999999999980"),
            (72_057_594_037_927_936.0, "72057594037927940"), // 2^56
            (1e17, "1E+17"),
            (-1e17, "-1E+17"),
            (1.234e17, "1.234E+17"),
            (1.2345678901234568e17, "1.2345678901234568E+17"),
            (1e18, "1E+18"),
            (1_152_921_504_606_846_976.0, "1.152921504606847E+18"), // 2^60
            (9_223_372_036_854_775_808.0, "9.223372036854776E+18"), // 2^63
            (1e21, "1E+21"),
            (123_456_789_012_345_680_000.0, "1.2345678901234568E+20"),
            (1e22, "1E+22"),
            (1e100, "1E+100"),
            (1e-100, "1E-100"),
            // Ordinary values stay positional.
            (0.5, "0.5"),
            (4.35, "4.35"),
            (1.0 / 3.0, "0.3333333333333333"),
            (2.0 / 3.0, "0.6666666666666666"),
            (-123.456, "-123.456"),
            (123_456_789.123_456_79, "123456789.12345679"),
            (30_000_000_000.0, "30000000000"),
            (0.000_123_456_789, "0.000123456789"),
        ];
        assert!(cases.len() >= 37);
        for (v, want) in cases {
            assert_eq!(format_double(*v), *want, "{v:e}");
        }
    }

    /// The grid and export display format a double with the current culture (`∞`); the
    /// invariant spelling stays available for call sites that use it.
    #[test]
    fn non_finite_doubles_use_the_current_culture_in_display_text() {
        let f = DateTimeFormat::default();
        let show = |d: f64| display_text(&Value::Double(d), &f);
        assert_eq!(show(f64::INFINITY), "\u{221e}");
        assert_eq!(show(f64::NEG_INFINITY), "-\u{221e}");
        assert_eq!(show(f64::NAN), "NaN");
        assert_eq!(show(1.5), "1.5");
        assert_eq!(format_double_current(f64::INFINITY), "\u{221e}");
        assert_eq!(format_double(f64::INFINITY), "Infinity");
        assert_eq!(format_double(f64::NEG_INFINITY), "-Infinity");
    }

    #[test]
    fn out_of_range_ticks_show_raw() {
        assert_eq!(DateTimeFormat::default().format(-5), "-5");
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(0), "00:00:00");
        assert_eq!(format_duration(1), "00:00:00.0000001");
        assert_eq!(
            format_duration(TICKS_PER_DAY * 2 + 3_661 * TICKS_PER_SECOND),
            "2.01:01:01"
        );
        assert_eq!(format_duration(-TICKS_PER_SECOND), "-00:00:01");
    }

    #[test]
    fn values() {
        let f = DateTimeFormat::default();
        assert_eq!(display_text(&Value::Null, &f), "");
        assert_eq!(display_text(&Value::Bool(true), &f), "True");
        assert_eq!(display_text(&Value::Bool(false), &f), "False");
        assert_eq!(display_text(&Value::Double(0.1), &f), "0.1");
        assert_eq!(
            display_text(&Value::UInt64(u64::MAX), &f),
            "18446744073709551615"
        );
    }
}
