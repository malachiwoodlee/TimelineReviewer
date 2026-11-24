// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! The 15 types whose `ProcessFile` parses by hand, one module each (SPEC §3.5.3, §3.5.7).

use crate::convert::empty_value;
use crate::csv::{CsvMode, ScanSpec, decode_utf8, scan_records, split_fields};
use crate::dotnet::{self, DateOrder};
use crate::loader::{
    Failure, IngestError, MessageSink, RecordLoader, ScanInput, Verdict, missing_field,
};
use crate::model::{FileTypeDef, HandParsedId};
use crate::tz::{self, Style};
use timeline_reviewer_core::{RecordIndex, RecordRef, RowValues, Ticks, Value};

pub mod analyze_mft;
pub mod autoruns;
pub mod convert_ps_history;
pub mod density_scout;
pub mod forensic_timeline;
pub mod kape_mini_timeline;
pub mod mac_time;
pub mod pe_scan;
pub mod psort_timeline;
pub mod shimcache_parser;
pub mod shimcache_volatility;
pub mod sigcheck;
pub mod sigcheck_troy;
pub mod super_timeline;
pub mod wisp;

/// The loader for a hand-parsed type. `first_line` is the file's first line.
pub fn loader(id: HandParsedId, def: &FileTypeDef, first_line: &str) -> Box<dyn RecordLoader> {
    match id {
        HandParsedId::DensityScout => density_scout::loader(),
        HandParsedId::PeScan => pe_scan::loader(first_line),
        HandParsedId::Wisp => wisp::loader(first_line),
        HandParsedId::PsortTimeline => psort_timeline::loader(def, first_line),
        HandParsedId::SuperTimeline => super_timeline::loader(def, first_line),
        HandParsedId::MacTime => mac_time::loader(def, first_line),
        HandParsedId::ForensicTimeline => forensic_timeline::loader(def, first_line),
        HandParsedId::KapeMiniTimeline => kape_mini_timeline::loader(def, first_line),
        HandParsedId::AnalyzeMft => analyze_mft::loader(),
        HandParsedId::ShimcacheParser => shimcache_parser::loader(def, first_line),
        HandParsedId::ShimcacheVolatility => shimcache_volatility::loader(def, first_line),
        HandParsedId::ConvertPsHistoryToCsv => convert_ps_history::loader(def, first_line),
        HandParsedId::Sigcheck => sigcheck::loader(def, first_line),
        HandParsedId::SigcheckTroy => sigcheck_troy::loader(def, first_line),
        HandParsedId::Autoruns => autoruns::loader(def, first_line),
    }
}

/// A row of defaults for `def` (a C# object before its setters run).
pub(crate) fn blank_row(def: &FileTypeDef) -> RowValues {
    RowValues(def.columns.iter().map(empty_value).collect())
}

pub(crate) fn set(def: &FileTypeDef, row: &mut RowValues, column: &str, v: Value) {
    let i = def
        .column_index(column)
        .unwrap_or_else(|| panic!("{} has no column {column}", def.id.0));
    row.0[i] = v;
}

pub(crate) fn text_value(s: &str) -> Value {
    Value::Text(s.to_string())
}

/// `DateTime.Parse(s, Invariant, AssumeUniversal).ToUniversalTime`: the text read as UTC
/// (or with its own offset), converted to local time, and back.
pub(crate) fn parse_utc(s: &str) -> Result<i64, String> {
    let p = dotnet::parse_datetime(s, DateOrder::MonthFirst)
        .ok_or_else(|| format!("String '{s}' was not recognized as a valid DateTime."))?;
    p.parse_to_utc_ticks(Style::AssumeUniversal)
        .map_err(|e| e.message(s))
}

/// `DateTime.Parse(s, null, AssumeUniversal).ToUniversalTime` (the current culture).
pub(crate) fn parse_utc_current(s: &str) -> Result<i64, String> {
    let p = dotnet::parse_datetime_current(s, tz::culture_order())
        .ok_or_else(|| format!("String '{s}' was not recognized as a valid DateTime."))?;
    p.parse_to_utc_ticks(Style::AssumeUniversal)
        .map_err(|e| e.message(s))
}

fn bad_format(s: &str) -> String {
    format!("The input string '{s}' was not in a correct format.")
}

pub(crate) fn parse_i32(s: &str) -> Result<i64, String> {
    dotnet::parse_i32_style(s)
        .map(i64::from)
        .ok_or_else(|| bad_format(s))
}

pub(crate) fn parse_i64(s: &str) -> Result<i64, String> {
    dotnet::parse_i64_style(s).ok_or_else(|| bad_format(s))
}

pub(crate) fn parse_u64(s: &str) -> Result<u64, String> {
    dotnet::parse_u64_style(s).ok_or_else(|| bad_format(s))
}

pub(crate) fn parse_f32(s: &str) -> Result<f64, String> {
    s.trim()
        .parse::<f32>()
        .map(crate::convert::f32_as_f64)
        .map_err(|_| bad_format(s))
}

pub(crate) fn ticks(t: i64) -> Value {
    Value::Ticks(Ticks(t))
}

/// A loader over positional fields (`csv.GetField(n)`): no header names, one `build` function.
pub(crate) struct Positional {
    pub delimiter: u8,
    pub mode: CsvMode,
    pub skip: usize,
    /// Fields the plugin reads with `csv.GetField(i)`: a record with fewer throws CsvHelper's
    /// `MissingFieldException` (the default `MissingFieldFound`) for the first missing index.
    pub needed: usize,
    pub accept: fn(&[String], &[u8]) -> Verdict,
    pub build: fn(&FileTypeDef, &[String]) -> Result<RowValues, String>,
}

impl RecordLoader for Positional {
    fn scan_input(
        &self,
        name: &str,
        input: &mut dyn ScanInput,
        def: &FileTypeDef,
        index: &mut RecordIndex,
        msgs: &mut dyn MessageSink,
    ) -> Result<(), IngestError> {
        let spec = ScanSpec {
            delimiter: self.delimiter,
            mode: self.mode,
            skip: self.skip,
            decode: decode_utf8,
        };
        scan_records(name, input, &spec, index, msgs, |raw| {
            let fields = split_fields(raw, self.delimiter, self.mode, decode_utf8);
            match (self.accept)(&fields, raw) {
                Verdict::Accept if fields.len() < self.needed => {
                    Verdict::Fail(missing_field(fields.len()))
                }
                Verdict::Accept => match (self.build)(def, &fields) {
                    Ok(_) => Verdict::Accept,
                    Err(m) => Verdict::Fail(Failure::Plain(m)),
                },
                other => other,
            }
        })
    }

    fn materialize(
        &self,
        rec: RecordRef<'_>,
        def: &FileTypeDef,
        row: &mut RowValues,
    ) -> Result<(), IngestError> {
        let fields = split_fields(rec.bytes, self.delimiter, self.mode, decode_utf8);
        *row = (self.build)(def, &fields).map_err(|message| IngestError::Load {
            line: rec.line,
            message,
        })?;
        Ok(())
    }
}

pub(crate) fn accept_all(_: &[String], _: &[u8]) -> Verdict {
    Verdict::Accept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tz::{ZoneSpec, pin_thread};

    fn t(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> i64 {
        dotnet::ticks_of(y, mo, d, h, mi, 0, 0).unwrap()
    }

    #[test]
    fn parse_utc_in_the_fall_back_hour_is_the_written_time() {
        let _p = pin_thread(ZoneSpec::Windows("Eastern Standard Time"), None);
        // The review's bug: this came out 05:30.
        assert_eq!(parse_utc("2024-11-03 06:30"), Ok(t(2024, 11, 3, 6, 30)));
        assert_eq!(parse_utc("2024-11-03T06:30Z"), Ok(t(2024, 11, 3, 6, 30)));
        assert_eq!(parse_utc("2024-11-03 05:30"), Ok(t(2024, 11, 3, 5, 30)));
        assert_eq!(parse_utc("2024-03-10 02:30"), Ok(t(2024, 3, 10, 2, 30)));
    }

    #[test]
    fn parse_utc_year_one_gains_a_day_and_the_far_end_names_the_range() {
        let _p = pin_thread(ZoneSpec::Windows("Eastern Standard Time"), None);
        assert_eq!(parse_utc("0001-01-01 00:00"), Ok(t(1, 1, 2, 0, 0)));
        drop(_p);
        let _p = pin_thread(ZoneSpec::Windows("AUS Eastern Standard Time"), None);
        assert_eq!(
            parse_utc("9999-12-31 23:00"),
            Err(
                "The DateTime represented by the string '9999-12-31 23:00' is out of range.".into()
            )
        );
        assert_eq!(
            parse_utc("junk"),
            Err("String 'junk' was not recognized as a valid DateTime.".into())
        );
    }
}
