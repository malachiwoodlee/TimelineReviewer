//! The Find across files window (S-07, S-12): a second webview window on the same UI bundle
//! (`?window=find`). Closing it hides it, so the terms and results stay for the next Tools ▸ Find.

use std::sync::mpsc;
use std::time::Duration;

use serde::Serialize;
use tauri::{
    AppHandle, Emitter, Listener, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use timeline_reviewer_core::FileId;

use crate::platform::OwnWebContext;

pub const LABEL: &str = "find";
const MAIN: &str = "main";
/// The event the main window listens for: open this file's tab on this term.
pub const OPEN_RESULT_EVENT: &str = "find-open-result";
/// The main window emits this once the term is applied to the tab.
pub const OPEN_RESULT_DONE_EVENT: &str = "find-open-result-done";
const OPEN_RESULT_WAIT: Duration = Duration::from_secs(15);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenResult<'a> {
    file_id: FileId,
    term: &'a str,
}

/// Shows the window, creating it on first use.
pub fn show<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    if let Some(w) = app.get_webview_window(LABEL) {
        w.show()?;
        return focus_after_show(app, &w);
    }
    let w = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html?window=find".into()))
        .title("Find")
        .inner_size(760.0, 560.0)
        .min_inner_size(480.0, 320.0)
        .theme(crate::menu::saved_theme(app))
        // Dropped files open in the main window only (X13).
        .disable_drag_drop_handler()
        .incognito(crate::platform::INCOGNITO)
        .own_web_context(app, LABEL)
        .visible(false)
        .build()?;
    crate::aux_windows::no_menu(&w)?;
    w.show()?;
    focus_after_show(app, &w)
}

/// Takes focus for `w`, which the caller has just shown. On Linux the show is only queued: tao's
/// `set_visible` posts a request that the main loop maps later. A `set_focus` made now (from the
/// menu handler, which already runs on the main thread, `run_on_main_thread` runs inline there)
/// finds the window unmapped and does nothing. A GLib idle callback runs after the queued show,
/// from either path. Elsewhere the show is immediate.
#[cfg(target_os = "linux")]
fn focus_after_show<R: Runtime>(app: &AppHandle<R>, w: &WebviewWindow<R>) -> tauri::Result<()> {
    let w = w.clone();
    app.run_on_main_thread(move || {
        gtk::glib::idle_add_local_once(move || {
            let _ = w.set_focus();
        });
    })?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn focus_after_show<R: Runtime>(_app: &AppHandle<R>, w: &WebviewWindow<R>) -> tauri::Result<()> {
    w.set_focus()
}

/// Hides the window instead of closing it.
pub fn hide<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.hide();
    }
}

/// How often a waiting open-result looks at the export.
const EXPORT_POLL: Duration = Duration::from_millis(100);

/// Sleeps in `poll` steps while `busy()` holds, unless `give_up()` says to stop.
fn wait_while(busy: impl Fn() -> bool, give_up: impl Fn() -> bool, poll: Duration) {
    while busy() && !give_up() {
        std::thread::sleep(poll);
    }
}

/// Tells the main window to open `file`'s tab on `term` and brings it forward. Returns when the main
/// window reports the term applied (or after `OPEN_RESULT_WAIT`, so a window that never answers
/// cannot hold the Find window's wait overlay).
pub fn open_result<R: Runtime>(app: &AppHandle<R>, file: FileId, term: &str) -> tauri::Result<()> {
    // An export is modal in TLE: the result opens after it ends, and the Find window's wait overlay
    // stays up until then. A quit ends the wait.
    let shared = app.try_state::<std::sync::Arc<crate::state::Shared>>();
    wait_while(
        || shared.as_ref().is_some_and(|s| s.export_busy()),
        || {
            shared
                .as_ref()
                .is_some_and(|s| s.exiting.load(std::sync::atomic::Ordering::SeqCst))
        },
        EXPORT_POLL,
    );
    let (tx, rx) = mpsc::channel();
    let listener = app.once(OPEN_RESULT_DONE_EVENT, move |_| {
        let _ = tx.send(());
    });
    if let Err(e) = app.emit_to(
        MAIN,
        OPEN_RESULT_EVENT,
        OpenResult {
            file_id: file,
            term,
        },
    ) {
        app.unlisten(listener);
        return Err(e);
    }
    if let Some(w) = app.get_webview_window(MAIN) {
        w.set_focus()?;
    }
    if rx.recv_timeout(OPEN_RESULT_WAIT).is_err() {
        app.unlisten(listener);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_open_result_waits_for_the_export_and_a_quit_ends_the_wait() {
        use std::cell::Cell;
        let polls = Cell::new(0);
        let busy = || {
            polls.set(polls.get() + 1);
            polls.get() <= 3
        };
        wait_while(busy, || false, Duration::from_millis(1));
        assert_eq!(polls.get(), 4, "looked until the export ended");
        let started = std::time::Instant::now();
        wait_while(|| true, || true, Duration::from_secs(60));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a quit does not wait"
        );
    }

    #[test]
    fn the_open_result_payload_is_camel_case() {
        let v = serde_json::to_value(OpenResult {
            file_id: FileId(7),
            term: "chrome",
        })
        .unwrap();
        assert_eq!(v, serde_json::json!({ "fileId": 7, "term": "chrome" }));
    }
}
