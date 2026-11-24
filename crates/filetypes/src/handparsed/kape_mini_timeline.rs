// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! KapeMiniTimeline `[TFP Timelines.cs:1042, 1066-1072]`: rows whose first field isn't a date are
//! skipped without using a Line number; the time parses with `AssumeUniversal` and no
//! `AdjustToUniversal`, so .NET returns local time (D-5: the Mac's zone stands in).

use super::*;
use crate::shared::{Accept, Hooks, MappedCsv, Opts, Reader, Rec};

fn accept(rec: &Rec) -> Accept {
    if dotnet::parse_datetime_current(rec.at(0), tz::culture_order()).is_some() {
        Accept::Yes
    } else {
        Accept::Skip
    }
}

pub fn loader(def: &FileTypeDef, first_line: &str) -> Box<dyn RecordLoader> {
    let hooks = Hooks {
        accept,
        ..Hooks::NONE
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
