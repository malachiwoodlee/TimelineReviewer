//! `open`: path in, mapped UTF-8 source with a record index out.

use crate::delimiter::{generic_delimiter, is_tsv};
use crate::encoding::{self, Encoding};
use crate::excel::{excel_to_tsv_from, is_excel, is_xls};
use crate::held::{FIRST_LINE_WINDOW, HeldReader, SourceHandle, first_line_of_utf8};
use crate::scan::{self, MAX_RECORD_BYTES, ScanOptions, record_range};
use crate::source::{
    Backing, Bytes, CopyError, FileWindow, PreadReader, ReadError, Stamp, clone_file, copy_from,
    free_bytes, read_full_at, rewound,
};
use crate::{IngestError, lines};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use timeline_reviewer_core::serilog::{self, Arg};
use timeline_reviewer_core::{Message, MessageLevel, RecordIndex};

/// Files over this size get the "will take time to load" warning (TLE's file open).
pub const SIZE_WARNING_BYTES: u64 = 1_048_576_000;

/// A row failed to convert partway through a load. TLE keeps every row read before it (X1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadFailure {
    /// 1-based Line of the record that failed.
    pub line: u32,
    /// The exception text (plus ` (<inner>)` when there is one).
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelimiterMode {
    /// Generic CSV rules: `.tsv` is tab, else the most frequent of `,` tab `|` `;` (O-14);
    /// a leading `#TYPE` line is skipped (O-15).
    Generic,
    /// A typed file's own delimiter. No `#TYPE` skipping.
    Fixed(u8),
}

pub struct OpenOptions<'a> {
    /// Where copies, transcodes, and TSV conversions go (`~/Library/Caches/TimelineReviewer`).
    pub cache_dir: PathBuf,
    pub delimiter: DelimiterMode,
    pub cancel: Option<&'a AtomicBool>,
    /// Encoding when there is no BOM: UTF-8, or Windows-1252 for Sigcheck and SigcheckTroy.
    pub default_encoding: Encoding,
    /// Scan progress: (bytes scanned, total bytes), about every 65,536 records.
    pub progress: Option<&'a (dyn Fn(u64, u64) + Sync)>,
    /// Try to clone a local file into the cache (the default). False skips the clone and goes
    /// to the copy fallback, as `open` does anyway when the clone fails.
    pub clone_source: bool,
    /// True when the cache folder is on a local volume (`volume::is_local`, run once by the
    /// engine at startup; amendment 12.7 R-A). Only then does `open` map a file it created in
    /// the cache, and only then does it copy a local file after a failed clone. False reads
    /// every cache file with `pread` and reads an un-clonable original in place.
    pub map_cache_files: bool,
    /// The largest local file `open` copies into the cache after a failed clone (R-B step 4).
    /// 0 turns the copy off. Default `DEFAULT_SNAPSHOT_COPY_MAX`.
    pub snapshot_copy_max: u64,
    /// Where messages go as they happen. With a sink, `open` sends every message it produces
    /// (the Loading line, warnings, each bad-data field) straight to it and leaves
    /// `Opened::messages` empty, so memory stays bounded on a file with millions of bad
    /// fields; the caller's Messages queue applies TLE's own trimming. With none, they are
    /// collected in `Opened::messages`.
    pub message_sink: Option<&'a (dyn Fn(Message) + Sync)>,
}

impl<'a> OpenOptions<'a> {
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            delimiter: DelimiterMode::Generic,
            cancel: None,
            default_encoding: Encoding::Utf8,
            progress: None,
            clone_source: true,
            map_cache_files: true,
            snapshot_copy_max: DEFAULT_SNAPSHOT_COPY_MAX,
            message_sink: None,
        }
    }
}

/// Local files up to this size are copied into the cache when the clone fails (4 GiB).
pub const DEFAULT_SNAPSHOT_COPY_MAX: u64 = 4 << 30;

/// Free space the cache's file system keeps after a copy, so the store still fits (1 GiB).
const COPY_FREE_MARGIN: u64 = 1 << 30;

/// Whether a `size`-byte file may be copied into a cache with `free` bytes available: the
/// file's size twice over (the copy and the work product) plus the margin.
fn copy_fits(size: u64, free: u64) -> bool {
    free >= size.saturating_mul(2).saturating_add(COPY_FREE_MARGIN)
}

/// How the tab got a stable view of the source file (amendment 12.7 R-B).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Snapshot {
    /// A copy-on-write clone in the cache (APFS, btrfs, XFS with reflink).
    Clone,
    /// A byte copy in the cache (clone failed or was off; or a non-local volume).
    Copy,
    /// No snapshot: the original is read in place with `pread` over the descriptor `open`
    /// held. `Opened::stamp` is the change guard's baseline (R-C).
    InPlace,
}

/// How the indexed bytes relate to the file the user opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A local file: snapshotted into the cache (`Opened::snapshot`) or read in place.
    Local,
    /// Copied to the cache because the volume is not local (§3.2 rule 3).
    CopiedFromNonLocal,
    /// Converted to a TSV in the cache (Excel).
    ExcelTsv,
    /// Transcoded to UTF-8 in the cache.
    Transcoded,
}

/// Cache files an open owns. They are deleted on drop: when `open` returns an error the guard
/// drops inside it, and on success it moves into the `Opened` and drops with it.
#[derive(Debug, Default)]
struct TempFiles(Vec<PathBuf>);

impl TempFiles {
    /// Register `p` before creating it, so a half-written file is still removed.
    fn add(&mut self, p: &Path) {
        self.0.push(p.to_path_buf());
    }

    /// Delete `p` now and stop tracking it.
    fn remove(&mut self, p: &Path) {
        let _ = fs::remove_file(p);
        self.0.retain(|q| q != p);
    }
}

impl Drop for TempFiles {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = fs::remove_file(p);
        }
    }
}

pub struct Opened {
    /// The path the caller asked for.
    pub source: PathBuf,
    /// The file that `backing` covers: a cache file (clone, copy, transcode, TSV) or, for a
    /// local file that could not be snapshotted, `source` itself.
    pub working: PathBuf,
    pub origin: Origin,
    /// How `open` snapshotted the source (or that it did not).
    pub snapshot: Snapshot,
    /// `fstat` of the source descriptor when `open` took it.
    pub stamp: Stamp,
    /// True for .xlsx/.xls: such tabs have no Line or Tag columns (D-4).
    pub is_excel: bool,
    pub encoding: Encoding,
    pub delimiter: u8,
    pub header: Vec<String>,
    pub index: RecordIndex,
    pub ragged_rows: u64,
    /// How record bytes are read: a map of a cache file we own, or `pread` on the original.
    /// The evidence is never mapped in place, so a truncated source cannot raise SIGBUS.
    pub backing: Backing,
    /// Warnings and notes for the Messages log (`file` is None; the engine fills it in).
    /// The first is always "Loading {path}...". Empty when `OpenOptions::message_sink` took them.
    pub messages: Vec<Message>,
    /// A duplicate of the descriptor on `working` that `open` indexed. The held-fd readers
    /// below read it, so nothing reopens `working` by path.
    working_fd: File,
    /// Cache files this value owns; deleted on drop.
    _temp: TempFiles,
}

impl Opened {
    /// Bytes of the file the index covers.
    pub fn byte_len(&self) -> u64 {
        self.backing.len()
    }

    /// `fstat` of the descriptor on the file the index covers, now. For an in-place tab this
    /// is the original's current size and times; use `stamp` and `source_changed` for the
    /// change guard.
    pub fn working_metadata(&self) -> std::io::Result<fs::Metadata> {
        self.working_fd.metadata()
    }

    /// The first line of the file the index covers, read from the held descriptor: a leading
    /// UTF-8 byte order mark dropped, the line cut at the first CR or LF. The loader
    /// selection input (`matcher::match_first_line`); the same text `matcher::read_first_line`
    /// gives for the working file, without reopening it.
    pub fn first_line(&self) -> std::io::Result<String> {
        // Never past the open-time length: appended bytes are not part of the tab.
        let want = usize::try_from(self.backing.len())
            .map_or(FIRST_LINE_WINDOW, |l| l.min(FIRST_LINE_WINDOW));
        let mut head = vec![0u8; want];
        let n = read_full_at(&self.working_fd, &mut head, 0)?;
        Ok(first_line_of_utf8(&head[..n]))
    }

    /// A `Read + Seek` over a duplicate of the held descriptor, starting at offset 0. It reads
    /// the inode `open` indexed whatever the path names now, and it ends at the open-time
    /// length (`byte_len`): bytes appended later are not there (tle-ry9.32 G2). The loaders
    /// scan from this (`RecordLoader::scan_input`).
    pub fn working_reader(&self) -> std::io::Result<HeldReader> {
        Ok(HeldReader::new(
            self.working_fd.try_clone()?,
            self.backing.len(),
        ))
    }

    /// Raw bytes of the record with 1-based `line`, at most `MAX_RECORD_BYTES` of them: a
    /// pathological giant record comes back cut there. Borrowed from the map, or a slice of a
    /// cached `pread` block (owned only when it spans two blocks). `ReadError::PastEnd` when `line` is not in the index; `Short`
    /// or `Io` when the read itself failed (amendment 12.7 R-D).
    pub fn read_record(&self, line: u32) -> Result<Bytes<'_>, ReadError> {
        let r = record_range(&self.index, self.backing.len() as usize, line)
            .ok_or(ReadError::PastEnd)?;
        let end = r.end.min(r.start.saturating_add(MAX_RECORD_BYTES));
        self.backing.read(r.start as u64..end as u64)
    }

    /// `read_record` with every failure folded into `None`. Callers that must tell a missing
    /// line from a failed read use `read_record`, and a caller that drops a record from what
    /// it shows says so when the read failed (R-D).
    pub fn record(&self, line: u32) -> Option<Bytes<'_>> {
        self.read_record(line).ok()
    }

    /// True when record bytes are read from the original file in place, so the change guard
    /// applies (amendment 12.7 R-C).
    pub fn reads_source_in_place(&self) -> bool {
        // A transcode or Excel TSV of an in-place source is a cache file: `working` differs.
        self.snapshot == Snapshot::InPlace
            && self.working == self.source
            && self.backing.pread_file().is_some()
    }

    /// The change guard's check: a fresh `fstat` of the held source descriptor against
    /// `stamp`. `Ok(false)` when nothing reads the source in place (a snapshot or a
    /// conversion is what the tab reads, and nobody else can change it). `Ok(true)` means size
    /// or mtime moved since `open`; a ctime-only bump does not count (tle-ry9.42).
    pub fn source_changed(&self) -> std::io::Result<bool> {
        match (self.reads_source_in_place(), self.backing.pread_file()) {
            (true, Some(f)) => self.stamp.changed(f),
            _ => Ok(false),
        }
    }
}

impl Opened {
    /// True when the record with 1-based `line` is longer than `MAX_RECORD_BYTES`, so `record`
    /// returned only its head and the last field(s) show truncated.
    pub fn record_is_truncated(&self, line: u32) -> bool {
        record_range(&self.index, self.backing.len() as usize, line)
            .is_some_and(|r| r.len() > MAX_RECORD_BYTES)
    }

    /// A value failed to convert at `failure.line` (D-1, X1). The load does not fail:
    /// the index keeps the rows before that line, and the Messages get TLE's text, the raw
    /// record, and the debug hint. The caller shows the Messages window (the original sets a
    /// show-Messages flag). Returns the number of rows kept.
    pub fn apply_load_failure(&mut self, failure: &LoadFailure) -> usize {
        let keep = failure.line.saturating_sub(1) as usize;
        // The raw record goes after the message, after a blank line, when the failing record
        // exists (CsvHelper's parser context, TLE's plugin-failure handling).
        // `RawRecord` runs to the end of the record's line terminator, so it includes it (and
        // not the blank lines after it).
        // A line past the index has no record to show. A record that exists but could not be
        // read (the file shrank, the medium failed) is reported in the message's place (F9).
        let mut unreadable = None;
        let raw = match self.read_record(failure.line) {
            Ok(r) => {
                let body_len = r
                    .iter()
                    .rposition(|&b| b != b'\r' && b != b'\n')
                    .map_or(0, |i| i + 1);
                let rest = &r[body_len..];
                let term = if rest.starts_with(b"\r\n") {
                    2
                } else {
                    rest.len().min(1)
                };
                Some(String::from_utf8_lossy(&r[..body_len + term]).into_owned())
            }
            Err(ReadError::PastEnd) => None,
            Err(e) => {
                unreadable = Some(e.to_string());
                None
            }
        };
        if keep < self.index.len() {
            let mut idx = RecordIndex::with_capacity(keep);
            for &off in &self.index.offsets()[..keep] {
                idx.push(off);
            }
            self.index = idx;
        }
        // `Error processing {Filename}: {Msg}`: Filename is the full path as opened.
        // `Msg` is one string: the message, then CRLF CRLF and the raw record. Serilog quotes it
        // and the sink then drops every CRLF pair, so the raw record joins the message.
        let mut msg = failure.message.clone();
        if let Some(raw) = raw.filter(|r| !r.is_empty()) {
            msg.push_str("\r\n\r\n");
            msg.push_str(&raw);
        } else if let Some(why) = unreadable {
            msg.push_str("\r\n\r\n");
            msg.push_str(&format!("The raw record could not be read: {why}"));
        }
        self.messages.push(tle(
            MessageLevel::Error,
            TPL_ERROR_PROCESSING,
            &[self.source.display().to_string().into(), msg.into()],
        ));
        // `Log.Information`, not Error. No arguments, so no quoting.
        self.messages
            .push(tle(MessageLevel::Info, TPL_DEBUG_HINT, &[]));
        keep
    }
}

fn note(level: MessageLevel, text: String) -> Message {
    Message {
        level,
        text,
        file: None,
    }
}

/// `Log.Information("Loading {FileName}...", arg1)`: the first line TLE's file open writes. `arg1` is
/// the full path. `open` puts it first in `Opened::messages` (or sends it first to
/// `OpenOptions::message_sink`, before any early return, as TLE's file open logs it before the
/// zero-length check); on an `Err` without a sink the caller writes it before the error's own
/// line.
pub fn loading_message(path: &Path) -> Message {
    tle(
        MessageLevel::Info,
        TPL_LOADING,
        &[path.display().to_string().into()],
    )
}

// Message templates, each the literal from TLE's file open, `the plugin check` or the plugin
// as TLE logs it. Rendered through `serilog` the way TLE's message sink does.
const TPL_LOADING: &str = "Loading {FileName}...";
const TPL_ERROR_PROCESSING: &str = "Error processing {Filename}: {Msg}";
const TPL_DEBUG_HINT: &str = "For more information, enable debug messages via View | Show Debug messages. Each successfully processed row is shown in the debug output (plugin dependent), so the bad data is generally the row following the last row shown in debug output";
const TPL_BAD_DATA: &str = "Bad data found in {Field}! Skipping. Raw data: {RawRecord}";
const TPL_BIG_FILE: &str = "The selected file is {Size:N0} in size and will take time to load. TLE can handle files at least 14 GB in size, but be patient...";

/// A Messages line: `template` and `args` rendered as Serilog and the sink do.
pub(crate) fn tle(level: MessageLevel, template: &str, args: &[Arg]) -> Message {
    note(level, serilog::render_for_sink(template, args))
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A fresh path in the cache for `name`, so two opens of the same file never collide.
fn cache_path(dir: &Path, name: &str, ext: &str) -> PathBuf {
    let stem = Path::new(name)
        .file_stem()
        .map_or_else(|| "file".into(), |s| s.to_string_lossy().into_owned());
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dot = if ext.is_empty() { "" } else { "." };
    dir.join(format!(
        "ingest-{}-{n}-{stem}{dot}{ext}",
        std::process::id()
    ))
}

fn ensure_cache_dir(dir: &Path) -> Result<(), IngestError> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    if !dir.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| IngestError::io(dir, e))?;
    }
    // Evidence copies live here (§3.4.2): keep the directory private.
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|e| IngestError::io(dir, e))
}

/// Bytes of the file's start the Generic CSV delimiter rules look at. The header line is far
/// shorter; a longer one (or a `#TYPE` line past this) falls back to comma.
const DELIMITER_PREFIX: u64 = 1 << 20;

/// Messages in order: into the caller's sink when it gave one, else into a list.
struct Out<'a> {
    v: Vec<Message>,
    sink: Option<&'a (dyn Fn(Message) + Sync)>,
}

impl Out<'_> {
    fn push(&mut self, m: Message) {
        match self.sink {
            Some(s) => s(m),
            None => self.v.push(m),
        }
    }
}

/// Bad-data warnings with TLE's text: `Log.Warning("Bad data found in {Field}! Skipping. Raw data: {RawRecord}")`.
fn bad_data_message(field: &str, raw: &str) -> Message {
    tle(
        MessageLevel::Warning,
        TPL_BAD_DATA,
        &[field.into(), raw.into()],
    )
}

/// Fails the open when the source's `fstat` no longer matches the stamp taken at the start:
/// the bytes read so far may come from two versions of the file (amendment 12.7 R-C).
fn check_unchanged(
    stamp: &Stamp,
    file: &File,
    path: &Path,
    doing: &'static str,
) -> Result<(), IngestError> {
    match stamp.changed(file) {
        Ok(false) => Ok(()),
        Ok(true) => Err(IngestError::Changed {
            path: path.display().to_string(),
            doing,
        }),
        Err(e) => Err(IngestError::io(path, e)),
    }
}

/// A failed copy into the cache as the open's error. `copy` is the cache file. A shrunk
/// source is a change; a cache-side error names the cache file, not the source.
fn copy_failed(e: CopyError, path: &Path, copy: &Path) -> IngestError {
    match e {
        CopyError::Source(e) => IngestError::io(path, e),
        CopyError::Shrank { .. } => IngestError::Changed {
            path: path.display().to_string(),
            doing: "copied",
        },
        CopyError::Dest(e) => IngestError::io(copy, e),
    }
}

/// Open `path` and index it. The one open of the source goes through `SourceHandle::open`.
pub fn open(path: &Path, opts: &OpenOptions<'_>) -> Result<Opened, IngestError> {
    run(path, opts, None)
}

/// `open` on a source the caller already opened with `SourceHandle::open`, so the caller's
/// pre-open reads (the encoding sniff) and `open` use one descriptor. The Loading line is the
/// caller's to write if `SourceHandle::open` failed; here it goes out first, as in `open`.
pub fn open_handle(handle: SourceHandle, opts: &OpenOptions<'_>) -> Result<Opened, IngestError> {
    let path = handle.path().to_path_buf();
    run(&path, opts, Some(handle))
}

fn run(
    path: &Path,
    opts: &OpenOptions<'_>,
    held: Option<SourceHandle>,
) -> Result<Opened, IngestError> {
    // TLE logs "Loading ..." before it opens the file info and checks for a zero length, so with a
    // sink it goes out before any early return. With no sink, an `Err` drops the list and the caller writes the
    // Loading line itself.
    let mut messages = Out {
        v: Vec::new(),
        sink: opts.message_sink,
    };
    messages.push(loading_message(path));
    // The one open of the source (amendment 12.7 R-B): the stamp, the clone, the copy, the
    // sniff, the scan, and the in-place reader all use this descriptor. It is a regular file
    // (`SourceHandle::open` checked `fstat` before anything was read).
    let handle = match held {
        Some(h) => h,
        None => SourceHandle::open(path)?,
    };
    let (source, _, stamp) = handle.into_parts();
    let size = stamp.size;
    if size == 0 {
        return Err(IngestError::Empty);
    }
    if size > SIZE_WARNING_BYTES {
        messages.push(tle(MessageLevel::Warning, TPL_BIG_FILE, &[size.into()]));
    }
    let mut temp = TempFiles::default();
    let name = path
        .file_name()
        .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    let ext = path
        .extension()
        .map_or_else(String::new, |e| e.to_string_lossy().into_owned());

    // 1. Snapshot. A non-local volume is copied to the cache (rule 3). A local file is cloned
    //    into the cache (instant, copy-on-write), else, when the cache is local and the file
    //    fits the limits, copied from the held descriptor. The snapshot is ours, so a file
    //    truncated or overwritten under us cannot change what the tab reads. With neither,
    //    `input` stays the original, read in place with `pread` under the change guard.
    let mut origin = Origin::Local;
    let mut snapshot = Snapshot::InPlace;
    let mut input = path.to_path_buf();
    // The descriptor every later step reads: the held source, or our open of the snapshot.
    let mut input_file = source;
    let mut input_is_ours = false;
    let to_cache = |e: std::io::Error| IngestError::io(path, e);
    // Locality is judged on the held descriptor, not on the name (F2).
    if !crate::volume::is_local_fd(&input_file) {
        ensure_cache_dir(&opts.cache_dir)?;
        let copy = cache_path(&opts.cache_dir, &name, &ext);
        temp.add(&copy);
        // A non-local source has to be copied (rule 3): a cache-side failure fails the open too.
        copy_from(&input_file, &copy, size).map_err(|e| copy_failed(e, path, &copy))?;
        check_unchanged(&stamp, &input_file, path, "copied")?;
        messages.push(note(
            MessageLevel::Info,
            format!("'{name}' is on a non-local volume; copied to the cache before indexing"),
        ));
        origin = Origin::CopiedFromNonLocal;
        snapshot = Snapshot::Copy;
        input_file = File::open(&copy).map_err(to_cache)?;
        input = copy;
        input_is_ours = true;
    } else {
        let cache_ok = ensure_cache_dir(&opts.cache_dir).is_ok();
        if opts.clone_source && cache_ok {
            let dst = cache_path(&opts.cache_dir, &name, &ext);
            if clone_file(&input_file, &dst).is_ok() {
                temp.add(&dst);
                // The copy branch checks the stamp after it copies; so does the clone (F6).
                check_unchanged(&stamp, &input_file, path, "cloned")?;
                input_file = File::open(&dst).map_err(to_cache)?;
                input = dst;
                input_is_ours = true;
                snapshot = Snapshot::Clone;
            }
        }
        if snapshot == Snapshot::InPlace
            && cache_ok
            && opts.map_cache_files
            && opts.snapshot_copy_max > 0
            && size <= opts.snapshot_copy_max
            && free_bytes(&opts.cache_dir).is_ok_and(|free| copy_fits(size, free))
        {
            let dst = cache_path(&opts.cache_dir, &name, &ext);
            temp.add(&dst);
            match copy_from(&input_file, &dst, size) {
                Ok(()) => {
                    check_unchanged(&stamp, &input_file, path, "copied")?;
                    input_file = File::open(&dst).map_err(to_cache)?;
                    input = dst;
                    input_is_ours = true;
                    snapshot = Snapshot::Copy;
                }
                // The cache could not take the copy (ENOSPC, EIO on the cache, no permission).
                // The evidence is fine: read it in place under the change guard (F3).
                Err(CopyError::Dest(e)) => {
                    temp.remove(&dst);
                    messages.push(note(
                        MessageLevel::Info,
                        format!(
                            "'{name}' could not be copied to the cache ({e}); reading it in place instead"
                        ),
                    ));
                }
                // The source failed or shrank: the open fails (R-D).
                Err(e) => return Err(copy_failed(e, path, &dst)),
            }
        }
    }
    // A second handle on the held source, kept for the end-of-open check when it is read in
    // place (the backing and the scan window get their own).
    let guard_fd = (snapshot == Snapshot::InPlace)
        .then(|| input_file.try_clone())
        .transpose()
        .map_err(to_cache)?;

    // 2. Excel (`EndsWith("xlsx")`/`EndsWith("xls")`, no dot, any case): first sheet to TSV.
    let (working, working_file, working_is_ours, encoding, excel_input) = if is_excel(path) {
        ensure_cache_dir(&opts.cache_dir)?;
        let tsv = cache_path(&opts.cache_dir, &name, "tsv");
        temp.add(&tsv);
        let src = rewound(&input_file).map_err(to_cache)?;
        excel_to_tsv_from(src, &tsv, opts.cancel, is_xls(path))?;
        // The snapshot is no longer needed.
        if input_is_ours {
            temp.remove(&input);
        }
        if origin == Origin::Local {
            origin = Origin::ExcelTsv;
        }
        let f = File::open(&tsv).map_err(|e| IngestError::io(&tsv, e))?;
        (tsv, f, true, Encoding::Utf8, true)
    } else {
        // 3. `File.ReadLines(p).Take(2).Count < 2` is "No content found" and no tab.
        if !lines::has_two_lines_in(&input_file).map_err(to_cache)? {
            return Err(IngestError::NoContent);
        }
        // 4. Sniff the encoding; transcode when it isn't UTF-8.
        let mut head = [0u8; 4];
        let n = read_full_at(&input_file, &mut head, 0).map_err(to_cache)?;
        let enc = encoding::detect(&head[..n], opts.default_encoding);
        if enc.is_utf8() {
            (input, input_file, input_is_ours, enc, false)
        } else {
            ensure_cache_dir(&opts.cache_dir)?;
            let dst = cache_path(&opts.cache_dir, &name, "utf8.txt");
            temp.add(&dst);
            let f = File::create(&dst).map_err(|e| IngestError::io(&dst, e))?;
            let mut w = BufWriter::with_capacity(1 << 20, f);
            // TLE is silent about malformed input (the decoder substitutes), so the lossy
            // flag is not reported.
            encoding::transcode_reader(PreadReader::new(&input_file), enc, &mut w)
                .map_err(|e| IngestError::io(&dst, e))?;
            w.flush().map_err(|e| IngestError::io(&dst, e))?;
            if input_is_ours {
                temp.remove(&input);
            }
            if origin == Origin::Local {
                origin = Origin::Transcoded;
            }
            let f = File::open(&dst).map_err(|e| IngestError::io(&dst, e))?;
            (dst, f, true, enc, false)
        }
    };

    // 5. Delimiter, 6. record index. The backing is a map of a cache file we own on a local
    //    volume (R-A); otherwise `pread` over the descriptor: the held source for an in-place
    //    read (the open-time length, so appended bytes are not ours), or a cache file.
    let backing = if working_is_ours && opts.map_cache_files {
        Backing::mapped_from(&working_file)
    } else if working_is_ours {
        working_file
            .metadata()
            .and_then(|m| Ok(Backing::pread_from(working_file.try_clone()?, m.len())))
    } else {
        working_file
            .try_clone()
            .map(|f| Backing::pread_from(f, size))
    }
    .map_err(|e| IngestError::io(&working, e))?;
    if !working_is_ours {
        // The tab will read the original for as long as it is open (R-B step 5).
        messages.push(note(
            MessageLevel::Info,
            format!(
                "'{name}' is read in place. If the file changes while it's open, its tab stops showing rows."
            ),
        ));
    }
    // A UTF-8 BOM stays in the file's bytes; skip it. Transcoded files have none.
    let start = if encoding.is_utf8() {
        encoding.bom_len()
    } else {
        0
    };
    let generic = !excel_input && matches!(opts.delimiter, DelimiterMode::Generic);
    let (delimiter, skip_type) = match (excel_input, opts.delimiter) {
        (true, _) => (b'\t', false),
        (false, DelimiterMode::Fixed(d)) => (d, false),
        (false, DelimiterMode::Generic) => {
            let prefix = match backing.read(start as u64..start as u64 + DELIMITER_PREFIX) {
                Ok(p) => p,
                Err(ReadError::PastEnd) => Bytes::Borrowed(&[]),
                Err(e) => return Err(IngestError::io(&working, e.into())),
            };
            (generic_delimiter(path, &prefix), true)
        }
    };
    let forward = |b: scan::BadData| {
        if let Some(s) = opts.message_sink {
            s(bad_data_message(&b.field, &b.raw));
        }
    };
    // The descriptor the held-fd readers (`Opened::first_line`, `working_reader`, ...) share.
    let working_fd = working_file
        .try_clone()
        .map_err(|e| IngestError::io(&working, e))?;
    let mut window = FileWindow::new(working_file, backing.len());
    let scanned = scan::scan_window(
        &mut window,
        &ScanOptions {
            delimiter,
            skip_type_line: skip_type,
            start,
            cancel: opts.cancel,
            progress: opts.progress,
            // CsvHelper's BadDataFound handler is set for Generic CSV, but not for .tsv.
            bad_data: generic && !is_tsv(path),
            on_bad_data: opts
                .message_sink
                .map(|_| &forward as &(dyn Fn(scan::BadData) + Sync)),
        },
    );
    let result = match scanned {
        Ok(r) => r,
        // Two or more lines but no header record (only blank lines, or `#TYPE` and nothing
        // else): TLE opens a tab with no columns and no rows.
        Err(IngestError::Empty) => scan::Scan {
            header: Vec::new(),
            header_range: 0..0,
            index: RecordIndex::with_capacity(0),
            ragged_rows: 0,
            max_fields: 0,
            len: backing.len(),
            bad_data: Vec::new(),
        },
        Err(IngestError::Io { source, .. }) => return Err(IngestError::io(&working, source)),
        Err(e) => return Err(e),
    };
    // An in-place source that moved during the open gave an index built from mixed bytes:
    // refuse the tab (R-C). A shrunk file already ended the scan early without an error.
    if let Some(f) = &guard_fd {
        check_unchanged(&stamp, f, path, "opened")?;
    }
    for b in &result.bad_data {
        messages.push(bad_data_message(&b.field, &b.raw));
    }
    Ok(Opened {
        source: path.to_path_buf(),
        working,
        origin,
        snapshot,
        stamp,
        is_excel: excel_input,
        encoding,
        delimiter,
        header: result.header,
        index: result.index,
        ragged_rows: result.ragged_rows,
        backing,
        messages: messages.v,
        working_fd,
        _temp: temp,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_needs_twice_the_file_plus_a_gigabyte_free() {
        let gib = 1u64 << 30;
        assert!(copy_fits(gib, 3 * gib));
        assert!(!copy_fits(gib, 3 * gib - 1));
        assert!(copy_fits(0, gib));
        assert!(!copy_fits(0, gib - 1));
        assert!(
            !copy_fits(u64::MAX, u64::MAX - 1),
            "no overflow wraps to a pass"
        );
    }
}
