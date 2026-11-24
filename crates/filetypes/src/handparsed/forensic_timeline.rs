// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! ForensicTimeline `[TFP Timelines.cs:86-149]`: header-matched columns read as written; the
//! Color column comes from `ArtifactName` (first match wins).

use super::*;
use crate::color;
use crate::shared::{Hooks, MappedCsv, Opts, Reader, Rec, SkipBase};

fn post(rec: &Rec, row: &mut RowValues) -> Result<(), String> {
    let artifact = rec.col_field("ArtifactName");
    if let Some(c) = color::forensic_timeline(artifact) {
        set(rec.def, row, "Color", text_value(c));
    }
    Ok(())
}

pub fn loader(def: &FileTypeDef, first_line: &str) -> Box<dyn RecordLoader> {
    let hooks = Hooks {
        accept: |_| crate::shared::Accept::Yes,
        post,
        skip_base: SkipBase::None,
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
