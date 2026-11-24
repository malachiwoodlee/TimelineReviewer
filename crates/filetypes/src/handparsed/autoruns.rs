// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! Autoruns `[TFP Microsoft.cs:358]`: Enabled is true when the fourth field is exactly `enabled`.

use super::*;
use crate::shared::{Hooks, MappedCsv, Opts, Reader, Rec, SkipBase};

fn post(rec: &Rec, row: &mut RowValues) -> Result<(), String> {
    set(rec.def, row, "Enabled", Value::Bool(rec.at(3) == "enabled"));
    Ok(())
}

pub fn loader(def: &FileTypeDef, first_line: &str) -> Box<dyn RecordLoader> {
    let hooks = Hooks {
        accept: |_| crate::shared::Accept::Yes,
        post,
        skip_base: SkipBase::Some(&["Enabled"]),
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
