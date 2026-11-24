//! The filter UI's commands (M11): criteria text to and from the AST, completion for the Filter
//! Editor's text view, the popup's value lists, and the layout's filter state. The criteria
//! language lives in `crates/query`; the UI never parses it.

use crate::state::Shared;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::State;
use timeline_reviewer_core::ipc::IpcError;
use timeline_reviewer_core::{FileId, FilterNode, LayoutFilter};
use timeline_reviewer_engine::values::ColumnValues;
use timeline_reviewer_query::complete::{CompletionKind, complete};

type Sh<'a> = State<'a, Arc<Shared>>;

fn failed(e: impl std::fmt::Display) -> IpcError {
    IpcError::Failed {
        message: e.to_string(),
    }
}

/// The text to AST step of the Filter Editor. A parse error carries its message and the UTF-16
/// offset the editor underlines, so it is an `Ok` value, not an IPC failure.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ParsedCriteria {
    Ok { node: FilterNode },
    Error { message: String, pos: usize },
}

/// Criteria text to a `FilterNode` (blank text is no filter).
#[tauri::command]
pub async fn criteria_parse(text: String) -> Result<ParsedCriteria, IpcError> {
    if text.trim().is_empty() {
        return Ok(ParsedCriteria::Error {
            message: "Empty criteria".into(),
            pos: 0,
        });
    }
    Ok(match timeline_reviewer_query::parse(&text) {
        Ok(node) => ParsedCriteria::Ok { node },
        Err(e) => ParsedCriteria::Error {
            message: e.message,
            // The parser's byte offset, as the UTF-16 offset JavaScript indexes with.
            pos: text
                .get(..e.pos.min(text.len()))
                .map_or(0, |s| s.encode_utf16().count()),
        },
    })
}

/// A `FilterNode` to its criteria text.
#[tauri::command]
pub async fn criteria_print(node: FilterNode) -> Result<String, IpcError> {
    Ok(timeline_reviewer_query::print(&node))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionOut {
    pub label: String,
    pub kind: &'static str,
    pub insert: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionsOut {
    pub from: usize,
    pub to: usize,
    pub items: Vec<CompletionOut>,
}

/// Suggestions for the Filter Editor's text view at `caret` (UTF-16 units), with the file's
/// column names.
#[tauri::command]
pub async fn criteria_complete(
    shared: Sh<'_>,
    file_id: FileId,
    text: String,
    caret: usize,
    force: bool,
) -> Result<CompletionsOut, IpcError> {
    let schema = shared.engine.schema(file_id)?;
    let names: Vec<&str> = schema.columns.iter().map(|c| c.name.as_str()).collect();
    let c = complete(&text, caret, &names, force);
    Ok(CompletionsOut {
        from: c.from,
        to: c.to,
        items: c
            .items
            .into_iter()
            .map(|i| CompletionOut {
                label: i.label,
                kind: match i.kind {
                    CompletionKind::Column => "column",
                    CompletionKind::Function => "function",
                    CompletionKind::Keyword => "keyword",
                },
                insert: i.insert,
            })
            .collect(),
    })
}

/// The Values tab of the column popup (F-06): distinct values, searched and capped in Rust.
#[tauri::command]
pub async fn column_values(
    shared: Sh<'_>,
    file_id: FileId,
    column: String,
    search: Option<String>,
    limit: usize,
) -> Result<ColumnValues, IpcError> {
    let sh = shared.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        sh.engine
            .column_values(file_id, &column, search.as_deref(), limit)
    })
    .await
    .map_err(failed)?
}

/// What the layout keeps of the filter UI (F-08, F-09).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterState {
    pub filter: Option<LayoutFilter>,
    pub recent_filters: Vec<String>,
}

#[tauri::command]
pub async fn set_filter_state(
    shared: Sh<'_>,
    file_id: FileId,
    state: FilterState,
) -> Result<(), IpcError> {
    shared
        .engine
        .set_filter_state(file_id, state.filter, state.recent_filters)
}
