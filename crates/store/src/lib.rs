//! timeline-reviewer-store: the DuckDB store (SPEC 3.4).
//!
//! One database file per app run, typed values only, one appender per file, per-file
//! `f<id>` / `t<id>` tables, and per-generation TEMP `s<id>_g<gen>` hit tables.

mod batch;
mod error;
mod sql;
mod store;

pub use batch::{
    BatchBuilder, ColumnDef, RESERVED_LINE_COLUMN, arrow_schema, arrow_type, duck_type,
    safe_column_names, safe_columns,
};
pub use error::{Result, StoreError};
pub use sql::{file_table, hit_table, ident, literal, tag_table};
pub use store::{
    Conn, IngestWriter, InitConn, InterruptHandle, MIN_MEMORY_LIMIT_MIB, MemoryClamp, Param,
    SORT_KEY_PREFIX, Store, StoreConfig, physical_ram_mib,
};

pub use duckdb::Connection;

/// Opens an in-memory DuckDB database (smoke tests only; the app uses [`Store`]).
pub fn open_in_memory() -> duckdb::Result<Connection> {
    Connection::open_in_memory()
}
