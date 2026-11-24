//! The engine API trait (frozen at M1). `timeline-reviewer-engine` implements it; the Tauri
//! shell and the headless tests call it. No Tauri types appear here.
//!
//! Progress and Messages (SPEC §3.3): ingest and store threads report through an
//! [`EventSink`] the caller passes to `open_file`. The shell implements it over a
//! `tauri::ipc::Channel<StreamEvent>` (≤ 10 Hz for progress); tests implement it over a vector.
//! The engine never blocks on the sink.

use crate::ipc::{FetchPageRequest, FileSchema, IpcError, StreamEvent, ViewReady};
use crate::{FileId, ViewState};
use std::sync::Arc;

/// Receives ordered Rust-to-UI stream events: ingest progress, view-ready notices, and
/// Messages lines.
pub trait EventSink: Send + Sync {
    fn emit(&self, event: StreamEvent);
}

/// A sink that drops every event, for callers that don't care about progress.
#[derive(Clone, Copy, Debug, Default)]
pub struct NullSink;

impl EventSink for NullSink {
    fn emit(&self, _event: StreamEvent) {}
}

pub trait Engine: Send + Sync {
    /// Opens a file and starts ingest. Pages are available in file order immediately.
    /// `sink` receives this file's `IngestProgress`, `ViewReady`, and `Log` events until the
    /// file closes.
    fn open_file(&self, path: &str, sink: Arc<dyn EventSink>) -> Result<FileSchema, IpcError>;
    /// Stops ingest if it is running, drops the file's tables, and ends its events.
    fn close_file(&self, file: FileId) -> Result<(), IpcError>;
    /// Asks a running ingest to stop at the next batch boundary. No-op when ingest is done.
    fn cancel_ingest(&self, file: FileId) -> Result<(), IpcError>;
    /// Replaces the view; returns the new generation and counts.
    fn set_view_state(&self, file: FileId, view: ViewState) -> Result<ViewReady, IpcError>;
    /// One Arrow IPC stream message holding the requested page (§3.14 page format).
    fn fetch_page(&self, req: FetchPageRequest) -> Result<Vec<u8>, IpcError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct VecSink(Mutex<Vec<StreamEvent>>);

    impl EventSink for VecSink {
        fn emit(&self, event: StreamEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    #[test]
    fn sinks_are_object_safe_and_ordered() {
        let sink = Arc::new(VecSink::default());
        let dynamic: Arc<dyn EventSink> = sink.clone();
        for rows in [1, 2] {
            dynamic.emit(StreamEvent::IngestProgress {
                file_id: FileId(1),
                rows,
                bytes_done: 0,
                bytes_total: 0,
            });
        }
        NullSink.emit(StreamEvent::IngestProgress {
            file_id: FileId(1),
            rows: 3,
            bytes_done: 0,
            bytes_total: 0,
        });
        assert_eq!(sink.0.lock().unwrap().len(), 2);
    }
}
