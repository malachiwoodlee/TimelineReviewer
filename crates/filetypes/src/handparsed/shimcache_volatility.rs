// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! ShimcacheVolatility `[TFP Misc.cs:2456-2470]` (same shape as ShimcacheParser, with an Order
//! column and no `N/A`): empty times stay null; Exec Flag is true only for `True`.

use super::*;
use crate::shared::{Hooks, MappedCsv, Opts, Reader, Rec, SkipBase};

fn post(rec: &Rec, row: &mut RowValues) -> Result<(), String> {
    let def = rec.def;
    let f = |n: &str| rec.field(n).unwrap_or("");
    set(def, row, "Order", Value::Int64(parse_i32(f("order"))?));
    if !f("last modified").is_empty() {
        set(
            def,
            row,
            "LastModified",
            ticks(parse_utc(f("last modified"))?),
        );
    }
    if !f("last update").is_empty() {
        set(def, row, "LastUpdate", ticks(parse_utc(f("last update"))?));
    }
    set(def, row, "Executed", Value::Bool(f("exec flag") == "True"));
    let size = f("file size");
    set(
        def,
        row,
        "FileSize",
        Value::Int64(if size.is_empty() { 0 } else { parse_i64(size)? }),
    );
    set(def, row, "FilePath", text_value(f("file path")));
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
            hooks,
            reader: Reader::Own {
                missing_throws: true,
            },
            ..Opts::standard()
        },
    ))
}
