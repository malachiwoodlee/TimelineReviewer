//! Typed columns, the Arrow schema for a file's table, and a builder that turns core
//! `RowValues` into the `RecordBatch` the appender takes (SPEC 3.4.3).

use crate::error::{Result, StoreError};
use arrow::array::{
    ArrayBuilder, ArrayRef, BooleanBuilder, Float64Builder, Int64Builder, RecordBatch,
    StringBuilder, UInt32Builder, UInt64Builder,
};
use arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use std::sync::Arc;
use timeline_reviewer_core::{ColumnType, Line, RowValues, Value};

/// One typed column of a file's table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnDef {
    pub name: String,
    pub ty: ColumnType,
}

impl ColumnDef {
    pub fn new(name: impl Into<String>, ty: ColumnType) -> Self {
        Self {
            name: name.into(),
            ty,
        }
    }
}

/// The DuckDB column type for a column (SPEC 3.4.3). Ticks and durations are `BIGINT`.
pub fn duck_type(ty: ColumnType) -> &'static str {
    match ty {
        ColumnType::Text => "VARCHAR",
        ColumnType::Int64 | ColumnType::Ticks | ColumnType::Duration => "BIGINT",
        ColumnType::UInt64 => "UBIGINT",
        ColumnType::Double => "DOUBLE",
        ColumnType::Bool => "BOOLEAN",
    }
}

/// The Arrow type the appender takes for a column.
pub fn arrow_type(ty: ColumnType) -> DataType {
    match ty {
        ColumnType::Text => DataType::Utf8,
        ColumnType::Int64 | ColumnType::Ticks | ColumnType::Duration => DataType::Int64,
        ColumnType::UInt64 => DataType::UInt64,
        ColumnType::Double => DataType::Float64,
        ColumnType::Bool => DataType::Boolean,
    }
}

/// `line UInt32` (not null) followed by the typed columns, all nullable (D-1).
pub fn arrow_schema(cols: &[ColumnDef]) -> SchemaRef {
    let mut fields = vec![Field::new("line", DataType::UInt32, false)];
    fields.extend(
        cols.iter()
            .map(|c| Field::new(&c.name, arrow_type(c.ty), true)),
    );
    Arc::new(Schema::new(fields))
}

/// The name of the row id column in every `f<id>` table. It is reserved: no typed column
/// may use it, ignoring ASCII case (DuckDB identifiers fold ASCII only, so `Line`, `LINE`,
/// and `line` are one name while `LİNE` is another).
///
/// Contract for ingest and the file-type layer: a source header that collides with it (a
/// generic CSV with a `Line` column, say) must be renamed before it reaches `ColumnDef`.
/// [`safe_column_names`] does that deterministically.
pub const RESERVED_LINE_COLUMN: &str = "line";

/// The app's own Tag column. The store keeps no column for it (tags live outside the file
/// table), so a typed column may still use the name, but [`safe_columns`] renames a source
/// header that equals it (ignoring ASCII case) so the grid never shows two `Tag` columns.
pub const RESERVED_TAG_COLUMN: &str = "tag";

/// DuckDB's identifier comparison: ASCII case-insensitive, other characters exact
/// (verified against DuckDB 1.5.6: `"É"` and `"é"` are two distinct columns).
fn fold(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// Renames source headers so they are valid, distinct typed columns, and drops blank ones.
///
/// A blank header (empty or whitespace only, .NET `string.IsNullOrWhiteSpace`) is dropped,
/// as TLE's generic CSV loader leaves such a column out of every row (SPEC O-16,
/// `[TFP GenericCsv.cs:99-122]`: `if (string.IsNullOrWhiteSpace(names[i])) continue;`).
/// The result holds one name per *non-blank* header, in order. A loader that keeps source
/// fields by position must skip the same columns: use [`safe_columns`], which marks them.
///
/// A header equal to the reserved `line` or `tag` column (ignoring ASCII case) or to an
/// earlier header gets the first free suffix `_2`, `_3`, ... (so `Line` becomes `Line_2`,
/// `Tag` becomes `Tag_2`, and a second `Name` becomes `Name_2`). Other headers pass through
/// unchanged.
///
/// UNVERIFIED against TLE: the notes do not say how Timeline Explorer treats a `Line`
/// header in a generic CSV, so the suffix scheme is ours. Revisit if the Q8 black-box run
/// shows what TLE does.
pub fn safe_column_names<S: AsRef<str>>(headers: &[S]) -> Vec<String> {
    safe_columns(headers).into_iter().flatten().collect()
}

/// Like [`safe_column_names`] but position-aligned with `headers`: `None` marks a blank
/// header whose column TLE drops (O-16), so the loader skips that source field.
pub fn safe_columns<S: AsRef<str>>(headers: &[S]) -> Vec<Option<String>> {
    let mut taken: std::collections::HashSet<String> = std::collections::HashSet::from([
        RESERVED_LINE_COLUMN.to_owned(),
        RESERVED_TAG_COLUMN.to_owned(),
    ]);
    // First pass: every header that keeps its name claims it, so a renamed header never
    // lands on a name a later header owns.
    let mut keep = vec![false; headers.len()];
    for (i, h) in headers.iter().enumerate() {
        let h = h.as_ref();
        if h.chars().all(char::is_whitespace) {
            continue;
        }
        if taken.insert(fold(h)) {
            keep[i] = true;
        }
    }
    let mut out = Vec::with_capacity(headers.len());
    for (i, h) in headers.iter().enumerate() {
        let h = h.as_ref();
        if h.chars().all(char::is_whitespace) {
            out.push(None);
            continue;
        }
        if keep[i] {
            out.push(Some(h.to_owned()));
            continue;
        }
        let mut n = 2u32;
        let name = loop {
            let cand = format!("{h}_{n}");
            if taken.insert(fold(&cand)) {
                break cand;
            }
            n += 1;
        };
        out.push(Some(name));
    }
    out
}

pub(crate) fn validate_columns(cols: &[ColumnDef]) -> Result<()> {
    if cols.is_empty() {
        return Err(StoreError::Schema("no columns".into()));
    }
    let mut seen = std::collections::HashSet::new();
    for c in cols {
        let folded = fold(&c.name);
        if c.name.is_empty() {
            return Err(StoreError::Schema("empty column name".into()));
        }
        if folded == RESERVED_LINE_COLUMN {
            return Err(StoreError::Schema(
                "`line` is reserved for the row id column".into(),
            ));
        }
        if !seen.insert(folded) {
            return Err(StoreError::Schema(format!(
                "duplicate column name `{}` (names compare ignoring ASCII case)",
                c.name
            )));
        }
    }
    Ok(())
}

enum ColBuilder {
    Text(StringBuilder),
    Int(Int64Builder),
    UInt(UInt64Builder),
    Double(Float64Builder),
    Bool(BooleanBuilder),
}

fn value_kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "Null",
        Value::Text(_) => "Text",
        Value::Int64(_) => "Int64",
        Value::UInt64(_) => "UInt64",
        Value::Double(_) => "Double",
        Value::Bool(_) => "Bool",
        Value::Ticks(_) => "Ticks",
        Value::Duration(_) => "Duration",
    }
}

fn type_kind(ty: ColumnType) -> &'static str {
    match ty {
        ColumnType::Text => "Text",
        ColumnType::Int64 => "Int64",
        ColumnType::UInt64 => "UInt64",
        ColumnType::Double => "Double",
        ColumnType::Bool => "Bool",
        ColumnType::Ticks => "Ticks",
        ColumnType::Duration => "Duration",
    }
}

/// Builds one `RecordBatch` from typed rows. Values must match their column's type; `Null`
/// fits any column. Typed values only, never display text (SPEC 3.4.2).
pub struct BatchBuilder {
    cols: Vec<ColumnDef>,
    schema: SchemaRef,
    line: UInt32Builder,
    builders: Vec<ColBuilder>,
}

impl BatchBuilder {
    pub fn new(cols: &[ColumnDef]) -> Result<Self> {
        validate_columns(cols)?;
        let builders = cols
            .iter()
            .map(|c| match c.ty {
                ColumnType::Text => ColBuilder::Text(StringBuilder::new()),
                ColumnType::Int64 | ColumnType::Ticks | ColumnType::Duration => {
                    ColBuilder::Int(Int64Builder::new())
                }
                ColumnType::UInt64 => ColBuilder::UInt(UInt64Builder::new()),
                ColumnType::Double => ColBuilder::Double(Float64Builder::new()),
                ColumnType::Bool => ColBuilder::Bool(BooleanBuilder::new()),
            })
            .collect();
        Ok(Self {
            cols: cols.to_vec(),
            schema: arrow_schema(cols),
            line: UInt32Builder::new(),
            builders,
        })
    }

    pub fn len(&self) -> usize {
        self.line.len()
    }

    pub fn is_empty(&self) -> bool {
        self.line.len() == 0
    }

    /// Appends one row. On a type error the builder is left unchanged.
    pub fn push(&mut self, line: Line, row: &RowValues) -> Result<()> {
        if row.0.len() != self.cols.len() {
            return Err(StoreError::Schema(format!(
                "row has {} values, table has {} columns",
                row.0.len(),
                self.cols.len()
            )));
        }
        for (c, v) in self.cols.iter().zip(&row.0) {
            let ok = matches!(
                (c.ty, v),
                (_, Value::Null)
                    | (ColumnType::Text, Value::Text(_))
                    | (ColumnType::Int64, Value::Int64(_))
                    | (ColumnType::UInt64, Value::UInt64(_))
                    | (ColumnType::Double, Value::Double(_))
                    | (ColumnType::Bool, Value::Bool(_))
                    | (ColumnType::Ticks, Value::Ticks(_))
                    | (ColumnType::Duration, Value::Duration(_))
            );
            if !ok {
                return Err(StoreError::TypeMismatch {
                    column: c.name.clone(),
                    expected: type_kind(c.ty),
                    got: value_kind(v),
                });
            }
        }
        self.line.append_value(line);
        for (b, v) in self.builders.iter_mut().zip(&row.0) {
            match (b, v) {
                (ColBuilder::Text(b), Value::Text(s)) => b.append_value(s),
                (ColBuilder::Int(b), Value::Int64(n) | Value::Duration(n)) => b.append_value(*n),
                (ColBuilder::Int(b), Value::Ticks(t)) => b.append_value(t.0),
                (ColBuilder::UInt(b), Value::UInt64(n)) => b.append_value(*n),
                (ColBuilder::Double(b), Value::Double(x)) => b.append_value(*x),
                (ColBuilder::Bool(b), Value::Bool(x)) => b.append_value(*x),
                (ColBuilder::Text(b), _) => b.append_null(),
                (ColBuilder::Int(b), _) => b.append_null(),
                (ColBuilder::UInt(b), _) => b.append_null(),
                (ColBuilder::Double(b), _) => b.append_null(),
                (ColBuilder::Bool(b), _) => b.append_null(),
            }
        }
        Ok(())
    }

    /// Finishes the batch and resets the builder for the next one.
    pub fn finish(&mut self) -> Result<RecordBatch> {
        let mut arrays: Vec<ArrayRef> = vec![Arc::new(self.line.finish())];
        for b in &mut self.builders {
            arrays.push(match b {
                ColBuilder::Text(b) => Arc::new(b.finish()),
                ColBuilder::Int(b) => Arc::new(b.finish()),
                ColBuilder::UInt(b) => Arc::new(b.finish()),
                ColBuilder::Double(b) => Arc::new(b.finish()),
                ColBuilder::Bool(b) => Arc::new(b.finish()),
            });
        }
        Ok(RecordBatch::try_new(self.schema.clone(), arrays)?)
    }
}
