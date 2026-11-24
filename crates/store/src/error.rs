//! Store errors.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("duckdb: {0}")]
    Duck(duckdb::Error),
    #[error("arrow: {0}")]
    Arrow(#[from] arrow::error::ArrowError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// The running query was stopped through its `InterruptHandle` (P16).
    #[error("query interrupted")]
    Interrupted,
    #[error("invalid table definition: {0}")]
    Schema(String),
    #[error("column {column}: expected {expected}, got {got}")]
    TypeMismatch {
        column: String,
        expected: &'static str,
        got: &'static str,
    },
    /// Ingest must write rows in strictly increasing `line` order through one appender
    /// (SPEC 3.4.2).
    #[error("rows out of line order: line {line} follows line {previous}")]
    OutOfOrder { previous: u32, line: u32 },
    #[error("file {0} already has an open appender (one appender per file)")]
    AppenderOpen(u64),
    #[error("file {0} has no tables in this store")]
    UnknownFile(u64),
    #[error("a store is already open in {0}")]
    AlreadyOpen(String),
    /// `begin_ingest` on a table that already holds rows. Line order is enforced per
    /// writer, so a second writer could not keep `line` increasing (SPEC 3.4.2).
    #[error("file {0} already has rows: ingest writes a table once")]
    TableNotEmpty(u64),
    /// `ensure_sort_key` on a file that is still being ingested or holds no rows yet. The key
    /// is filled in one pass over the rows present, so a column added now would miss the rows
    /// an appender writes later (P6).
    #[error("file {file} is not ready for a sort key: {reason}")]
    SortKeyNotReady { file: u64, reason: &'static str },
    /// A store setting is out of range (for example `storeMemoryLimitMiB`).
    #[error("invalid store config: {0}")]
    Config(String),
}

/// True for the error DuckDB raises when `InterruptHandle::interrupt` stops a query. DuckDB
/// formats it as `INTERRUPT Error: Interrupted!`; the exception-type prefix is the only
/// reliable marker, because user text (`'INTERRUPT'::BIGINT`, a column named `INTERRUPTS`)
/// can put the word anywhere else in another error's message.
fn is_interrupt(e: &duckdb::Error) -> bool {
    matches!(
        e,
        duckdb::Error::DuckDBFailure(_, Some(msg)) if msg.starts_with("INTERRUPT Error")
    )
}

impl From<duckdb::Error> for StoreError {
    fn from(e: duckdb::Error) -> Self {
        if is_interrupt(&e) {
            StoreError::Interrupted
        } else {
            StoreError::Duck(e)
        }
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;
