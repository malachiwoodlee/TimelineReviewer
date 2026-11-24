// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! CSV record scanning and field splitting with CsvHelper's quoting rules: a quote opens a
//! field only at the field start, `""` inside quotes is one quote, a lone quote closes, and
//! blank lines are ignored.

use crate::loader::{
    Failure, IngestError, MessageSink, ParserState, ScanInput, Verdict, report_load_failure,
};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, SeekFrom};
use timeline_reviewer_core::RecordIndex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CsvMode {
    /// Quotes with `""` escapes.
    Standard,
    /// `CsvMode.Escape`: no quotes; a backslash escapes the next byte (PsortTimeline).
    Escape,
    /// One record per physical line (DensityScout).
    Lines,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum St {
    FieldStart,
    Unquoted,
    Quoted,
    QuoteSeen,
}

/// Calls `f(offset, record_bytes)` for every non-blank record. Stops when `f` returns false.
/// A UTF-8 BOM at the start of the file is skipped.
pub fn for_each_record(
    path: &str,
    delim: u8,
    mode: CsvMode,
    f: impl FnMut(u64, &[u8]) -> bool,
) -> std::io::Result<()> {
    for_each_record_cap(path, delim, mode, 1 << 20, f)
}

/// [`for_each_record`] over a reader instead of a path: the records of everything `input`
/// yields from its current position (callers seek to the start first). Offsets count from
/// that position.
pub fn for_each_record_from(
    input: impl Read,
    delim: u8,
    mode: CsvMode,
    f: impl FnMut(u64, &[u8]) -> bool,
) -> std::io::Result<()> {
    for_each_record_reader(input, delim, mode, 1 << 20, f)
}

/// [`for_each_record`] with the read buffer size explicit (tests use tiny buffers to put every
/// kind of byte on a chunk boundary).
fn for_each_record_cap(
    path: &str,
    delim: u8,
    mode: CsvMode,
    cap: usize,
    f: impl FnMut(u64, &[u8]) -> bool,
) -> std::io::Result<()> {
    for_each_record_reader(File::open(path)?, delim, mode, cap, f)
}

fn for_each_record_reader(
    input: impl Read,
    delim: u8,
    mode: CsvMode,
    cap: usize,
    mut f: impl FnMut(u64, &[u8]) -> bool,
) -> std::io::Result<()> {
    let mut r = BufReader::with_capacity(cap, input);
    // The part of the current record that came from earlier chunks.
    let mut rec: Vec<u8> = Vec::new();
    // Absolute offset of the first byte of the chunk, and of the current record.
    let mut base: u64 = 0;
    let mut start: u64 = 0;
    let mut st = St::FieldStart;
    let mut esc = false;
    // The previous chunk ended on a CR, so a leading LF belongs to that line break.
    let mut skip_lf = false;
    let mut first = true;
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            break;
        }
        let n = buf.len();
        let mut i = 0;
        if first {
            first = false;
            if buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
                i = 3;
                start = 3;
            }
        }
        if skip_lf {
            skip_lf = false;
            if buf[i] == b'\n' {
                i += 1;
                start = base + i as u64;
            }
        }
        // Bytes of this chunk from `run` on belong to the current record.
        let mut run = i;
        while i < n {
            let b = buf[i];
            let in_quotes = mode == CsvMode::Standard && st == St::Quoted;
            if (b == b'\n' || b == b'\r') && !in_quotes && !esc {
                let keep_going = if rec.is_empty() {
                    run == i || f(start, &buf[run..i])
                } else {
                    rec.extend_from_slice(&buf[run..i]);
                    f(start, &rec)
                };
                if !keep_going {
                    return Ok(());
                }
                rec.clear();
                st = St::FieldStart;
                i += 1;
                if b == b'\r' {
                    if i < n {
                        if buf[i] == b'\n' {
                            i += 1;
                        }
                    } else {
                        skip_lf = true;
                    }
                }
                start = base + i as u64;
                run = i;
                continue;
            }
            match mode {
                CsvMode::Lines => {}
                CsvMode::Escape => esc = !esc && b == b'\\',
                CsvMode::Standard => {
                    st = match st {
                        St::FieldStart => {
                            if b == b'"' {
                                St::Quoted
                            } else if b == delim {
                                St::FieldStart
                            } else {
                                St::Unquoted
                            }
                        }
                        St::Unquoted => {
                            if b == delim {
                                St::FieldStart
                            } else {
                                St::Unquoted
                            }
                        }
                        St::Quoted => {
                            if b == b'"' {
                                St::QuoteSeen
                            } else {
                                St::Quoted
                            }
                        }
                        St::QuoteSeen => {
                            if b == b'"' {
                                St::Quoted
                            } else if b == delim {
                                St::FieldStart
                            } else {
                                St::Unquoted
                            }
                        }
                    };
                }
            }
            i += 1;
        }
        rec.extend_from_slice(&buf[run..n]);
        base += n as u64;
        r.consume(n);
    }
    if !rec.is_empty() {
        f(start, &rec);
    }
    Ok(())
}

/// Splits one record into fields, unquoting as CsvHelper does. `decode` turns field bytes into text.
pub fn split_fields(
    rec: &[u8],
    delim: u8,
    mode: CsvMode,
    decode: fn(&[u8]) -> String,
) -> Vec<String> {
    split_fields_keep(rec, delim, mode, decode, None)
}

/// Collects the fields of one record. With `keep`, a field whose index is not marked `true` is
/// walked (the quote state still needs every byte) but never copied or decoded: it comes back as
/// an empty string. Search converts three or four columns of a 33-column record, so skipping the
/// other 29 allocations is most of its cost.
struct FieldSink<'a> {
    out: Vec<String>,
    cur: Vec<u8>,
    keep: Option<&'a [bool]>,
    decode: fn(&[u8]) -> String,
    wanted: bool,
}

impl<'a> FieldSink<'a> {
    fn new(keep: Option<&'a [bool]>, decode: fn(&[u8]) -> String) -> Self {
        let mut s = Self {
            out: Vec::new(),
            cur: Vec::new(),
            keep,
            decode,
            wanted: true,
        };
        s.wanted = s.is_wanted();
        s
    }

    fn is_wanted(&self) -> bool {
        self.keep
            .is_none_or(|k| k.get(self.out.len()).copied().unwrap_or(false))
    }

    #[inline]
    fn push(&mut self, b: u8) {
        if self.wanted {
            self.cur.push(b);
        }
    }

    fn end_field(&mut self) {
        if self.wanted {
            self.out.push((self.decode)(&self.cur));
            self.cur.clear();
        } else {
            self.out.push(String::new());
        }
        self.wanted = self.is_wanted();
    }
}

/// [`split_fields`] that decodes only the fields marked in `keep` (`None`: all of them).
pub fn split_fields_keep(
    rec: &[u8],
    delim: u8,
    mode: CsvMode,
    decode: fn(&[u8]) -> String,
    keep: Option<&[bool]>,
) -> Vec<String> {
    let mut s = FieldSink::new(keep, decode);
    match mode {
        CsvMode::Lines => {
            s.out
                .push(if s.wanted { decode(rec) } else { String::new() });
            return s.out;
        }
        CsvMode::Escape => {
            let mut esc = false;
            for &b in rec {
                if esc {
                    s.push(b);
                    esc = false;
                } else if b == b'\\' {
                    esc = true;
                } else if b == delim {
                    s.end_field();
                } else {
                    s.push(b);
                }
            }
            s.end_field();
        }
        CsvMode::Standard => {
            let mut st = St::FieldStart;
            for &b in rec {
                match st {
                    St::FieldStart | St::Unquoted => {
                        if b == delim {
                            s.end_field();
                            st = St::FieldStart;
                        } else if st == St::FieldStart && b == b'"' {
                            st = St::Quoted;
                        } else {
                            s.push(b);
                            st = St::Unquoted;
                        }
                    }
                    St::Quoted => {
                        if b == b'"' {
                            st = St::QuoteSeen;
                        } else {
                            s.push(b);
                        }
                    }
                    St::QuoteSeen => {
                        if b == b'"' {
                            s.push(b'"');
                            st = St::Quoted;
                        } else if b == delim {
                            s.end_field();
                            st = St::FieldStart;
                        } else {
                            s.push(b);
                            st = St::Unquoted;
                        }
                    }
                }
            }
            s.end_field();
        }
    }
    s.out
}

pub fn decode_utf8(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

pub fn decode_1252(b: &[u8]) -> String {
    crate::dotnet::decode_cp1252(b)
}

/// How a loader walks its file.
pub struct ScanSpec {
    pub delimiter: u8,
    pub mode: CsvMode,
    /// Records before the first data record (the header, plus any preamble).
    pub skip: usize,
    /// Turns bytes into text, for the error report's parser state.
    pub decode: fn(&[u8]) -> String,
}

/// Length of the line break at `bytes[at..]` (CRLF, CR, LF; 0 at the end of the file).
fn line_break_len(bytes: &[u8], at: usize) -> usize {
    match bytes.get(at) {
        Some(b'\r') if bytes.get(at + 1) == Some(&b'\n') => 2,
        Some(b'\r' | b'\n') => 1,
        _ => 0,
    }
}

/// The `Row` and `RawRow` CsvParser reports for the record starting at byte `start`: every line
/// break outside quotes before it (blank lines too) adds a row; a break inside a quoted field
/// adds a raw row. `end` is where the record's own text ends.
fn rows_through(
    file: &[u8],
    bom: usize,
    start: usize,
    end: usize,
    mode: CsvMode,
    delim: u8,
) -> (u64, u64) {
    let mut row = 1u64;
    let mut quoted_breaks = 0u64;
    let mut i = bom;
    let mut in_quotes = false;
    let mut field_start = true;
    // The previous byte closed a quote, so an immediate `"` is an escaped quote.
    let mut just_closed = false;
    while i < end {
        let b = file[i];
        if mode == CsvMode::Standard && b == b'"' && (in_quotes || field_start || just_closed) {
            in_quotes = !in_quotes;
            just_closed = !in_quotes;
            field_start = false;
            i += 1;
            continue;
        }
        just_closed = false;
        if b == b'\r' || b == b'\n' {
            let n = line_break_len(file, i);
            if in_quotes {
                quoted_breaks += 1;
            } else if i < start {
                row += 1;
            }
            i += n;
            field_start = !in_quotes;
            continue;
        }
        field_start = b == delim && !in_quotes;
        i += 1;
    }
    (row, row + quoted_breaks)
}

/// CsvHelper's parser and reader state at a failed record. `offset` is where the record starts
/// in the file; `rec` is its text without the line break.
fn parser_state(
    input: &mut dyn ScanInput,
    spec: &ScanSpec,
    offset: u64,
    rec: &[u8],
) -> ParserState {
    let mut file = Vec::new();
    if input.seek(SeekFrom::Start(0)).is_err() || input.read_to_end(&mut file).is_err() {
        return ParserState::default();
    }
    let start = offset as usize;
    let end = start + rec.len();
    let after = end + line_break_len(&file, end);
    let bom = if file.starts_with(&[0xEF, 0xBB, 0xBF]) {
        3
    } else {
        0
    };
    let char_count = (spec.decode)(&file[bom..after.min(file.len())])
        .encode_utf16()
        .count() as u64;
    let (row, raw_row) = rows_through(&file, bom, start, end, spec.mode, spec.delimiter);
    // The header is the last skipped record: the file's `skip`th record.
    let mut header = None;
    let mut seen = 0usize;
    // The bytes are in memory already: walk them instead of reading the input again.
    let _ = for_each_record_from(&file[..], spec.delimiter, spec.mode, |_, r| {
        seen += 1;
        if seen == spec.skip {
            header = Some(split_fields(r, spec.delimiter, spec.mode, spec.decode));
            return false;
        }
        true
    });
    ParserState {
        header,
        char_count,
        row,
        raw_row,
        count: split_fields(rec, spec.delimiter, spec.mode, spec.decode).len(),
        raw_record: (spec.decode)(&file[start..after.min(file.len())]),
    }
}

/// Records per batch handed to the workers, and the bytes a batch may hold before it flushes.
const BATCH_RECORDS: usize = 8192;
const BATCH_BYTES: usize = 16 << 20;

/// Records waiting for validation: their bytes back to back, and where each starts in the file.
#[derive(Default)]
struct Batch {
    bytes: Vec<u8>,
    /// (file offset, start in `bytes`, end in `bytes`)
    recs: Vec<(u64, usize, usize)>,
}

/// Indexes a file's data records. `check(raw_record)` decides each one; a `Fail` keeps the rows
/// so far, reports through `msgs`, and ends the scan (X1).
///
/// Finding record boundaries is sequential (a quote can span lines); validating and converting
/// each record is not, so batches of records go to the rayon pool and the verdicts are read back
/// in file order. The first `Fail` or `Stop` in file order ends the scan and the records before
/// it are kept, exactly as a one-record-at-a-time scan would; verdicts past it are discarded.
/// `check` must depend only on the record's bytes. A thread that pinned the zone or culture
/// (tests) scans on its own thread, because the pool's threads don't carry the pin.
pub fn scan_records(
    name: &str,
    input: &mut dyn ScanInput,
    spec: &ScanSpec,
    index: &mut RecordIndex,
    msgs: &mut dyn MessageSink,
    check: impl Fn(&[u8]) -> Verdict + Sync,
) -> Result<(), IngestError> {
    scan_records_in(
        name,
        input,
        spec,
        index,
        msgs,
        check,
        (BATCH_RECORDS, BATCH_BYTES),
        !crate::tz::is_thread_pinned(),
    )
}

/// Validates a batch (on the pool when `parallel`) and applies its verdicts in file order to
/// `index` and `failure`. False ends the scan.
fn run_batch(
    batch: &Batch,
    check: &(impl Fn(&[u8]) -> Verdict + Sync),
    parallel: bool,
    index: &mut RecordIndex,
    failure: &mut Option<(Failure, u64, Vec<u8>)>,
) -> bool {
    use rayon::prelude::*;
    let rec = |&(_, a, b): &(u64, usize, usize)| &batch.bytes[a..b];
    let verdicts: Vec<Verdict> = if parallel && batch.recs.len() > 1 {
        batch
            .recs
            .par_iter()
            .with_min_len(64)
            .map(|r| check(rec(r)))
            .collect()
    } else {
        batch.recs.iter().map(|r| check(rec(r))).collect()
    };
    for (r, v) in batch.recs.iter().zip(verdicts) {
        match v {
            Verdict::Accept => index.push(r.0),
            Verdict::Skip => {}
            Verdict::Stop => return false,
            Verdict::Fail(f) => {
                *failure = Some((f, r.0, rec(r).to_vec()));
                return false;
            }
        }
    }
    true
}

/// [`scan_records`] with the batch limits and the parallel switch explicit (tests drive both).
#[allow(clippy::too_many_arguments)]
fn scan_records_in(
    name: &str,
    input: &mut dyn ScanInput,
    spec: &ScanSpec,
    index: &mut RecordIndex,
    msgs: &mut dyn MessageSink,
    check: impl Fn(&[u8]) -> Verdict + Sync,
    (max_records, max_bytes): (usize, usize),
    parallel: bool,
) -> Result<(), IngestError> {
    let io_err = |e: std::io::Error| IngestError::Io {
        path: name.to_string(),
        message: e.to_string(),
    };
    input.seek(SeekFrom::Start(0)).map_err(io_err)?;
    let mut seen = 0usize;
    let mut failure: Option<(Failure, u64, Vec<u8>)> = None;
    let mut batch = Batch::default();
    let full = |b: &Batch| b.recs.len() >= max_records || b.bytes.len() >= max_bytes;
    let res = if parallel {
        // This thread finds boundaries and hands batches over; a second thread validates them
        // on the pool and applies the verdicts in order, while this one reads on.
        let (tx, rx) = std::sync::mpsc::sync_channel::<Batch>(2);
        std::thread::scope(|sc| {
            let worker = sc.spawn(|| {
                let mut fail = None;
                for b in rx {
                    if !run_batch(&b, &check, true, index, &mut fail) {
                        break; // dropping `rx` makes the next `send` fail
                    }
                }
                fail
            });
            let mut open = true;
            let res = for_each_record_from(&mut *input, spec.delimiter, spec.mode, |off, rec| {
                seen += 1;
                if seen <= spec.skip {
                    return true;
                }
                let start = batch.bytes.len();
                batch.bytes.extend_from_slice(rec);
                batch.recs.push((off, start, batch.bytes.len()));
                if full(&batch) {
                    open = tx.send(std::mem::take(&mut batch)).is_ok();
                }
                open
            });
            if open && !batch.recs.is_empty() {
                let _ = tx.send(std::mem::take(&mut batch));
            }
            drop(tx);
            failure = worker.join().expect("scan worker panicked");
            res
        })
    } else {
        let mut go = true;
        let res = for_each_record_from(&mut *input, spec.delimiter, spec.mode, |off, rec| {
            seen += 1;
            if seen <= spec.skip {
                return true;
            }
            let start = batch.bytes.len();
            batch.bytes.extend_from_slice(rec);
            batch.recs.push((off, start, batch.bytes.len()));
            if full(&batch) {
                go = run_batch(&batch, &check, false, index, &mut failure);
                batch.bytes.clear();
                batch.recs.clear();
            }
            go
        });
        if go && !batch.recs.is_empty() {
            run_batch(&batch, &check, false, index, &mut failure);
        }
        res
    };
    res.map_err(io_err)?;
    if let Some((f, off, raw)) = failure {
        let st = parser_state(input, spec, off, &raw);
        report_load_failure(msgs, name, &f, &st);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recs(text: &[u8], mode: CsvMode) -> Vec<(u64, Vec<u8>)> {
        let dir =
            std::env::temp_dir().join(format!("tle_csv_{}_{}", std::process::id(), text.len()));
        std::fs::write(&dir, text).unwrap();
        let mut out = Vec::new();
        for_each_record(dir.to_str().unwrap(), b',', mode, |o, r| {
            out.push((o, r.to_vec()));
            true
        })
        .unwrap();
        let _ = std::fs::remove_file(dir);
        out
    }

    #[test]
    fn records_split_on_unquoted_newlines_only() {
        let r = recs(b"a,b\r\n\"x\ny\",2\n\n3,4", CsvMode::Standard);
        assert_eq!(r.len(), 3);
        assert_eq!(r[0], (0, b"a,b".to_vec()));
        assert_eq!(r[1], (5, b"\"x\ny\",2".to_vec()));
        assert_eq!(r[2].1, b"3,4".to_vec());
    }

    #[test]
    fn bom_is_skipped_and_offsets_stay_absolute() {
        let r = recs(b"\xEF\xBB\xBFh\nv", CsvMode::Standard);
        assert_eq!(r, vec![(3, b"h".to_vec()), (5, b"v".to_vec())]);
    }

    #[test]
    fn fields_unquote_and_double_quotes_collapse() {
        let f = split_fields(
            b"a,\"b,\"\"c\"\"\",,\"d\"",
            b',',
            CsvMode::Standard,
            decode_utf8,
        );
        assert_eq!(f, vec!["a", "b,\"c\"", "", "d"]);
        let e = split_fields(b"a\\,b,c", b',', CsvMode::Escape, decode_utf8);
        assert_eq!(e, vec!["a,b", "c"]);
        let q = split_fields(b"x\"y,z", b',', CsvMode::Standard, decode_utf8);
        assert_eq!(q, vec!["x\"y", "z"]);
    }

    /// Runs `scan_records_in` over `text` (a header, then one record per line) with a check
    /// that fails on `bad*`, stops on `stop*`, and skips `skip*`.
    fn scan_text(
        text: &str,
        limits: (usize, usize),
        parallel: bool,
    ) -> (Vec<u64>, Vec<(crate::loader::MessageLevel, String)>) {
        // One name per call site's text, so messages (which name the file) compare equal. The
        // scan reads an in-memory input, not a path.
        let name = format!(
            "tle_scan_{}_{}",
            std::process::id(),
            text.len() * 31 + text.bytes().map(usize::from).sum::<usize>()
        );
        let mut input = std::io::Cursor::new(text.as_bytes().to_vec());
        let spec = ScanSpec {
            delimiter: b',',
            mode: CsvMode::Standard,
            skip: 1,
            decode: decode_utf8,
        };
        let mut index = RecordIndex::default();
        let mut sink = crate::loader::VecSink::default();
        scan_records_in(
            &name,
            &mut input,
            &spec,
            &mut index,
            &mut sink,
            |raw| {
                if raw.starts_with(b"bad") {
                    Verdict::Fail(Failure::plain(String::from_utf8_lossy(raw).into_owned()))
                } else if raw.starts_with(b"stop") {
                    Verdict::Stop
                } else if raw.starts_with(b"skip") {
                    Verdict::Skip
                } else {
                    Verdict::Accept
                }
            },
            limits,
            parallel,
        )
        .unwrap();
        let offsets = index.offsets().to_vec();
        (offsets, sink.0)
    }

    /// The parallel scan reads verdicts in file order: whatever the batch size, the rows kept
    /// and the failure reported equal a one-record-at-a-time scan. The first failure in file
    /// order wins when several bad records share a batch or sit in later batches.
    #[test]
    fn batched_scan_keeps_file_order_semantics() {
        let rows = |marks: &[(usize, &str)]| {
            let mut t = String::from("h\n");
            for i in 0..40 {
                match marks.iter().find(|m| m.0 == i) {
                    Some((_, m)) => t.push_str(&format!("{m}{i}\n")),
                    None => t.push_str(&format!("ok{i}\n")),
                }
            }
            t
        };
        for marks in [
            vec![],
            vec![(17, "bad")],
            vec![(5, "bad"), (6, "bad"), (30, "bad")],
            vec![(9, "skip"), (12, "stop"), (13, "bad")],
            vec![(2, "bad"), (3, "stop")],
            vec![(39, "bad")],
            vec![(0, "skip"), (1, "skip")],
        ] {
            let text = rows(&marks);
            let want = scan_text(&text, (usize::MAX, usize::MAX), false);
            for limits in [(1, usize::MAX), (3, usize::MAX), (7, usize::MAX), (64, 20)] {
                assert_eq!(scan_text(&text, limits, true), want, "{marks:?} {limits:?}");
                assert_eq!(
                    scan_text(&text, limits, false),
                    want,
                    "{marks:?} {limits:?}"
                );
            }
        }
        // The kept rows stop at the first failure in file order, not at the lowest verdict index
        // a worker finished first.
        let (offsets, msgs) = scan_text(&rows(&[(5, "bad"), (6, "bad")]), (3, usize::MAX), true);
        assert_eq!(offsets.len(), 5);
        assert!(
            msgs[0].1.contains("bad5") && !msgs[0].1.contains("bad6"),
            "{msgs:?}"
        );
    }

    /// The byte-at-a-time original, kept as the oracle for the chunked version.
    fn reference_for_each_record(
        path: &str,
        delim: u8,
        mode: CsvMode,
        cap: usize,
        mut f: impl FnMut(u64, &[u8]) -> bool,
    ) -> std::io::Result<()> {
        let file = File::open(path)?;
        let mut r = BufReader::with_capacity(cap, file);
        let mut rec: Vec<u8> = Vec::with_capacity(4096);
        let mut pos: u64 = 0;
        let mut start: u64 = 0;
        let mut st = St::FieldStart;
        let mut esc = false;
        let mut skip_lf = false;
        let mut first = true;
        loop {
            let buf = r.fill_buf()?;
            if buf.is_empty() {
                break;
            }
            let n = buf.len();
            let mut i = 0;
            if first {
                first = false;
                if buf.starts_with(&[0xEF, 0xBB, 0xBF]) {
                    i = 3;
                    pos += 3;
                    start = 3;
                }
            }
            while i < n {
                let b = buf[i];
                i += 1;
                if skip_lf {
                    skip_lf = false;
                    if b == b'\n' {
                        pos += 1;
                        start = pos;
                        continue;
                    }
                }
                let in_quotes = mode == CsvMode::Standard && st == St::Quoted;
                let terminator = (b == b'\n' || b == b'\r') && !in_quotes && !esc;
                if terminator {
                    if !rec.is_empty() && !f(start, &rec) {
                        return Ok(());
                    }
                    rec.clear();
                    st = St::FieldStart;
                    skip_lf = b == b'\r';
                    pos += 1;
                    start = pos;
                    continue;
                }
                rec.push(b);
                pos += 1;
                match mode {
                    CsvMode::Lines => {}
                    CsvMode::Escape => esc = !esc && b == b'\\',
                    CsvMode::Standard => {
                        st = match st {
                            St::FieldStart => {
                                if b == b'"' {
                                    St::Quoted
                                } else if b == delim {
                                    St::FieldStart
                                } else {
                                    St::Unquoted
                                }
                            }
                            St::Unquoted => {
                                if b == delim {
                                    St::FieldStart
                                } else {
                                    St::Unquoted
                                }
                            }
                            St::Quoted => {
                                if b == b'"' {
                                    St::QuoteSeen
                                } else {
                                    St::Quoted
                                }
                            }
                            St::QuoteSeen => {
                                if b == b'"' {
                                    St::Quoted
                                } else if b == delim {
                                    St::FieldStart
                                } else {
                                    St::Unquoted
                                }
                            }
                        };
                    }
                }
            }
            r.consume(n);
        }
        if !rec.is_empty() {
            f(start, &rec);
        }
        Ok(())
    }

    /// The chunked reader matches the byte-at-a-time original on every input shape, with the
    /// buffer sized so each kind of byte lands on a chunk boundary: CRLF split across chunks,
    /// quotes, escapes, blank lines, a BOM, and a final record without a line break.
    #[test]
    fn chunked_reader_matches_the_byte_at_a_time_original() {
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let alphabet: &[u8] = b"ab,,\"\"\n\r\r\n\\ ";
        let dir = std::env::temp_dir().join(format!("tle_chunk_{}", std::process::id()));
        for case in 0..400 {
            let len = (next() % 60) as usize;
            let mut text: Vec<u8> = (0..len)
                .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
                .collect();
            if case % 7 == 0 {
                text.splice(0..0, [0xEF, 0xBB, 0xBF]);
            }
            std::fs::write(&dir, &text).unwrap();
            for mode in [CsvMode::Standard, CsvMode::Escape, CsvMode::Lines] {
                for cap in [1usize, 2, 3, 5, 8, 1 << 20] {
                    let collect = |reference: bool| {
                        let mut out = Vec::new();
                        let mut f = |o: u64, r: &[u8]| {
                            out.push((o, r.to_vec()));
                            out.len() < 4 || case % 2 == 0
                        };
                        let p = dir.to_str().unwrap();
                        if reference {
                            reference_for_each_record(p, b',', mode, cap, &mut f).unwrap();
                        } else {
                            for_each_record_cap(p, b',', mode, cap, &mut f).unwrap();
                        }
                        out
                    };
                    assert_eq!(collect(false), collect(true), "{text:?} {mode:?} cap {cap}");
                }
            }
        }
        let _ = std::fs::remove_file(dir);
    }

    /// `split_fields_keep` returns every field's text for a kept index and an empty string for
    /// the rest, in all three modes, with quoted delimiters, doubled quotes and a trailing field.
    #[test]
    fn split_fields_keep_matches_split_fields_on_the_kept_indexes() {
        let recs: [&[u8]; 5] = [
            b"a,b,c",
            b"\"x,y\",\"he said \"\"hi\"\"\",,tail",
            b",,",
            b"one",
            b"p\\,q,r\\\\s,t",
        ];
        for mode in [CsvMode::Standard, CsvMode::Escape, CsvMode::Lines] {
            for rec in recs {
                let all = split_fields(rec, b',', mode, decode_utf8);
                for mask in 0u32..32 {
                    let keep: Vec<bool> = (0..5).map(|i| mask >> i & 1 == 1).collect();
                    let got = split_fields_keep(rec, b',', mode, decode_utf8, Some(&keep));
                    assert_eq!(got.len(), all.len(), "{rec:?} {mode:?} {mask}");
                    for (i, (g, a)) in got.iter().zip(&all).enumerate() {
                        let want = if keep.get(i).copied().unwrap_or(false) {
                            a.as_str()
                        } else {
                            ""
                        };
                        assert_eq!(g, want, "{rec:?} {mode:?} mask {mask} field {i}");
                    }
                }
            }
        }
    }
}
