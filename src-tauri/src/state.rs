//! Shared shell state: the engine, the UI's channels, and what arrived before the UI was ready.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tauri::ipc::Channel;
use timeline_reviewer_core::engine::EventSink;
use timeline_reviewer_core::ipc::StreamEvent;
use timeline_reviewer_engine::EngineImpl;

use crate::menu::MenuState;
use crate::opens::Opens;

pub struct Shared {
    pub engine: EngineImpl,
    events: Mutex<Option<Channel<StreamEvent>>>,
    messages: Mutex<Option<Channel<String>>>,
    /// Paths delivered (command line, Finder, drop) before the webview called `ui_ready`.
    pending_opens: Mutex<Opens>,
    /// The menu state last applied; an unchanged state is not applied again (it rebuilds items).
    menu_state: Mutex<Option<MenuState>>,
    #[cfg(feature = "e2e")]
    dialogs: Mutex<Vec<crate::dialogs::record::Recorded>>,
    #[cfg(feature = "e2e")]
    canned: Mutex<crate::dialogs::record::Canned>,
    ready: AtomicBool,
    /// Set while an export (its save panel included) runs.
    export_busy: AtomicBool,
    pub debug: AtomicBool,
    /// Set once an exit began, so a second close or ⌘Q does not restart it.
    pub exiting: AtomicBool,
    /// Exit prompts (`exit_prompt`) currently on screen; the quit fallback waits while any shows.
    pub exit_prompts_open: AtomicUsize,
    /// Which quit request the fallback watcher belongs to; a newer request or a "No" answer
    /// bumps it, which retires the older watcher.
    pub exit_generation: AtomicU64,
    pub title: String,
}

impl Shared {
    pub fn new(engine: EngineImpl, title: String) -> Arc<Shared> {
        Arc::new(Shared {
            engine,
            events: Mutex::new(None),
            messages: Mutex::new(None),
            pending_opens: Mutex::new(Opens::default()),
            menu_state: Mutex::new(None),
            #[cfg(feature = "e2e")]
            dialogs: Mutex::new(Vec::new()),
            #[cfg(feature = "e2e")]
            canned: Mutex::new(Default::default()),
            ready: AtomicBool::new(false),
            export_busy: AtomicBool::new(false),
            debug: AtomicBool::new(false),
            exiting: AtomicBool::new(false),
            exit_prompts_open: AtomicUsize::new(0),
            exit_generation: AtomicU64::new(0),
            title,
        })
    }

    /// The sink every engine call uses: events reach the UI's channel once it exists.
    pub fn sink(self: &Arc<Self>) -> Arc<dyn EventSink> {
        Arc::new(Forward(self.clone()))
    }

    pub fn attach(&self, events: Channel<StreamEvent>, messages: Channel<String>) {
        *self.events.lock().unwrap_or_else(|e| e.into_inner()) = Some(events);
        *self.messages.lock().unwrap_or_else(|e| e.into_inner()) = Some(messages);
    }

    pub fn send_messages(&self, text: String) {
        if let Some(c) = self
            .messages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            let _ = c.send(text);
        }
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }

    /// True while an export runs.
    pub fn export_busy(&self) -> bool {
        self.export_busy.load(Ordering::SeqCst)
    }

    /// Claims the single export slot; `None` when an export already runs. Dropping the guard frees
    /// it; the caller then flushes what waited with `take_held`.
    pub fn begin_export(self: &Arc<Self>) -> Option<ExportGuard> {
        (!self.export_busy.swap(true, Ordering::SeqCst)).then(|| ExportGuard(self.clone()))
    }

    /// Queues paths until the UI is ready and no export runs (TLE's export dialog is modal, so an
    /// open cannot change the view under it); returns false when the caller should emit them now.
    pub fn queue_opens(&self, opens: &mut Opens) -> bool {
        let mut q = self.pending_opens.lock().unwrap_or_else(|e| e.into_inner());
        if self.is_ready() && !self.export_busy() {
            return false;
        }
        q.paths.append(&mut opens.paths);
        q.sessions.append(&mut opens.sessions);
        true
    }

    /// Marks the UI ready and returns what was queued.
    pub fn take_ready(&self) -> Opens {
        let mut q = self.pending_opens.lock().unwrap_or_else(|e| e.into_inner());
        self.ready.store(true, Ordering::SeqCst);
        std::mem::take(&mut *q)
    }

    /// The webview is loading a page: opens queue again until that page calls `ui_ready`.
    pub fn page_loading(&self) {
        let _q = self.pending_opens.lock().unwrap_or_else(|e| e.into_inner());
        self.ready.store(false, Ordering::SeqCst);
    }

    /// What waited for an export to end; empty while the UI is not ready or an export still runs.
    pub fn take_held(&self) -> Opens {
        let mut q = self.pending_opens.lock().unwrap_or_else(|e| e.into_inner());
        if !self.is_ready() || self.export_busy() {
            return Opens::default();
        }
        std::mem::take(&mut *q)
    }

    /// Records `state` as applied; false when it equals the last applied state.
    pub fn menu_changed(&self, state: &MenuState) -> bool {
        let mut last = self.menu_state.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref() == Some(state) {
            return false;
        }
        *last = Some(state.clone());
        true
    }

    /// The last menu state the UI sent, when it has sent one.
    pub fn last_menu_state(&self) -> Option<MenuState> {
        self.menu_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[cfg(feature = "e2e")]
    pub fn record_dialog(&self, kind: &str, title: &str, text: &str) {
        self.dialogs.lock().unwrap_or_else(|e| e.into_inner()).push(
            crate::dialogs::record::Recorded {
                kind: kind.into(),
                title: title.into(),
                text: text.into(),
            },
        );
    }

    #[cfg(feature = "e2e")]
    pub fn take_dialogs(&self) -> Vec<crate::dialogs::record::Recorded> {
        std::mem::take(&mut *self.dialogs.lock().unwrap_or_else(|e| e.into_inner()))
    }

    #[cfg(feature = "e2e")]
    pub fn canned(&self) -> crate::dialogs::record::Canned {
        self.canned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[cfg(feature = "e2e")]
    pub fn set_canned(&self, c: crate::dialogs::record::Canned) {
        *self.canned.lock().unwrap_or_else(|e| e.into_inner()) = c;
    }
}

/// Holds the export slot until dropped.
pub struct ExportGuard(Arc<Shared>);

impl Drop for ExportGuard {
    fn drop(&mut self) {
        self.0.export_busy.store(false, Ordering::SeqCst);
    }
}

struct Forward(Arc<Shared>);

impl EventSink for Forward {
    fn emit(&self, event: StreamEvent) {
        if let Some(c) = self
            .0
            .events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            let _ = c.send(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opens::Opens;
    use timeline_reviewer_engine::EngineConfig;

    fn shared(name: &str) -> Arc<Shared> {
        let d = std::env::temp_dir().join(format!("tle-state-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cfg = EngineConfig::new(d.join("cache"), d.join("data"));
        Shared::new(EngineImpl::new(cfg).unwrap(), "t".into())
    }

    fn one(p: &str) -> Opens {
        Opens::files(vec![p.to_string()])
    }

    /// : the UI registers its listeners, then calls `ui_ready`. Everything that arrives
    /// before that call waits here and comes back from it, in order; nothing is emitted early.
    #[test]
    fn opens_before_ui_ready_queue_in_order_and_flush_once() {
        let sh = shared("flush");
        let mut a = one("/a.csv");
        let mut b = Opens {
            paths: vec!["/b.csv".into()],
            sessions: vec!["/s.tle_sess".into()],
        };
        assert!(sh.queue_opens(&mut a), "queued: the UI is not ready");
        assert!(sh.queue_opens(&mut b));
        assert!(!sh.is_ready());
        let flushed = sh.take_ready();
        assert_eq!(flushed.paths, ["/a.csv", "/b.csv"]);
        assert_eq!(flushed.sessions, ["/s.tle_sess"]);
        assert!(sh.is_ready());
        // A second ui_ready (webview reload) gets nothing twice.
        assert!(sh.take_ready().is_empty());
    }

    /// A reload leaves a page with no listener: opens queue until the new page calls `ui_ready`,
    /// which flushes them once.
    #[test]
    fn a_page_reload_queues_opens_until_the_new_page_is_ready() {
        let sh = shared("reload");
        sh.take_ready();
        sh.page_loading();
        assert!(!sh.is_ready());
        let mut o = one("/during-reload.csv");
        assert!(sh.queue_opens(&mut o), "queued: no page is listening");
        assert_eq!(sh.take_ready().paths, ["/during-reload.csv"]);
        assert!(sh.is_ready());
    }

    /// While an export runs opens wait (the export dialog is modal in TLE); the end of the export
    /// releases them in order, and one export runs at a time.
    #[test]
    fn opens_wait_for_a_running_export_and_come_back_after_it() {
        let sh = shared("export");
        sh.take_ready();
        let guard = sh.begin_export().expect("free");
        assert!(sh.begin_export().is_none(), "one export at a time");
        let mut a = one("/a.csv");
        let mut s = Opens {
            paths: Vec::new(),
            sessions: vec!["/s.tle_sess".into()],
        };
        assert!(sh.queue_opens(&mut a));
        assert!(sh.queue_opens(&mut s));
        assert!(sh.take_held().is_empty(), "still exporting");
        drop(guard);
        let held = sh.take_held();
        assert_eq!(held.paths, ["/a.csv"]);
        assert_eq!(held.sessions, ["/s.tle_sess"]);
        assert!(sh.take_held().is_empty());
        let mut late = one("/late.csv");
        assert!(!sh.queue_opens(&mut late), "free again: emitted at once");
        assert!(sh.begin_export().is_some());
    }

    /// Opens held for an export stay queued when the page is not ready, for `ui_ready` to flush.
    #[test]
    fn held_opens_wait_for_a_ready_page() {
        let sh = shared("held-not-ready");
        let guard = sh.begin_export().expect("free");
        let mut o = one("/x.csv");
        assert!(sh.queue_opens(&mut o));
        drop(guard);
        assert!(sh.take_held().is_empty(), "no page is listening yet");
        assert_eq!(sh.take_ready().paths, ["/x.csv"]);
    }

    /// After `ui_ready` an open is emitted at once (the listener is already registered), and
    /// `queue_opens` leaves the paths with the caller.
    #[test]
    fn opens_after_ui_ready_are_not_queued() {
        let sh = shared("after");
        sh.take_ready();
        let mut o = one("/late.csv");
        assert!(!sh.queue_opens(&mut o));
        assert_eq!(o.paths, ["/late.csv"]);
        assert!(sh.take_ready().is_empty());
    }
}
