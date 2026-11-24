// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! MacTime `[TFP Timelines.cs:906-911, 947-950]`: the time reads from the first field
//! (`AssumeUniversal`, then `ToUniversalTime`); year 1 gives null. The file name keeps its
//! quotes: the constructor that trims them (`:803`) is never called, because CsvHelper uses the
//! parameterless constructor and sets properties.

use super::*;
use crate::color;
use crate::shared::{Hooks, MappedCsv, Opts, Reader, Rec, SkipBase};
use crate::tz::Style;
use std::cmp::Ordering;

fn post(rec: &Rec, row: &mut RowValues) -> Result<(), String> {
    let def = rec.def;
    let parsed = dotnet::parse_datetime(rec.at(0), DateOrder::MonthFirst)
        .and_then(|p| p.parse_to_utc_ticks(Style::AssumeUniversal).ok());
    match parsed {
        Some(t) if dotnet::year_of(t) != 1 => set(def, row, "Timestamp", ticks(t)),
        _ => set(def, row, "Timestamp", Value::Null),
    }
    let name = rec.col_field("FileName").unwrap_or("").to_string();
    set(def, row, "FileName", Value::Text(name.clone()));
    if let Some(c) = color::mac_time(&name) {
        set(def, row, "Color", text_value(c));
    }
    Ok(())
}

pub fn loader(def: &FileTypeDef, first_line: &str) -> Box<dyn RecordLoader> {
    let hooks = Hooks {
        accept: |_| crate::shared::Accept::Yes,
        post,
        skip_base: SkipBase::Some(&["Timestamp"]),
    };
    Box::new(MappedCsv::new(
        def,
        first_line,
        Opts {
            hooks,
            reader: Reader::Own {
                missing_throws: true,
            },
            ..Opts::standard()
        },
    ))
}

/// The Meta column's sort key (G-05): the text before the first `-`, read
/// with `Int32.TryParse`. `None` when it doesn't parse.
pub fn meta_sort_key(meta: &str) -> Option<i32> {
    let head = meta.split('-').next().unwrap_or(meta);
    dotnet::parse_i32_style(head)
}

/// The custom Meta comparison: integers compare only when both parse, equal integers compare
/// equal (no tie-break on the rest of the text). `None` means "use the default value compare".
pub fn meta_compare(a: &str, b: &str) -> Option<Ordering> {
    Some(meta_sort_key(a)?.cmp(&meta_sort_key(b)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_sorts_by_integer_before_first_dash() {
        assert_eq!(meta_sort_key("51206-128-4"), Some(51206));
        assert_eq!(meta_sort_key("7"), Some(7));
        assert_eq!(meta_sort_key("x-1"), None);
        assert_eq!(meta_compare("9-1", "10-1"), Some(Ordering::Less));
        assert_eq!(meta_compare("5-1", "5-2"), Some(Ordering::Equal));
        assert_eq!(meta_compare("a", "5-2"), None);
    }
}
