//! One open file: its type, loader, record access, typed schema, and per-tab state.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use timeline_reviewer_core::ipc::IpcError;
use timeline_reviewer_core::wintz;
use timeline_reviewer_core::{
    ColumnType, FileId, LayoutModel, Line, MessageLevel, RecordIndex, RecordRef, RowValues, Value,
};
use timeline_reviewer_export::{DateKind, DateTimeFormat};
use timeline_reviewer_filetypes::csv::CsvMode;
use timeline_reviewer_filetypes::loader::RecordLoader;
use timeline_reviewer_filetypes::model::{FileTypeDef, HandParsedId, LoaderKind, TimePolicy};
use timeline_reviewer_ingest::scan::MAX_RECORD_BYTES;
use timeline_reviewer_ingest::{Bytes, ReadError};
use timeline_reviewer_store::{Conn, InterruptHandle, StoreError};

use crate::messages::Log;
use crate::view::Snapshot;

/// Whether the tab may still read the source's bytes (amendment 12.7 R-C, R-D). Anything but
/// `Ok` is final: the tab shows no source bytes from then on, and the examiner closes it and
/// opens the file again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceState {
    Ok,
    /// The source's size or mtime moved after the open (R-C). A ctime-only bump is metadata
    /// and leaves the state Ok (tle-ry9.42).
    Changed,
    /// A read of the source failed (EIO, a pulled drive, a short read) or its `fstat` did (R-D).
    Lost,
}

impl SourceState {
    fn code(self) -> u8 {
        match self {
            SourceState::Ok => 0,
            SourceState::Changed => 1,
            SourceState::Lost => 2,
        }
    }

    fn from_code(c: u8) -> Self {
        match c {
            0 => SourceState::Ok,
            1 => SourceState::Changed,
            _ => SourceState::Lost,
        }
    }
}

/// R-C's Messages text and the error a stopped pass returns. `name` is the file's name.
pub fn changed_text(name: &str) -> String {
    format!(
        "'{name}' changed on disk after it was opened. Its rows can't be shown. Close the tab and open the file again."
    )
}

/// R-D's text: the same stop, with the system's error text.
pub fn lost_text(name: &str, why: &str) -> String {
    format!(
        "'{name}' could not be read from disk ({why}). Its rows can't be shown. Close the tab and open the file again."
    )
}

/// The file name of the path the user opened (the name the Messages lines use).
pub fn display_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned())
}

/// True for a store error that is the disk's or the drive's, not a bad query (R-D). DuckDB
/// reports its own I/O failures as `IO Error: ...`.
pub fn is_store_io(e: &StoreError) -> bool {
    matches!(e, StoreError::Io(_)) || e.to_string().contains("IO Error")
}

/// R-D's one Messages line for a store I/O error: it names the run folder.
pub fn store_io_text(run_dir: &std::path::Path, why: &str) -> String {
    format!(
        "The store in '{}' could not be read or written ({why}). Open tabs may stop showing rows. Check that the folder's drive is still attached.",
        run_dir.display()
    )
}

/// Sparse `(Line, line count)` lists keyed by lowercase column name.
pub type ZoneCache = HashMap<String, Arc<Vec<(u32, u16)>>>;

/// One typed column of the tab (store column order).
#[derive(Clone, Debug)]
pub struct ColMeta {
    pub name: String,
    pub ty: ColumnType,
    /// What `z`/`K` show for this column's timestamps (SPEC 3.5.5).
    pub kind: DateKind,
    /// A text column whose name contains `Zone`: its rows grow to fit line breaks (G-13).
    pub zone: bool,
}

/// How a column's timestamps are stored, from the loader's time policy. `AsWritten` columns
/// can hold Local cells when the text carries an offset; per-cell kinds are the TIMEZONES 5.4
/// follow-up (M9 item 9), so such a column reads as Unspecified here.
pub fn date_kind_for(policy: Option<TimePolicy>) -> DateKind {
    match policy {
        Some(TimePolicy::ToUtc) | Some(TimePolicy::ToUtcFromLocal) => DateKind::Utc,
        Some(TimePolicy::AssumeUniversalLocal) => DateKind::Local,
        _ => DateKind::Unspecified,
    }
}

/// How to find where one record ends when the index's next offset is not that boundary
/// (types whose loader skips records, such as AnalyzeMft's `BAAD MFT Record`).
#[derive(Clone, Copy, Debug)]
pub struct RecShape {
    pub delimiter: u8,
    pub mode: CsvMode,
    pub may_skip: bool,
}

pub fn rec_shape(def: &FileTypeDef) -> RecShape {
    let (delimiter, mode, may_skip) = match def.loader {
        LoaderKind::Shared(o) => (o.delimiter, CsvMode::Standard, false),
        LoaderKind::Generic => (b',', CsvMode::Standard, false),
        LoaderKind::HandParsed(id) => {
            let mode = match id {
                HandParsedId::PsortTimeline => CsvMode::Escape,
                HandParsedId::DensityScout => CsvMode::Lines,
                _ => CsvMode::Standard,
            };
            let skips = matches!(
                id,
                HandParsedId::AnalyzeMft
                    | HandParsedId::KapeMiniTimeline
                    | HandParsedId::SuperTimeline
            );
            (b',', mode, skips)
        }
    };
    RecShape {
        delimiter,
        mode,
        may_skip,
    }
}

/// Length of the first CSV record in `b` (CsvHelper's quoting rules, as in
/// `filetypes::csv::for_each_record`), not counting its terminator.
pub fn first_record_len(b: &[u8], delim: u8, mode: CsvMode) -> usize {
    #[derive(Clone, Copy, PartialEq)]
    enum St {
        Start,
        Unq,
        Quo,
        QSeen,
    }
    let (mut st, mut esc) = (St::Start, false);
    for (i, &c) in b.iter().enumerate() {
        let in_q = mode == CsvMode::Standard && st == St::Quo;
        if (c == b'\n' || c == b'\r') && !in_q && !esc {
            return i;
        }
        match mode {
            CsvMode::Lines => {}
            CsvMode::Escape => esc = !esc && c == b'\\',
            CsvMode::Standard => {
                st = match (st, c) {
                    (St::Start, b'"') => St::Quo,
                    (St::Start, d) | (St::Unq, d) if d == delim => St::Start,
                    (St::Start, _) | (St::Unq, _) => St::Unq,
                    (St::Quo, b'"') => St::QSeen,
                    (St::Quo, _) => St::Quo,
                    (St::QSeen, b'"') => St::Quo,
                    (St::QSeen, d) if d == delim => St::Start,
                    (St::QSeen, _) => St::Unq,
                };
            }
        }
    }
    b.len()
}

/// A cancel-and-pause handle for the background sort-key build.
#[derive(Default)]
pub struct SortKeyCtl {
    pub cancel: AtomicBool,
    /// Set while a view change is running without needing a key: the build yields.
    pub pause: AtomicBool,
    pub done: AtomicBool,
}

pub struct Doc {
    pub id: FileId,
    pub path: String,
    pub def: &'static FileTypeDef,
    pub loader: Box<dyn RecordLoader>,
    pub opened: timeline_reviewer_ingest::Opened,
    /// Start offset of each accepted record, from the file-type loader (Line = position + 1).
    pub index: RecordIndex,
    pub shape: RecShape,
    pub cols: Vec<ColMeta>,
    pub is_excel: bool,
    pub is_generic: bool,
    /// The tab's display format, fixed when the tab opened (Z-01, X9).
    pub date_format: String,
    pub fmt: DateTimeFormat,
    pub layout: Mutex<LayoutModel>,
    /// Visible flag per column (the search scope, S-05).
    pub visible: RwLock<Vec<bool>>,
    pub custom_sort: Vec<String>,
    pub generation: AtomicU64,
    pub conn: Mutex<Conn>,
    pub interrupt: Arc<InterruptHandle>,
    pub snapshot: RwLock<Option<Arc<Snapshot>>>,
    /// Search bitsets keyed by the matcher spec, so a sort or group change that keeps the
    /// same search does not rescan the file.
    pub search_cache: Mutex<HashMap<String, Arc<Vec<u64>>>>,
    /// Tag bits by line (mirrors the store's `t<id>`).
    pub tags: RwLock<Vec<u64>>,
    pub sk: Arc<SortKeyCtl>,
    pub rules: RwLock<Vec<crate::pages::CompiledRule>>,
    /// The value sets Unique/Duplicate rules compare against, by source column: built once per
    /// file (the data does not change after the open), shared by every rule on that column.
    pub agg_sets: Mutex<HashMap<usize, Arc<crate::pages::AggSet>>>,
    /// Source columns whose set a background thread is building now.
    pub agg_building: Mutex<std::collections::HashSet<usize>>,
    /// The rules' styles and the merged styles pages have used (format-rule style table).
    pub styles: Mutex<crate::pages::StylePool>,
    /// Sparse `(Line, line count)` lists of `*Zone*` columns, by lowercase column name.
    /// Builds that have taken a generation and not yet installed (or dropped) their snapshot.
    pub inflight: AtomicU32,
    /// Makes "take a generation and count the build" atomic against `reexpand`'s check.
    pub gen_lock: Mutex<()>,
    /// Keeps `ViewReady` events in install order.
    pub emit_lock: Mutex<()>,
    pub zone_cache: Mutex<ZoneCache>,
    /// The column popup's sorted distinct values by lowercase column name (`values.rs`).
    pub values_cache: Mutex<HashMap<String, Arc<crate::values::ValuesCache>>>,
    pub sink: Arc<dyn timeline_reviewer_core::engine::EventSink>,
    /// `SourceState` as its code: the one state every pass reads before it reads a byte.
    pub(crate) source: AtomicU8,
    /// The Messages text of the stop (R-C or R-D), set by whoever made the one transition.
    pub(crate) stop: OnceLock<String>,
    /// The engine's Messages log, for the stop's one Error line.
    pub(crate) log: Arc<Log>,
    /// The folder the store and the cache live in (the run folder a store I/O error names).
    pub(crate) run_dir: PathBuf,
    /// Set once the engine has written the store I/O Error line (R-D: one line).
    pub(crate) store_noted: Arc<AtomicBool>,
    /// Test-only fault points shared with the engine (see [`TestHooks`]).
    #[cfg(test)]
    pub(crate) hooks: Arc<TestHooks>,
}

/// Test-only fault points in `Doc`, so a test can change the source at an exact point inside a
/// pass, or make a record fail to convert, without a slow reader.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct TestHooks {
    /// Runs once, in the first `Doc::record` that finds the tab `Ok`: that is after the
    /// pass's before-guard and before its after-guard.
    pub record: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// Lines whose `materialize` returns `None` while the source is fine (a conversion fault
    /// no shipped loader can make: the scan converts every record it accepts).
    pub bad_lines: Mutex<Vec<Line>>,
}

impl Doc {
    pub fn rows(&self) -> u32 {
        self.index.len() as u32
    }

    pub fn source_state(&self) -> SourceState {
        SourceState::from_code(self.source.load(Ordering::Acquire))
    }

    /// Moves the tab from `Ok` to `state` and writes the one Messages Error. A tab that has
    /// stopped already keeps its first reason; later calls change nothing and say nothing.
    fn stop_source(&self, state: SourceState, text: String) {
        if self
            .source
            .compare_exchange(
                SourceState::Ok.code(),
                state.code(),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            let _ = self.stop.set(text.clone());
            self.log
                .emit(self.sink.as_ref(), MessageLevel::Error, text, Some(self.id));
        }
    }

    /// A read of the source failed (R-D): stop the tab as `Lost`.
    pub(crate) fn lose_source(&self, why: &str) {
        self.stop_source(SourceState::Lost, lost_text(&display_name(&self.path), why));
    }

    /// The change guard (R-C). Run it before and after every pass that reads source bytes.
    /// `Ok` when the tab may read the source: nothing stopped it, and a fresh `fstat` of the
    /// held descriptor still matches the open-time stamp. Otherwise the tab stops (once, with
    /// one Messages Error) and this returns the stop's text as the error: the caller discards
    /// the pass and shows no row from it.
    pub fn guard(&self) -> Result<(), IpcError> {
        if self.source_state() == SourceState::Ok {
            match self.opened.source_changed() {
                Ok(false) => return Ok(()),
                Ok(true) => self.stop_source(
                    SourceState::Changed,
                    changed_text(&display_name(&self.path)),
                ),
                Err(e) => self.stop_source(
                    SourceState::Lost,
                    lost_text(&display_name(&self.path), &e.to_string()),
                ),
            }
        }
        Err(IpcError::Failed {
            message: self.stop_text(),
        })
    }

    /// The text of the stop. Only meaningful once the state is not `Ok`.
    pub fn stop_text(&self) -> String {
        self.stop.get().cloned().unwrap_or_else(|| {
            let name = display_name(&self.path);
            match self.source_state() {
                SourceState::Lost => lost_text(&name, "read failed"),
                _ => changed_text(&name),
            }
        })
    }

    /// A store call failed. An I/O failure (R-D) gets one Messages Error that names the run
    /// folder, once per run; the app stays up and the caller returns the error as usual.
    pub(crate) fn note_store_error(&self, e: &StoreError) {
        if is_store_io(e) && !self.store_noted.swap(true, Ordering::AcqRel) {
            self.log.emit(
                self.sink.as_ref(),
                MessageLevel::Error,
                store_io_text(&self.run_dir, &e.to_string()),
                Some(self.id),
            );
        }
    }

    /// The record's bytes, without its line terminator. `None` when the line is not in the
    /// index, and, from the moment the tab has stopped, always: a stopped tab reads no source
    /// bytes. A failed read (R-D: EIO, a short read, a record the open-time length does not
    /// hold) stops the tab as `Lost` with one Messages Error. It is never a blank row.
    pub fn record(&self, line: Line) -> Option<Bytes<'_>> {
        if self.source_state() != SourceState::Ok {
            return None;
        }
        #[cfg(test)]
        {
            let h = self
                .hooks
                .record
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some(h) = h {
                h();
            }
        }
        let start = self.index.offset_of(line)?;
        let next = self
            .index
            .offset_of(line + 1)
            .unwrap_or_else(|| self.opened.backing.len());
        let end = next.min(start.saturating_add(MAX_RECORD_BYTES as u64));
        let raw = match self.opened.backing.read(start..end) {
            Ok(raw) => raw,
            Err(e) => {
                let why = match e {
                    ReadError::PastEnd => {
                        "the record lies past the length the file had when it was opened".into()
                    }
                    other => other.to_string(),
                };
                self.lose_source(&why);
                return None;
            }
        };
        let mut len = if self.shape.may_skip {
            first_record_len(&raw, self.shape.delimiter, self.shape.mode)
        } else {
            raw.len()
        };
        while len > 0 && matches!(raw[len - 1], b'\n' | b'\r') {
            len -= 1;
        }
        let mut raw = raw;
        raw.truncate(len);
        Some(raw)
    }

    /// Materializes one record into typed values: the same function ingest ran.
    pub fn materialize(&self, line: Line) -> Option<RowValues> {
        let bytes = self.record(line)?;
        #[cfg(test)]
        if self
            .hooks
            .bad_lines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&line)
        {
            return None;
        }
        let mut row = RowValues::default();
        self.loader
            .materialize(
                RecordRef {
                    line,
                    bytes: &bytes,
                },
                self.def,
                &mut row,
            )
            .ok()?;
        Some(row)
    }

    /// [`materialize`](Self::materialize) plus each column's `DateTime` kind (empty when the
    /// loader reports none: the column's kind applies).
    pub fn materialize_k(&self, line: Line) -> Option<(RowValues, Vec<wintz::Kind>)> {
        let bytes = self.record(line)?;
        let mut row = RowValues::default();
        let mut kinds = Vec::new();
        self.loader
            .materialize_kinds(
                RecordRef {
                    line,
                    bytes: &bytes,
                },
                self.def,
                &mut row,
                &mut kinds,
            )
            .ok()?;
        Some((row, kinds))
    }

    pub fn col_index(&self, name: &str) -> Option<usize> {
        self.cols
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(name))
    }

    /// Display text of one cell (null is blank, bool is `True`/`False`, dates in the tab's
    /// format). The one formatter every path uses: pages, search, export, copy.
    pub fn display_into(&self, col: usize, v: &Value, kind: Option<wintz::Kind>, out: &mut String) {
        use std::fmt::Write;
        match v {
            Value::Null => {}
            Value::Text(s) => out.push_str(s),
            Value::Int64(i) => {
                let _ = write!(out, "{i}");
            }
            Value::UInt64(u) => {
                let _ = write!(out, "{u}");
            }
            Value::Bool(b) => out.push_str(if *b { "True" } else { "False" }),
            Value::Ticks(t) => self.fmt.format_kind_into(
                out,
                t.0,
                kind.map_or(self.cols[col].kind, DateKind::from),
            ),
            _ => out.push_str(&timeline_reviewer_export::display_text_kind(
                v,
                &self.fmt,
                kind.map_or(self.cols[col].kind, DateKind::from),
            )),
        }
    }

    /// Display text with the cell's own kind (`None`: the column's kind).
    pub fn display_kind(&self, col: usize, v: &Value, kind: Option<wintz::Kind>) -> String {
        let mut s = String::new();
        self.display_into(col, v, kind, &mut s);
        s
    }

    pub fn display(&self, col: usize, v: &Value) -> String {
        self.display_kind(col, v, None)
    }

    pub fn is_tagged(&self, line: Line) -> bool {
        let t = self.tags.read().unwrap_or_else(|e| e.into_inner());
        let (w, b) = ((line / 64) as usize, line % 64);
        t.get(w).is_some_and(|x| x >> b & 1 == 1)
    }
}
