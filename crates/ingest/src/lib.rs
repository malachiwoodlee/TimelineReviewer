//! timeline-reviewer-ingest: the file front end (SPEC §3.2, §3.5.2, §4.5 M2).
//!
//! `open` turns a path into a mapped, UTF-8, record-indexed source:
//!
//! 1. A file on a network or removable volume is copied to the cache first (§3.2 rule 3). A
//!    local file is cloned into the cache (`fclonefileat`/`FICLONE`, copy-on-write), else copied
//!    when the cache is local and the file fits `OpenOptions::snapshot_copy_max` and the free
//!    space: the open snapshots the evidence, and nothing the user does to the original can
//!    fault a mapping. With neither, the file is read in place with `pread` over the one
//!    descriptor `open` holds, never mapped, and `Opened::source_changed` is the change guard
//!    (amendment 12.7 R-B, R-C).
//! 2. `.xlsx`/`.xls` (path ends with those letters, any case, no dot needed) convert to a
//!    temporary TSV through calamine, first sheet only (rule 5).
//! 3. Fewer than two `File.ReadLines` lines is "No content" (TLE's file open).
//! 4. The encoding is a BOM (UTF-8, UTF-16/32), else the type's default: UTF-8, or Windows-1252
//!    for Sigcheck types (`OpenOptions::default_encoding`). Anything but UTF-8 is transcoded
//!    into the cache.
//! 5. The Generic CSV delimiter rules (O-14, O-15) pick the delimiter.
//! 6. `csv-core` builds the record index, one `u64` offset per accepted record (§3.4 `RecordIndex`),
//!    reading the file through a bounded window: memory does not grow with a field's size.
//!
//! The scanner works on bytes and never validates UTF-8: invalid bytes index fine and the page
//! builder decodes them as U+FFFD. Excel files carry no Line or Tag columns (D-4, `Opened::is_excel`).
//! A record is read at page time up to `scan::MAX_RECORD_BYTES` (4 MiB); a pathological giant
//! field is shown truncated there.

pub mod delimiter;
pub mod encoding;
pub mod excel;
mod held;
pub mod lines;
mod open;
pub mod paths;
pub mod queue;
pub mod scan;
pub mod source;
pub mod volume;

pub use held::{HeldReader, SourceHandle};
pub use open::{
    DEFAULT_SNAPSHOT_COPY_MAX, DelimiterMode, LoadFailure, OpenOptions, Opened, Origin,
    SIZE_WARNING_BYTES, Snapshot, loading_message, open, open_handle,
};
pub use source::{Backing, Bytes, CopyError, ReadError, Stamp};

use std::io;
use timeline_reviewer_core::MessageLevel;

/// `12345678` -> `12,345,678` (.NET `N0`).
pub(crate) fn n0(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[derive(Debug, thiserror::Error)]
pub enum IngestError {
    #[error("cannot read '{path}': {source}")]
    Io { path: String, source: io::Error },
    /// Zero bytes: "0 byte file detected. Skipping..." (no tab).
    #[error("file is empty")]
    Empty,
    /// Fewer than two `File.ReadLines` lines: "No content found in X! Aborting...". A file with
    /// two or more lines but no header or no data records is not an error: it gets an empty tab.
    #[error("no content: fewer than two lines")]
    NoContent,
    #[error("Excel conversion failed: {0}")]
    Excel(String),
    #[error("cancelled")]
    Cancelled,
    #[error("more than 4,294,967,295 records")]
    TooManyRecords,
    /// The source file's size or mtime moved, or it shrank, while `open` was working on
    /// it (amendment 12.7 R-C): the bytes read so far may come from two versions of the file.
    /// `doing` is what `open` was doing: "cloned", "copied", or "opened". The engine shows the
    /// R-C text for this variant without matching on a message string.
    #[error("'{path}' changed on disk while it was being {doing}")]
    Changed { path: String, doing: &'static str },
}

impl IngestError {
    /// The Messages line TLE writes for this failure (TLE's file open, X1).
    /// `path` is the full path as given (TLE's file open arg1), not the file name.
    pub fn tle_message(&self, path: &str) -> String {
        use timeline_reviewer_core::serilog::render_for_sink as r;
        match self {
            IngestError::Empty => r("0 byte file detected. Skipping...", &[]),
            IngestError::NoContent => r(
                "No content found in {FileName}! Aborting...",
                &[path.into()],
            ),
            IngestError::Excel(e) => r(
                "Error loading Excel spreadsheet. Try using EZViewer instead as it has better Excel support. Error: {Message}",
                &[e.into()],
            ),
            IngestError::Io { source, .. } => r(
                "Error loading file {FileName}: {Msg}",
                &[path.into(), source.to_string().into()],
            ),
            // The three below are this port's own failures; they reuse TLE's generic load-error line.
            IngestError::Changed { doing, .. } => r(
                "Error loading file {FileName}: {Msg}",
                &[
                    path.into(),
                    format!("the file changed on disk while it was being {doing}").into(),
                ],
            ),
            IngestError::Cancelled => r(
                "Error loading file {FileName}: {Msg}",
                &[path.into(), "cancelled".into()],
            ),
            IngestError::TooManyRecords => r(
                "Error loading file {FileName}: {Msg}",
                &[path.into(), "more than 4,294,967,295 records".into()],
            ),
        }
    }

    /// The level of that Messages line: `Log.Warning` for the two skip cases, `Log.Error` otherwise.
    pub fn level(&self) -> MessageLevel {
        match self {
            IngestError::Empty | IngestError::NoContent => MessageLevel::Warning,
            _ => MessageLevel::Error,
        }
    }

    pub(crate) fn io(path: &std::path::Path, source: io::Error) -> Self {
        IngestError::Io {
            path: path.display().to_string(),
            source,
        }
    }
}
