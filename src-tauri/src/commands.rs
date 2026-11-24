//! The §3.14 command contract. Every command is `async` and runs engine work on the blocking
//! pool. Rejections are the wire `IpcError` (`{kind: ...}`), which the UI's `IpcRejection`
//! wraps. Row pages and tall-row lists go back as raw bytes through `tauri::ipc::Response`.

use crate::dialogs::{self, Level};
use crate::menu::{self, MenuState};
use crate::state::Shared;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::ipc::{Channel, Response};
use tauri::{AppHandle, State};
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::ipc::{
    FetchPageRequest, FetchTallRowsRequest, FileSchema, IpcError, SetViewStateRequest, StreamEvent,
    ViewReady,
};
use timeline_reviewer_core::{FileId, LayoutModel, MessageLevel};
use timeline_reviewer_engine::{FindResult, SessionFailure, StyleEntry};

type Sh<'a> = State<'a, Arc<Shared>>;

fn failed(e: impl std::fmt::Display) -> IpcError {
    IpcError::Failed {
        message: e.to_string(),
    }
}

/// Runs blocking engine work off the async runtime's threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, IpcError> + Send + 'static,
) -> Result<T, IpcError> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(failed)?
}

// ---- startup --------------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiReady {
    pub title: String,
    pub pending_opens: Vec<String>,
    /// Sessions that arrived while the webview loaded (command line, Finder): open these first.
    pub pending_sessions: Vec<String>,
    pub copy_column_headers: bool,
    pub copy_right_click: bool,
    pub multiline_tabs: bool,
    pub details_pane: bool,
    pub theme: String,
}

/// The webview is up: it hands over its channels and gets what arrived while it loaded. The
/// 250 ms Messages timer (A-12) starts here.
#[tauri::command]
pub async fn ui_ready(
    app: AppHandle,
    shared: Sh<'_>,
    events: Channel<StreamEvent>,
    messages: Channel<String>,
) -> Result<UiReady, IpcError> {
    shared.attach(events, messages);
    let s = shared.engine.tle_settings();
    menu::apply_settings(&app, &s);
    let pending = shared.take_ready();
    Ok(UiReady {
        title: shared.title.clone(),
        pending_opens: pending.paths,
        pending_sessions: pending.sessions,
        copy_column_headers: s.copy_column_headers,
        copy_right_click: s.copy_right_click,
        multiline_tabs: s.multiline_tabs,
        details_pane: s.details_pane.unwrap_or(false),
        theme: s.theme.clone(),
    })
}

/// Keeps the toggles that live in the Tools and View menus (A-02). They reach
/// `TLE_settings.xml` at exit, as in TLE (§3.9).
#[tauri::command]
pub async fn set_toggles(
    shared: Sh<'_>,
    copy_column_headers: bool,
    copy_right_click: bool,
    multiline_tabs: bool,
    details_pane: bool,
) -> Result<(), IpcError> {
    let mut s = shared.engine.tle_settings();
    s.copy_column_headers = copy_column_headers;
    s.copy_right_click = copy_right_click;
    s.multiline_tabs = multiline_tabs;
    s.details_pane = Some(details_pane);
    shared.engine.update_tle_settings(s);
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatSettings {
    pub date_time_format: String,
    pub font_name: String,
    pub font_size: String,
}

/// Tools ▸ Datetime format, Font, Font size (A-02).
#[tauri::command]
pub async fn get_format(shared: Sh<'_>) -> Result<FormatSettings, IpcError> {
    let s = shared.engine.tle_settings();
    Ok(FormatSettings {
        date_time_format: s.date_time_format,
        font_name: s.font_name,
        font_size: s.font_size,
    })
}

/// A font size TLE can read back: a whole number above zero (a fraction rounds).
pub fn whole_font_size(text: &str) -> Option<i32> {
    let n = text.trim().parse::<f64>().ok()?;
    (n.is_finite() && n >= 0.5 && n <= f64::from(i32::MAX)).then(|| n.round() as i32)
}

/// New tabs take the new date format; open tabs keep theirs (Z-01, X9). Saved at exit.
#[tauri::command]
pub async fn set_format(shared: Sh<'_>, f: FormatSettings) -> Result<(), IpcError> {
    let mut s = shared.engine.tle_settings();
    s.date_time_format = f.date_time_format;
    s.font_name = f.font_name;
    // TLE reads FontSize as a whole number and ignores one that is not above zero.
    if let Some(n) = whole_font_size(&f.font_size) {
        s.font_size = n.to_string();
    }
    shared.engine.update_tle_settings(s);
    Ok(())
}

/// View ▸ Show Debug messages (A-11): logs the switch; the level is not saved.
#[tauri::command]
pub async fn set_debug(shared: Sh<'_>, on: bool) -> Result<(), IpcError> {
    shared.debug.store(on, std::sync::atomic::Ordering::SeqCst);
    let text = if on {
        "Debugging enabled"
    } else {
        "Debugging disabled"
    };
    shared
        .engine
        .log_message(&*shared.sink(), MessageLevel::Info, text.into());
    Ok(())
}

#[tauri::command]
pub async fn set_menu_state(app: AppHandle, state: MenuState) -> Result<(), IpcError> {
    menu::apply_state(&app, &state);
    Ok(())
}

// ---- files and views ------------------------------------------------------------------------

#[tauri::command]
pub async fn open_file(shared: Sh<'_>, path: String) -> Result<FileSchema, IpcError> {
    let (sh, sink) = (shared.inner().clone(), shared.sink());
    blocking(move || sh.engine.open_file(&path, sink)).await
}

#[tauri::command]
pub async fn close_file(shared: Sh<'_>, file_id: FileId) -> Result<(), IpcError> {
    let sh = shared.inner().clone();
    blocking(move || sh.engine.close_file(file_id)).await
}

#[tauri::command]
pub async fn cancel_ingest(shared: Sh<'_>, file_id: FileId) -> Result<(), IpcError> {
    shared.engine.cancel_ingest(file_id)
}

#[tauri::command]
pub async fn set_view_state(
    shared: Sh<'_>,
    req: SetViewStateRequest,
) -> Result<ViewReady, IpcError> {
    let sh = shared.inner().clone();
    blocking(move || sh.engine.set_view_state(req.file_id, req.view)).await
}

#[tauri::command]
pub async fn fetch_page(shared: Sh<'_>, req: FetchPageRequest) -> Result<Response, IpcError> {
    let sh = shared.inner().clone();
    blocking(move || sh.engine.fetch_page(req))
        .await
        .map(Response::new)
}

#[tauri::command]
pub async fn fetch_tall_rows(
    shared: Sh<'_>,
    req: FetchTallRowsRequest,
) -> Result<Response, IpcError> {
    let sh = shared.inner().clone();
    blocking(move || sh.engine.fetch_tall_rows(req))
        .await
        .map(Response::new)
}

/// Go to line # (G-16, X10): the view row showing `line`, or null.
#[tauri::command]
pub async fn locate_line(
    shared: Sh<'_>,
    file_id: FileId,
    generation: u64,
    line: u32,
) -> Result<Option<u64>, IpcError> {
    let sh = shared.inner().clone();
    blocking(move || sh.engine.locate_line(file_id, generation, line)).await
}

/// Opens or closes the group row at view row `row` (R-03): a new generation with the new row count.
#[tauri::command]
pub async fn set_group_expanded_at(
    shared: Sh<'_>,
    file_id: FileId,
    generation: u64,
    row: u64,
    expanded: bool,
) -> Result<ViewReady, IpcError> {
    let sh = shared.inner().clone();
    blocking(move || {
        sh.engine
            .set_group_expanded_at(file_id, generation, row, expanded)
    })
    .await
}

/// Collapse all groups (R-05) or expand all: a new generation with the new row count.
#[tauri::command]
pub async fn set_all_groups_expanded(
    shared: Sh<'_>,
    file_id: FileId,
    generation: u64,
    expanded: bool,
) -> Result<ViewReady, IpcError> {
    let sh = shared.inner().clone();
    blocking(move || {
        sh.engine
            .set_all_groups_expanded(file_id, generation, expanded)
    })
    .await
}

/// Select next tagged row (T-03): the view row of the first tagged row after `after_row`, wrapping, or null.
#[tauri::command]
pub async fn next_tagged(
    shared: Sh<'_>,
    file_id: FileId,
    generation: u64,
    after_row: Option<u64>,
) -> Result<Option<u64>, IpcError> {
    let sh = shared.inner().clone();
    blocking(move || sh.engine.next_tagged(file_id, generation, after_row)).await
}

/// F3 and Shift+F3 in Search mode (S-03): the view row of the next or previous matching row, or null.
#[tauri::command]
pub async fn next_match(
    shared: Sh<'_>,
    file_id: FileId,
    generation: u64,
    from_row: Option<u64>,
    backward: bool,
) -> Result<Option<u64>, IpcError> {
    let sh = shared.inner().clone();
    blocking(move || {
        sh.engine
            .next_match(file_id, generation, from_row, backward)
    })
    .await
}

/// The visible columns changed in the grid (Column Chooser, Hide This Column): search covers
/// exactly these (S-05). The caller rebuilds the view afterwards.
#[tauri::command]
pub async fn set_visible_columns(
    shared: Sh<'_>,
    file_id: FileId,
    columns: Vec<String>,
) -> Result<(), IpcError> {
    shared.engine.set_visible_columns(file_id, &columns)
}

/// One row of the Find-across-files results grid: a file and a term it matched (S-07).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FindRow {
    pub file_id: FileId,
    pub file_name: String,
    pub full_file_name: String,
    pub term: String,
    pub hits: u64,
}

/// The whole answer of a Find across files run (S-08): the rows, the files that could not be
/// searched, and the time the search took.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FindResponse {
    pub rows: Vec<FindRow>,
    pub not_searched: Vec<String>,
    /// Files whose tab stopped (the source changed or failed to read, R-C, R-D). They get their
    /// own reason in the status line, not the Excel one.
    pub stopped: Vec<String>,
    pub seconds: f64,
}

/// Find across files (S-07 to S-10): every open file, one pass each. A term with no hits in a
/// file makes no row; an Excel file is named in `not_searched`.
#[tauri::command]
pub async fn find_across_files(
    shared: Sh<'_>,
    terms: Vec<String>,
) -> Result<FindResponse, IpcError> {
    let sh = shared.inner().clone();
    blocking(move || {
        let t0 = std::time::Instant::now();
        let results = sh.engine.find_across_files(&terms);
        Ok(find_response(results, t0.elapsed().as_secs_f64()))
    })
    .await
}

/// The grid's rows from the engine's per-file counts: one row per file and term with at least
/// one hit, and the skipped (Excel) files by name.
fn find_response(results: Vec<FindResult>, seconds: f64) -> FindResponse {
    let file_name = |p: &str| {
        std::path::Path::new(p)
            .file_name()
            .map_or_else(|| p.to_owned(), |n| n.to_string_lossy().into_owned())
    };
    let (mut rows, mut not_searched, mut stopped) = (Vec::new(), Vec::new(), Vec::new());
    for r in results {
        match r.hits {
            None if r.stopped => stopped.push(file_name(&r.path)),
            None => not_searched.push(file_name(&r.path)),
            Some(hits) => {
                for (term, n) in r.terms.iter().zip(hits) {
                    if n > 0 {
                        rows.push(FindRow {
                            file_id: r.file,
                            file_name: file_name(&r.path),
                            full_file_name: r.path.clone(),
                            term: term.clone(),
                            hits: n,
                        });
                    }
                }
            }
        }
    }
    FindResponse {
        rows,
        not_searched,
        stopped,
        seconds,
    }
}

#[cfg(test)]
mod find_tests {
    use super::*;

    fn result(id: u64, path: &str, terms: &[&str], hits: Option<&[u64]>) -> FindResult {
        FindResult {
            stopped: false,
            file: FileId(id),
            path: path.into(),
            terms: terms.iter().map(|t| (*t).to_owned()).collect(),
            hits: hits.map(<[u64]>::to_vec),
        }
    }

    #[test]
    fn rows_are_files_and_terms_with_hits_and_excel_files_are_named() {
        let r = find_response(
            vec![
                result(1, "/x/a.csv", &["chrome", "edge"], Some(&[3, 0])),
                result(2, "/x/b.xlsx", &["chrome", "edge"], None),
                result(3, "/y/c.csv", &["chrome", "edge"], Some(&[0, 5])),
            ],
            0.5,
        );
        let rows: Vec<_> = r
            .rows
            .iter()
            .map(|x| (x.file_id.0, x.file_name.as_str(), x.term.as_str(), x.hits))
            .collect();
        assert_eq!(rows, [(1, "a.csv", "chrome", 3), (3, "c.csv", "edge", 5)]);
        assert_eq!(r.rows[0].full_file_name, "/x/a.csv");
        assert_eq!(r.not_searched, ["b.xlsx"]);
        assert!(r.stopped.is_empty());
        assert_eq!(r.seconds, 0.5);
    }

    #[test]
    fn a_stopped_tab_is_named_apart_from_the_excel_files() {
        let mut gone = result(4, "/x/d.csv", &["t"], None);
        gone.stopped = true;
        let r = find_response(vec![result(2, "/x/b.xlsx", &["t"], None), gone], 0.0);
        assert_eq!(r.not_searched, ["b.xlsx"]);
        assert_eq!(r.stopped, ["d.csv"]);
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["stopped"], serde_json::json!(["d.csv"]));
    }

    #[test]
    fn the_response_is_camel_case_on_the_wire() {
        let v = serde_json::to_value(find_response(
            vec![result(9, "/a.csv", &["t"], Some(&[1]))],
            0.0,
        ))
        .unwrap();
        assert_eq!(v["notSearched"], serde_json::json!([]));
        assert_eq!(v["stopped"], serde_json::json!([]));
        assert_eq!(v["rows"][0]["fileId"], 9);
        assert_eq!(v["rows"][0]["fullFileName"], "/a.csv");
    }
}

/// Shows the Find window (Tools ▸ Find); it is created on first use and hidden, never closed.
#[tauri::command]
pub async fn show_find_window(app: AppHandle) -> Result<(), IpcError> {
    crate::find_window::show(&app).map_err(failed)
}

/// A double click on a Find result (S-07): the main window opens that file's tab on the term.
#[tauri::command]
pub async fn open_find_result(
    app: AppHandle,
    file_id: FileId,
    term: String,
) -> Result<(), IpcError> {
    // Returns once the main window has applied the term, so the Find window's wait overlay covers it.
    blocking(move || crate::find_window::open_result(&app, file_id, &term).map_err(failed)).await
}

#[tauri::command]
pub async fn set_tags(
    shared: Sh<'_>,
    file_id: FileId,
    lines: Vec<u32>,
    tagged: bool,
) -> Result<(), IpcError> {
    let sh = shared.inner().clone();
    blocking(move || sh.engine.set_tags(file_id, &lines, tagged)).await
}

/// A run of view rows, `first` through `last` inclusive (the UI's `RowRange`).
#[derive(Deserialize)]
pub struct RowRange {
    first: u64,
    last: u64,
}

/// Flips the tag of every row in `ranges` of the view `generation`; resolves with the number of
/// rows that changed. M20: a select-all on 2M rows is two numbers over IPC, not two million Lines.
#[tauri::command]
pub async fn toggle_tags(
    shared: Sh<'_>,
    file_id: FileId,
    generation: u64,
    ranges: Vec<RowRange>,
) -> Result<u64, IpcError> {
    let sh = shared.inner().clone();
    let ranges: Vec<(u64, u64)> = ranges.iter().map(|r| (r.first, r.last)).collect();
    blocking(move || sh.engine.toggle_tags(file_id, generation, &ranges)).await
}

#[tauri::command]
pub async fn tagged_lines(shared: Sh<'_>, file_id: FileId) -> Result<Vec<u32>, IpcError> {
    shared.engine.tagged_lines(file_id)
}

#[tauri::command]
pub async fn style_table(shared: Sh<'_>, file_id: FileId) -> Result<Vec<StyleEntry>, IpcError> {
    shared.engine.style_table(file_id)
}

/// Replaces the tab's format rules and rebuilds the rule value sets (Unique/Duplicate rules run a
/// query over the file, so this runs off the main thread). The caller re-fetches `style_table`
/// and drops its cached pages.
#[tauri::command]
pub async fn set_format_rules(
    shared: Sh<'_>,
    file_id: FileId,
    rules: Vec<timeline_reviewer_core::FormatRule>,
) -> Result<(), IpcError> {
    let sh = shared.inner().clone();
    blocking(move || sh.engine.set_format_rules(file_id, rules)).await
}

/// The rules in `Settings/GlobalFormatRules.xml`, for the Global format rules window.
#[tauri::command]
pub async fn global_format_rules(
    shared: Sh<'_>,
) -> Result<Vec<timeline_reviewer_core::FormatRule>, IpcError> {
    shared.engine.global_format_rules()
}

/// Saves the global rules and their column list; tabs opened afterwards copy them.
#[tauri::command]
pub async fn save_global_format_rules(
    shared: Sh<'_>,
    rules: Vec<timeline_reviewer_core::FormatRule>,
    columns: Vec<(String, timeline_reviewer_core::ColumnType)>,
) -> Result<(), IpcError> {
    shared.engine.save_global_format_rules(rules, columns)
}

#[tauri::command]
pub async fn get_layout(shared: Sh<'_>, file_id: FileId) -> Result<LayoutModel, IpcError> {
    shared.engine.layout(file_id)
}

/// Saves the tab's layout (L-02). The live rule order changes (global rules move behind the
/// tab's own), so the caller re-fetches `style_table` and drops its cached pages.
#[tauri::command]
pub async fn save_layout(
    shared: Sh<'_>,
    file_id: FileId,
    snapshot: Option<timeline_reviewer_core::LayoutSnapshot>,
) -> Result<Option<String>, IpcError> {
    let sh = shared.inner().clone();
    blocking(move || {
        sh.engine
            .save_layout_with(file_id, snapshot.as_ref())
            .map(|p| p.map(|p| p.to_string_lossy().into_owned()))
    })
    .await
}

/// What the grid starts from when a tab opens (L-01, L-03, L-04, G-11): the layout's view, the
/// column widths it names (the rest get Best Fit), and the pinned column.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutOpen {
    pub view: timeline_reviewer_core::ViewState,
    pub widths: std::collections::BTreeMap<String, u32>,
    pub first_pinned: Option<String>,
}

#[tauri::command]
pub async fn layout_open(shared: Sh<'_>, file_id: FileId) -> Result<LayoutOpen, IpcError> {
    let layout = shared.engine.layout(file_id)?;
    // The filter panel seeds its own filter and recent list from the layout, and the find text
    // is emptied after every load (§3.7.1): only sort and groups start the view here.
    let mut view = shared.engine.initial_view(file_id)?;
    view.filter = None;
    view.find = None;
    Ok(LayoutOpen {
        view,
        widths: layout
            .columns
            .iter()
            .filter_map(|c| c.width.map(|w| (c.field.clone(), w)))
            .collect(),
        first_pinned: shared.engine.first_pinned(file_id)?,
    })
}

/// Tabs opened or closed since the session was opened or saved (N-06); Quit asks this.
#[tauri::command]
pub async fn session_dirty(shared: Sh<'_>) -> Result<bool, IpcError> {
    Ok(shared.engine.session_dirty())
}

#[tauri::command]
pub async fn set_session_dirty(shared: Sh<'_>, dirty: bool) -> Result<(), IpcError> {
    shared.engine.set_session_dirty(dirty);
    Ok(())
}

// ---- clipboard ------------------------------------------------------------------------------

/// A rectangle of the selection: view rows and display-column indexes (the Line and Tag columns
/// count as columns, as `columns` lists them).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyRange {
    pub row: u64,
    pub height: u64,
    pub col: usize,
    pub width: usize,
}

/// Copy builds the text in Rust and writes the clipboard from Rust (§3.14): cells never cross
/// IPC. Several ranges (⌘-click) join one after another; the header line comes first, once.
/// Returns the number of characters copied.
#[tauri::command]
pub async fn copy_selection(
    app: AppHandle,
    shared: Sh<'_>,
    file_id: FileId,
    generation: u64,
    ranges: Vec<CopyRange>,
    columns: Vec<String>,
    headers: bool,
) -> Result<usize, IpcError> {
    let sh = shared.inner().clone();
    let text = blocking(move || {
        let mut out = String::new();
        for (i, r) in ranges.iter().enumerate() {
            let end = (r.col + r.width).min(columns.len());
            let cols = columns.get(r.col..end).unwrap_or_default();
            out.push_str(&sh.engine.copy_text(
                file_id,
                generation,
                r.row..r.row + r.height,
                cols,
                headers && i == 0,
            )?);
        }
        Ok(out)
    })
    .await?;
    let n = text.chars().count();
    clipboard_write(&app, text).await?;
    Ok(n)
}

#[tauri::command]
pub async fn write_clipboard(app: AppHandle, text: String) -> Result<(), IpcError> {
    clipboard_write(&app, text).await
}

/// Writes the system clipboard. On macOS this is the clipboard plugin (arboard). On Linux it is the
/// GTK clipboard, the one WebKit's own copy writes: arboard's Wayland path needs the wlr/ext
/// data-control protocol, which GNOME's compositor does not offer, and its X11 fallback through
/// Xwayland does not reach a Wayland paste (tle-ry9.51: Ctrl+C in the find box copied nothing on
/// GNOME Wayland while Ctrl+Insert, WebKit's copy, worked). GTK is not thread-safe, so the write runs
/// on the main thread.
#[cfg(target_os = "linux")]
async fn clipboard_write(app: &AppHandle, text: String) -> Result<(), IpcError> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
        clipboard.set_text(&text);
        let _ = tx.send(());
    })
    .map_err(failed)?;
    // The main thread's closure takes microseconds; the wait is short.
    rx.recv().map_err(failed)
}

#[cfg(not(target_os = "linux"))]
async fn clipboard_write(app: &AppHandle, text: String) -> Result<(), IpcError> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard().write_text(text).map_err(failed)
}

// ---- sessions -------------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFileOut {
    pub path: String,
    pub tagged_lines: Vec<i32>,
}

/// What `open_session` tells the UI (SPEC O-05, D-21).
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SessionOpen {
    /// Parsed: close every tab, then open these files in order and apply the tags.
    Opened { files: Vec<SessionFileOut> },
    /// TLE caught it: the error is in Messages and nothing changed. The UI shows Messages.
    Caught,
    /// The uncaught NullReferenceException: state was reset and the UI closed its tabs; a modal
    /// alert already showed the .NET message. Nothing is sent anywhere (D-21).
    Crashed { message: String },
}

/// The window title with a session open (N-03): `<title> | Session: <path>`.
pub fn session_title(base: &str, session: Option<&std::path::Path>) -> String {
    match session {
        Some(p) => format!("{base} | Session: {}", p.display()),
        None => base.to_owned(),
    }
}

/// Puts the session path in the main window's title.
fn show_session_title(app: &AppHandle, shared: &Shared, session: &std::path::Path) {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_title(&session_title(&shared.title, Some(session)));
        // The title bar's proxy icon stands for the session file (N-03).
        crate::platform::set_represented_file(&w, session);
    }
}

#[tauri::command]
pub async fn open_session(
    app: AppHandle,
    shared: Sh<'_>,
    path: String,
) -> Result<SessionOpen, IpcError> {
    let (sh, sink) = (shared.inner().clone(), shared.sink());
    let opened = std::path::PathBuf::from(&path);
    let r =
        blocking(move || Ok(sh.engine.open_session(std::path::Path::new(&path), &*sink))).await?;
    Ok(match r {
        Ok(s) => {
            // The engine set the active project and cleared the load queue.
            show_session_title(&app, &shared, &opened);
            SessionOpen::Opened {
                files: s
                    .files
                    .into_iter()
                    .map(|f| SessionFileOut {
                        path: f.path,
                        tagged_lines: f.tagged_lines,
                    })
                    .collect(),
            }
        }
        Err(SessionFailure::Caught { .. }) => SessionOpen::Caught,
        Err(SessionFailure::CrashReport { message }) => SessionOpen::Crashed { message },
    })
}

/// TLE's Exceptionless handler after the uncaught NullReferenceException: a modal alert with
/// .NET's message (D-21). The webview calls this once it has closed its tabs, so the crash
/// alert comes after `CloseAllTabs`, as in `session open`.
#[tauri::command]
pub async fn crash_alert(app: AppHandle, message: String) -> Result<(), IpcError> {
    dialogs::alert(&app, Level::Error, "Unhandled exception", &message);
    Ok(())
}

/// Session ▸ Save: asks where, then writes every listed file with its tagged Lines.
/// Returns the path, or null when the panel was cancelled.
#[tauri::command]
pub async fn save_session(
    app: AppHandle,
    shared: Sh<'_>,
    file_ids: Vec<FileId>,
    paths: Vec<String>,
) -> Result<Option<String>, IpcError> {
    // Save writes straight to the open session file; with none open it asks (N-06).
    let out = match shared.engine.active_project_file() {
        Some(p) => p,
        None => {
            // The panel proposes no name, as TLE's does.
            let picked = dialogs::save_session_file(&app, "Save session", String::new()).await;
            let Some(mut out) = picked else {
                return Ok(None);
            };
            if out.extension().is_none() {
                out.set_extension(timeline_reviewer_sessions::SESSION_EXTENSION);
            }
            out
        }
    };
    let mut files = Vec::new();
    for (id, path) in file_ids.iter().zip(paths) {
        let lines = shared.engine.tagged_lines(*id)?;
        files.push(timeline_reviewer_sessions::SessionFile {
            path,
            tagged_lines: lines.into_iter().map(|l| l as i32).collect(),
        });
    }
    // An open session that no tab changed and that has no tabs now is not emptied: the exit
    // prompt must never turn a session file into {"SessionFiles":{}}.
    if files.is_empty() && !shared.engine.session_dirty() && out.exists() {
        return Ok(Some(out.to_string_lossy().into_owned()));
    }
    timeline_reviewer_sessions::write_session(&out, &timeline_reviewer_sessions::Session { files })
        .map_err(failed)?;
    // The saved file is now the open session: the next Save writes to it, and the title shows it.
    shared.engine.set_active_project(Some(out.clone()));
    shared.engine.set_session_dirty(false);
    show_session_title(&app, &shared, &out);
    Ok(Some(out.to_string_lossy().into_owned()))
}

// ---- dialogs --------------------------------------------------------------------------------

/// B-07 "Really close all open tabs?" titled "Open files: N", Yes and No.
#[tauri::command]
pub async fn confirm_close_all(app: AppHandle, count: usize) -> Result<bool, IpcError> {
    Ok(dialogs::confirm(
        &app,
        &format!("Open files: {count}"),
        "Really close all open tabs?",
    )
    .await)
}

/// What the exit prompts decided (A-09).
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExitChoice {
    /// Yes to "Are you sure you want to exit?".
    pub proceed: bool,
    /// Yes to "Save session before exiting?", asked only with a changed open session.
    pub save_session: bool,
}

/// TLE asks to save only with a session file open (`_activeProjectFile`) and changed
/// (`_projectDirty`).
pub fn session_prompt_needed(dirty: bool, has_session_file: bool) -> bool {
    dirty && has_session_file
}

/// The two Quit questions, TLE's way: always "Are you sure you want to exit?" (Please confirm,
/// Yes and No, No the default); after Yes, "Save session before exiting?" only when a session file
/// is open and changed. The webview saves the session and the layouts and then calls `quit_app`.
#[tauri::command]
pub async fn exit_prompt(app: AppHandle, shared: Sh<'_>) -> Result<ExitChoice, IpcError> {
    use std::sync::atomic::Ordering;
    // The quit fallback (lib.rs `watch_quit`) waits while a prompt is on screen.
    shared.exit_prompts_open.fetch_add(1, Ordering::SeqCst);
    let choice = exit_prompt_inner(&app, &shared).await;
    shared.exit_prompts_open.fetch_sub(1, Ordering::SeqCst);
    if !choice.proceed {
        // "No": the quit is cancelled, so its fallback watcher retires.
        shared.exit_generation.fetch_add(1, Ordering::SeqCst);
    }
    Ok(choice)
}

async fn exit_prompt_inner(app: &AppHandle, shared: &crate::state::Shared) -> ExitChoice {
    let app = app.clone();
    let sure = dialogs::confirm_default_no(&app, dialogs::EXIT_TITLE, dialogs::EXIT_PROMPT).await;
    if !sure {
        return ExitChoice {
            proceed: false,
            save_session: false,
        };
    }
    let changed = session_prompt_needed(
        shared.engine.session_dirty(),
        shared.engine.active_project_file().is_some(),
    );
    let save_session = changed
        && dialogs::confirm_default_no(&app, dialogs::EXIT_TITLE, dialogs::SAVE_SESSION_PROMPT)
            .await;
    ExitChoice {
        proceed: true,
        save_session,
    }
}

/// The exit prompts are answered: from here the app quits, and a webview that never calls
/// `quit_app` cannot hold it open.
#[tauri::command]
pub async fn begin_exit(app: AppHandle) -> Result<(), IpcError> {
    crate::begin_exit(&app);
    Ok(())
}

#[tauri::command]
pub async fn show_message(app: AppHandle, title: String, text: String) -> Result<(), IpcError> {
    dialogs::alert(&app, Level::Info, &title, &text);
    Ok(())
}

/// Paths in the order TLE's Open files list shows them: the culture compare, as the grid's
/// text sort uses (B-10).
#[tauri::command]
pub async fn sort_paths(paths: Vec<String>) -> Result<Vec<String>, IpcError> {
    Ok(menu::sorted_paths(paths))
}

// ---- e2e only -------------------------------------------------------------------------------

/// The dialogs a test build would have shown, oldest first; the record is emptied.
#[cfg(feature = "e2e")]
#[tauri::command]
pub async fn e2e_take_dialogs(
    shared: Sh<'_>,
) -> Result<Vec<crate::dialogs::record::Recorded>, IpcError> {
    Ok(shared.take_dialogs())
}

/// Sets the answers a test build gives to confirmations and panels.
#[cfg(feature = "e2e")]
#[tauri::command]
pub async fn e2e_set_dialogs(
    shared: Sh<'_>,
    canned: crate::dialogs::record::Canned,
) -> Result<(), IpcError> {
    shared.set_canned(canned);
    Ok(())
}

/// What the system clipboard holds, read from Rust.
#[cfg(feature = "e2e")]
#[tauri::command]
pub async fn e2e_read_clipboard(app: AppHandle) -> Result<String, IpcError> {
    #[cfg(target_os = "linux")]
    {
        // The same clipboard the copy command writes (see `clipboard_write`).
        let (tx, rx) = std::sync::mpsc::channel();
        app.run_on_main_thread(move || {
            let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
            let _ = tx.send(clipboard.wait_for_text().map(|s| s.to_string()));
        })
        .map_err(failed)?;
        rx.recv()
            .map_err(failed)?
            .ok_or_else(|| failed("the clipboard holds no text"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        use tauri_plugin_clipboard_manager::ClipboardExt;
        app.clipboard().read_text().map_err(failed)
    }
}

/// Runs the menu click `id` as if the user chose it (the native menu itself cannot be driven).
#[cfg(feature = "e2e")]
#[tauri::command]
pub async fn e2e_menu_click(app: AppHandle, id: String) -> Result<(), IpcError> {
    menu::click(&app, &id);
    Ok(())
}

/// The main window's title, for the session-title spec (N-03).
#[cfg(feature = "e2e")]
#[tauri::command]
pub async fn e2e_window_title(app: AppHandle) -> Result<String, IpcError> {
    use tauri::Manager;
    match app.get_webview_window("main") {
        Some(w) => w.title().map_err(failed),
        None => Ok(String::new()),
    }
}

/// The webview finished saving layouts (L-02): quit now.
#[tauri::command]
pub async fn quit_app(app: AppHandle) -> Result<(), IpcError> {
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod session_tests {
    use super::*;

    #[test]
    fn the_title_shows_the_session_path_in_the_original_pattern() {
        assert_eq!(
            session_title("TimelineReviewer v0.1.0", None),
            "TimelineReviewer v0.1.0"
        );
        assert_eq!(
            session_title(
                "TimelineReviewer v0.1.0",
                Some(std::path::Path::new("/cases/a.tle_sess"))
            ),
            "TimelineReviewer v0.1.0 | Session: /cases/a.tle_sess"
        );
    }

    #[test]
    fn font_size_is_a_whole_number_above_zero() {
        assert_eq!(whole_font_size("12"), Some(12));
        assert_eq!(whole_font_size(" 13.4 "), Some(13));
        assert_eq!(whole_font_size("0"), None);
        assert_eq!(whole_font_size("-3"), None);
        assert_eq!(whole_font_size("abc"), None);
        assert_eq!(whole_font_size("1e99"), None);
    }

    #[test]
    fn session_panels_start_on_the_desktop_with_both_filters() {
        let d = dialogs::desktop_dir().expect("HOME is set");
        if cfg!(target_os = "linux") {
            // $HOME when there is no desktop folder, else the XDG one (possibly localized).
            let home = std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME is set"));
            assert!(d == home || d.is_dir(), "{d:?}");
        } else {
            assert!(d.ends_with("Desktop"));
        }
        let names: Vec<&str> = dialogs::SESSION_FILTERS.iter().map(|f| f.0).collect();
        assert_eq!(
            names,
            [
                "TimelineReviewer project files (*.tle_sess)",
                "TimelineReviewer session files (*.tle_sess)"
            ]
        );
        assert!(dialogs::SESSION_FILTERS.iter().all(|f| f.1 == ["tle_sess"]));
    }
}
