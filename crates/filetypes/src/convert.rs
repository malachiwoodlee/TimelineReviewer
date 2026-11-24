// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
// Derived in part from CsvHelper v33.1.0 (https://github.com/JoshClose/CsvHelper), Copyright 2009-2024
// Josh Close, dual licensed under MS-PL and Apache-2.0; this project uses it under the Apache License,
// Version 2.0 (licenses/LICENSE-CsvHelper.txt). The rules below are ported from CsvHelper's parser and
// converters (read at commit 5dad8b8) into Rust and are MODIFIED from the original.
//! Text to typed value, the way `CsvLoader.Load<T>` and CsvHelper's converters do it, with the
//! D-1 rules of rev 2.3: an empty or missing value in a non-nullable value column is the type's
//! default, in a nullable column NULL; a non-empty value that won't convert is an error that
//! stops the load (X1: TLE keeps the rows before it).

use crate::dotnet::{self, DateOrder, Parsed};
use crate::model::{ColumnDef, ColumnType, ConverterId, TimePolicy};
use crate::tz::{self, Style};
use timeline_reviewer_core::wintz::{self, Kind};
use timeline_reviewer_core::{Ticks, Value};

/// A value CsvHelper would throw on. `message` is CsvHelper 33.1.0's
/// `TypeConverterException` text before `AddDetails` (the loader adds the parser state).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConvError {
    pub column: String,
    pub text: String,
    pub message: String,
}

impl ConvError {
    pub fn new(col: &ColumnDef, text: &str) -> Self {
        Self {
            column: col.name.to_string(),
            text: text.to_string(),
            message: crate::loader::conversion_message(text, col.name, col.clr),
        }
    }
}

pub fn default_value(ty: ColumnType) -> Value {
    match ty {
        ColumnType::Text => Value::Null,
        ColumnType::Int64 => Value::Int64(0),
        ColumnType::UInt64 => Value::UInt64(0),
        ColumnType::Double => Value::Double(0.0),
        ColumnType::Bool => Value::Bool(false),
        ColumnType::Ticks => Value::Ticks(Ticks(0)),
        ColumnType::Duration => Value::Duration(0),
    }
}

/// The value of an empty or missing field for this column when the reader maps empty values to
/// the type's default (`CsvLoader.Load`'s `IsDefaultSet`): NULL for a text or nullable column.
pub fn empty_value(col: &ColumnDef) -> Value {
    if col.ty == ColumnType::Text || col.clr_nullable {
        Value::Null
    } else {
        default_value(col.ty)
    }
}

fn int_range(clr: &str) -> (i128, i128) {
    match clr.trim_end_matches('?') {
        "int" => (i128::from(i32::MIN), i128::from(i32::MAX)),
        "short" => (i128::from(i16::MIN), i128::from(i16::MAX)),
        "ushort" => (0, i128::from(u16::MAX)),
        "uint" => (0, i128::from(u32::MAX)),
        "ulong" => (0, i128::from(u64::MAX)),
        _ => (i128::from(i64::MIN), i128::from(i64::MAX)),
    }
}

fn integer_value(col: &ColumnDef, text: &str, n: i128) -> Result<Value, ConvError> {
    let (lo, hi) = int_range(col.clr);
    if n < lo || n > hi {
        return Err(ConvError::new(col, text));
    }
    Ok(if col.ty == ColumnType::UInt64 {
        Value::UInt64(n as u64)
    } else {
        Value::Int64(n as i64)
    })
}

/// A `float` read as single precision shows its shortest decimal form.
pub fn f32_as_f64(v: f32) -> f64 {
    format!("{v}").parse().unwrap_or(f64::from(v))
}

/// Applies a column's time policy to a parsed reading of the text. `None` is a parse that
/// fails in the zone step ("The DateTime represented by the string '...' is out of range."),
/// which a CsvHelper converter reports like any other unreadable date. The kind is the
/// `DateTime` kind the C# value carries (Local with the ambiguous-DST bit for text with an
/// offset, Utc after `ToUniversalTime`, Unspecified for the time as written).
fn apply_policy(p: Parsed, policy: TimePolicy) -> Option<(i64, Kind)> {
    let utc = |d: tz::DateTime| {
        let u = d.to_universal_time(&wintz::local());
        (u.ticks, u.kind)
    };
    match policy {
        // CsvHelper's DateTimeConverter with style None (`AssumeUniversal & AdjustToUniversal`
        // is 0): an offset converts to local time, no offset keeps the wall clock.
        TimePolicy::AsWritten => p.parse_result(Style::None).ok().map(|d| (d.ticks, d.kind)),
        // `DateTimeOffset.DateTime` of RECmd's lenient converter: the time as written.
        TimePolicy::LenientCulture => Some((p.as_written(), Kind::Unspecified)),
        TimePolicy::ToUtc => p.parse_result(Style::AssumeUniversal).ok().map(utc),
        TimePolicy::ToUtcFromLocal => p.parse_result(Style::None).ok().map(utc),
        TimePolicy::AssumeUniversalLocal => p
            .parse_result(Style::AssumeUniversal)
            .ok()
            .map(|d| (d.ticks, d.kind)),
        // Hand-ported or computed policies never reach the generic converter.
        TimePolicy::L2tDateTime | TimePolicy::Mactime | TimePolicy::W3cDateTime => {
            Some((p.as_written(), Kind::Unspecified))
        }
    }
}

/// Converts one field the way `CsvLoader.Load<T>` does: an empty value in a non-nullable value
/// column is the type's default. `text` is `None` when the file lacks the column.
pub fn convert_field(col: &ColumnDef, text: Option<&str>) -> Result<Value, ConvError> {
    convert_field_with(col, text, true).map(|(v, _)| v)
}

/// As [`convert_field`], with the `DateTime` kind of the cell (Unspecified for anything that is
/// not a timestamp). With `empty_default` false (a plugin that builds its own `CsvReader`, so
/// nothing sets a default) an empty value in a non-nullable value column throws.
pub fn convert_field_with(
    col: &ColumnDef,
    text: Option<&str>,
    empty_default: bool,
) -> Result<(Value, Kind), ConvError> {
    let plain = |v: Value| (v, Kind::Unspecified);
    match col.converter {
        Some(ConverterId::W3cNumber) => {
            // EZTools.cs:8200: white space or `-` is null; text that won't parse is null.
            let Some(t) = text else {
                return Ok(plain(empty_value(col)));
            };
            if t.trim().is_empty() || t.trim() == "-" {
                return Ok(plain(Value::Null));
            }
            return match dotnet::parse_integer_style(t.trim()) {
                Some(n) if (i128::from(i64::MIN)..=i128::from(i64::MAX)).contains(&n) => {
                    integer_value(col, t, n).map(plain)
                }
                _ => Ok(plain(Value::Null)),
            };
        }
        Some(ConverterId::LenientDateTime) => {
            // Invariant culture, then the current one (D-10).
            let Some(t) = text else {
                return Ok(plain(Value::Null));
            };
            return Ok(plain(
                match dotnet::parse_datetime_lenient(t, tz::culture_order()) {
                    Some(p) => Value::Ticks(Ticks(p.as_written())),
                    None => Value::Null,
                },
            ));
        }
        Some(
            c @ (ConverterId::ParseTime | ConverterId::ParseTimeUtc | ConverterId::ParseTimeStripZ),
        ) => {
            let owned;
            let t = match (c, text) {
                (ConverterId::ParseTimeStripZ, Some(t)) => {
                    owned = t.replace('Z', "");
                    owned.as_str()
                }
                (_, Some(t)) => t,
                (_, None) => "",
            };
            // CsvLoader.ParseTime: `DateTime.TryParse(text, out d)` with the current culture and
            // style None, else DateTime.MinValue. ParseTimeUtc then calls ToUniversalTime.
            // A parse that fails in the zone step is a TryParse failure too.
            let parsed = dotnet::parse_datetime_current(t, tz::culture_order())
                .and_then(|p| p.parse_result(Style::None).ok());
            let (ticks, kind) = match (parsed, c == ConverterId::ParseTimeUtc) {
                (Some(d), false) => (d.ticks, d.kind),
                (Some(d), true) => {
                    let u = d.to_universal_time(&wintz::local());
                    (u.ticks, u.kind)
                }
                (None, false) => (0, Kind::Unspecified),
                (None, true) => (tz::min_value_to_universal_ticks(), Kind::Utc),
            };
            return Ok((Value::Ticks(Ticks(ticks)), kind));
        }
        None => {}
    }

    if col.ty == ColumnType::Text {
        return Ok(plain(
            text.map_or(Value::Null, |t| Value::Text(t.to_string())),
        ));
    }
    // A missing column reads as null; an empty field as "". NullableConverter turns both into
    // null; the default mapping turns both into the type's default.
    let t = text.unwrap_or("");
    if t.is_empty() {
        if col.clr_nullable {
            return Ok(plain(Value::Null));
        }
        if empty_default {
            return Ok(plain(default_value(col.ty)));
        }
    }
    let bad = || ConvError::new(col, t);
    match col.ty {
        ColumnType::Text => unreachable!("handled above"),
        ColumnType::Int64 | ColumnType::UInt64 => {
            integer_value(col, t, dotnet::parse_integer_style(t).ok_or_else(bad)?).map(plain)
        }
        ColumnType::Double => {
            let v = dotnet::parse_float_style(t).ok_or_else(bad)?;
            Ok(plain(Value::Double(
                if col.clr.trim_end_matches('?') == "float" {
                    f32_as_f64(v as f32)
                } else {
                    v
                },
            )))
        }
        ColumnType::Bool => parse_bool(t).map(|b| plain(Value::Bool(b))).ok_or_else(bad),
        ColumnType::Ticks => {
            // CsvHelper's DateTimeConverter reads with the CsvConfiguration culture, which is
            // InvariantCulture on every path, whatever the Mac's region.
            let p = dotnet::parse_datetime(t, DateOrder::MonthFirst).ok_or_else(bad)?;
            let (ticks, kind) = apply_policy(p, col.time_policy.unwrap_or(TimePolicy::AsWritten))
                .ok_or_else(bad)?;
            Ok((Value::Ticks(Ticks(ticks)), kind))
        }
        ColumnType::Duration => Ok(plain(Value::Duration(
            dotnet::parse_timespan(t).ok_or_else(bad)?,
        ))),
    }
}

/// CsvHelper 33.1.0's `BooleanConverter` with no extra true/false values: `bool.TryParse`
/// (`True` or `False` in any case, after trimming Unicode white space and NULs from both ends:
/// `TrimWhiteSpaceAndNull` uses `char.IsWhiteSpace`), then `short.TryParse` where 0 and 1
/// convert.
fn parse_bool(t: &str) -> Option<bool> {
    let w = t.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if w.eq_ignore_ascii_case("true") {
        return Some(true);
    }
    if w.eq_ignore_ascii_case("false") {
        return Some(false);
    }
    match dotnet::parse_integer_style(t) {
        Some(0) => Some(false),
        Some(1) => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(ty: ColumnType, clr: &'static str, nullable: bool) -> ColumnDef {
        ColumnDef {
            name: "X",
            ty,
            clr,
            clr_nullable: nullable,
            header_names: &["x"],
            converter: None,
            time_policy: None,
            computed: None,
        }
    }

    #[test]
    fn bool_try_parse_trims_unicode_white_space_and_nuls() {
        let b = col(ColumnType::Bool, "bool", false);
        let v = |t: &str| convert_field(&b, Some(t)).ok();
        for (text, want) in [
            ("true", true),
            ("  False\t", false),
            // char.IsWhiteSpace: no-break space, em space, ideographic space, NEL, LS.
            ("\u{a0}true\u{2003}", true),
            ("\u{3000}FALSE\u{3000}", false),
            ("\u{85}True\u{2028}", true),
            ("\0true\0", true),
            (" \0\u{a0}False", false),
        ] {
            assert_eq!(v(text), Some(Value::Bool(want)), "{text:?}");
        }
        // Not white space: zero-width space, BOM.
        assert_eq!(v("\u{200b}true"), None);
        assert_eq!(v("\u{feff}true"), None);
        assert_eq!(v("tru e"), None);
    }

    /// The `short.TryParse` fallback of CsvHelper's BooleanConverter: only 0 and 1 convert, by
    /// the integer rules (sign, white space, leading zeros, trailing NUL).
    #[test]
    fn bool_short_fallback_converts_only_zero_and_one() {
        let b = col(ColumnType::Bool, "bool", false);
        let v = |t: &str| convert_field(&b, Some(t)).ok();
        for (text, want) in [
            ("0", false),
            ("1", true),
            ("00", false),
            ("01", true),
            ("+1", true),
            ("-0", false),
            (" 1 ", true),
            ("\t0\r\n", false),
            ("1\0", true),
            ("0\0\0", false),
        ] {
            assert_eq!(v(text), Some(Value::Bool(want)), "{text:?}");
        }
        for bad in [
            "2", "10", "-1", "1.0", "1,0", "0x1", "", "+", "1\0 ", "\u{a0}1",
        ] {
            if bad.is_empty() {
                continue; // an empty field is the default, not a conversion
            }
            assert_eq!(v(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn integer_columns_accept_trailing_nuls() {
        let i = col(ColumnType::Int64, "int", false);
        assert_eq!(convert_field(&i, Some("42\0")).unwrap(), Value::Int64(42));
        assert!(convert_field(&i, Some("4\u{0}2")).is_err());
        let d = col(ColumnType::Double, "double", false);
        assert_eq!(
            convert_field(&d, Some("2.5\0")).unwrap(),
            Value::Double(2.5)
        );
    }

    #[test]
    fn empty_values_follow_nullability() {
        let int = col(ColumnType::Int64, "int", false);
        let nint = col(ColumnType::Int64, "int?", true);
        assert_eq!(convert_field(&int, Some("")).unwrap(), Value::Int64(0));
        assert_eq!(convert_field(&nint, Some("")).unwrap(), Value::Null);
        assert_eq!(convert_field(&int, None).unwrap(), Value::Int64(0));
        let dt = col(ColumnType::Ticks, "DateTime", false);
        assert_eq!(
            convert_field(&dt, Some("")).unwrap(),
            Value::Ticks(Ticks(0))
        );
        let b = col(ColumnType::Bool, "bool", false);
        assert_eq!(convert_field(&b, Some("")).unwrap(), Value::Bool(false));
        let s = col(ColumnType::Text, "string", true);
        assert_eq!(
            convert_field(&s, Some("")).unwrap(),
            Value::Text(String::new())
        );
        assert_eq!(convert_field(&s, None).unwrap(), Value::Null);
    }

    #[test]
    fn bad_values_fail_and_range_is_checked() {
        let int = col(ColumnType::Int64, "int", false);
        let e = convert_field(&int, Some("abc")).unwrap_err();
        assert!(e.message.contains("Text: 'abc'") && e.message.contains("Int32Converter"));
        assert!(convert_field(&int, Some("3000000000")).is_err());
        assert_eq!(
            convert_field(
                &col(ColumnType::UInt64, "ulong", false),
                Some("18446744073709551615")
            )
            .unwrap(),
            Value::UInt64(u64::MAX)
        );
        assert!(convert_field(&col(ColumnType::Bool, "bool", false), Some("maybe")).is_err());
        assert_eq!(
            convert_field(&col(ColumnType::Bool, "bool", false), Some("TRUE")).unwrap(),
            Value::Bool(true)
        );
    }

    #[test]
    fn converters() {
        let mut w = col(ColumnType::Int64, "int?", true);
        w.converter = Some(ConverterId::W3cNumber);
        assert_eq!(convert_field(&w, Some("-")).unwrap(), Value::Null);
        assert_eq!(convert_field(&w, Some(" 80 ")).unwrap(), Value::Int64(80));
        let mut p = col(ColumnType::Ticks, "DateTime", false);
        p.converter = Some(ConverterId::ParseTime);
        assert_eq!(
            convert_field(&p, Some("junk")).unwrap(),
            Value::Ticks(Ticks(0))
        );
        let mut l = col(ColumnType::Ticks, "DateTime?", true);
        l.converter = Some(ConverterId::LenientDateTime);
        assert_eq!(convert_field(&l, Some("junk")).unwrap(), Value::Null);
        assert!(matches!(
            convert_field(&l, Some("2024-01-02 03:04:05")).unwrap(),
            Value::Ticks(_)
        ));
    }

    /// The kind a timestamp cell carries: Utc after `ToUniversalTime`, Local for text with an
    /// offset, Unspecified for the time as written and for every other type.
    #[test]
    fn timestamp_cells_report_their_datetime_kind() {
        let _p = tz::pin_thread(
            tz::ZoneSpec::Windows("Eastern Standard Time"),
            Some(dotnet::DateOrder::MonthFirst),
        );
        let kind = |policy: Option<TimePolicy>, conv: Option<ConverterId>, text: &str| {
            let mut c = col(ColumnType::Ticks, "DateTime", false);
            c.time_policy = policy;
            c.converter = conv;
            convert_field_with(&c, Some(text), true).unwrap().1
        };
        let plain = "2024-07-01 10:00:00";
        let zulu = "2024-07-01T10:00:00Z";
        let asw = Some(TimePolicy::AsWritten);
        assert_eq!(kind(asw, None, plain), Kind::Unspecified);
        assert_eq!(kind(asw, None, zulu), Kind::Local);
        // 2024-11-03 05:30Z is 01:30 EDT, the first copy of the repeated hour.
        assert_eq!(
            kind(asw, None, "2024-11-03T05:30:00Z"),
            Kind::LocalAmbiguousDst
        );
        assert_eq!(kind(Some(TimePolicy::ToUtc), None, plain), Kind::Utc);
        assert_eq!(
            kind(Some(TimePolicy::ToUtcFromLocal), None, zulu),
            Kind::Utc
        );
        assert_eq!(
            kind(Some(TimePolicy::LenientCulture), None, plain),
            Kind::Unspecified
        );
        assert_eq!(
            kind(None, Some(ConverterId::ParseTimeUtc), plain),
            Kind::Utc
        );
        assert_eq!(
            kind(None, Some(ConverterId::ParseTime), plain),
            Kind::Unspecified
        );
        assert_eq!(kind(None, Some(ConverterId::ParseTime), zulu), Kind::Local);
        let int = col(ColumnType::Int64, "int", false);
        assert_eq!(
            convert_field_with(&int, Some("5"), true).unwrap(),
            (Value::Int64(5), Kind::Unspecified)
        );
    }
}
