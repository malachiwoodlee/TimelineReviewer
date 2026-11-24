// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! The shared loader (`CsvLoader.Load<T>`, `[TFP CsvLoader.cs:104-187]`) and the header-mapped
//! engine the CSV-shaped hand-parsed loaders reuse.
//!
//! Headers match ignoring case; a column the file lacks keeps its default; columns the class
//! lacks are ignored; `Line` numbers records from 1 (the position in the record index).

use crate::computed;
use crate::convert::convert_field_with;
use crate::csv::{CsvMode, ScanSpec, decode_utf8, scan_records, split_fields, split_fields_keep};
use crate::loader::{
    Failure, IngestError, MessageSink, RecordLoader, ScanInput, Verdict, missing_field,
};
use crate::model::{FileTypeDef, FixupId, LoaderKind};
use timeline_reviewer_core::wintz::Kind;
use timeline_reviewer_core::{RecordIndex, RecordRef, RowValues, Value};

/// What a hand-parsed type decides per record, before conversion.
pub enum Accept {
    Yes,
    Skip,
    Stop,
}

/// One record as the hooks see it.
pub struct Rec<'a> {
    pub def: &'a FileTypeDef,
    /// The file's header names, lowercased.
    pub header: &'a [String],
    /// File field index feeding each column (by the table's header names).
    pub col_src: &'a [Option<usize>],
    pub fields: &'a [String],
    pub raw: &'a [u8],
}

impl Rec<'_> {
    /// A field by header name (ignoring case); `None` when the file lacks the header or the record is short.
    pub fn field(&self, name: &str) -> Option<&str> {
        let n = name.to_lowercase();
        let i = self.header.iter().position(|h| *h == n)?;
        self.fields.get(i).map(String::as_str)
    }

    /// The text of a field by position.
    pub fn at(&self, i: usize) -> &str {
        self.fields.get(i).map_or("", String::as_str)
    }

    /// The field feeding a column through the table's header names.
    pub fn col_field(&self, column: &str) -> Option<&str> {
        let ci = self.def.column_index(column)?;
        self.fields.get(self.col_src[ci]?).map(String::as_str)
    }

    pub fn set(&self, row: &mut RowValues, column: &str, v: Value) {
        if let Some(i) = self.def.column_index(column) {
            row.0[i] = v;
        }
    }
}

/// How the plugin's `CsvReader` is set up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    /// `CsvLoader.Load<T>`: an empty value in a non-nullable value column is the type's default,
    /// and `MissingFieldFound` is null, so a short row leaves the missing columns at their
    /// defaults `[TFP CsvLoader.cs:112-120]`.
    Shared,
    /// The plugin builds its own `CsvReader`: nothing maps an empty value to a default, so an
    /// empty value in a non-nullable value column throws. `missing_throws` is true when the
    /// configuration leaves `MissingFieldFound` at its default, which throws on a short row.
    Own { missing_throws: bool },
}

/// Which columns the generic conversion skips because the hook builds them.
#[derive(Clone, Copy)]
pub enum SkipBase {
    None,
    All,
    Some(&'static [&'static str]),
}

/// Per-type behavior layered over the engine.
#[derive(Clone, Copy)]
pub struct Hooks {
    /// Decides a record before conversion (SuperTimeline's trailer, AnalyzeMft's
    /// `BAAD MFT Record`, KapeMiniTimeline's non-date rows).
    pub accept: fn(&Rec) -> Accept,
    /// Runs after the generic conversion. A returned message is a plugin exception.
    pub post: fn(&Rec, &mut RowValues) -> Result<(), String>,
    pub skip_base: SkipBase,
}

impl Hooks {
    pub const NONE: Hooks = Hooks {
        accept: |_| Accept::Yes,
        post: |_, _| Ok(()),
        skip_base: SkipBase::None,
    };
}

pub struct MappedCsv {
    delimiter: u8,
    mode: CsvMode,
    /// Records before the first data record.
    skip: usize,
    decode: fn(&[u8]) -> String,
    header: Vec<String>,
    col_src: Vec<Option<usize>>,
    fixup: Option<FixupId>,
    hooks: Hooks,
    reader: Reader,
    /// True for a table type on the shared loader (no hooks, no hand-built reader): each
    /// column converts on its own, so a subset can convert alone and every cell has a kind.
    plain: bool,
}

#[derive(Clone, Copy)]
pub struct Opts {
    pub delimiter: u8,
    pub mode: CsvMode,
    pub skip: usize,
    pub decode: fn(&[u8]) -> String,
    pub fixup: Option<FixupId>,
    pub hooks: Hooks,
    pub reader: Reader,
}

impl Opts {
    pub fn standard() -> Self {
        Self {
            delimiter: b',',
            mode: CsvMode::Standard,
            skip: 1,
            decode: decode_utf8,
            fixup: None,
            hooks: Hooks::NONE,
            reader: Reader::Shared,
        }
    }
}

impl MappedCsv {
    pub fn new(def: &FileTypeDef, header_line: &str, o: Opts) -> Self {
        let header: Vec<String> = split_fields(
            header_line.trim_start_matches('\u{feff}').as_bytes(),
            o.delimiter,
            o.mode,
            o.decode,
        )
        .into_iter()
        .map(|h| h.to_lowercase())
        .collect();
        let col_src = def
            .columns
            .iter()
            .map(|c| {
                c.header_names
                    .iter()
                    .find_map(|n| header.iter().position(|h| h == n))
            })
            .collect();
        Self {
            delimiter: o.delimiter,
            mode: o.mode,
            skip: o.skip,
            decode: o.decode,
            header,
            col_src,
            fixup: o.fixup,
            hooks: o.hooks,
            reader: o.reader,
            plain: false,
        }
    }

    /// The shared loader for a table entry.
    pub fn shared(def: &FileTypeDef, header_line: &str) -> Self {
        let LoaderKind::Shared(s) = def.loader else {
            panic!("{} is not a shared-loader type", def.id.0)
        };
        let mut m = Self::new(
            def,
            header_line,
            Opts {
                delimiter: s.delimiter,
                fixup: s.fixup,
                ..Opts::standard()
            },
        );
        m.plain = true;
        m
    }

    fn fields(&self, raw: &[u8]) -> Vec<String> {
        split_fields(raw, self.delimiter, self.mode, self.decode)
    }

    fn skipped(&self, name: &str) -> bool {
        match self.hooks.skip_base {
            SkipBase::None => false,
            SkipBase::All => true,
            SkipBase::Some(n) => n.contains(&name),
        }
    }

    fn build(
        &self,
        def: &FileTypeDef,
        fields: &[String],
        raw: &[u8],
    ) -> Result<RowValues, Failure> {
        self.build_with(def, fields, raw, None, None)
    }

    /// Converts a record. `only` limits the columns converted (the rest stay `Null`); `kinds`
    /// receives each column's `DateTime` kind. Both are for a `plain` loader: a hand-ported
    /// type's hooks can rewrite any column, so those convert whole and report no kinds.
    fn build_with(
        &self,
        def: &FileTypeDef,
        fields: &[String],
        raw: &[u8],
        only: Option<&[usize]>,
        mut kinds: Option<&mut Vec<Kind>>,
    ) -> Result<RowValues, Failure> {
        let empty_default = self.reader == Reader::Shared;
        let mut row = RowValues(Vec::with_capacity(def.columns.len()));
        let missing_throws = self.reader
            == (Reader::Own {
                missing_throws: true,
            });
        if let Some(k) = kinds.as_deref_mut() {
            k.clear();
        }
        for (i, col) in def.columns.iter().enumerate() {
            // A reader with the default MissingFieldFound throws when a mapped column's field
            // is beyond the record's last field (CsvReader.GetField(index)), in property order.
            if missing_throws
                && col.computed.is_none()
                && let Some(j) = self.col_src[i].filter(|j| *j >= fields.len())
            {
                return Err(missing_field(j));
            }
            let mut kind = Kind::Unspecified;
            if only.is_some_and(|o| !o.contains(&i)) {
                row.0.push(Value::Null);
            } else if col.computed.is_some()
                || self.skipped(col.name)
                || (col.header_names.is_empty() && col.converter.is_none())
            {
                row.0.push(crate::convert::empty_value(col));
            } else {
                let text = self.col_src[i]
                    .and_then(|j| fields.get(j))
                    .map(String::as_str);
                let (v, k) =
                    convert_field_with(col, text, empty_default).map_err(|e| Failure::Csv {
                        message: e.message,
                        index: self.col_src[i].unwrap_or(0),
                    })?;
                row.0.push(v);
                kind = k;
            }
            if let Some(ks) = kinds.as_deref_mut() {
                ks.push(kind);
            }
        }
        if let (Some(FixupId::JleCmdAutoFileAttributesZero), Some(i)) =
            (self.fixup, def.column_index("FileAttributes"))
        {
            let zero = Value::Text("0".to_string());
            if row.0[i] == zero {
                row.0[i] = Value::Text(String::new());
            }
        }
        computed::apply(def, &mut row);
        let rec = Rec {
            def,
            header: &self.header,
            col_src: &self.col_src,
            fields,
            raw,
        };
        (self.hooks.post)(&rec, &mut row).map_err(Failure::Plain)?;
        Ok(row)
    }

    /// True when `cols` can convert alone: a plain loader with no computed column among them
    /// (a computed column reads the others).
    fn partial_ok(&self, def: &FileTypeDef, cols: &[usize]) -> bool {
        self.plain
            && cols
                .iter()
                .all(|&c| def.columns.get(c).is_some_and(|d| d.computed.is_none()))
    }
}

impl RecordLoader for MappedCsv {
    fn scan_input(
        &self,
        name: &str,
        input: &mut dyn ScanInput,
        def: &FileTypeDef,
        index: &mut RecordIndex,
        msgs: &mut dyn MessageSink,
    ) -> Result<(), IngestError> {
        let spec = ScanSpec {
            delimiter: self.delimiter,
            mode: self.mode,
            skip: self.skip,
            decode: self.decode,
        };
        scan_records(name, input, &spec, index, msgs, |raw| {
            let fields = self.fields(raw);
            let rec = Rec {
                def,
                header: &self.header,
                col_src: &self.col_src,
                fields: &fields,
                raw,
            };
            match (self.hooks.accept)(&rec) {
                Accept::Skip => return Verdict::Skip,
                Accept::Stop => return Verdict::Stop,
                Accept::Yes => {}
            }
            match self.build(def, &fields, raw) {
                Ok(_) => Verdict::Accept,
                Err(m) => Verdict::Fail(m),
            }
        })
    }

    fn materialize(
        &self,
        rec: RecordRef<'_>,
        def: &FileTypeDef,
        row: &mut RowValues,
    ) -> Result<(), IngestError> {
        let fields = self.fields(rec.bytes);
        *row = self
            .build(def, &fields, rec.bytes)
            .map_err(|f| IngestError::Load {
                line: rec.line,
                message: f.text().to_string(),
            })?;
        Ok(())
    }

    fn materialize_kinds(
        &self,
        rec: RecordRef<'_>,
        def: &FileTypeDef,
        row: &mut RowValues,
        kinds: &mut Vec<Kind>,
    ) -> Result<(), IngestError> {
        if !self.plain {
            kinds.clear();
            return self.materialize(rec, def, row);
        }
        let fields = self.fields(rec.bytes);
        *row = self
            .build_with(def, &fields, rec.bytes, None, Some(kinds))
            .map_err(|f| IngestError::Load {
                line: rec.line,
                message: f.text().to_string(),
            })?;
        Ok(())
    }

    fn materialize_columns(
        &self,
        rec: RecordRef<'_>,
        def: &FileTypeDef,
        cols: &[usize],
        row: &mut RowValues,
    ) -> Result<(), IngestError> {
        if !self.partial_ok(def, cols) {
            return self.materialize(rec, def, row);
        }
        // Only the requested columns' fields are copied and decoded; the rest come back empty
        // (and are never read: `build_with` pushes `Null` for a column outside `cols`).
        let mut keep = vec![false; self.header.len().max(1)];
        for &c in cols {
            if let Some(j) = self.col_src.get(c).copied().flatten() {
                if j >= keep.len() {
                    keep.resize(j + 1, false);
                }
                keep[j] = true;
            }
        }
        let fields = split_fields_keep(
            rec.bytes,
            self.delimiter,
            self.mode,
            self.decode,
            Some(&keep),
        );
        *row = self
            .build_with(def, &fields, rec.bytes, Some(cols), None)
            .map_err(|f| IngestError::Load {
                line: rec.line,
                message: f.text().to_string(),
            })?;
        Ok(())
    }
}
