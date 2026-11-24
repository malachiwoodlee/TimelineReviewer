use crate::display::{DateKind, DateTimeFormat, display_text_kind, excel_serial};
use crate::{
    CellStyle, ExportError, ExportOptions, ExportSummary, RowSource, Ticker, XLSX_MAX_DATA_ROWS,
};
use rust_xlsxwriter::{Color, Format, FormatUnderline, Workbook};
use std::collections::HashMap;
use std::path::Path;
use timeline_reviewer_core::Value;

/// Excel's cell text limit, in UTF-16 code units.
const MAX_CELL_UNITS: usize = 32_767;
/// Largest integer magnitude a double holds exactly.
const MAX_EXACT_INT: u64 = 1 << 53;

pub(crate) fn write(
    src: &mut dyn RowSource,
    tmp: &Path,
    opts: &mut ExportOptions<'_>,
) -> Result<ExportSummary, ExportError> {
    let mut wb = Workbook::new();
    // Every export streams, grouped or not: the vendored rust_xlsxwriter
    // (third_party/rust_xlsxwriter/PATCH.md) writes outline levels in constant-memory mode.
    let grouped = src.has_groups();
    let sheet = wb.add_worksheet_with_constant_memory()?;
    sheet.set_name(sanitize_sheet_name(&opts.sheet_name))?;
    sheet.set_screen_gridlines(true);
    sheet.group_symbols_above(true);

    for (c, col) in src.columns().iter().enumerate() {
        sheet.write_string(0, c as u16, clip(&col.name).0)?;
    }

    // Per column: its date format, and the Excel number format when Excel can show it.
    let fmts: Vec<DateTimeFormat> = src
        .columns()
        .iter()
        .map(|c| c.date_format.clone().unwrap_or_else(|| opts.format.clone()))
        .collect();
    let excel_fmts: Vec<Option<String>> = fmts.iter().map(|f| f.excel_number_format()).collect();
    let kinds: Vec<DateKind> = src.columns().iter().map(|c| c.date_kind).collect();
    let ncols = src.columns().len();
    let mut ticker = Ticker::new(opts);
    let mut sum = ExportSummary::default();
    let mut rows = 0u64;
    // Formats by (column for dates else usize::MAX, style); rule colors repeat heavily.
    let mut cache: HashMap<(usize, CellStyle), Format> = HashMap::new();
    let plain = CellStyle::default();
    while let Some(row) = src.next_row_ex()? {
        let (values, level, styles, row_kinds) = (
            row.values,
            if grouped { row.outline_level.min(7) } else { 0 },
            row.styles,
            row.kinds,
        );
        if values.len() != ncols
            || !(styles.is_empty() || styles.len() == ncols)
            || !(row_kinds.is_empty() || row_kinds.len() == ncols)
        {
            return Err(ExportError::Source(format!(
                "row {} has {} values, {} styles, and {} kinds for {} columns",
                rows + 1,
                values.len(),
                styles.len(),
                row_kinds.len(),
                ncols
            )));
        }
        rows += 1;
        if rows > XLSX_MAX_DATA_ROWS {
            return Err(ExportError::TooManyRowsForXlsx { rows });
        }
        let r = rows as u32; // header is row 0
        for _ in 0..level {
            sheet.group_rows(r, r)?;
        }
        for (c, v) in values.iter().enumerate() {
            let col = c as u16;
            let style = styles.get(c).and_then(|s| s.as_ref());
            let kind_of = |c: usize| row_kinds.get(c).copied().unwrap_or(kinds[c]);
            let styled = style.is_some_and(|s| *s != plain);
            let mut fmt_for = |date_col: Option<usize>| -> Option<Format> {
                if !styled && date_col.is_none() {
                    return None;
                }
                let key = (
                    date_col.unwrap_or(usize::MAX),
                    style.cloned().unwrap_or_default(),
                );
                Some(
                    cache
                        .entry(key)
                        .or_insert_with(|| {
                            let mut f = style.map(build_format).unwrap_or_default();
                            if let Some(dc) = date_col
                                && let Some(nf) = &excel_fmts[dc]
                            {
                                f = f.set_num_format(nf.as_str());
                            }
                            f
                        })
                        .clone(),
                )
            };
            match v {
                Value::Null => {
                    if let Some(f) = fmt_for(None) {
                        sheet.write_blank(r, col, &f)?; // keeps the rule's fill on empty cells
                    }
                }
                Value::Bool(b) => match fmt_for(None) {
                    Some(f) => {
                        sheet.write_boolean_with_format(r, col, *b, &f)?;
                    }
                    None => {
                        sheet.write_boolean(r, col, *b)?;
                    }
                },
                Value::Int64(i) if i.unsigned_abs() <= MAX_EXACT_INT => match fmt_for(None) {
                    Some(f) => {
                        sheet.write_number_with_format(r, col, *i as f64, &f)?;
                    }
                    None => {
                        sheet.write_number(r, col, *i as f64)?;
                    }
                },
                Value::UInt64(u) if *u <= MAX_EXACT_INT => match fmt_for(None) {
                    Some(f) => {
                        sheet.write_number_with_format(r, col, *u as f64, &f)?;
                    }
                    None => {
                        sheet.write_number(r, col, *u as f64)?;
                    }
                },
                Value::Double(d) if d.is_finite() => match fmt_for(None) {
                    Some(f) => {
                        sheet.write_number_with_format(r, col, *d, &f)?;
                    }
                    None => {
                        sheet.write_number(r, col, *d)?;
                    }
                },
                Value::Ticks(t) if excel_fmts[c].is_some() && excel_serial(t.0).is_some() => {
                    let serial = excel_serial(t.0).unwrap_or_default();
                    let f = fmt_for(Some(c)).unwrap_or_default();
                    sheet.write_number_with_format(r, col, serial, &f)?;
                }
                other => {
                    // Text, durations, non-finite doubles, integers beyond 2^53, dates Excel
                    // can't hold: display text.
                    let full = match other {
                        Value::Int64(i) => {
                            sum.integers_as_text += 1;
                            i.to_string()
                        }
                        Value::UInt64(u) => {
                            sum.integers_as_text += 1;
                            u.to_string()
                        }
                        Value::Ticks(_) => {
                            sum.dates_as_text += 1;
                            display_text_kind(other, &fmts[c], kind_of(c))
                        }
                        v => display_text_kind(v, &fmts[c], kind_of(c)),
                    };
                    let (text, cut) = clip(&full);
                    if cut {
                        sum.truncated_cells += 1;
                    }
                    match fmt_for(None) {
                        Some(f) => {
                            sheet.write_string_with_format(r, col, text, &f)?;
                        }
                        None => {
                            sheet.write_string(r, col, text)?;
                        }
                    };
                }
            }
        }
        ticker.tick(rows)?;
    }
    ticker.finish(rows);
    wb.save(tmp)?;
    sum.rows = rows;
    Ok(sum)
}

fn build_format(s: &CellStyle) -> Format {
    let mut f = Format::new();
    if let Some(c) = s.fill {
        f = f.set_background_color(Color::RGB(c));
    }
    if let Some(c) = s.text_color {
        f = f.set_font_color(Color::RGB(c));
    }
    if let Some(n) = &s.font_name {
        f = f.set_font_name(n.as_str());
    }
    if let Some(sz) = s.font_size {
        f = f.set_font_size(f64::from(sz) / 100.0);
    }
    if s.strikeout {
        f = f.set_font_strikethrough();
    }
    if s.bold {
        f = f.set_bold();
    }
    if s.italic {
        f = f.set_italic();
    }
    if s.underline {
        f = f.set_underline(FormatUnderline::Single);
    }
    f
}

/// Cuts `s` to at most [`MAX_CELL_UNITS`] UTF-16 code units, never inside a surrogate pair.
fn clip(s: &str) -> (&str, bool) {
    if s.len() <= MAX_CELL_UNITS {
        return (s, false); // a UTF-16 unit takes at least one UTF-8 byte
    }
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > MAX_CELL_UNITS {
            return (&s[..i], true);
        }
    }
    (s, false)
}

/// Excel sheet names: at most 31 UTF-16 units, none of `[ ] : * ? / \`, not empty, no edge
/// quotes, and not "History" (reserved by Excel, any case; renamed `History_`).
fn sanitize_sheet_name(name: &str) -> String {
    let mut units = 0;
    let cleaned: String = name
        .chars()
        .map(|c| if "[]:*?/\\".contains(c) { '_' } else { c })
        .take_while(|c| {
            units += c.len_utf16();
            units <= 31
        })
        .collect();
    let cleaned = cleaned.trim_matches('\'').to_string();
    if cleaned.trim().is_empty() {
        "Sheet1".into()
    } else if cleaned.eq_ignore_ascii_case("history") {
        format!("{cleaned}_")
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_names() {
        assert_eq!(sanitize_sheet_name("a/b:c"), "a_b_c");
        assert_eq!(sanitize_sheet_name(""), "Sheet1");
        assert_eq!(sanitize_sheet_name(&"x".repeat(40)).len(), 31);
        assert_eq!(sanitize_sheet_name("'quoted'"), "quoted");
        // 30 letters + 1 emoji = 32 UTF-16 units: the emoji is dropped whole.
        let n = sanitize_sheet_name(&format!("{}\u{1F600}", "a".repeat(30)));
        assert_eq!(n, "a".repeat(30));
        // 29 letters + emoji = 31 units fits.
        let n = sanitize_sheet_name(&format!("{}\u{1F600}", "a".repeat(29)));
        assert_eq!(n.encode_utf16().count(), 31);
        for h in ["History", "history", "HISTORY"] {
            assert_eq!(sanitize_sheet_name(h), format!("{h}_"));
        }
        assert_eq!(sanitize_sheet_name("Histories"), "Histories");
    }

    #[test]
    fn clip_counts_utf16_units() {
        let emoji = "\u{1F600}".repeat(20_000); // 40,000 units
        let (t, cut) = clip(&emoji);
        assert!(cut);
        assert_eq!(t.encode_utf16().count(), 32_766); // 16,383 emoji; a 16,384th would pass the limit
        let fits = "\u{1F600}".repeat(16_383);
        let (t, cut) = clip(&fits);
        assert!(!cut);
        assert_eq!(t.encode_utf16().count(), 32_766);
        let (_, cut) = clip(&"x".repeat(32_767));
        assert!(!cut);
        let over = "x".repeat(32_768);
        let (t, cut) = clip(&over);
        assert!(cut && t.len() == 32_767);
    }
}
