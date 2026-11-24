//! The .NET `OrdinalIgnoreCase` fold now lives in `timeline-reviewer-core` (`fold`), because
//! the ingest crate orders folder entries by it too. This module re-exports it unchanged, so
//! `timeline_reviewer_query::fold::*` keeps its API and behavior.

pub use timeline_reviewer_core::fold::*;
