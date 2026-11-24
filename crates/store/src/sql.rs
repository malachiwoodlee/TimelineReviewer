//! Names and quoting for the SQL the store and the planner write (SPEC 3.4.2).

use timeline_reviewer_core::FileId;

/// Double-quotes an identifier, doubling embedded quotes.
pub fn ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Single-quotes a string literal, doubling embedded quotes.
pub fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// The typed table for a file: `f<id>(line, columns...)`.
pub fn file_table(file: FileId) -> String {
    format!("f{}", file.0)
}

/// The tags table: `t<id>(line PRIMARY KEY)`.
pub fn tag_table(file: FileId) -> String {
    format!("t{}", file.0)
}

/// The per-generation search-hit table: `s<id>_g<generation>(line UINTEGER)`, TEMP on the
/// connection that runs the queries. The planner joins it with
/// `SEMI JOIN s<id>_g<generation> USING (line)`.
pub fn hit_table(file: FileId, generation: u64) -> String {
    format!("s{}_g{}", file.0, generation)
}

/// Prefix shared by every hit table of one file (`s<id>_g`).
pub(crate) fn hit_prefix(file: FileId) -> String {
    format!("s{}_g", file.0)
}
