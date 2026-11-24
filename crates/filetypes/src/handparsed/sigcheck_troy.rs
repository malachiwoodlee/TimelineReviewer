// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! SigcheckTroy [TFP Microsoft.cs:105, 239]: the file is Windows-1252; Verified is true when the `Verified` field is
//! `Signed` (a plain comparison, so any other text is false).

use super::*;
use crate::csv::decode_1252;
use crate::shared::{Hooks, MappedCsv, Opts, Reader, Rec, SkipBase};

fn post(rec: &Rec, row: &mut RowValues) -> Result<(), String> {
    set(
        rec.def,
        row,
        "Verified",
        Value::Bool(rec.field("verified") == Some("Signed")),
    );
    Ok(())
}

pub fn loader(def: &FileTypeDef, first_line: &str) -> Box<dyn RecordLoader> {
    let hooks = Hooks {
        accept: |_| crate::shared::Accept::Yes,
        post,
        skip_base: SkipBase::Some(&["Verified"]),
    };
    Box::new(MappedCsv::new(
        def,
        first_line,
        Opts {
            decode: decode_1252,
            hooks,
            reader: Reader::Own {
                missing_throws: true,
            },
            ..Opts::standard()
        },
    ))
}
