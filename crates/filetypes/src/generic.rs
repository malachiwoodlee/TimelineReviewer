// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! Generic CSV (`[TFP GenericCsv.cs]`): one dynamic row per record, all strings. The delimiter
//! is the one the header line has most of (comma, tab, pipe, semicolon; ties go to the earlier
//! one); `.tsv` is always tab. A PowerShell `#TYPE` first line is skipped. A column without a
//! name is left out; of two columns with one name, the last value is kept in the first one's
//! place (D-3). Generic CSV and Excel files get no layout (X2).

use crate::csv::{
    CsvMode, ScanSpec, decode_utf8, for_each_record_from, scan_records, split_fields,
};
use crate::loader::{IngestError, MessageSink, RecordLoader, ScanInput};
use crate::model::FileTypeDef;
use std::io::{BufRead, BufReader, Read, SeekFrom};
use timeline_reviewer_core::{RecordIndex, RecordRef, RowValues, Value};

const DELIMITERS: [u8; 4] = *b",\t|;";

/// The delimiter the header (the first line that isn't `#TYPE`) has most of.
pub fn detect_delimiter(path: &str) -> std::io::Result<u8> {
    detect_delimiter_from(std::fs::File::open(path)?)
}

/// [`detect_delimiter`] over a reader, from its current position.
pub fn detect_delimiter_from(input: impl Read) -> std::io::Result<u8> {
    let r = BufReader::new(input);
    let mut header = Vec::new();
    for line in r.split(b'\n') {
        let line = line?;
        if !line.starts_with(b"#TYPE") {
            header = line;
            break;
        }
    }
    let mut best = DELIMITERS[0];
    let mut best_count: i64 = -1;
    for d in DELIMITERS {
        let n = header.iter().filter(|b| **b == d).count() as i64;
        if n > best_count {
            best = d;
            best_count = n;
        }
    }
    Ok(best)
}

pub struct GenericLoader {
    delimiter: u8,
    /// Records before the data: the header, plus a `#TYPE` line.
    skip: usize,
    /// Distinct column names in first-seen order.
    columns: Vec<String>,
    /// For each header position, the output column it feeds (`None` for an unnamed column).
    slot: Vec<Option<usize>>,
}

impl GenericLoader {
    /// Reads the file's first records to find the delimiter and header.
    pub fn open(path: &str) -> std::io::Result<Self> {
        Self::open_input(path, &mut std::fs::File::open(path)?)
    }

    /// [`open`](Self::open) over a reader: the delimiter, `#TYPE` line, and header come from
    /// `input` (read from its first byte). `name` is only the file's name, for the `.tsv`
    /// rule; nothing is opened by it. The engine passes the reader over the descriptor
    /// `ingest::open` holds.
    pub fn open_input(name: &str, input: &mut dyn ScanInput) -> std::io::Result<Self> {
        let delimiter = if name.to_lowercase().ends_with(".tsv") {
            b'\t'
        } else {
            input.seek(SeekFrom::Start(0))?;
            detect_delimiter_from(&mut *input)?
        };
        let mut records: Vec<Vec<u8>> = Vec::new();
        input.seek(SeekFrom::Start(0))?;
        for_each_record_from(&mut *input, delimiter, CsvMode::Standard, |_, r| {
            records.push(r.to_vec());
            records.len() < 2
        })?;
        let has_type = records.first().is_some_and(|r| r.starts_with(b"#TYPE"));
        let header_rec = records.get(usize::from(has_type));
        let names = header_rec
            .map(|r| split_fields(r, delimiter, CsvMode::Standard, decode_utf8))
            .unwrap_or_default();
        let mut columns: Vec<String> = Vec::new();
        let mut slot = Vec::new();
        for n in &names {
            if n.trim().is_empty() {
                slot.push(None);
            } else if let Some(i) = columns.iter().position(|c| c == n) {
                slot.push(Some(i));
            } else {
                columns.push(n.clone());
                slot.push(Some(columns.len() - 1));
            }
        }
        Ok(Self {
            delimiter,
            skip: 1 + usize::from(has_type),
            columns,
            slot,
        })
    }

    pub fn delimiter(&self) -> u8 {
        self.delimiter
    }

    /// The row's columns, in order (the engine adds Line and Tag).
    pub fn columns(&self) -> &[String] {
        &self.columns
    }
}

impl RecordLoader for GenericLoader {
    fn scan_input(
        &self,
        name: &str,
        input: &mut dyn ScanInput,
        _def: &FileTypeDef,
        index: &mut RecordIndex,
        msgs: &mut dyn MessageSink,
    ) -> Result<(), IngestError> {
        let spec = ScanSpec {
            delimiter: self.delimiter,
            mode: CsvMode::Standard,
            skip: self.skip,
            decode: decode_utf8,
        };
        scan_records(name, input, &spec, index, msgs, |_| {
            crate::loader::Verdict::Accept
        })
    }

    fn materialize(
        &self,
        rec: RecordRef<'_>,
        _def: &FileTypeDef,
        row: &mut RowValues,
    ) -> Result<(), IngestError> {
        let fields = split_fields(rec.bytes, self.delimiter, CsvMode::Standard, decode_utf8);
        let mut vals = vec![Value::Null; self.columns.len()];
        for (i, s) in self.slot.iter().enumerate() {
            if let (Some(c), Some(f)) = (s, fields.get(i)) {
                // The last of two same-named columns wins, in the first one's place.
                vals[*c] = Value::Text(f.clone());
            }
        }
        *row = RowValues(vals);
        Ok(())
    }
}
