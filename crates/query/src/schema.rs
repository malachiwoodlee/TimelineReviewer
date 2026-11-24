//! What the planner and evaluator need to know about a file's columns and the clock.

use timeline_reviewer_core::ColumnType;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnDef {
    pub name: String,
    pub ty: ColumnType,
    /// Visible columns are the search scope (S-05).
    pub visible: bool,
}

impl ColumnDef {
    pub fn new(name: &str, ty: ColumnType) -> Self {
        Self {
            name: name.to_string(),
            ty,
            visible: true,
        }
    }
}

/// Typed columns of one file, in definition order. The store table is `f<fileID>`.
/// `Line` (BIGINT view of the `line` column) and `Tag` (membership in `t<fileID>`) are virtual
/// columns the criteria language can reference when the file doesn't define them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Schema {
    pub columns: Vec<ColumnDef>,
}

impl Schema {
    pub fn new(columns: Vec<ColumnDef>) -> Self {
        Self { columns }
    }

    /// Index of the first column whose name equals `name`, ignoring case.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| {
            c.name.eq_ignore_ascii_case(name) || c.name.to_lowercase() == name.to_lowercase()
        })
    }
}

/// The only place the clock enters a result (§3.6.1): the Mac's clock, in UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    /// `UtcNow` in ticks.
    pub now_ticks: i64,
    /// First day of the week, 0 = Sunday.
    pub week_start: u8,
}

impl Clock {
    pub fn new(now_ticks: i64) -> Self {
        Self {
            now_ticks,
            week_start: 0,
        }
    }
}
