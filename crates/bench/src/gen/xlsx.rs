//! XLSX generator for the Excel ingest test (M2 item 5): `rows` data rows plus a header row, in
//! one sheet, written with rust_xlsxwriter's constant-memory mode so generating it doesn't
//! need the whole sheet in RAM. 1,048,575 data rows plus the header fill Excel's 1,048,576-row
//! limit.

use super::XLSX_MAX_SHEET_ROWS;
use super::mft::Rng;
use super::ticks::{TICKS_PER_DAY, TICKS_PER_SEC, days_since_year_1, fmt_ts};
use rust_xlsxwriter::{Workbook, XlsxError};
use std::path::Path;

const HEADER: [&str; 8] = [
    "EntryNumber",
    "FileName",
    "ParentPath",
    "FileSize",
    "InUse",
    "Created0x10",
    "Extension",
    "Notes",
];
const WORDS: [&str; 8] = [
    "kernel", "update", "setup", "report", "config", "driver", "service", "cache",
];
const EXTS: [&str; 5] = [".dll", ".exe", ".txt", ".log", ""];

pub fn generate_xlsx(path: &Path, rows: u64, seed: u64) -> Result<(), XlsxError> {
    assert!(
        rows < XLSX_MAX_SHEET_ROWS,
        "{rows} data rows plus a header exceed Excel's {XLSX_MAX_SHEET_ROWS}-row limit"
    );
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet_with_constant_memory()?;
    for (c, h) in HEADER.iter().enumerate() {
        ws.write_string(0, c as u16, *h)?;
    }
    let start = days_since_year_1(2005, 1, 1);
    let span = (days_since_year_1(2026, 12, 31) - start) as u64;
    let mut ts = String::with_capacity(32);
    for i in 1..=rows {
        let mut r = Rng(seed ^ i.wrapping_mul(0xD6E8_FEB8_6659_FD93));
        let row = i as u32;
        ws.write_number(row, 0, i as f64)?;
        let ext = r.pick(&EXTS);
        let name = format!("{}_{}{ext}", r.pick(&WORDS), r.below(100_000));
        ws.write_string(row, 1, &name)?;
        ws.write_string(row, 2, format!(".\\Windows\\{}", r.pick(&WORDS)))?;
        ws.write_number(row, 3, (r.next() >> (30 + r.below(30))) as f64)?;
        ws.write_boolean(row, 4, r.below(10) < 9)?;
        let t =
            (start + r.below(span) as i64) * TICKS_PER_DAY + r.below(86_400) as i64 * TICKS_PER_SEC;
        ts.clear();
        fmt_ts(t, &mut ts);
        ws.write_string(row, 5, &ts)?;
        ws.write_string(row, 6, ext)?;
        if r.below(500) == 0 {
            ws.write_string(row, 7, "note with\ttab and \"quotes\"")?;
        }
    }
    wb.save(path)
}
