use crate::display::{DateKind, DateTimeFormat, display_text_kind};
use crate::{ExportError, ExportOptions, ExportSummary, RowSource, Ticker};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

pub(crate) fn write(
    src: &mut dyn RowSource,
    tmp: &Path,
    opts: &mut ExportOptions<'_>,
) -> Result<ExportSummary, ExportError> {
    let mut out = BufWriter::with_capacity(1 << 20, File::create(tmp)?);
    out.write_all(b"\xEF\xBB\xBF")?;
    let mut w = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_writer(out);
    w.write_record(src.columns().iter().map(|c| c.name.as_str()))?;

    let fmts: Vec<DateTimeFormat> = src
        .columns()
        .iter()
        .map(|c| c.date_format.clone().unwrap_or_else(|| opts.format.clone()))
        .collect();
    let kinds: Vec<DateKind> = src.columns().iter().map(|c| c.date_kind).collect();
    let ncols = src.columns().len();
    let mut ticker = Ticker::new(opts);
    let mut rows = 0u64;
    let mut cell = String::new();
    while let Some(row) = src.next_row_ex()? {
        let (row, row_kinds) = (row.values, row.kinds);
        if row.len() != ncols || !(row_kinds.is_empty() || row_kinds.len() == ncols) {
            return Err(ExportError::Source(format!(
                "row {} has {} values and {} kinds for {} columns",
                rows + 1,
                row.len(),
                row_kinds.len(),
                ncols
            )));
        }
        for (c, ((v, fmt), kind)) in row.iter().zip(&fmts).zip(&kinds).enumerate() {
            cell = display_text_kind(v, fmt, row_kinds.get(c).copied().unwrap_or(*kind));
            w.write_field(&cell)?;
        }
        w.write_record(None::<&[u8]>)?; // ends the record
        rows += 1;
        ticker.tick(rows)?;
    }
    drop(cell);
    ticker.finish(rows);
    let mut out = w.into_inner().map_err(|e| e.into_error())?;
    out.flush()?;
    out.get_ref().sync_all()?;
    Ok(ExportSummary {
        rows,
        ..Default::default()
    })
}
