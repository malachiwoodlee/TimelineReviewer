// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! ShimcacheParser `[TFP Misc.cs:2456-2470]`: columns by header name; `N/A` marks an empty
//! Last Update and File Size; Exec Flag is true only for `True`; times parse with
//! `AssumeUniversal` then `ToUniversalTime`.

use super::*;
use crate::shared::{Hooks, MappedCsv, Opts, Reader, Rec, SkipBase};

fn post(rec: &Rec, row: &mut RowValues) -> Result<(), String> {
    let def = rec.def;
    let f = |n: &str| rec.field(n).unwrap_or("");
    set(
        def,
        row,
        "LastModified",
        ticks(parse_utc(f("last modified"))?),
    );
    let up = f("last update");
    if !up.is_empty() && up != "N/A" {
        set(def, row, "LastUpdate", ticks(parse_utc(up)?));
    }
    set(def, row, "Executed", Value::Bool(f("exec flag") == "True"));
    let size = f("file size");
    set(
        def,
        row,
        "FileSize",
        Value::Int64(if !size.is_empty() && size != "N/A" {
            parse_i64(size)?
        } else {
            0
        }),
    );
    set(def, row, "FilePath", text_value(f("path")));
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
