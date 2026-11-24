//! The Excel-style column popup's value list (F-06, P11): the distinct values of one column,
//! case-sensitive, in the text sort order (SPEC 3.6.1: CLDR root, tertiary, so `a` before `A`),
//! with no counts. Blank cells (null or empty text) are one `(Blanks)` entry the caller adds, so
//! they are not in the list. A search narrows the list in the engine (the .NET ignore-case
//! contains of S-09), and `limit` caps what crosses IPC.
//!
//! A timestamp column lists days, not instants: the popup shows them as a year, month, day tree.

use crate::EngineImpl;
use serde::Serialize;
use std::sync::Arc;
use timeline_reviewer_core::ipc::IpcError;
use timeline_reviewer_core::{ColumnType, FileId, LayoutFilter, Value};
use timeline_reviewer_store::{file_table, ident};

/// Ticks in one day (`TimeSpan.TicksPerDay`).
const TICKS_PER_DAY: i64 = 864_000_000_000;

/// One distinct value: the typed value the filter compares with, and the text the popup shows.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ValueItem {
    pub value: Value,
    pub text: String,
}

/// What `column_values` returns.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnValues {
    /// The column's type, so the popup knows whether to draw a date tree.
    pub ty: ColumnType,
    /// At most `limit` values, in display order. A timestamp column's values are the first tick
    /// of each day, and their text is `yyyy-MM-dd`.
    pub items: Vec<ValueItem>,
    /// How many distinct values match (before the cap).
    pub total: u64,
    /// Whether any row of the column is blank (null or empty text); the search does not change it.
    pub has_blanks: bool,
}

fn failed(e: impl std::fmt::Display) -> IpcError {
    IpcError::Failed {
        message: e.to_string(),
    }
}

/// A column's sorted distinct values, built once per file and column. A loaded file's rows never
/// change, so the list stays valid for the file's life (the view generation does not matter), and
/// every popup keystroke narrows this list in memory instead of asking the store again.
pub struct ValuesCache {
    pub ty: ColumnType,
    pub items: Vec<ValueItem>,
    pub has_blanks: bool,
}

impl EngineImpl {
    /// The cached sorted list of `column`, built on first use.
    fn values_cache(&self, file: FileId, column: &str) -> Result<Arc<ValuesCache>, IpcError> {
        let doc = self.doc(file)?;
        // R-C: the list is the tab's rows as they were read at the open. A tab whose source
        // changed shows none of them, and the build below is guarded again when it ends.
        doc.guard()?;
        let idx = doc
            .col_index(column)
            .ok_or_else(|| failed(format!("no values for column {column}")))?;
        let (name, ty) = (doc.cols[idx].name.clone(), doc.cols[idx].ty);
        let key = name.to_lowercase();
        if let Some(hit) = doc
            .values_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
        {
            return Ok(hit.clone());
        }
        let (tbl, c) = (file_table(file), ident(&name));
        let conn = doc.conn.lock().unwrap_or_else(|e| e.into_inner());
        let blank_pred = match ty {
            ColumnType::Text => format!("{c} IS NULL OR {c} = ''"),
            _ => format!("{c} IS NULL"),
        };
        let has_blanks = !conn
            .query_rows(
                &format!("SELECT 1 FROM {tbl} WHERE {blank_pred} LIMIT 1"),
                &[ColumnType::Int64],
            )
            .map_err(|e| {
                doc.note_store_error(&e);
                failed(e)
            })?
            .is_empty();
        // The distinct non-blank values; a timestamp column lists the first tick of each day.
        let source = match ty {
            ColumnType::Ticks => format!(
                "SELECT DISTINCT ({c} // {TICKS_PER_DAY}) * {TICKS_PER_DAY} AS v FROM {tbl} WHERE {c} IS NOT NULL"
            ),
            ColumnType::Text => {
                format!("SELECT DISTINCT {c} AS v FROM {tbl} WHERE {c} IS NOT NULL AND {c} <> ''")
            }
            _ => format!("SELECT DISTINCT {c} AS v FROM {tbl} WHERE {c} IS NOT NULL"),
        };
        let order = if ty == ColumnType::Text {
            "tl_sortkey(v), v"
        } else {
            "v"
        };
        let rows = conn
            .query_rows(&format!("SELECT v FROM ({source}) ORDER BY {order}"), &[ty])
            .map_err(|e| {
                doc.note_store_error(&e);
                failed(e)
            })?;
        drop(conn);
        doc.guard()?;
        let items = rows
            .into_iter()
            .filter_map(|mut r| r.pop())
            .map(|v| {
                let text = value_text(&v);
                ValueItem { value: v, text }
            })
            .collect();
        let built = Arc::new(ValuesCache {
            ty,
            items,
            has_blanks,
        });
        doc.values_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, built.clone());
        Ok(built)
    }

    /// Distinct values of `column` for the popup. `search` keeps values whose text contains it,
    /// ignoring case; `limit` caps the list.
    pub fn column_values(
        &self,
        file: FileId,
        column: &str,
        search: Option<&str>,
        limit: usize,
    ) -> Result<ColumnValues, IpcError> {
        let cache = self.values_cache(file, column)?;
        let search = search.filter(|s| !s.is_empty());
        let (items, total) = match search {
            None => (
                cache.items.iter().take(limit).cloned().collect::<Vec<_>>(),
                cache.items.len() as u64,
            ),
            Some(s) => {
                let needle = timeline_reviewer_query::fold::fold(s);
                let mut buf = String::new();
                let mut hits = Vec::new();
                let mut total = 0u64;
                for i in &cache.items {
                    buf.clear();
                    timeline_reviewer_query::fold::fold_into(&i.text, &mut buf);
                    if buf.contains(&needle) {
                        total += 1;
                        if hits.len() < limit {
                            hits.push(i.clone());
                        }
                    }
                }
                (hits, total)
            }
        };
        Ok(ColumnValues {
            ty: cache.ty,
            items,
            total,
            has_blanks: cache.has_blanks,
        })
    }
}

/// The popup's text for one value.
fn value_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Text(s) => s.clone(),
        Value::Int64(n) => n.to_string(),
        Value::UInt64(n) => n.to_string(),
        Value::Double(d) => timeline_reviewer_export::format_double_current(*d),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Ticks(t) => timeline_reviewer_query::datetime::format_ticks(t.0)[..10].to_string(),
        Value::Duration(d) => timeline_reviewer_export::format_duration(*d),
    }
}

impl EngineImpl {
    /// Keeps the layout in step with the filter UI (F-08, F-09): the filter panel's criteria and
    /// enable flag, and the recent-filter list. The layout save at close and quit writes them
    /// (L-02). The auto filter row's visibility is not saved: TLE turns the row on after every
    /// layout load.
    pub fn set_filter_state(
        &self,
        file: FileId,
        filter: Option<LayoutFilter>,
        recent_filters: Vec<String>,
    ) -> Result<(), IpcError> {
        let doc = self.doc(file)?;
        let mut l = doc.layout.lock().unwrap_or_else(|e| e.into_inner());
        l.filter = filter;
        l.recent_filters = recent_filters;
        Ok(())
    }
}
