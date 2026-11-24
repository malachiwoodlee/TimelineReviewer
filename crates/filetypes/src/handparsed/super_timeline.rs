// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! SuperTimeline `[TFP Timelines.cs:462-477, 730, 752]`: reading stops at a row whose date starts
//! with `Processing`; MACB is lowercased; the inode reads with `int.TryParse` (bad gives 0); the
//! time is `date` + `time` in `MM/dd/yyyy HH:mm:ss` (MinValue when it doesn't parse).

use super::*;
use crate::color;
use crate::shared::{Accept, Hooks, MappedCsv, Opts, Reader, Rec, SkipBase};
use crate::tz::Style;

fn accept(rec: &Rec) -> Accept {
    if rec.field("date").unwrap_or("").starts_with("Processing") {
        Accept::Stop
    } else {
        Accept::Yes
    }
}

fn post(rec: &Rec, row: &mut RowValues) -> Result<(), String> {
    let def = rec.def;
    let f = |n: &str| rec.field(n).unwrap_or("");
    let joined = format!("{} {}", f("date"), f("time"));
    // TryParseExact(..., AssumeUniversal) then ToUniversalTime; MinValue when it fails.
    let ts = dotnet::parse_exact(&joined, "MM/dd/yyyy HH:mm:ss")
        .and_then(|p| p.parse_to_utc_ticks(Style::AssumeUniversal).ok())
        .unwrap_or(0);
    set(def, row, "Timestamp", ticks(ts));
    set(def, row, "TimeZone", text_value(f("timezone")));
    set(def, row, "Macb", text_value(&f("macb").to_lowercase()));
    set(def, row, "SourceName", text_value(f("source")));
    set(def, row, "SourceDescription", text_value(f("sourcetype")));
    set(def, row, "Type", text_value(f("type")));
    set(def, row, "Username", text_value(f("user")));
    set(def, row, "HostName", text_value(f("host")));
    set(def, row, "ShortDescription", text_value(f("short")));
    set(def, row, "LongDescription", text_value(f("desc")));
    set(def, row, "Version", text_value(f("version")));
    set(def, row, "FileName", text_value(f("filename")));
    set(
        def,
        row,
        "Inode",
        Value::Int64(dotnet::parse_i32_style(f("inode")).map_or(0, i64::from)),
    );
    set(def, row, "Notes", text_value(f("notes")));
    set(def, row, "Format", text_value(f("format")));
    set(def, row, "Extra", text_value(f("extra")));
    if let Some(c) = color::super_timeline(rec.field("desc"), f("source"), f("sourcetype")) {
        set(def, row, "Color", text_value(c));
    }
    Ok(())
}

pub fn loader(def: &FileTypeDef, first_line: &str) -> Box<dyn RecordLoader> {
    Box::new(MappedCsv::new(
        def,
        first_line,
        Opts {
            hooks: Hooks {
                accept,
                post,
                skip_base: SkipBase::All,
            },
            reader: Reader::Own {
                missing_throws: false,
            },
            ..Opts::standard()
        },
    ))
}
