//! The engine's `RowSource` for export (checklist item 7): visible columns in display order,
//! rows in view order (group order when grouped), optional tagged-only, group levels as XLSX
//! outline levels, per-cell styles from format rules, and each column's `date_kind` from the
//! loader's as-written or converted-to-UTC mode.

use crate::model::{Doc, SourceState};
use crate::view::{GROUP_BIT, Snapshot};
use std::sync::Arc;
use timeline_reviewer_core::{ColumnType, Value};
use timeline_reviewer_export::{CellStyle, DateKind, ExportColumn, ExportError, Row, RowSource};
use timeline_reviewer_query::{Clock, Evaluator};

#[derive(Clone, Copy)]
enum Src {
    Line,
    Tag,
    Col(usize),
    Missing,
}

pub struct ViewRows {
    doc: Arc<Doc>,
    snap: Arc<Snapshot>,
    cols: Vec<ExportColumn>,
    src: Vec<Src>,
    /// Lines to write, in view order (data rows only).
    order: Vec<u32>,
    next: usize,
    vals: Vec<Value>,
    styles: Vec<Option<CellStyle>>,
    /// Per-cell `DateTime` kinds for the row in `vals` (`Row::kinds`).
    kinds: Vec<DateKind>,
    /// Outline level of a data row.
    outline: u8,
    /// `order` holds group rows too (`GROUP_BIT` entries).
    group_rows: bool,
    /// Outline level of the row in `vals`.
    level: u8,
}

/// The workbook style of a merged rule style: its colors and its font, size in hundredths of a point.
fn cell_style_of(s: &crate::pages::StyleEntry) -> CellStyle {
    CellStyle {
        fill: s.background.as_deref().and_then(parse_rgb),
        text_color: s.text.as_deref().and_then(parse_rgb),
        font_name: s.font_family.clone(),
        font_size: s.font_size_centipoints,
        bold: s.bold,
        italic: s.italic,
        underline: s.underline,
        strikeout: s.strikeout,
    }
}

fn parse_rgb(s: &str) -> Option<u32> {
    let h = s.strip_prefix('#')?;
    let h = if h.len() == 8 { &h[2..] } else { h };
    u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6)
}

impl ViewRows {
    /// `columns` are the visible columns in display order. `tagged_only` keeps tagged rows.
    pub fn new(doc: Arc<Doc>, snap: Arc<Snapshot>, columns: &[String], tagged_only: bool) -> Self {
        let mut cols = Vec::new();
        let mut src = Vec::new();
        for name in columns {
            if !doc.is_excel && name.eq_ignore_ascii_case("line") {
                cols.push(ExportColumn::new("Line", ColumnType::UInt64));
                src.push(Src::Line);
            } else if !doc.is_excel && name.eq_ignore_ascii_case("tag") {
                cols.push(ExportColumn::new("Tag", ColumnType::Bool));
                src.push(Src::Tag);
            } else if let Some(i) = doc.col_index(name) {
                let m = &doc.cols[i];
                let mut c = ExportColumn::new(m.name.clone(), m.ty);
                c.date_kind = m.kind;
                cols.push(c);
                src.push(Src::Col(i));
            } else {
                cols.push(ExportColumn::new(name.clone(), ColumnType::Text));
                src.push(Src::Missing);
            }
        }
        let order: Vec<u32> = snap
            .flat
            .iter()
            .filter(|&&e| e & GROUP_BIT == 0)
            .map(|&e| snap.lines[e as usize])
            .filter(|&l| !tagged_only || doc.is_tagged(l))
            .collect();
        let outline = snap.levels.len().min(7) as u8;
        let n = cols.len();
        Self {
            doc,
            snap,
            cols,
            src,
            order,
            next: 0,
            vals: vec![Value::Null; n],
            styles: vec![None; n],
            kinds: vec![DateKind::Unspecified; n],
            outline,
            group_rows: false,
            level: outline,
        }
    }

    /// Export walks every data row, collapsed groups included: a collapsed group still exports
    /// its rows (the grid's data-aware export writes the data, E-05).
    pub fn with_all_rows(mut self) -> Self {
        if self.snap.levels.is_empty() {
            return self;
        }
        self.order = self.snap.lines.iter().copied().collect();
        self
    }

    /// XLSX: every group is written as a row of its own ahead of its data rows, with its label
    /// (`{Field}: {value}  (Count: N0)`) in the first column. A group row sits at its depth and
    /// the data rows at the deepest level, so Excel's outline nests each group under its parent
    /// and a collapsed outline still shows the group and its count. Every group is written,
    /// collapsed or not.
    pub fn with_group_rows(mut self) -> Self {
        let snap = self.snap.clone();
        if snap.levels.is_empty() {
            return self;
        }
        let open = vec![true; snap.expanded.len()];
        let flat = crate::view::flatten(&snap.levels, &snap.node_base, &open, snap.lines.len());
        self.order = flat
            .iter()
            .map(|&e| {
                if e & GROUP_BIT != 0 {
                    e
                } else {
                    snap.lines[e as usize]
                }
            })
            .collect();
        self.group_rows = true;
        self
    }

    /// A stopped tab (R-C, R-D) writes no more rows: the export fails with the stop's text.
    fn check_source(&self) -> Result<(), ExportError> {
        if self.doc.source_state() == SourceState::Ok {
            Ok(())
        } else {
            Err(ExportError::Source(self.doc.stop_text()))
        }
    }

    fn advance(&mut self) -> bool {
        let Some(&entry) = self.order.get(self.next) else {
            return false;
        };
        self.next += 1;
        if self.group_rows && entry & GROUP_BIT != 0 {
            // A group row: its label in the first column, nothing else, at its own level.
            let (level, idx) = self.snap.node_level(entry & !GROUP_BIT);
            for i in 0..self.vals.len() {
                self.vals[i] = Value::Null;
                self.styles[i] = None;
                self.kinds[i] = self.cols[i].date_kind;
            }
            if let Some(first) = self.vals.first_mut() {
                *first = Value::Text(self.snap.levels[level][idx].label.clone());
            }
            self.level = level.min(7) as u8;
            return true;
        }
        self.level = self.outline;
        let line = entry;
        let (row, kinds) = self.doc.materialize_k(line).unzip();
        let kinds: Vec<_> = kinds.unwrap_or_default();
        for (i, s) in self.src.iter().enumerate() {
            self.vals[i] = match s {
                Src::Line => Value::UInt64(u64::from(line)),
                Src::Tag => Value::Bool(self.doc.is_tagged(line)),
                Src::Col(c) => row
                    .as_ref()
                    .and_then(|r| r.0.get(*c).cloned())
                    .unwrap_or(Value::Null),
                Src::Missing => Value::Null,
            };
            self.kinds[i] = match s {
                Src::Col(c) => kinds
                    .get(*c)
                    .copied()
                    .map_or(self.cols[i].date_kind, DateKind::from),
                _ => self.cols[i].date_kind,
            };
            self.styles[i] = None;
        }
        let rules = self.doc.rules.read().unwrap_or_else(|e| e.into_inner());
        if let (Some(row), false) = (&row, rules.is_empty()) {
            let schema = crate::view::schema_of(&self.doc);
            let mut ev = Evaluator::new(&schema, Clock::new(0));
            let doc = &self.doc;
            let disp = |v: &Value| crate::pages::display_key(doc, v);
            ev.display = &disp;
            let tagged = self.doc.is_tagged(line);
            // The same merge the grid draws: matching rules in order, a later rule winning per
            // attribute, and a cell's style over its row's.
            let rs = crate::pages::row_styles(
                &rules,
                &ev,
                &timeline_reviewer_query::Row {
                    values: &row.0,
                    line,
                    tagged,
                },
            );
            for (i, s) in self.src.iter().enumerate() {
                let merged = match s {
                    Src::Col(c) => rs.for_column(*c),
                    _ => rs.row.clone(),
                };
                self.styles[i] = merged.as_ref().map(cell_style_of);
            }
        }
        true
    }
}

impl RowSource for ViewRows {
    fn columns(&self) -> &[ExportColumn] {
        &self.cols
    }

    fn row_count(&self) -> u64 {
        self.order.len() as u64
    }

    fn next_row(&mut self) -> Result<Option<&[Value]>, ExportError> {
        self.check_source()?;
        let more = self.advance();
        // A read that failed inside `advance` stopped the tab; the row it built is blank.
        self.check_source()?;
        Ok(more.then_some(&self.vals[..]))
    }

    fn has_groups(&self) -> bool {
        !self.snap.levels.is_empty()
    }

    fn next_row_ex(&mut self) -> Result<Option<Row<'_>>, ExportError> {
        self.check_source()?;
        if !self.advance() {
            return Ok(None);
        }
        self.check_source()?;
        Ok(Some(Row {
            values: &self.vals,
            outline_level: self.level,
            styles: &self.styles,
            kinds: &self.kinds,
        }))
    }
}
