//! Shared types for TimelineReviewer (SPEC §3.1).
//!
//! FROZEN at M1: changes to this crate's public API, the engine trait, or `ipc` need
//! review, because every crate and the frontend compile against them.

pub mod engine;
pub mod fold;
mod fold_table;
pub mod ipc;
pub mod numfmt;
pub mod serilog;
pub mod types;
pub mod wintz;
mod wintz_data;
pub mod wire;

pub use types::*;
