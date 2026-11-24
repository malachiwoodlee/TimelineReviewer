#![allow(dead_code)]
use arrow::array::{Array, AsArray};
use arrow::datatypes::{UInt8Type, UInt16Type, UInt32Type};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use timeline_reviewer_core::FileId;
use timeline_reviewer_core::engine::{Engine, EventSink};
use timeline_reviewer_core::ipc::{FetchPageRequest, StreamEvent};
use timeline_reviewer_engine::{EngineConfig, EngineImpl};

#[derive(Default)]
pub struct VecSink(pub Mutex<Vec<StreamEvent>>);

impl EventSink for VecSink {
    fn emit(&self, event: StreamEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl VecSink {
    pub fn logs(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                StreamEvent::Log { message } => Some(message.text.clone()),
                _ => None,
            })
            .collect()
    }
}

pub struct Env {
    pub dir: tempfile::TempDir,
    pub engine: EngineImpl,
}

pub fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = EngineConfig::new(dir.path().join("cache"), dir.path().join("data"));
    cfg.page_threads = Some(2);
    let engine = EngineImpl::new(cfg).unwrap();
    Env { dir, engine }
}

impl Env {
    pub fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let p = self.dir.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    pub fn open(&self, p: &Path) -> (FileId, Arc<VecSink>) {
        let sink = Arc::new(VecSink::default());
        let schema = self
            .engine
            .open_file(p.to_str().unwrap(), sink.clone())
            .unwrap_or_else(|e| panic!("open {}: {e:?}; logs {:?}", p.display(), sink.logs()));
        (schema.file_id, sink)
    }
}

/// One decoded page: display text per requested column, plus the meta columns.
pub struct Page {
    pub cells: Vec<Vec<String>>,
    pub lines: Vec<u32>,
    pub tags: Vec<bool>,
    pub kinds: Vec<u8>,
    pub depths: Vec<u8>,
    pub labels: Vec<String>,
    pub row_styles: Vec<u16>,
    /// Per row, one style index per requested column.
    pub cell_styles: Vec<Vec<u16>>,
    /// The page's style table (its `styles` schema metadata, JSON).
    pub styles_json: String,
    pub highlights: Vec<Vec<u8>>,
}

pub fn page(
    engine: &EngineImpl,
    file: FileId,
    generation: u64,
    start: u64,
    count: u32,
    cols: &[&str],
) -> Page {
    let bytes = engine
        .fetch_page(FetchPageRequest {
            file_id: file,
            generation,
            start,
            count,
            columns: cols.iter().map(|c| c.to_string()).collect(),
        })
        .unwrap();
    let mut r =
        arrow_ipc::reader::StreamReader::try_new(std::io::Cursor::new(bytes), None).unwrap();
    let batch = r.next().unwrap().unwrap();
    let n = cols.len();
    let strs = |i: usize| -> Vec<String> {
        let a = batch.column(i).as_string::<i32>();
        (0..a.len()).map(|k| a.value(k).to_string()).collect()
    };
    Page {
        cells: (0..n).map(strs).collect(),
        lines: batch
            .column(n)
            .as_primitive::<UInt32Type>()
            .values()
            .to_vec(),
        tags: {
            let a = batch.column(n + 1).as_boolean();
            (0..a.len()).map(|k| a.value(k)).collect()
        },
        kinds: batch
            .column(n + 2)
            .as_primitive::<UInt8Type>()
            .values()
            .to_vec(),
        depths: batch
            .column(n + 3)
            .as_primitive::<UInt8Type>()
            .values()
            .to_vec(),
        labels: strs(n + 4),
        row_styles: batch
            .column(n + 6)
            .as_primitive::<UInt16Type>()
            .values()
            .to_vec(),
        cell_styles: {
            let a = batch.column(n + 7).as_binary::<i32>();
            (0..a.len())
                .map(|k| {
                    a.value(k)
                        .chunks(2)
                        .map(|b| u16::from_le_bytes([b[0], b[1]]))
                        .collect()
                })
                .collect()
        },
        styles_json: batch
            .schema()
            .metadata()
            .get("styles")
            .cloned()
            .unwrap_or_default(),
        highlights: {
            let a = batch.column(n + 8).as_binary::<i32>();
            (0..a.len()).map(|k| a.value(k).to_vec()).collect()
        },
    }
}
