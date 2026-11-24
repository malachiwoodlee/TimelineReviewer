//! Excel to TSV through calamine, first sheet only (O-02, O-03, SPEC §3.2 rule 5).
//!
//! `.xlsx` streams cell by cell, so a 1,048,576-row sheet never sits in memory as a whole.
//! `.xls` (at most 65,536 rows) loads the first sheet's range. Either way the result is a
//! UTF-8 TSV whose first row is the header. Cells that hold a tab, quote, CR, or LF are quoted
//! and their quotes doubled, so the normal scanner reads them back as one field.

use crate::IngestError;
use crate::delimiter::ends_with_ignore_case;
use calamine::{Data, DataRef, Reader, Xls, Xlsx, open_workbook_from_rs};
use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, PartialEq, Eq)]
pub struct ExcelStats {
    pub sheet: String,
    pub rows: u64,
    pub max_cols: usize,
}

/// TLE's file open: `arg1.EndsWith("xlsx", 5) || arg1.EndsWith("xls", 5)`. StringComparison 5
/// is OrdinalIgnoreCase, so case does not matter, and there is no dot in the test: `fooxls`
/// is Excel, `.xlsm` is not.
pub fn is_excel(path: &Path) -> bool {
    ends_with_ignore_case(path, b"xlsx") || is_xls(path)
}

/// The legacy BIFF reader applies: the path ends with `xls`.
pub fn is_xls(path: &Path) -> bool {
    ends_with_ignore_case(path, b"xls")
}

fn err<E: std::fmt::Display>(e: E) -> IngestError {
    IngestError::Excel(e.to_string())
}

fn push_cell(out: &mut Vec<u8>, text: &str) {
    if text
        .bytes()
        .any(|b| matches!(b, b'\t' | b'\n' | b'\r' | b'"'))
    {
        out.push(b'"');
        for b in text.bytes() {
            if b == b'"' {
                out.push(b'"');
            }
            out.push(b);
        }
        out.push(b'"');
    } else {
        out.extend_from_slice(text.as_bytes());
    }
}

fn datetime_text(dt: &calamine::ExcelDateTime) -> String {
    if dt.is_datetime() {
        let (y, mo, d, h, mi, s, ms) = dt.to_ymd_hms_milli();
        if ms == 0 {
            format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}")
        } else {
            format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}.{ms:03}")
        }
    } else {
        // Duration: a fraction of a day.
        let total = (dt.as_f64() * 86_400.0).round() as i64;
        format!(
            "{:02}:{:02}:{:02}",
            total / 3600,
            total / 60 % 60,
            total % 60
        )
    }
}

fn bool_text(b: bool) -> String {
    if b { "TRUE" } else { "FALSE" }.to_string()
}

fn ref_text(v: &DataRef<'_>) -> String {
    match v {
        DataRef::Empty => String::new(),
        DataRef::Int(i) => i.to_string(),
        DataRef::Float(f) => f.to_string(),
        DataRef::String(s) => s.clone(),
        DataRef::SharedString(s) => (*s).to_string(),
        DataRef::Bool(b) => bool_text(*b),
        DataRef::DateTime(dt) => datetime_text(dt),
        DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => s.clone(),
        DataRef::Error(e) => e.to_string(),
    }
}

fn data_text(v: &Data) -> String {
    match v {
        Data::Empty => String::new(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => f.to_string(),
        Data::String(s) => s.clone(),
        Data::Bool(b) => bool_text(*b),
        Data::DateTime(dt) => datetime_text(dt),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Error(e) => e.to_string(),
    }
}

struct RowSink<W: Write> {
    w: BufWriter<W>,
    line: Vec<u8>,
    /// Fields written to the current row so far (the next free column index).
    next_col: usize,
    rows: u64,
    max_cols: usize,
}

impl<W: Write> RowSink<W> {
    fn new(w: W) -> Self {
        Self {
            w: BufWriter::with_capacity(1 << 20, w),
            line: Vec::with_capacity(1024),
            next_col: 0,
            rows: 0,
            max_cols: 0,
        }
    }

    /// Put `text` at 0-based column `col`; columns arrive in increasing order.
    fn cell(&mut self, col: usize, text: &str) {
        // One tab between neighbours, plus one per skipped (empty) column.
        let tabs = if self.next_col == 0 {
            col
        } else {
            col + 1 - self.next_col
        };
        self.line.extend(std::iter::repeat_n(b'\t', tabs));
        push_cell(&mut self.line, text);
        self.next_col = col + 1;
    }

    /// Finish the row. A row with no cells at all writes nothing.
    fn end_row(&mut self) -> std::io::Result<()> {
        if self.next_col > 0 {
            self.line.push(b'\n');
            self.w.write_all(&self.line)?;
            self.rows += 1;
            self.max_cols = self.max_cols.max(self.next_col);
        }
        self.line.clear();
        self.next_col = 0;
        Ok(())
    }
}

/// Convert the first sheet of `src` to a UTF-8 TSV at `dst`.
pub fn excel_to_tsv(
    src: &Path,
    dst: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<ExcelStats, IngestError> {
    excel_to_tsv_as(src, dst, cancel, is_xls(src))
}

/// `excel_to_tsv` when the reader is already chosen: `src` may be a cache copy whose name no
/// longer ends the way the original did.
pub fn excel_to_tsv_as(
    src: &Path,
    dst: &Path,
    cancel: Option<&AtomicBool>,
    is_xls: bool,
) -> Result<ExcelStats, IngestError> {
    let f = File::open(src).map_err(|e| IngestError::io(src, e))?;
    excel_to_tsv_from(f, dst, cancel, is_xls)
}

/// `excel_to_tsv_as` over a file already open and positioned at its start (`open` converts
/// the one descriptor it holds on the source).
pub fn excel_to_tsv_from(
    src: File,
    dst: &Path,
    cancel: Option<&AtomicBool>,
    is_xls: bool,
) -> Result<ExcelStats, IngestError> {
    let out = File::create(dst).map_err(|e| IngestError::io(dst, e))?;
    let mut sink = RowSink::new(out);
    let io = |e| IngestError::io(dst, e);
    let src = BufReader::new(src);

    let sheet = if is_xls {
        let mut wb: Xls<_> = open_workbook_from_rs(src).map_err(err)?;
        let name = wb
            .sheet_names()
            .first()
            .cloned()
            .ok_or_else(|| err("workbook has no sheets"))?;
        let range = wb.worksheet_range(&name).map_err(err)?;
        let c0 = range.start().map_or(0, |s| s.1 as usize);
        for row in range.rows() {
            for (i, v) in row.iter().enumerate() {
                if *v != Data::Empty {
                    sink.cell(c0 + i, &data_text(v));
                }
            }
            sink.end_row().map_err(io)?;
        }
        name
    } else {
        let mut wb: Xlsx<_> = open_workbook_from_rs(src).map_err(err)?;
        let name = wb
            .sheet_names()
            .first()
            .cloned()
            .ok_or_else(|| err("workbook has no sheets"))?;
        let mut rd = wb.worksheet_cells_reader(&name).map_err(err)?;
        let mut cur_row: Option<u32> = None;
        let mut n = 0u64;
        while let Some(cell) = rd.next_cell().map_err(err)? {
            let (r, c) = cell.get_position();
            if cur_row != Some(r) {
                sink.end_row().map_err(io)?;
                cur_row = Some(r);
            }
            n += 1;
            if n & 0xFFFF == 0 && cancel.is_some_and(|f| f.load(Ordering::Relaxed)) {
                return Err(IngestError::Cancelled);
            }
            let v = cell.get_value();
            if !matches!(v, DataRef::Empty) {
                sink.cell(c as usize, &ref_text(v));
            }
        }
        sink.end_row().map_err(io)?;
        name
    };
    sink.w.flush().map_err(io)?;
    Ok(ExcelStats {
        sheet,
        rows: sink.rows,
        max_cols: sink.max_cols,
    })
}
