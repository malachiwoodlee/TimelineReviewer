// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! PsortTimeline `[TFP Timelines.cs:163-190, 359-365]`: CSV escape mode; fields by header name;
//! the time parses with `AssumeUniversal` then `ToUniversalTime`; the Color column comes from
//! the seven timeline checks over `source_long` and `source`. (CsvHelper only logs bad data in
//! escape mode; it still returns the record, so nothing is skipped here.)

use super::*;
use crate::color;
use crate::shared::{Hooks, MappedCsv, Opts, Reader, SkipBase};
use crate::tz::Style;

fn post(rec: &crate::shared::Rec, row: &mut RowValues) -> Result<(), String> {
    let def = rec.def;
    let f = |n: &str| rec.field(n).unwrap_or("");
    // DateTime.TryParse(..., AssumeUniversal) then ToUniversalTime; MinValue when unreadable.
    let ts = dotnet::parse_datetime(f("datetime"), DateOrder::MonthFirst)
        .and_then(|p| p.parse_to_utc_ticks(Style::AssumeUniversal).ok())
        .unwrap_or(0);
    set(def, row, "Timestamp", ticks(ts));
    set(
        def,
        row,
        "TimestampDescription",
        text_value(f("timestamp_desc")),
    );
    set(def, row, "Source", text_value(f("source")));
    set(def, row, "SourceLong", text_value(f("source_long")));
    set(def, row, "Message", text_value(f("message")));
    set(def, row, "Parser", text_value(f("parser")));
    set(def, row, "DisplayName", text_value(f("display_name")));
    set(def, row, "TagInfo", text_value(f("tag")));
    let source_long = rec.field("source_long");
    if let Some(c) = color::psort_timeline(source_long, f("source")) {
        set(def, row, "Color", text_value(c));
    }
    Ok(())
}

pub fn loader(def: &FileTypeDef, first_line: &str) -> Box<dyn RecordLoader> {
    let hooks = Hooks {
        accept: |_| crate::shared::Accept::Yes,
        post,
        skip_base: SkipBase::All,
    };
    Box::new(MappedCsv::new(
        def,
        first_line,
        Opts {
            mode: CsvMode::Escape,
            hooks,
            reader: Reader::Own {
                missing_throws: false,
            },
            ..Opts::standard()
        },
    ))
}
