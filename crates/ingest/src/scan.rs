// Derived in part from CsvHelper v33.1.0 (https://github.com/JoshClose/CsvHelper), Copyright 2009-2024
// Josh Close, dual licensed under MS-PL and Apache-2.0; this project uses it under the Apache License,
// Version 2.0 (licenses/LICENSE-CsvHelper.txt). The rules below are ported from CsvHelper's parser and
// converters (read at commit 5dad8b8) into Rust and are MODIFIED from the original.
//! csv-core record scanner and the record index (SPEC §3.2, §3.4.2).
//!
//! RFC 4180 quoting (a quote opens only at the start of a field), quoted newlines, CR / LF /
//! CRLF terminators, ragged rows (the record is accepted whatever its field count), NUL and
//! invalid UTF-8 bytes (fields are bytes). Blank lines are skipped and never get a Line number,
//! the way CsvHelper skips them. The header is not a data record: Line 1 is the first record
//! after it (O-17).
//!
//! Memory stays bounded whatever the file holds. The scan reads through a `Window` (one 8 MiB
//! buffer), keeps only a record's start offset, and throws field bytes away: a quote that never
//! closes makes the rest of the file one record, and that record costs offsets, not bytes.
//! Fields are materialized lazily at page time by `Scratch`, which reads at most
//! `MAX_RECORD_BYTES` of a record, so a pathological giant field is shown truncated there.

use crate::IngestError;
use crate::source::{SliceWindow, Window};
use csv_core::{ReadRecordResult, Reader, ReaderBuilder};
use std::io;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use timeline_reviewer_core::RecordIndex;

/// The most bytes of one record a page build reads. Beyond this a field is cut: a giant field
/// (an unbalanced quote swallows the rest of the file) shows its first 4 MiB. TLE shows it
/// whole; holding hundreds of MiB for one cell is the departure.
pub const MAX_RECORD_BYTES: usize = 4 << 20;

pub struct ScanOptions<'a> {
    pub delimiter: u8,
    /// O-15: skip a first record that starts with `#TYPE` (PowerShell output).
    pub skip_type_line: bool,
    /// Where scanning starts (3 after a UTF-8 BOM). Offsets in the index stay absolute.
    pub start: usize,
    pub cancel: Option<&'a AtomicBool>,
    /// Called about every 65,536 records with (bytes scanned, total bytes).
    pub progress: Option<&'a (dyn Fn(u64, u64) + Sync)>,
    /// Report CsvHelper-style bad-data fields (Generic CSV, not TSV).
    pub bad_data: bool,
    /// Where bad-data fields go as the scan finds them. With none they are collected in
    /// `Scan::bad_data`. A caller that must stay bounded on a pathological file passes a sink.
    pub on_bad_data: Option<&'a (dyn Fn(BadData) + Sync)>,
}

impl ScanOptions<'_> {
    pub fn new(delimiter: u8) -> Self {
        Self {
            delimiter,
            skip_type_line: false,
            start: 0,
            cancel: None,
            progress: None,
            bad_data: false,
            on_bad_data: None,
        }
    }
}

/// One field CsvHelper's `BadDataFound` fires for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadData {
    /// 1-based Line of the record; 0 for the header.
    pub line: u32,
    /// The field as written, quotes included, no delimiter (`BadDataFoundArgs.Field`).
    pub field: String,
    /// The whole record with its line terminator (`BadDataFoundArgs.RawRecord`).
    pub raw: String,
}

#[derive(Debug)]
pub struct Scan {
    /// Header field names, decoded lossily.
    pub header: Vec<String>,
    /// Byte range of the header record.
    pub header_range: Range<usize>,
    /// Absolute offset of every data record. Line n is entry n-1.
    pub index: RecordIndex,
    /// Data records whose field count differs from the header's.
    pub ragged_rows: u64,
    pub max_fields: usize,
    /// Total bytes of the source (the last record ends here).
    pub len: u64,
    /// Bad-data fields, in file order, when `ScanOptions::bad_data` was set and there is no
    /// `on_bad_data` sink.
    pub bad_data: Vec<BadData>,
}

fn builder(delimiter: u8) -> ReaderBuilder {
    let mut b = ReaderBuilder::new();
    b.delimiter(delimiter);
    b
}

fn io_err(e: io::Error) -> IngestError {
    // `open` swaps in the real path.
    IngestError::Io {
        path: String::new(),
        source: e,
    }
}

/// One whole record from an in-memory slice. Grows the scratch buffers and resumes after
/// OutputFull / OutputEndsFull (csv-core contract). Returns (result, bytes consumed, output
/// bytes, field ends written).
fn read_rec(
    rdr: &mut Reader,
    input: &[u8],
    out: &mut Vec<u8>,
    ends: &mut Vec<usize>,
) -> (ReadRecordResult, usize, usize, usize) {
    let (mut nin_t, mut nout_t, mut nend_t) = (0, 0, 0);
    let mut eof_sent = false;
    loop {
        let (res, nin, nout, nend) =
            rdr.read_record(&input[nin_t..], &mut out[nout_t..], &mut ends[nend_t..]);
        nin_t += nin;
        nout_t += nout;
        nend_t += nend;
        match res {
            ReadRecordResult::OutputFull => out.resize(out.len() * 2, 0),
            ReadRecordResult::OutputEndsFull => ends.resize(ends.len() * 2, 0),
            // Input exhausted: one empty-input call flushes an unterminated final record.
            ReadRecordResult::InputEmpty if !eof_sent => eof_sent = true,
            r => return (r, nin_t, nout_t, nend_t),
        }
    }
}

/// Reads one record at a time from a `Window` with bounded buffers.
struct RecReader {
    rdr: Reader,
    out: Vec<u8>,
    /// Where field bytes go once `out` is at `out_cap`: written and ignored.
    sink: Vec<u8>,
    ends: Vec<usize>,
    /// `out` may grow to this many bytes; past it, field bytes are dropped.
    out_cap: usize,
    /// Data records: neither field bytes nor field ends are kept, only the field count.
    count_only: bool,
}

struct Rec {
    kind: ReadRecordResult,
    /// Offset just past the record and its terminator.
    end: u64,
    nfields: usize,
    /// Field bytes kept in `out` (the header's names).
    kept: usize,
    saw_quote: bool,
}

impl RecReader {
    fn new(delimiter: u8, out_init: usize, out_cap: usize, count_only: bool) -> Self {
        Self {
            rdr: builder(delimiter).build(),
            out: vec![0; out_init],
            sink: vec![0; 1 << 16],
            ends: vec![0; 256],
            out_cap,
            count_only,
        }
    }

    fn read(
        &mut self,
        w: &mut dyn Window,
        mut pos: u64,
        want_quote: bool,
        cancel: Option<&AtomicBool>,
    ) -> Result<Rec, IngestError> {
        self.rdr.reset();
        let (mut olen, mut nend_buf, mut nfields) = (0usize, 0usize, 0usize);
        let mut overflow_at: Option<usize> = None;
        let mut saw_quote = false;
        let mut windows = 0u32;
        loop {
            windows += 1;
            if windows & 0x3F == 0 && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(IngestError::Cancelled);
            }
            let win = w.window(pos).map_err(io_err)?;
            let dst = if overflow_at.is_some() {
                &mut self.sink[..]
            } else {
                &mut self.out[olen..]
            };
            let (res, nin, nout, nend) = self.rdr.read_record(win, dst, &mut self.ends[nend_buf..]);
            if want_quote && nin > 0 && memchr::memchr(b'"', &win[..nin]).is_some() {
                saw_quote = true;
            }
            let at_eof = win.is_empty();
            pos += nin as u64;
            if overflow_at.is_none() {
                olen += nout;
            }
            nend_buf += nend;
            nfields += nend;
            match res {
                ReadRecordResult::OutputFull => {
                    if self.out.len() < self.out_cap {
                        let n = (self.out.len() * 2).min(self.out_cap);
                        self.out.resize(n, 0);
                    } else if overflow_at.is_none() {
                        // Keep the head; the rest of the record's bytes go to the sink.
                        overflow_at = Some(olen);
                    }
                }
                ReadRecordResult::OutputEndsFull => {
                    if self.count_only {
                        nend_buf = 0;
                    } else {
                        let n = self.ends.len() * 2;
                        self.ends.resize(n, 0);
                    }
                }
                ReadRecordResult::InputEmpty if !at_eof => {}
                kind => {
                    return Ok(Rec {
                        kind,
                        end: pos,
                        nfields,
                        kept: overflow_at.unwrap_or(olen),
                        saw_quote,
                    });
                }
            }
        }
    }

    /// Names of the first `nfields` fields of the record last read with `count_only` false.
    fn names(&self, rec: &Rec) -> Vec<String> {
        let mut names = Vec::with_capacity(rec.nfields);
        let mut s = 0usize;
        for &e in &self.ends[..rec.nfields.min(self.ends.len())] {
            let (a, b) = (s.min(rec.kept), e.min(rec.kept));
            names.push(String::from_utf8_lossy(&self.out[a..b.max(a)]).into_owned());
            s = e;
        }
        names
    }
}

fn skip_blank(w: &mut dyn Window, mut pos: u64) -> Result<u64, IngestError> {
    loop {
        let win = w.window(pos).map_err(io_err)?;
        if win.is_empty() {
            return Ok(pos);
        }
        let n = win
            .iter()
            .take_while(|&&b| b == b'\n' || b == b'\r')
            .count();
        pos += n as u64;
        if n < win.len() {
            return Ok(pos);
        }
    }
}

/// Scan `data`: parse the header, then index every data record in one pass.
pub fn scan(data: &[u8], opts: &ScanOptions<'_>) -> Result<Scan, IngestError> {
    scan_window(&mut SliceWindow(data), opts)
}

/// `scan` over any `Window` (a file read with `pread`, for instance).
pub fn scan_window(w: &mut dyn Window, opts: &ScanOptions<'_>) -> Result<Scan, IngestError> {
    let len = w.len();
    let mut hdr = RecReader::new(opts.delimiter, 1 << 16, MAX_RECORD_BYTES, false);
    let mut bad = Bad::new(opts.on_bad_data);
    let mut pos = skip_blank(w, opts.start as u64)?;
    // The header is the first record, or the second when the first is a #TYPE line.
    for attempt in 0..2 {
        if pos >= len {
            break;
        }
        let hstart = pos;
        let skip_this = attempt == 0
            && opts.skip_type_line
            && w.window(pos).map_err(io_err)?.starts_with(b"#TYPE");
        let r = hdr.read(w, pos, opts.bad_data, opts.cancel)?;
        let after = skip_blank(w, r.end)?;
        if !matches!(r.kind, ReadRecordResult::Record) {
            break;
        }
        pos = after;
        if skip_this {
            continue;
        }
        let names = hdr.names(&r);
        if r.saw_quote {
            // `ReadHeader` processes every header field.
            bad.check(w, hstart, r.end, opts.delimiter, 0, Access::All)?;
        }
        // Row fields are read by index and a blank header name is skipped
        // (`string.IsNullOrWhiteSpace(names[i])` in `GenericCsv.ProcessFile`).
        bad.named = names.iter().map(|n| !n.trim().is_empty()).collect();
        return scan_data(
            w,
            pos,
            opts,
            names,
            hstart as usize..pos as usize,
            r.nfields,
            bad,
        );
    }
    Err(IngestError::Empty)
}

fn scan_data(
    w: &mut dyn Window,
    mut pos: u64,
    opts: &ScanOptions<'_>,
    header: Vec<String>,
    header_range: Range<usize>,
    hfields: usize,
    mut bad: Bad,
) -> Result<Scan, IngestError> {
    let len = w.len();
    let mut rr = RecReader::new(opts.delimiter, 1 << 16, 1 << 16, true);
    let mut index = RecordIndex::with_capacity((len.saturating_sub(pos) / 400 + 16) as usize);
    let (mut ragged, mut max_fields) = (0u64, hfields);
    while pos < len {
        if index.len() & 0xFFFF == 0xFFFF {
            if opts.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(IngestError::Cancelled);
            }
            if let Some(p) = opts.progress {
                p(pos, len);
            }
        }
        let start = pos;
        let r = rr.read(w, pos, opts.bad_data, opts.cancel)?;
        pos = skip_blank(w, r.end)?;
        if !matches!(r.kind, ReadRecordResult::Record) {
            break;
        }
        if index.len() >= u32::MAX as usize {
            return Err(IngestError::TooManyRecords);
        }
        index.push(start);
        if r.nfields != hfields {
            ragged += 1;
            max_fields = max_fields.max(r.nfields);
        }
        if r.saw_quote {
            let named = std::mem::take(&mut bad.named);
            let res = bad.check(
                w,
                start,
                r.end,
                opts.delimiter,
                index.len() as u32,
                Access::Named(&named),
            );
            bad.named = named;
            res?;
        }
    }
    Ok(Scan {
        header,
        header_range,
        index,
        ragged_rows: ragged,
        max_fields,
        len,
        bad_data: bad.found,
    })
}

struct Bad<'a> {
    found: Vec<BadData>,
    sink: Option<&'a (dyn Fn(BadData) + Sync)>,
    /// Per header column: the name is not blank, so row fields there are read.
    named: Vec<bool>,
}

impl<'a> Bad<'a> {
    fn new(sink: Option<&'a (dyn Fn(BadData) + Sync)>) -> Self {
        Self {
            found: Vec::new(),
            sink,
            named: Vec::new(),
        }
    }

    /// Run the CsvHelper check over the record at `start..end` (it contains a quote byte).
    fn check(
        &mut self,
        w: &mut dyn Window,
        start: u64,
        end: u64,
        delim: u8,
        line: u32,
        access: Access<'_>,
    ) -> Result<(), IngestError> {
        let win = w.window(start).map_err(io_err)?;
        // One byte past csv-core's record end: it stops after a CR, and the LF of a CRLF belongs
        // to `RawRecord`.
        let take = ((end - start) as usize + 1)
            .min(MAX_RECORD_BYTES)
            .min(win.len());
        let Some((fields, raw_end)) = bad_fields(&win[..take], delim, access) else {
            return Ok(());
        };
        let raw = String::from_utf8_lossy(&win[..raw_end]).into_owned();
        for f in fields {
            let b = BadData {
                line,
                field: String::from_utf8_lossy(&win[f]).into_owned(),
                raw: raw.clone(),
            };
            match self.sink {
                Some(sink) => sink(b),
                None => self.found.push(b),
            }
        }
        Ok(())
    }
}

/// Which fields of a record the plugin reads, and so which can raise `BadDataFound`.
#[derive(Clone, Copy)]
pub enum Access<'a> {
    /// Every field (the header record: `ReadHeader` builds `Record`).
    All,
    /// Field `i` when `named[i]`; fields past the header's width are never read.
    Named(&'a [bool]),
}

/// The fields of `rec` (one record, quotes included) for which CsvHelper 33.1.0 raises
/// `BadDataFound` in RFC 4180 mode, and the offset where the record ends, line terminator
/// included (`RawRecord`). `None` when there is none.
///
/// Source: CsvHelper v33.1.0 (commit 5dad8b8b1d8b074f8353cfd482e939db788a8927),
/// `src/CsvHelper/CsvParser.cs`, `ReadLine` (RFC4180 branch, sets `fieldIsBadData`), `AddField`,
/// `GetField`, `ProcessRFC4180Field`, `ProcessRFC4180BadField` (the callback, with
/// `new BadDataFoundArgs(new string(buffer, start, length), RawRecord, Context)`), and
/// `RawRecord => new string(buffer, rowStartPosition, bufferPosition - rowStartPosition)`.
/// Rules ported:
/// - The callback runs when a field is read (`GetField`), not when it is parsed, so only fields
///   `access` names can fire, and an empty field never does (`field.Length == 0` returns first).
/// - A field is quoted only if its first character is a quote. In a quoted field, a quote when
///   not in quotes, not first, and not right after a quote marks the field bad (and stops
///   quote toggling for it); any other quote toggles. Line breaks inside quotes belong to the
///   field (`LineBreakInQuotedFieldIsBadData` is false by default; TLE does not set it).
/// - A quote anywhere in an unquoted field marks it bad.
/// - A quoted, not-yet-bad field is still bad when it does not start and end with a quote, or
///   is a single quote (`ProcessRFC4180Field`). That is how an unterminated quote at the end of
///   the file, and text after a closing quote, are caught.
/// - `Field` is the raw span without its delimiter or terminator, quotes included. `RawRecord`
///   runs to the end of the terminator (CRLF, CR, or LF), so it includes it.
pub fn bad_fields(rec: &[u8], delim: u8, access: Access<'_>) -> Option<(Vec<Range<usize>>, usize)> {
    let n = rec.len();
    let mut bad = Vec::new();
    let (mut pos, mut idx) = (0usize, 0usize);
    let raw_end = loop {
        let fstart = pos;
        let (mut quoted, mut inq, mut flagged, mut qc, mut cprev) =
            (false, false, false, 0usize, 0u8);
        // (end of the field, end of the record when this field ends it)
        let (fend, rec_end) = loop {
            if pos >= n {
                break (n, Some(n));
            }
            let c = rec[pos];
            pos += 1;
            let first = pos - 1 == fstart;
            if first {
                quoted = c == b'"';
            }
            if quoted {
                if c == b'"' {
                    qc += 1;
                    if !inq && !first && cprev != b'"' {
                        flagged = true;
                    } else if !flagged {
                        inq = !inq;
                    }
                }
                if inq {
                    cprev = c;
                    continue;
                }
            } else if c == b'"' {
                flagged = true;
            }
            if c == delim {
                break (pos - 1, None);
            }
            if c == b'\r' || c == b'\n' {
                let crlf = c == b'\r' && rec.get(pos) == Some(&b'\n');
                break (pos - 1, Some(pos + usize::from(crlf)));
            }
            cprev = c;
        };
        let f = &rec[fstart..fend];
        let fires = !f.is_empty()
            && (flagged || (qc > 0 && (f[0] != b'"' || f[f.len() - 1] != b'"' || f.len() == 1)));
        let read = match access {
            Access::All => true,
            Access::Named(named) => named.get(idx).copied().unwrap_or(false),
        };
        if fires && read {
            bad.push(fstart..fend);
        }
        idx += 1;
        if let Some(e) = rec_end {
            break e;
        }
    };
    if bad.is_empty() {
        None
    } else {
        Some((bad, raw_end))
    }
}

/// Byte range of the record with 1-based `line`. The last record ends at `len`.
pub fn record_range(index: &RecordIndex, len: usize, line: u32) -> Option<Range<usize>> {
    let s = index.offset_of(line)? as usize;
    let e = index
        .offset_of(line.checked_add(1)?)
        .map_or(len, |e| e as usize);
    Some(s..e)
}

/// Per-thread field parser: one reader, reusable buffers. This is the same csv-core
/// configuration the scanner used, so a record the scanner found parses to the same fields.
/// It reads at most `MAX_RECORD_BYTES` of a record.
pub struct Scratch {
    rdr: Reader,
    out: Vec<u8>,
    ends: Vec<usize>,
    nend: usize,
    truncated: bool,
}

impl Scratch {
    pub fn new(delimiter: u8) -> Self {
        Scratch {
            rdr: builder(delimiter).build(),
            out: vec![0; 4096],
            ends: vec![0; 64],
            nend: 0,
            truncated: false,
        }
    }

    /// Parse the bytes of one record (a range from `record_range`).
    pub fn parse(&mut self, rec: &[u8]) {
        self.truncated = rec.len() > MAX_RECORD_BYTES;
        let rec = &rec[..rec.len().min(MAX_RECORD_BYTES)];
        self.rdr.reset();
        let (_, _, _, nend) = read_rec(&mut self.rdr, rec, &mut self.out, &mut self.ends);
        self.nend = nend;
    }

    /// True when the last record was longer than `MAX_RECORD_BYTES` and was cut there.
    pub fn was_truncated(&self) -> bool {
        self.truncated
    }

    pub fn nfields(&self) -> usize {
        self.nend
    }

    pub fn field(&self, i: usize) -> &[u8] {
        if i >= self.nend {
            return &[];
        }
        let s = if i == 0 { 0 } else { self.ends[i - 1] };
        &self.out[s..self.ends[i]]
    }
}
