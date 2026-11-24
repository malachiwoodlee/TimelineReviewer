//! timeline-reviewer-query: the criteria language (parser, printer, SQL compiler, Rust
//! evaluator), the find-panel syntax, the matcher spec, and the view planner
//! (SPEC §3.6, §3.4.2, M4).

mod case_table;
pub mod casing;
pub mod collate;
pub mod complete;
pub mod datetime;
pub mod eval;
pub mod find;
pub mod fold;
pub mod funcs;
pub mod matcher;
pub mod numparse;
pub mod parse;
pub mod plan;
pub mod portable;
pub mod print;
pub mod schema;
pub mod sql;
pub mod udf;

pub use eval::{Evaluator, Row};
pub use funcs::MACROS_SQL;
pub use matcher::{MatchExpr, MatcherSpec, TermMode};
pub use parse::{ParseError, parse};
pub use plan::{HitSet, Plan, PlanContext, PlanError, SORT_KEY_PREFIX, plan};
pub use print::print;
pub use schema::{Clock, ColumnDef, Schema};
pub use udf::register_functions;
