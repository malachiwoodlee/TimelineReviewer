// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! ConvertPSHistoryToCSV `[TFP Misc.cs:2913-2923]`: ExecutionTimestamp reads with the exact
//! format `yyyy-MM-dd'T'HH:mm:ss'Z'` with `AssumeUniversal | AdjustToUniversal`, so the value is
//! UTC as written; empty or unreadable text is `default(DateTime)`.

use super::*;
use crate::shared::{Hooks, MappedCsv, Opts, Reader, Rec, SkipBase};

fn post(rec: &Rec, row: &mut RowValues) -> Result<(), String> {
    let text = rec.col_field("ExecutionTimestamp").unwrap_or("");
    let t = dotnet::parse_exact(text, "yyyy-MM-dd'T'HH:mm:ss'Z'").map_or(0, |p| p.ticks);
    set(rec.def, row, "ExecutionTimestamp", ticks(t));
    Ok(())
}

pub fn loader(def: &FileTypeDef, first_line: &str) -> Box<dyn RecordLoader> {
    let hooks = Hooks {
        accept: |_| crate::shared::Accept::Yes,
        post,
        skip_base: SkipBase::Some(&["ExecutionTimestamp"]),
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
