//! Shared fixtures: a typed table with nulls, odd text, and edge ticks, loaded into DuckDB
//! for the conformance and planner tests.
#![allow(dead_code)]

use duckdb::Connection;
use timeline_reviewer_core::{ColumnType, Ticks, Value};
use timeline_reviewer_query::datetime::{self, parse_datetime};
use timeline_reviewer_query::{ColumnDef, Schema};

pub fn schema() -> Schema {
    Schema::new(vec![
        ColumnDef::new("Name", ColumnType::Text),
        ColumnDef::new("Tool", ColumnType::Text),
        ColumnDef::new("Count", ColumnType::Int64),
        ColumnDef::new("Big", ColumnType::UInt64),
        ColumnDef::new("Score", ColumnType::Double),
        ColumnDef::new("Flag", ColumnType::Bool),
        ColumnDef::new("Ts", ColumnType::Ticks),
        ColumnDef::new("Dur", ColumnType::Duration),
    ])
}

pub fn ticks_of(s: &str) -> i64 {
    parse_datetime(s).unwrap_or_else(|| panic!("bad date {s}"))
}

/// `now` for tests: 2024-06-15 14:30:00 UTC (a Saturday).
pub fn now() -> i64 {
    ticks_of("2024-06-15 14:30:00")
}

pub fn rows() -> Vec<Vec<Value>> {
    let names: Vec<Option<&str>> = vec![
        Some("Alpha"),
        Some("alpha"),
        Some("BETA"),
        Some("beta gamma"),
        Some("Émile"),
        Some("émile"),
        Some("straße"),
        Some(""),
        None,
        Some("O'Neil"),
        Some("LogFile|Exec"),
        Some("  padded  "),
        Some("Zeta42"),
        Some("100"),
        Some("12.5"),
        Some("Alpha"),
    ];
    let tools: Vec<Option<&str>> = vec![
        Some("EZ Tools"),
        Some("Chainsaw"),
        Some("Axiom"),
        Some("Hayabusa"),
        None,
    ];
    let counts: Vec<Option<i64>> = vec![
        Some(-5),
        Some(0),
        Some(1),
        Some(2),
        Some(3),
        Some(10),
        Some(42),
        Some(4624),
        Some(-100),
        None,
        Some(7),
    ];
    let bigs: Vec<Option<u64>> = vec![Some(0), Some(1), Some(u64::MAX), Some(5), Some(100), None];
    let scores: Vec<Option<f64>> = vec![
        Some(-1.5),
        Some(0.0),
        Some(0.5),
        Some(1.5),
        Some(2.5),
        Some(std::f64::consts::PI),
        Some(100.0),
        Some(-0.25),
        Some(1000.0),
        None,
        Some(49.0),
    ];
    let flags: Vec<Option<bool>> = vec![Some(true), Some(false), None];
    let ts: Vec<Option<i64>> = [
        "0001-01-01 00:00:00",
        "1601-01-01 00:00:00",
        "1970-01-01 00:00:00",
        "2000-02-29 12:34:56.7891234",
        "2020-01-31 10:00:00",
        "2023-12-31 23:59:59",
        "2024-06-15 14:30:00",
        "2024-06-10 08:00:00",
        "2024-06-01 00:00:00",
        "2024-05-20 17:45:30.5",
        "2023-03-05 06:07:08.1234567",
    ]
    .iter()
    .map(|s| Some(ticks_of(s)))
    .chain([
        Some(datetime::MAX_TICKS),
        Some(621_355_968_000_000_000 - 1),
        Some(-12_345),
        None,
    ])
    .collect();
    let durs: Vec<Option<i64>> = vec![
        Some(0),
        Some(36_000_000_000),
        Some(863_999_999_999),
        Some(-500_000_000),
        None,
        Some(90_000_000_000),
    ];
    (0..64usize)
        .map(|i| {
            let pick = |len: usize, k: usize| {
                let h = (i as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                    ^ (k as u64 + 1).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
                let h = (h ^ (h >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                ((h >> 32) as usize) % len
            };
            vec![
                names[pick(names.len(), 1)].map_or(Value::Null, |s| Value::Text(s.into())),
                tools[pick(tools.len(), 2)].map_or(Value::Null, |s| Value::Text(s.into())),
                counts[pick(counts.len(), 3)].map_or(Value::Null, Value::Int64),
                bigs[pick(bigs.len(), 4)].map_or(Value::Null, Value::UInt64),
                scores[pick(scores.len(), 5)].map_or(Value::Null, Value::Double),
                flags[pick(flags.len(), 6)].map_or(Value::Null, Value::Bool),
                ts[pick(ts.len(), 7)].map_or(Value::Null, |t| Value::Ticks(Ticks(t))),
                durs[pick(durs.len(), 8)].map_or(Value::Null, Value::Duration),
            ]
        })
        .collect()
}

/// Display text for display-text filters: numbers as Rust prints them, ticks in the default
/// 7-digit format.
pub fn display(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::Text(s) => Some(s.clone()),
        Value::Int64(n) => Some(n.to_string()),
        Value::UInt64(n) => Some(n.to_string()),
        Value::Double(d) => Some(format!("{d}")),
        Value::Bool(true) => Some("True".into()),
        Value::Bool(false) => Some("False".into()),
        Value::Ticks(t) => Some(datetime::format_ticks(t.0)),
        Value::Duration(d) => Some(datetime::format_time(*d)),
    }
}

pub fn sql_literal(v: &Value) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Text(s) => format!("'{}'", s.replace('\'', "''")),
        Value::Int64(n) | Value::Duration(n) => n.to_string(),
        Value::UInt64(n) => n.to_string(),
        Value::Double(d) => format!("CAST({d:?} AS DOUBLE)"),
        Value::Bool(b) => b.to_string().to_uppercase(),
        Value::Ticks(t) => t.0.to_string(),
    }
}

/// A DuckDB connection with the planner's functions and macros, but no tables.
pub fn bare() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    timeline_reviewer_query::register_functions(&conn).unwrap();
    conn.execute_batch(timeline_reviewer_query::funcs::STORE_TL_TS_MACRO_SQL)
        .unwrap();
    conn.execute_batch(timeline_reviewer_query::MACROS_SQL)
        .unwrap();
    conn
}

/// Opens DuckDB with the functions, the macros, table `f1`, empty `t1`, and the fixture rows.
pub fn open(rows: &[Vec<Value>]) -> Connection {
    let conn = bare();
    conn.execute_batch(
        "CREATE TABLE f1(line UINTEGER, \"Name\" VARCHAR, \"Tool\" VARCHAR, \"Count\" BIGINT, \
         \"Big\" UBIGINT, \"Score\" DOUBLE, \"Flag\" BOOLEAN, \"Ts\" BIGINT, \"Dur\" BIGINT); \
         CREATE TABLE t1(line UINTEGER PRIMARY KEY);",
    )
    .unwrap();
    for (i, r) in rows.iter().enumerate() {
        let vals: Vec<String> = r.iter().map(sql_literal).collect();
        conn.execute_batch(&format!(
            "INSERT INTO f1 VALUES ({}, {})",
            i + 1,
            vals.join(", ")
        ))
        .unwrap();
    }
    conn
}

pub fn lines(conn: &Connection, sql: &str) -> Vec<u32> {
    let mut stmt = conn.prepare(sql).unwrap_or_else(|e| panic!("{sql}\n{e}"));
    stmt.query_map([], |r| r.get::<_, u32>(0))
        .unwrap_or_else(|e| panic!("{sql}\n{e}"))
        .map(|r| r.unwrap_or_else(|e| panic!("{sql}\n{e}")))
        .collect()
}

pub fn try_lines(conn: &Connection, sql: &str) -> Result<Vec<u32>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| r.get::<_, u32>(0))
        .map_err(|e| e.to_string())?;
    rows.map(|r| r.map_err(|e| e.to_string())).collect()
}

/// Runs one of the plan's queries with its bound parameters and returns the first column.
pub fn plan_lines(conn: &Connection, p: &timeline_reviewer_query::Plan, sql: &str) -> Vec<u32> {
    try_plan_lines(conn, p, sql).unwrap_or_else(|e| panic!("{sql}\n{e}"))
}

pub fn try_plan_lines(
    conn: &Connection,
    p: &timeline_reviewer_query::Plan,
    sql: &str,
) -> Result<Vec<u32>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(duckdb::params_from_iter(p.duck_params()), |r| {
            r.get::<_, u32>(0)
        })
        .map_err(|e| e.to_string())?;
    rows.map(|r| r.map_err(|e| e.to_string())).collect()
}

/// One implementation (SPEC 3.2 rule 7): none of the SQL a plan emits may use DuckDB's own
/// case, collation, or pattern functions, under any of their names. DuckDB's Unicode tables
/// and collation differ from .NET's, so the planner calls `tl_fold`, `tl_like`, `tl_sortkey`,
/// `tl_to_upper`, and `tl_to_lower` instead. Scans `rows_sql`, `count_sql`, and every
/// `group_sql` query, with quoted identifiers and string literals blanked out first.
pub fn assert_no_duckdb_text_rules(p: &timeline_reviewer_query::Plan, label: &str) {
    let all = std::iter::once(&p.rows_sql)
        .chain(std::iter::once(&p.count_sql))
        .chain(&p.group_sql);
    for sql in all {
        let bad = duckdb_text_rule_use(sql);
        assert!(bad.is_none(), "{label}: DuckDB `{}` in {sql}", bad.unwrap());
    }
}

/// The first banned word in `sql`, if any: `upper`, `lower`, `ucase`, `lcase` as a function
/// call; `ilike`, `ilike_escape`, `nocase`, and `collate` anywhere (a COLLATE clause of any
/// name); the case-insensitive LIKE operators `~~*` and `!~~*`; and the regexp functions
/// (`regexp_matches`, `regexp_full_match`, `regexp_replace`) called with an `'i'` flag or a
/// `(?i)` group, which fold case with DuckDB's tables.
pub fn duckdb_text_rule_use(sql: &str) -> Option<String> {
    // Blank "quoted identifiers" and 'string literals' (a column may be named `lower(x)`).
    let mut clean = String::with_capacity(sql.len());
    let mut quote: Option<char> = None;
    for ch in sql.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None => clean.push(ch),
        }
    }
    let lower = clean.to_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &lower[start..i];
            let called = lower[i..].trim_start().starts_with('(');
            let banned = match word {
                "ilike" | "ilike_escape" | "not_ilike_escape" | "nocase" | "collate" => true,
                "upper" | "lower" | "ucase" | "lcase" => called,
                _ => false,
            };
            if banned {
                return Some(word.to_string());
            }
        } else {
            i += 1;
        }
    }
    // `~~*` is ILIKE and `!~~*` is NOT ILIKE; plain `~~` (LIKE) is not a case rule.
    if clean.contains("~~*") {
        return Some("~~*".to_string());
    }
    regexp_case_flag_use(sql)
}

/// A regexp function in `sql` called with an `'i'` option or a `(?i)` group in a literal
/// argument. The option is the 3rd argument of `regexp_matches` and `regexp_full_match` and the
/// 4th of `regexp_replace`.
fn regexp_case_flag_use(sql: &str) -> Option<String> {
    let chars: Vec<char> = sql.chars().collect();
    // `quoted[i]` is true for characters inside a quote (and the quote characters themselves).
    let mut quoted = vec![false; chars.len()];
    let mut quote: Option<char> = None;
    for (i, &ch) in chars.iter().enumerate() {
        match quote {
            Some(q) => {
                quoted[i] = true;
                if ch == q {
                    quote = None;
                }
            }
            None if ch == '"' || ch == '\'' => {
                quoted[i] = true;
                quote = Some(ch);
            }
            None => {}
        }
    }
    let mut i = 0;
    while i < chars.len() {
        if quoted[i] || !(chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && !quoted[i] && (chars[i].is_ascii_alphanumeric() || chars[i] == '_')
        {
            i += 1;
        }
        let word: String = chars[start..i].iter().collect::<String>().to_lowercase();
        let flag_at = match word.as_str() {
            "regexp_matches" | "regexp_full_match" => 2,
            "regexp_replace" => 3,
            _ => continue,
        };
        let mut j = i;
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        if j >= chars.len() || chars[j] != '(' || quoted[j] {
            continue;
        }
        // Split the call's top-level arguments.
        let (mut depth, mut args, mut cur) = (0usize, Vec::<String>::new(), String::new());
        for k in j..chars.len() {
            let ch = chars[k];
            if !quoted[k] {
                match ch {
                    '(' => {
                        depth += 1;
                        if depth == 1 {
                            continue;
                        }
                    }
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    ',' if depth == 1 => {
                        args.push(std::mem::take(&mut cur));
                        continue;
                    }
                    _ => {}
                }
            }
            cur.push(ch);
        }
        args.push(cur);
        for (n, arg) in args.iter().enumerate() {
            let Some(lit) = arg
                .trim()
                .strip_prefix('\'')
                .and_then(|a| a.strip_suffix('\''))
            else {
                continue;
            };
            let lit = lit.to_lowercase();
            let option_i = n == flag_at
                && !lit.is_empty()
                && lit.chars().all(|c| c.is_ascii_alphabetic())
                && lit.contains('i');
            // RE2 inline flags: `(?i)`, `(?is)`, `(?s-m:...)`; the letters before any `-`.
            let inline_i = lit.match_indices("(?").any(|(at, _)| {
                lit[at + 2..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .any(|c| c == 'i')
            });
            if option_i || inline_i {
                return Some(format!("{word} with an `i` flag"));
            }
        }
    }
    None
}
