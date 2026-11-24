//! The load queue and wait-form text (X11, X12; TLE's load queue).
//!
//! One file loads at a time (D-8). There is no tab until a load finishes (X11) and no cancel
//! (X12): the queue empties only on exit or when a session opens. A generation counter
//! drops results that finish after a session opened. This struct is plain state; the engine
//! owns the worker thread and the wait-form events it drives from `wait_text`.

use crate::n0;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// Taken when a load starts; checked when it finishes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    generation: u64,
}

#[derive(Debug, Default)]
pub struct LoadQueue {
    queue: VecDeque<PathBuf>,
    generation: u64,
}

fn name_of(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

impl LoadQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue<I, S>(&mut self, paths: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<PathBuf>,
    {
        self.queue.extend(paths.into_iter().map(Into::into));
    }

    /// Next file to load, with its ticket and the wait-form text for it.
    pub fn pop(&mut self) -> Option<(PathBuf, Ticket, String)> {
        let p = self.queue.pop_front()?;
        let text = Self::wait_text(&name_of(&p), self.queue.len());
        Some((
            p,
            Ticket {
                generation: self.generation,
            },
            text,
        ))
    }

    /// Files still queued behind the current load.
    pub fn waiting(&self) -> usize {
        self.queue.len()
    }

    /// "Loading file <name>..." plus " (N more waiting)" when N > 0, N in .NET `N0` format
    /// ("1,234 more waiting"). Re-shown when the count changes while the file loads.
    pub fn wait_text(file_name: &str, more_waiting: usize) -> String {
        if more_waiting > 0 {
            let n = n0(more_waiting as u64);
            format!("Loading file {file_name}... ({n} more waiting)")
        } else {
            format!("Loading file {file_name}...")
        }
    }

    /// A session opened: drop everything queued and invalidate loads in flight.
    pub fn clear_for_session_open(&mut self) {
        self.queue.clear();
        self.generation += 1;
    }

    /// Exit: drop everything queued.
    pub fn clear_on_exit(&mut self) {
        self.queue.clear();
    }

    /// False when a session opened since `ticket` was taken: discard the result.
    pub fn is_current(&self, ticket: Ticket) -> bool {
        ticket.generation == self.generation
    }

    /// Messages line for a discarded stale result, logged at Information. `path` is the full
    /// path the load was queued with (TLE's load queue logs `fileName`, not its file name).
    pub fn stale_message(path: &str) -> String {
        timeline_reviewer_core::serilog::render_for_sink(
            "{FileName} was read for the previous session: not opened",
            &[path.into()],
        )
    }
}
