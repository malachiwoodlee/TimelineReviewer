//! File ▸ Export ▸ Excel and CSV (SPEC E-01 to E-05). The command runs TLE's whole sequence:
//! the no-rows message, the save panel, the export on the blocking pool, and the success or
//! failure message. Every panel and message goes through `dialogs`, so a test build records them.

use crate::dialogs::{self, Level};
use crate::state::Shared;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use timeline_reviewer_core::FileId;
use timeline_reviewer_core::ipc::IpcError;
use timeline_reviewer_export::{
    EXPORT_DIALOG_TITLE, ExportError, ExportKind, FAILURE_TITLE, NO_DATA_MESSAGE, NO_DATA_TITLE,
    SUCCESS_TITLE, default_file_name, failure_message, success_message,
};

/// How an export ended, for the webview.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ExportOutcome {
    /// No visible rows: "No visible data to export" was shown.
    NoData,
    /// The save panel was cancelled, or another export was already running. Nothing is shown.
    Cancelled,
    Done {
        path: String,
        rows: u64,
    },
    /// "Could not export to <path>: <message>" was shown.
    Failed {
        path: String,
        message: String,
    },
}

/// What the webview hears while an export runs.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum ExportEvent {
    /// The panel was confirmed and writing begins: `total` data rows will be written (rows under
    /// collapsed groups included).
    Started { total: u64 },
    /// Rows written so far.
    Rows { rows: u64 },
}

fn kind_of(s: &str) -> Option<ExportKind> {
    match s {
        "csv" => Some(ExportKind::Csv),
        "xlsx" => Some(ExportKind::Xlsx),
        _ => None,
    }
}

fn extension(kind: ExportKind) -> &'static str {
    match kind {
        ExportKind::Csv => "csv",
        ExportKind::Xlsx => "xlsx",
    }
}

fn filter(kind: ExportKind) -> (&'static str, &'static [&'static str]) {
    match kind {
        ExportKind::Csv => ("CSV files", &["csv"]),
        ExportKind::Xlsx => ("Excel files", &["xlsx"]),
    }
}

/// `DefaultExt`: a name typed without an extension gets the format's.
fn with_extension(mut p: PathBuf, kind: ExportKind) -> PathBuf {
    if p.extension().is_none() {
        p.set_extension(extension(kind));
    }
    p
}

/// Exports the view of `file_id` at `generation`: `columns` are the visible columns' titles in
/// display order, `visible_rows` is the view's row count (zero shows TLE's "Export not
/// possible"). `progress` gets the rows written so far. Opens that arrived while it ran (Finder,
/// Dock, the open panels) are delivered once it ends.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_view(
    app: AppHandle,
    shared: State<'_, Arc<Shared>>,
    file_id: FileId,
    generation: u64,
    format: String,
    columns: Vec<String>,
    visible_rows: u64,
    progress: Channel<ExportEvent>,
) -> Result<ExportOutcome, IpcError> {
    let sh = shared.inner().clone();
    let outcome = run_export(
        &app,
        &sh,
        file_id,
        generation,
        format,
        columns,
        visible_rows,
        progress,
    )
    .await;
    // The export slot is free again here: what waited goes out.
    crate::opens::flush_held(&app, &sh);
    outcome
}

#[allow(clippy::too_many_arguments)]
async fn run_export(
    app: &AppHandle,
    shared: &Arc<Shared>,
    file_id: FileId,
    generation: u64,
    format: String,
    columns: Vec<String>,
    visible_rows: u64,
    progress: Channel<ExportEvent>,
) -> Result<ExportOutcome, IpcError> {
    let Some(kind) = kind_of(&format) else {
        return Err(IpcError::Failed {
            message: format!("unknown export format {format}"),
        });
    };
    if visible_rows == 0 {
        dialogs::alert(app, Level::Warning, NO_DATA_TITLE, NO_DATA_MESSAGE);
        return Ok(ExportOutcome::NoData);
    }
    let name = default_file_name(
        timeline_reviewer_core::wintz::local().now_local().ticks,
        kind,
    );
    let Some(_busy) = shared.begin_export() else {
        return Ok(ExportOutcome::Cancelled);
    };
    // No start folder in TLE (the current folder); in an AppImage the user's original folder.
    let start = crate::platform::dialog_start_dir();
    let Some(picked) =
        dialogs::save_file(app, EXPORT_DIALOG_TITLE, start, name, filter(kind)).await
    else {
        return Ok(ExportOutcome::Cancelled);
    };
    let path = with_extension(picked, kind);

    let (sh, out) = (shared.clone(), path.clone());
    let run = tauri::async_runtime::spawn_blocking(move || {
        let mut rows = |n: u64| {
            let _ = progress.send(ExportEvent::Rows { rows: n });
        };
        let mut total = |n: u64| {
            let _ = progress.send(ExportEvent::Started { total: n });
        };
        sh.engine.export_with_total(
            file_id,
            generation,
            kind,
            &out,
            &columns,
            false,
            None,
            Some(&mut rows),
            Some(&mut total),
        )
    })
    .await;

    let shown = path.display().to_string();
    let result = run
        .map_err(|e| ExportError::Source(e.to_string()))
        .and_then(|r| r);
    Ok(match result {
        Ok(summary) => {
            dialogs::alert(app, Level::Info, SUCCESS_TITLE, &success_message(&path));
            ExportOutcome::Done {
                path: shown,
                rows: summary.rows,
            }
        }
        Err(ExportError::Cancelled) => ExportOutcome::Cancelled,
        Err(e) => {
            let message = e.to_string();
            dialogs::alert(
                app,
                Level::Error,
                FAILURE_TITLE,
                &failure_message(&path, &message),
            );
            ExportOutcome::Failed {
                path: shown,
                message,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_map_to_kinds() {
        assert_eq!(kind_of("csv"), Some(ExportKind::Csv));
        assert_eq!(kind_of("xlsx"), Some(ExportKind::Xlsx));
        assert_eq!(kind_of("xls"), None);
    }

    #[test]
    fn a_name_without_an_extension_gets_one() {
        assert_eq!(
            with_extension(PathBuf::from("/tmp/out"), ExportKind::Csv),
            PathBuf::from("/tmp/out.csv")
        );
        assert_eq!(
            with_extension(PathBuf::from("/tmp/out.data"), ExportKind::Xlsx),
            PathBuf::from("/tmp/out.data")
        );
    }

    #[test]
    fn events_serialize_with_their_tag() {
        let started = serde_json::to_string(&ExportEvent::Started { total: 7 }).unwrap();
        assert_eq!(started, r#"{"event":"started","total":7}"#);
        let rows = serde_json::to_string(&ExportEvent::Rows { rows: 8192 }).unwrap();
        assert_eq!(rows, r#"{"event":"rows","rows":8192}"#);
    }
}
