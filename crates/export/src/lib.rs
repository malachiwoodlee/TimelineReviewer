//! timeline-reviewer-export: CSV and XLSX writers over a [`RowSource`] (SPEC §3.10, §2.12).
//!
//! The engine (M9) implements [`RowSource`] over the filtered, sorted view: visible columns in
//! display order, rows in view order (grouped views are flat rows in group order, E-05).
//! Both writers are data-aware like TLE's (X5): XLSX carries typed cells, outline
//! groups, and per-cell styles; CSV is UTF-8 with BOM.
//!
//! Both writers stream, write to a uniquely named temporary file in the target directory, fsync
//! it, rename it over the target, and fsync the directory. A failure or cancel removes the
//! temporary file and leaves any existing target alone. Cancel and progress are checked every
//! 8,192 rows; once the last row is read, XLSX `save` runs to the end and can't be cancelled.

mod csv_out;
mod display;
mod xlsx_out;

pub use display::{
    DEFAULT_DATE_TIME_FORMAT, DateKind, DateTimeFormat, display_text, display_text_kind,
    excel_serial, format_double, format_double_current, format_duration,
};

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use timeline_reviewer_core::{ColumnType, Value};

/// Excel's sheet limit is 1,048,576 rows; one is the header row.
pub const XLSX_MAX_DATA_ROWS: u64 = 1_048_575;

/// Save dialog title (E-01).
pub const EXPORT_DIALOG_TITLE: &str = "Select a file to export data";
/// XLSX sheet name (E-03).
pub const EXPORT_SHEET_NAME: &str = "Timeline Explorer export";
/// Message and title when no rows are visible (E-01).
pub const NO_DATA_MESSAGE: &str = "No visible data to export";
pub const NO_DATA_TITLE: &str = "Export not possible";
/// Title of the success message (E-01).
pub const SUCCESS_TITLE: &str = "Export successful!";
/// Title of the failure message (E-01).
pub const FAILURE_TITLE: &str = "Export failed";

/// "Data exported to <path>" (E-01).
pub fn success_message(path: &Path) -> String {
    format!("Data exported to {}", path.display())
}

/// "Could not export to <path>: <message>" (E-01).
pub fn failure_message(path: &Path, message: &str) -> String {
    format!("Could not export to {}: {message}", path.display())
}

/// The export file type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    Csv,
    Xlsx,
}

/// `yyyyMMdd_HHmmss_TimelineExplorer_Export.<ext>` (E-01). `local_ticks` is the local wall-clock
/// time as .NET ticks since 0001-01-01; the caller applies the time zone.
pub fn default_file_name(local_ticks: i64, kind: ExportKind) -> String {
    let stamp = DateTimeFormat::parse("yyyyMMdd_HHmmss").format(local_ticks);
    let ext = match kind {
        ExportKind::Csv => "csv",
        ExportKind::Xlsx => "xlsx",
    };
    format!("{stamp}_TimelineExplorer_Export.{ext}")
}

/// One exported column (visible columns only, in display order).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportColumn {
    pub name: String,
    pub ty: ColumnType,
    /// This column's date display format; `None` uses [`ExportOptions::format`].
    pub date_format: Option<DateTimeFormat>,
    /// What `z`/`zz`/`zzz`/`K` show for this column's timestamps. The engine sets it from the
    /// loader's as-written or converted-to-UTC mode (SPEC 3.5.5); Unspecified by default. A
    /// row's [`Row::kinds`] overrides it cell by cell.
    pub date_kind: DateKind,
}

impl ExportColumn {
    pub fn new(name: impl Into<String>, ty: ColumnType) -> Self {
        Self {
            name: name.into(),
            ty,
            date_format: None,
            date_kind: DateKind::Unspecified,
        }
    }
}

/// Appearance of one XLSX cell, from format rules (SPEC §6). Colors are `0xRRGGBB`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellStyle {
    pub fill: Option<u32>,
    pub text_color: Option<u32>,
    pub font_name: Option<String>,
    /// Font size in hundredths of a point (8.25 pt is 825).
    pub font_size: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
}

/// One row from [`RowSource::next_row_ex`].
pub struct Row<'a> {
    pub values: &'a [Value],
    /// Outline depth for XLSX: 0 is top level, 1 is inside one group, and so on (max 7; ignored unless [`RowSource::has_groups`]).
    pub outline_level: u8,
    /// One entry per column, or empty for no styles. XLSX only.
    pub styles: &'a [Option<CellStyle>],
    /// One entry per column: the `DateTime` kind of that cell, which `z`, `zz`, `zzz`, and `K`
    /// show. Empty means every cell takes its column's [`ExportColumn::date_kind`]. A cell is
    /// recomputed from its record by the loader (a mixed as-written column has cells of every
    /// kind), so the engine fills this from the page builder's kinds.
    pub kinds: &'a [DateKind],
}

/// Streams the rows of a view. Each row holds one [`Value`] per column of [`columns`](Self::columns).
pub trait RowSource {
    fn columns(&self) -> &[ExportColumn];
    /// Number of rows `next_row` will yield. Used for the XLSX row limit and for progress.
    fn row_count(&self) -> u64;
    /// The next row, or `None` at the end. The slice is valid until the next call.
    fn next_row(&mut self) -> Result<Option<&[Value]>, ExportError>;
    /// True when [`Row::outline_level`] can be above 0. Grouped exports stream like flat ones.
    fn has_groups(&self) -> bool {
        false
    }
    /// The next row with its group depth and cell styles. The writers call this one. The
    /// default wraps [`next_row`](Self::next_row) with no outline and no styles; the engine
    /// overrides it for grouped and rule-colored views.
    fn next_row_ex(&mut self) -> Result<Option<Row<'_>>, ExportError> {
        Ok(self.next_row()?.map(|values| Row {
            values,
            outline_level: 0,
            styles: &[],
            kinds: &[],
        }))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error(
        "{rows} rows exceed Excel's limit of {XLSX_MAX_DATA_ROWS} data rows; export to CSV instead"
    )]
    TooManyRowsForXlsx { rows: u64 },
    #[error("export cancelled")]
    Cancelled,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("CSV error: {0}")]
    Csv(#[from] csv::Error),
    #[error("XLSX error: {0}")]
    Xlsx(#[from] rust_xlsxwriter::XlsxError),
    #[error("row source error: {0}")]
    Source(String),
}

/// What an export wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportSummary {
    pub rows: u64,
    /// XLSX only: text cells cut to Excel's 32,767-character cell limit.
    pub truncated_cells: u64,
    /// XLSX only: 64-bit integers beyond 2^53 written as text so no digit is lost.
    pub integers_as_text: u64,
    /// XLSX only: timestamps written as display text because Excel can't hold them (before
    /// 1900-03-01, out of range) or can't show the column's format (more than 3 fraction digits).
    pub dates_as_text: u64,
}

pub struct ExportOptions<'a> {
    pub format: DateTimeFormat,
    /// XLSX sheet name; TLE always writes [`EXPORT_SHEET_NAME`]. Sanitized to Excel's rules.
    pub sheet_name: String,
    /// Set from another thread to stop at the next row.
    pub cancel: Option<&'a AtomicBool>,
    /// Called with rows written so far, about every 8,192 rows and at the end.
    pub progress: Option<&'a mut dyn FnMut(u64)>,
}

impl Default for ExportOptions<'_> {
    fn default() -> Self {
        Self {
            format: DateTimeFormat::default(),
            sheet_name: EXPORT_SHEET_NAME.into(),
            cancel: None,
            progress: None,
        }
    }
}

const PROGRESS_EVERY: u64 = 8192;

pub(crate) struct Ticker<'a> {
    cancel: Option<&'a AtomicBool>,
    progress: Option<&'a mut dyn FnMut(u64)>,
}

impl<'a> Ticker<'a> {
    pub(crate) fn new(opts: &mut ExportOptions<'a>) -> Self {
        Self {
            cancel: opts.cancel,
            progress: opts.progress.take(),
        }
    }

    pub(crate) fn tick(&mut self, rows: u64) -> Result<(), ExportError> {
        if rows.is_multiple_of(PROGRESS_EVERY) {
            if self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(ExportError::Cancelled);
            }
            if let Some(p) = self.progress.as_mut() {
                p(rows);
            }
        }
        Ok(())
    }

    pub(crate) fn finish(&mut self, rows: u64) {
        if let Some(p) = self.progress.as_mut() {
            p(rows);
        }
    }
}

/// CSV: RFC 4180, UTF-8 with BOM, CRLF, header of captions, display-text values (dates in each
/// column's display format).
pub fn export_csv(
    src: &mut dyn RowSource,
    path: &Path,
    mut opts: ExportOptions<'_>,
) -> Result<ExportSummary, ExportError> {
    with_temp(path, |tmp| csv_out::write(src, tmp, &mut opts))
}

/// XLSX: one sheet with grid lines, plain header, typed numbers, booleans and dates (E-03),
/// outline groups (E-05), and per-cell styles.
/// Refuses before writing anything when the source has more than [`XLSX_MAX_DATA_ROWS`] rows.
pub fn export_xlsx(
    src: &mut dyn RowSource,
    path: &Path,
    mut opts: ExportOptions<'_>,
) -> Result<ExportSummary, ExportError> {
    if src.row_count() > XLSX_MAX_DATA_ROWS {
        return Err(ExportError::TooManyRowsForXlsx {
            rows: src.row_count(),
        });
    }
    with_temp(path, |tmp| xlsx_out::write(src, tmp, &mut opts))
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Temporary files of the exports running now, and where their list is mirrored on disk.
static ACTIVE_TEMPS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static TEMP_JOURNAL: Mutex<Option<PathBuf>> = Mutex::new(None);

const JOURNAL_PREFIX: &str = "export-temp-files-";
const JOURNAL_SUFFIX: &str = ".txt";

/// This process's journal inside `dir`: one journal per process, named with its pid.
fn journal_path(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("{JOURNAL_PREFIX}{pid}{JOURNAL_SUFFIX}"))
}

/// `export-temp-files-<pid>.txt` -> pid.
fn journal_pid(name: &str) -> Option<u32> {
    let digits = name
        .strip_prefix(JOURNAL_PREFIX)?
        .strip_suffix(JOURNAL_SUFFIX)?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn pid_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Journal text: each entry is its byte length, a newline, the path, a newline. The length lets a
/// path hold any character, a newline included.
fn encode_journal(active: &[PathBuf]) -> String {
    let mut text = String::new();
    for p in active {
        let s = p.to_string_lossy();
        text.push_str(&format!("{}\n{s}\n", s.len()));
    }
    text
}

/// The paths in journal `text`; a malformed tail ends the list.
fn decode_journal(text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((len, tail)) = rest.split_once('\n') {
        let Ok(len) = len.parse::<usize>() else { break };
        let Some(path) = tail.get(..len) else { break };
        let Some(next) = tail[len..].strip_prefix('\n') else {
            break;
        };
        out.push(PathBuf::from(path));
        rest = next;
    }
    out
}

/// Mirrors the running exports' temporary files to this process's journal so a run that dies
/// without cleaning up (a kill, a crash) leaves a list a later launch can sweep.
fn write_journal(active: &[PathBuf]) {
    let Some(journal) = TEMP_JOURNAL.lock().ok().and_then(|j| j.clone()) else {
        return;
    };
    if active.is_empty() {
        let _ = std::fs::remove_file(&journal);
        return;
    }
    let _ = std::fs::write(&journal, encode_journal(active));
}

fn set_active(tmp: &Path, on: bool) {
    if let Ok(mut active) = ACTIVE_TEMPS.lock() {
        active.retain(|p| p != tmp);
        if on {
            active.push(tmp.to_path_buf());
        }
        write_journal(&active);
    }
}

/// Only a file this module names is ever removed by a sweep: an absolute path whose file name is
/// `.<name>.<pid>.<seq>.tmp` with the journal's own `pid`.
fn is_export_temp(p: &Path, pid: u32) -> bool {
    if !p.is_absolute() {
        return false;
    }
    let Some(name) = p.file_name().map(|n| n.to_string_lossy()) else {
        return false;
    };
    let Some(inner) = name.strip_prefix('.').and_then(|n| n.strip_suffix(".tmp")) else {
        return false;
    };
    let mut parts = inner.rsplitn(3, '.');
    let (seq, name_pid, base) = (parts.next(), parts.next(), parts.next());
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    matches!((seq, name_pid, base), (Some(s), Some(n), Some(b))
        if digits(s) && digits(n) && n.parse() == Ok(pid) && !b.is_empty())
}

/// Starts mirroring running exports' temporary files to this process's journal inside `dir`.
pub fn set_temp_journal(dir: &Path) {
    if let Ok(mut j) = TEMP_JOURNAL.lock() {
        *j = Some(journal_path(dir, std::process::id()));
    }
}

/// Removes the temporary files of exports that are running now (the app is exiting under them).
pub fn remove_active_temps() {
    if let Ok(mut active) = ACTIVE_TEMPS.lock() {
        for p in active.drain(..) {
            let _ = std::fs::remove_file(p);
        }
        write_journal(&active);
    }
}

/// At launch: for every journal in `dir` whose process is gone, removes the temporary files it
/// listed and did not clean up, then deletes the journal. A journal of a process still running
/// (another instance mid-export) is left alone. Returns how many files it removed.
pub fn sweep_orphan_temps(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for e in entries.flatten() {
        let Some(pid) = journal_pid(&e.file_name().to_string_lossy()) else {
            continue;
        };
        if pid == std::process::id() || pid_alive(pid) {
            continue;
        }
        let journal = e.path();
        if let Ok(text) = std::fs::read_to_string(&journal) {
            removed += decode_journal(&text)
                .iter()
                .filter(|p| is_export_temp(p, pid) && std::fs::remove_file(p).is_ok())
                .count();
        }
        let _ = std::fs::remove_file(&journal);
    }
    removed
}

fn with_temp<T>(
    target: &Path,
    f: impl FnOnce(&Path) -> Result<T, ExportError>,
) -> Result<T, ExportError> {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "export".into());
    // pid separates processes; the counter separates exports within one.
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp: PathBuf = target.with_file_name(format!(".{name}.{}.{seq}.tmp", std::process::id()));
    set_active(&tmp, true);
    let done = f(&tmp).and_then(|v| {
        std::fs::File::open(&tmp)?.sync_all()?;
        std::fs::rename(&tmp, target)?;
        let dir = match target.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        std::fs::File::open(dir)?.sync_all()?;
        Ok(v)
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    set_active(&tmp, false);
    done
}
