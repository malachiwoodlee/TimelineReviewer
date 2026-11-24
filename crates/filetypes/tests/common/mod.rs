// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
#![allow(dead_code)]
use std::sync::atomic::{AtomicUsize, Ordering};
use timeline_reviewer_core::{RecordIndex, RecordRef, RowValues, SourceFile, Ticks, Value};
use timeline_reviewer_filetypes::csv::{CsvMode, for_each_record};
use timeline_reviewer_filetypes::dotnet::{DateOrder, ticks_of};
use timeline_reviewer_filetypes::loader::{MessageLevel, VecSink};
use timeline_reviewer_filetypes::model::{FileTypeDef, LoaderKind};
use timeline_reviewer_filetypes::tz;
use timeline_reviewer_filetypes::{FILE_TYPES, matcher};

/// Pins the calling thread's zone and culture order until the guard drops. Tests never touch
/// the process-wide settings, so they cannot race each other or depend on the host's zone.
pub fn pin(zone: tz::ZoneSpec, order: Option<DateOrder>) -> tz::ThreadPin {
    tz::pin_thread(zone, order)
}

static N: AtomicUsize = AtomicUsize::new(0);

pub fn write_tmp(name: &str, bytes: &[u8]) -> String {
    let dir = std::env::temp_dir().join(format!(
        "tle_ft_{}_{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p.to_string_lossy().into_owned()
}

pub struct Loaded {
    pub def: &'static FileTypeDef,
    pub rows: Vec<RowValues>,
    pub msgs: Vec<(MessageLevel, String)>,
    pub index: RecordIndex,
}

impl Loaded {
    pub fn get(&self, row: usize, col: &str) -> &Value {
        let i = self
            .def
            .column_index(col)
            .unwrap_or_else(|| panic!("{} has no column {col}", self.def.id.0));
        &self.rows[row].0[i]
    }

    pub fn text(&self, row: usize, col: &str) -> String {
        match self.get(row, col) {
            Value::Text(s) => s.clone(),
            other => panic!("{col} is {other:?}, not text"),
        }
    }
}

pub fn t(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> Value {
    Value::Ticks(Ticks(ticks_of(y, mo, d, h, mi, s, 0).unwrap()))
}

/// Opens, scans, and materializes every accepted record.
pub fn load(path: &str) -> Loaded {
    // A test that cares pins first; every other load runs in UTC and reads the culture from the
    // environment (the CsvHelper paths ignore it).
    let _default = (!tz::is_thread_pinned()).then(|| pin(tz::ZoneSpec::Fixed { minutes: 0 }, None));
    let opened = timeline_reviewer_filetypes::open(path).unwrap();
    let meta = std::fs::metadata(path).unwrap();
    let src = SourceFile {
        path: path.to_string(),
        size: meta.len(),
        mtime: 0,
    };
    let mut index = RecordIndex::default();
    let mut sink = VecSink::default();
    opened
        .loader
        .scan(&src, opened.def, &mut index, &mut sink)
        .unwrap();
    let mode = match opened.def.loader {
        LoaderKind::HandParsed(timeline_reviewer_filetypes::model::HandParsedId::PsortTimeline) => {
            CsvMode::Escape
        }
        LoaderKind::HandParsed(timeline_reviewer_filetypes::model::HandParsedId::DensityScout) => {
            CsvMode::Lines
        }
        _ => CsvMode::Standard,
    };
    let delim = match opened.def.loader {
        LoaderKind::Shared(s) => s.delimiter,
        LoaderKind::Generic => b',',
        _ => b',',
    };
    let mut records = std::collections::BTreeMap::new();
    let delim = if matches!(opened.def.loader, LoaderKind::Generic) {
        detect_generic_delim(path)
    } else {
        delim
    };
    for_each_record(path, delim, mode, |o, r| {
        records.insert(o, r.to_vec());
        true
    })
    .unwrap();
    let mut rows = Vec::new();
    for line in 1..=index.len() as u32 {
        let off = index.offset_of(line).unwrap();
        let mut row = RowValues::default();
        opened
            .loader
            .materialize(
                RecordRef {
                    line,
                    bytes: &records[&off],
                },
                opened.def,
                &mut row,
            )
            .unwrap();
        rows.push(row);
    }
    Loaded {
        def: opened.def,
        rows,
        msgs: sink.0,
        index,
    }
}

fn detect_generic_delim(path: &str) -> u8 {
    if path.to_lowercase().ends_with(".tsv") {
        b'\t'
    } else {
        timeline_reviewer_filetypes::generic::detect_delimiter(path).unwrap()
    }
}

pub fn def(id: &str) -> &'static FileTypeDef {
    FILE_TYPES
        .iter()
        .find(|d| d.id.0 == id)
        .unwrap_or_else(|| panic!("no type {id}"))
}

pub fn header_of(id: &str) -> &'static str {
    def(id)
        .exact_lines()
        .next()
        .unwrap_or_else(|| panic!("{id} has no header line"))
}

pub fn first_line_claims(line: &str) -> &'static FileTypeDef {
    matcher::builtin().match_first_line(line)
}
