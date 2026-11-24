// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! The text Find across files searches (D-6): each row class's `ToString`
//! interpolation, rebuilt from the generated template, with .NET default formatting of the
//! current culture. Generic CSV rows are dictionaries: each value plus one space.

use crate::dotnet::{DateOrder, civil_from_days};
use crate::model::{FileTypeDef, ToStringPart};
use crate::tz;
use timeline_reviewer_core::numfmt::{self, Culture};
use timeline_reviewer_core::{RowValues, Value};

const TICKS_PER_SECOND: i64 = 10_000_000;
const TICKS_PER_DAY: i64 = 86_400 * TICKS_PER_SECOND;

/// `DateTime.ToString` for the culture's order: `M/d/yyyy h:mm:ss tt` (en-US) or
/// `dd/MM/yyyy HH:mm:ss` (day-first regions).
pub fn format_datetime(ticks: i64, order: DateOrder) -> String {
    let days = ticks.div_euclid(TICKS_PER_DAY);
    let secs = ticks.rem_euclid(TICKS_PER_DAY) / TICKS_PER_SECOND;
    let (y, m, d) = civil_from_days(days - 719_162);
    let (h, mi, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match order {
        DateOrder::MonthFirst => {
            let (h12, ampm) = match h {
                0 => (12, "AM"),
                1..=11 => (h, "AM"),
                12 => (12, "PM"),
                _ => (h - 12, "PM"),
            };
            format!("{m}/{d}/{y:04} {h12}:{mi:02}:{s:02} {ampm}")
        }
        DateOrder::DayFirst => format!("{d:02}/{m:02}/{y:04} {h:02}:{mi:02}:{s:02}"),
    }
}

/// `TimeSpan.ToString`: `[-][d.]hh:mm:ss[.fffffff]`.
pub fn format_timespan(ticks: i64) -> String {
    let neg = ticks < 0;
    let t = ticks.unsigned_abs() as i64;
    let (days, rem) = (t / TICKS_PER_DAY, t % TICKS_PER_DAY);
    let (secs, frac) = (rem / TICKS_PER_SECOND, rem % TICKS_PER_SECOND);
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
        secs % 3600 / 60,
        secs % 60
    ));
    if frac > 0 {
        s.push_str(&format!(".{frac:07}"));
    }
    s
}

pub fn format_value(v: &Value, order: DateOrder) -> String {
    match v {
        Value::Null => String::new(),
        Value::Text(s) => s.clone(),
        Value::Int64(n) => n.to_string(),
        Value::UInt64(n) => n.to_string(),
        // `$"{x}"` of a double: the current culture's `ToString`.
        Value::Double(f) => numfmt::format_double(*f, Culture::Current),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_string(),
        Value::Ticks(t) => format_datetime(t.0, order),
        Value::Duration(t) => format_timespan(*t),
    }
}

/// The row's `ToString` text, from the generated template.
pub fn to_string_text(def: &FileTypeDef, row: &RowValues) -> String {
    let order = tz::culture_order();
    let mut out = String::new();
    for p in def.to_string {
        match p {
            ToStringPart::Lit(s) => out.push_str(s),
            ToStringPart::Col(i) => {
                if let Some(v) = row.0.get(usize::from(*i)) {
                    out.push_str(&format_value(v, order));
                }
            }
        }
    }
    out
}

/// Generic CSV rows: each value followed by one space.
pub fn generic_find_text(values: &RowValues) -> String {
    let order = tz::culture_order();
    values
        .0
        .iter()
        .map(|v| format!("{} ", format_value(v, order)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dotnet::ticks_of;

    #[test]
    fn doubles_use_net_formatting_of_the_current_culture() {
        let f = |v: f64| format_value(&Value::Double(v), DateOrder::MonthFirst);
        assert_eq!(f(0.1), "0.1");
        assert_eq!(f(1e21), "1E+21");
        assert_eq!(f(f64::INFINITY), "\u{221e}");
        assert_eq!(f(f64::NEG_INFINITY), "-\u{221e}");
        assert_eq!(f(f64::NAN), "NaN");
    }

    #[test]
    fn datetime_defaults() {
        let t = ticks_of(2024, 1, 2, 15, 4, 5, 0).unwrap();
        assert_eq!(
            format_datetime(t, DateOrder::MonthFirst),
            "1/2/2024 3:04:05 PM"
        );
        assert_eq!(
            format_datetime(t, DateOrder::DayFirst),
            "02/01/2024 15:04:05"
        );
        assert_eq!(
            format_datetime(0, DateOrder::MonthFirst),
            "1/1/0001 12:00:00 AM"
        );
        assert_eq!(format_timespan(15_000_000), "00:00:01.5000000");
    }
}
