//! B1: one case-insensitive rule. SQL (the `tl_*` functions) and Rust (`fold`, the evaluator)
//! return the same answers for every character, including each one the M4 review found
//! and every entry of .NET's `OrdinalIgnoreCase` exception list.

mod common;

use common::*;
use std::sync::Arc;
use timeline_reviewer_core::{ColumnType, FileId, Value, ViewState};
use timeline_reviewer_query::fold::{fold, fold_char};
use timeline_reviewer_query::{Clock, ColumnDef, Evaluator, PlanContext, Row, Schema, parse, plan};

/// The review's characters plus the rest of .NET's list: dotless i, long s, Kelvin, sharp s
/// (small and capital), sigma forms, the Latin small letter turned-g pair added in Unicode 16,
/// titlecase digraphs, a ligature, and the Latin-1 oddities.
const NAMES: &[&str] = &[
    "\u{0131}",
    "I",
    "i",
    "\u{0130}",
    "\u{017F}",
    "S",
    "s",
    "\u{212A}",
    "k",
    "K",
    "\u{1E9E}",
    "\u{00DF}",
    "ss",
    "SS",
    "\u{01C5}",
    "\u{01C4}",
    "\u{01C6}",
    "\u{1F600}",
    "\u{FB00}",
    "\u{A7CB}",
    "\u{0264}",
    "\u{10D70}",
    "\u{10D50}",
    "\u{03C2}",
    "\u{03C3}",
    "\u{03A3}",
    "\u{2126}",
    "\u{03C9}",
    "\u{03A9}",
    "\u{00B5}",
    "\u{039C}",
    "\u{03BC}",
    "\u{00FF}",
    "\u{0178}",
    "\u{00F7}",
    "\u{00D7}",
    "\u{1C80}",
    "\u{0412}",
    "\u{10D0}",
    "\u{1C90}",
    "\u{0345}",
    "\u{0399}",
    "\u{03B9}",
    "\u{1FBE}",
    "e\u{0301}",
    "\u{00E9}",
    "\u{00C9}",
    "stra\u{00DF}e",
    "STRASSE",
    "Stra\u{1E9E}e",
    "\u{0149}",
    "\u{01F0}",
    "straSSe",
    "\u{2160}",
    "\u{2170}",
    "\u{24B6}",
    "\u{24D0}",
];

fn schema1() -> Schema {
    Schema::new(vec![ColumnDef::new("N", ColumnType::Text)])
}

#[test]
fn sql_fold_equals_rust_fold_for_every_scalar_value() {
    let conn = bare();
    let mut stmt = conn
        .prepare(
            "SELECT i::INTEGER, tl_fold(chr(i::INTEGER)) FROM range(1, 1114112) t(i) \
             WHERE NOT (i BETWEEN 55296 AND 57343) ORDER BY i",
        )
        .unwrap();
    let mut n = 0u32;
    let mut mapped = 0u32;
    for row in stmt
        .query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
    {
        let (cp, got) = row.unwrap();
        let c = char::from_u32(cp).unwrap();
        assert_eq!(got, fold_char(c).to_string(), "U+{cp:04X}");
        assert_eq!(got, fold(&c.to_string()), "U+{cp:04X}");
        n += 1;
        mapped += u32::from(fold_char(c) != c);
    }
    assert_eq!(n, 1_114_112 - 1 - 2048);
    assert!(mapped > 1400, "the table maps {mapped} code points");
}

/// `Upper` / `Lower` (tl_to_upper, tl_to_lower) are .NET `ToUpperInvariant` /
/// `ToLowerInvariant` per code point: SQL and Rust agree on every scalar value, and every
/// result is exactly one code point (no `ß` to `SS`, no `İ` to `i` plus a combining dot).
#[test]
fn sql_upper_lower_equal_rust_for_every_scalar_value_and_stay_one_to_one() {
    use timeline_reviewer_query::casing::{lower_char, upper_char};
    let conn = bare();
    let mut stmt = conn
        .prepare(
            "SELECT i::INTEGER, tl_to_upper(chr(i::INTEGER)), tl_to_lower(chr(i::INTEGER)) \
             FROM range(1, 1114112) t(i) WHERE NOT (i BETWEEN 55296 AND 57343) ORDER BY i",
        )
        .unwrap();
    let (mut up, mut low) = (0u32, 0u32);
    for row in stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, u32>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .unwrap()
    {
        let (cp, u, l) = row.unwrap();
        let c = char::from_u32(cp).unwrap();
        assert_eq!(u, upper_char(c).to_string(), "upper U+{cp:04X}");
        assert_eq!(l, lower_char(c).to_string(), "lower U+{cp:04X}");
        assert_eq!(u.chars().count(), 1, "upper U+{cp:04X}");
        assert_eq!(l.chars().count(), 1, "lower U+{cp:04X}");
        up += u32::from(upper_char(c) != c);
        low += u32::from(lower_char(c) != c);
    }
    assert!(up > 1400 && low > 1400, "mapped {up} upper, {low} lower");
    // The two .NET overrides of ICU's simple mappings (pal_casing.c).
    assert_eq!(upper_char('\u{131}'), '\u{131}');
    assert_eq!(lower_char('\u{130}'), '\u{130}');
}

#[test]
fn dotnet_ordinal_ignore_case_expectations() {
    let eq = |a: &str, b: &str| fold(a) == fold(b);
    assert!(!eq("\u{131}", "I") && !eq("\u{131}", "i")); // ı
    assert!(!eq("\u{17F}", "S") && !eq("\u{17F}", "s")); // ſ
    assert!(!eq("\u{212A}", "k") && !eq("\u{212A}", "K")); // Kelvin
    assert!(!eq("ß", "ss") && !eq("ß", "SS") && !eq("ß", "\u{1E9E}")); // ß, ẞ
    assert!(eq("ς", "σ") && eq("σ", "Σ") && eq("ς", "Σ")); // final sigma
    assert!(eq("\u{264}", "\u{A7CB}")); // ɤ / Ɤ (Unicode 16)
    assert!(eq("\u{10D70}", "\u{10D50}")); // supplementary pair
    assert!(!eq("\u{130}", "i") && !eq("\u{130}", "I")); // İ
    assert!(eq("\u{B5}", "\u{39C}") && eq("\u{B5}", "\u{3BC}")); // µ
    assert!(eq("\u{FF}", "\u{178}")); // ÿ
    assert!(!eq("e\u{301}", "\u{E9}")); // no normalization
}

fn run_both(conn: &duckdb::Connection, names: &[&str], templates: &[&str]) -> usize {
    let schema = schema1();
    let ev = Evaluator::new(&schema, Clock::new(0));
    let mut compared = 0;
    for lit in names {
        for tmpl in templates {
            let src = tmpl.replace("{}", lit);
            let ast = parse(&src).unwrap_or_else(|e| panic!("{src:?}: {e}"));
            let p = plan(
                &ViewState {
                    filter: Some(ast.clone()),
                    ..ViewState::default()
                },
                &PlanContext {
                    file: FileId(1),
                    generation: 1,
                    schema: &schema,
                    clock: Clock::new(0),
                    date_format: "yyyy-MM-dd",
                    custom_sort: &[],
                    sort_keys: &[],
                },
            )
            .unwrap();
            let sql = plan_lines(conn, &p, &p.rows_sql);
            let rust: Vec<u32> = names
                .iter()
                .enumerate()
                .filter(|(_, n)| {
                    ev.matches(
                        &ast,
                        &Row {
                            values: &[Value::Text(n.to_string())],
                            line: 0,
                            tagged: false,
                        },
                    )
                })
                .map(|(i, _)| i as u32 + 1)
                .collect();
            assert_eq!(sql, rust, "{src:?}");
            compared += 1;
        }
    }
    compared
}

#[test]
fn sql_and_rust_agree_on_every_special_character() {
    let conn = bare();
    conn.execute_batch(
        "CREATE TABLE f1(line UINTEGER, \"N\" VARCHAR); CREATE TABLE t1(line UINTEGER)",
    )
    .unwrap();
    {
        let mut ins = conn.prepare("INSERT INTO f1 VALUES (?, ?)").unwrap();
        for (i, n) in NAMES.iter().enumerate() {
            ins.execute(duckdb::params![i as u32 + 1, *n]).unwrap();
        }
    }
    let compared = run_both(
        &conn,
        NAMES,
        &[
            "[N] = '{}'",
            "[N] <> '{}'",
            "[N] < '{}'",
            "[N] <= '{}'",
            "[N] > '{}'",
            "[N] >= '{}'",
            "[N] Like '{}'",
            "[N] Like '{}%'",
            "[N] Like '%{}'",
            "[N] Like '_{}'",
            "[N] Not Like '%{}%'",
            "Contains([N], '{}')",
            "StartsWith([N], '{}')",
            "EndsWith([N], '{}')",
            "[N] In ('{}', 'x')",
            "CharIndex('{}', [N]) >= 0",
            "CharIndex('{}', [N], 1) >= 0",
            "Upper([N]) = Upper('{}')",
            "Lower([N]) = Lower('{}')",
            "Upper([N]) = '{}'",
            "Lower([N]) = '{}'",
            "Contains(Upper([N]), '{}')",
        ],
    );
    assert!(compared > 1000, "{compared}");
}

#[test]
fn matcher_and_evaluator_use_the_same_table() {
    // The matcher terms fold with `fold`, the same function SQL reaches through tl_fold.
    let schema = schema1();
    let mut b = timeline_reviewer_query::matcher::SpecBuilder::new(&schema, "yyyy");
    let t = b.term(
        "\u{17F}",
        timeline_reviewer_query::TermMode::Contains,
        timeline_reviewer_query::matcher::Target::Visible,
    );
    let spec = b.finish(timeline_reviewer_query::MatchExpr::Term(t));
    assert_eq!(spec.terms[0].folded, "\u{17F}");
    assert!(!spec.matches_row(&|_| Some("S".into())));
    assert!(spec.matches_row(&|_| Some("xx\u{17F}".into())));
}

// ---- registration and the function contract ----

#[test]
fn register_functions_is_idempotent_and_visible_to_clones() {
    let a = duckdb::Connection::open_in_memory().unwrap();
    timeline_reviewer_query::register_functions(&a).unwrap();
    timeline_reviewer_query::register_functions(&a).unwrap();
    let b = a.try_clone().unwrap();
    // A clone sees them already; registering again on it is a no-op, not an error.
    let one: String = b
        .query_row("SELECT tl_fold('ß')", [], |r| r.get(0))
        .unwrap();
    assert_eq!(one, "ß");
    timeline_reviewer_query::register_functions(&b).unwrap();
    // A different database needs its own registration.
    let c = duckdb::Connection::open_in_memory().unwrap();
    assert!(
        c.query_row("SELECT tl_fold('a')", [], |r| r.get::<_, String>(0))
            .is_err()
    );
    timeline_reviewer_query::register_functions(&c).unwrap();
    for name in timeline_reviewer_query::udf::FUNCTION_NAMES {
        let n: i64 = c
            .query_row(
                "SELECT count(*) FROM duckdb_functions() WHERE function_name = ?",
                [name],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1, "{name}");
    }
}

#[test]
fn functions_handle_null_constants_blanks_and_chunk_boundaries() {
    let conn = bare();
    let q = |sql: &str| -> Option<String> { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(q("SELECT tl_fold(NULL)"), None);
    assert_eq!(q("SELECT tl_fold('abc')").as_deref(), Some("ABC"));
    assert_eq!(q("SELECT tl_fold('')").as_deref(), Some(""));
    assert_eq!(
        q("SELECT CAST(tl_like('Abc', 'a_C') AS VARCHAR)").as_deref(),
        Some("true")
    );
    assert_eq!(q("SELECT CAST(tl_like(NULL, 'a') AS VARCHAR)"), None);
    assert_eq!(q("SELECT CAST(tl_like('a', NULL) AS VARCHAR)"), None);
    assert_eq!(
        q("SELECT CAST(tl_meta_int('12-3') AS VARCHAR)").as_deref(),
        Some("12")
    );
    assert_eq!(q("SELECT CAST(tl_meta_int('x') AS VARCHAR)"), None);
    assert_eq!(q("SELECT CAST(tl_meta_int(NULL) AS VARCHAR)"), None);
    // .NET char.ToUpperInvariant / ToLowerInvariant: simple, one code point to one.
    assert_eq!(q("SELECT tl_to_upper('straße')").as_deref(), Some("STRAßE"));
    assert_eq!(q("SELECT tl_to_lower('ΑΣ')").as_deref(), Some("ασ"));
    assert_eq!(q("SELECT tl_to_lower('İ')").as_deref(), Some("İ"));
    assert_eq!(
        q("SELECT CAST(length(tl_to_lower('İ')) AS VARCHAR)").as_deref(),
        Some("1")
    );
    assert_eq!(q("SELECT hex(tl_sortkey(NULL))"), None);
    // Many rows (several 2,048-row chunks), a repeated pattern, NULLs, long and short strings.
    let (rows, nulls, ok): (i64, i64, i64) = conn
        .query_row(
            "SELECT count(*), count(*) FILTER (WHERE f IS NULL), \
             count(*) FILTER (WHERE f = upper(s) AND l = (s ILIKE 'A%')) \
             FROM (SELECT i, CASE WHEN i % 7 = 0 THEN NULL ELSE repeat('a', (i % 40)::INT) || i::VARCHAR END s \
                   FROM range(0, 10000) t(i)) q, \
                  LATERAL (SELECT tl_fold(q.s) AS f, tl_like(q.s, 'a%') AS l)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(rows, 10_000);
    assert_eq!(nulls, 1429);
    assert_eq!(ok, 10_000 - 1429);
}

#[test]
fn store_init_conn_installs_the_functions_on_every_connection() {
    use timeline_reviewer_store::{Store, StoreConfig};
    let dir = std::env::temp_dir().join(format!("tlr-query-udf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = StoreConfig::new(&dir);
    cfg.init_sql = vec![timeline_reviewer_query::MACROS_SQL.to_string()];
    cfg.init_conn = vec![Arc::new(timeline_reviewer_query::register_functions)];
    let store = Store::open(&cfg).unwrap();
    for _ in 0..3 {
        let c = store.connect().unwrap();
        let (f, k): (String, bool) = c
            .raw()
            .query_row(
                "SELECT tl_fold('\u{17F}ß'), tl_sortkey('a') < tl_sortkey('B')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(f, "\u{17F}ß");
        assert!(k, "a must sort before B");
    }
    store.close();
    let _ = std::fs::remove_dir_all(&dir);
}
