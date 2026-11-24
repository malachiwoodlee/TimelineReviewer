//! Rework of the M4 review's findings: nesting depth (B2), literal binding and identifier
//! quoting (injection), bracketed column names, numeric overflow, NUL, NULL semantics, and the
//! store's `tl_ts` macro. Every deep-tree test runs on a thread with a 2 MiB stack, the size of
//! a default non-main thread's, in a debug build.

mod common;

use common::*;
use timeline_reviewer_core::{
    ColumnType, CompareOp, FileId, FilterNode, GroupSpec, SortDirection, SortSpec, Value, ViewState,
};
use timeline_reviewer_query::parse::{MAX_DEPTH, ast_depth};
use timeline_reviewer_query::{
    Clock, ColumnDef, Evaluator, PlanContext, Row, Schema, parse, plan, print,
};

const FMT: &str = "yyyy-MM-dd HH:mm:ss";

fn cx<'a>(schema: &'a Schema) -> PlanContext<'a> {
    PlanContext {
        file: FileId(1),
        generation: 1,
        schema,
        clock: Clock::new(now()),
        date_format: FMT,
        custom_sort: &[],
        sort_keys: &[],
    }
}

fn view(node: FilterNode) -> ViewState {
    ViewState {
        filter: Some(node),
        ..ViewState::default()
    }
}

fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(
            std::env::var("TLR_TEST_STACK_KIB")
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(2048)
                * 1024,
        )
        .spawn(f)
        .unwrap()
        .join()
        .expect("the thread must not overflow its stack or panic")
}

// ---- B2: depth ----

fn shapes(n: usize) -> Vec<(&'static str, String)> {
    vec![
        (
            "parens",
            format!("{}[Count] = 1{}", "(".repeat(n), ")".repeat(n)),
        ),
        ("not", format!("{}[Flag]", "Not ".repeat(n))),
        ("bang", format!("{}[Flag]", "!".repeat(n))),
        ("neg", format!("{}[Count] = 1", "-".repeat(n))),
        ("plus", format!("{}[Count] = 1", "+".repeat(n))),
        ("add chain", format!("[Count]{} = 1", " + 1".repeat(n))),
        ("mul chain", format!("[Count]{} = 1", " * 1".repeat(n))),
        ("sub chain", format!("[Count]{} = 1", " - 1".repeat(n))),
        (
            "function args",
            format!("{}[Count]{} = 1", "Abs(".repeat(n), ")".repeat(n)),
        ),
        (
            "iif",
            format!("{}1{}", "Iif([Flag], ".repeat(n), ", 2)".repeat(n)),
        ),
        (
            "in list",
            format!("{}[Count]{}", "([Count] In (".repeat(n), "))".repeat(n)),
        ),
        (
            "and in parens",
            format!("{}[Flag]{}", "([Flag] And ".repeat(n), ")".repeat(n)),
        ),
    ]
}

#[test]
fn deep_inputs_return_an_error_not_an_abort() {
    for n in [200usize, 1_000, 100_000] {
        let results = on_small_stack(move || {
            shapes(n)
                .into_iter()
                .map(|(name, src)| (name, parse(&src).map(|a| ast_depth(&a))))
                .collect::<Vec<_>>()
        });
        for (name, r) in results {
            let e = r.expect_err(&format!("{name} at {n} must be rejected"));
            assert!(e.message.contains("deeper than"), "{name} {n}: {e}");
        }
    }
}

/// Everything the parser accepts can be printed, planned, run in DuckDB, and evaluated on a
/// 2 MiB stack. Walks each shape up to its limit, so the deepest accepted tree is exercised.
#[test]
fn every_accepted_depth_is_safe_to_print_compile_run_and_evaluate() {
    let rows = rows();
    let conn = open(&rows);
    let results = on_small_stack(move || {
        let schema = schema();
        let eval = Evaluator::new(&schema, Clock::new(now()));
        let mut deepest: Vec<(&'static str, usize, usize)> = Vec::new();
        for n in (1..=140).step_by(1) {
            for (name, src) in shapes(n) {
                let Ok(ast) = parse(&src) else { continue };
                let depth = ast_depth(&ast);
                assert!(depth <= MAX_DEPTH, "{name} {n}: depth {depth}");
                let printed = print(&ast);
                assert_eq!(parse(&printed).unwrap(), ast, "{name} {n}");
                let p = plan(&view(ast.clone()), &cx(&schema)).unwrap();
                let sql_lines = try_plan_lines(&conn, &p, &p.rows_sql).unwrap_or_else(|e| {
                    panic!(
                        "{name} {n}: {e}\n{}",
                        &p.rows_sql[..200.min(p.rows_sql.len())]
                    )
                });
                let rust_lines: Vec<u32> = rows
                    .iter()
                    .enumerate()
                    .filter(|(i, r)| {
                        eval.matches(
                            &ast,
                            &Row {
                                values: r,
                                line: *i as u32 + 1,
                                tagged: false,
                            },
                        )
                    })
                    .map(|(i, _)| i as u32 + 1)
                    .collect();
                assert_eq!(sql_lines, rust_lines, "{name} {n}");
                match deepest.iter_mut().find(|d| d.0 == name) {
                    Some(d) => *d = (name, n, depth),
                    None => deepest.push((name, n, depth)),
                }
            }
        }
        deepest
    });
    // Every shape reached a limit inside the loop (n up to 140 > MAX_DEPTH) and stopped being
    // accepted before it; print them for the report.
    for (name, n, depth) in &results {
        println!("{name}: deepest accepted n={n} (tree depth {depth})");
        assert!(*n < 140, "{name} was still accepted at n=140");
    }
    assert_eq!(results.len(), 12, "{results:?}");
}

#[test]
fn the_limit_is_exact_for_an_arithmetic_chain() {
    // [Count] + 1 + 1 ... = 1: the chain's tree depth is terms + 1, plus the comparison.
    let ok = |terms: usize| parse(&format!("[Count]{} = 1", " + 1".repeat(terms))).is_ok();
    let max_terms = (1..300).take_while(|&t| ok(t)).last().unwrap();
    assert_eq!(max_terms + 2, MAX_DEPTH, "depth = terms + 2 at the limit");
    assert!(!ok(max_terms + 1));
}

// ---- injection: identifiers and literals ----

#[test]
fn injection_in_a_column_name_and_a_literal() {
    let evil = "x\" ; DROP TABLE t; --";
    let lit = "o'neil'); DROP TABLE t; --";
    let schema = Schema::new(vec![ColumnDef::new(evil, ColumnType::Text)]);
    let conn = bare();
    conn.execute_batch(&format!(
        "CREATE TABLE t(a INT); INSERT INTO t VALUES (1); CREATE TABLE t1(line UINTEGER); \
         CREATE TABLE f1(line UINTEGER, {} VARCHAR)",
        timeline_reviewer_query::sql::quote_ident(evil)
    ))
    .unwrap();
    {
        let mut ins = conn.prepare("INSERT INTO f1 VALUES (?, ?)").unwrap();
        ins.execute(duckdb::params![1u32, lit]).unwrap();
        ins.execute(duckdb::params![2u32, "other"]).unwrap();
    }
    let node = FilterNode::Compare {
        cmp: CompareOp::Eq,
        left: Box::new(FilterNode::Column { name: evil.into() }),
        right: Box::new(FilterNode::Literal {
            value: Value::Text(lit.into()),
        }),
    };
    let v = ViewState {
        filter: Some(node.clone()),
        sort: vec![SortSpec {
            field: evil.into(),
            direction: SortDirection::Descending,
        }],
        groups: vec![GroupSpec(evil.into())],
        ..ViewState::default()
    };
    let p = plan(&v, &cx(&schema)).unwrap();
    // The `"` doubling: the identifier appears escaped, never as a bare closing quote.
    let quoted = "\"x\"\" ; DROP TABLE t; --\"";
    assert!(p.rows_sql.contains(quoted), "{}", p.rows_sql);
    assert!(!p.rows_sql.contains("x\" ;"), "{}", p.rows_sql);
    // The literal is a parameter, never SQL text.
    assert!(!p.rows_sql.contains("o'neil"), "{}", p.rows_sql);
    assert_eq!(p.params, vec![Value::Text(lit.into())]);
    assert_eq!(plan_lines(&conn, &p, &p.rows_sql), vec![1]);
    assert_eq!(
        plan_lines(
            &conn,
            &p,
            &format!("SELECT count(*)::UINTEGER FROM ({})", p.rows_sql)
        ),
        vec![1]
    );
    for g in &p.group_sql {
        let mut stmt = conn.prepare(g).unwrap();
        let n = stmt
            .query_map(duckdb::params_from_iter(p.duck_params()), |_| Ok(()))
            .unwrap()
            .count();
        assert_eq!(n, 1);
    }
    // Run the plan's text as a batch too: if an injected statement were present it would run.
    let batch = p.rows_sql.replace("$1", "'o'");
    conn.execute_batch(&batch).unwrap();
    let t: i64 = conn
        .query_row("SELECT count(*) FROM t", [], |r| r.get(0))
        .unwrap();
    assert_eq!(t, 1, "table t must survive");
    // The printed filter round-trips (column name with quote and semicolon).
    let text = print(&node);
    assert_eq!(parse(&text).unwrap(), node, "{text}");
}

#[test]
fn nul_in_a_literal_is_bound_and_compares_exactly() {
    let schema = Schema::new(vec![ColumnDef::new("N", ColumnType::Text)]);
    let conn = bare();
    conn.execute_batch("CREATE TABLE f1(line UINTEGER, \"N\" VARCHAR)")
        .unwrap();
    {
        let mut ins = conn.prepare("INSERT INTO f1 VALUES (?, ?)").unwrap();
        ins.execute(duckdb::params![1u32, "v\0x"]).unwrap();
        ins.execute(duckdb::params![2u32, "v"]).unwrap();
        ins.execute(duckdb::params![3u32, "V\0X"]).unwrap();
    }
    let node = FilterNode::Compare {
        cmp: CompareOp::Eq,
        left: Box::new(FilterNode::Column { name: "N".into() }),
        right: Box::new(FilterNode::Literal {
            value: Value::Text("v\0x".into()),
        }),
    };
    let p = plan(&view(node.clone()), &cx(&schema)).unwrap();
    assert!(!p.rows_sql.contains('\0') || p.rows_sql.matches('\0').count() == 0);
    // SQL and the Rust evaluator agree: both ignore case, and the NUL is part of the value.
    let got = plan_lines(&conn, &p, &p.rows_sql);
    let ev = Evaluator::new(&schema, Clock::new(0));
    let want: Vec<u32> = ["v\0x", "v", "V\0X"]
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            ev.matches(
                &node,
                &Row {
                    values: &[Value::Text(s.to_string())],
                    line: 0,
                    tagged: false,
                },
            )
        })
        .map(|(i, _)| i as u32 + 1)
        .collect();
    assert_eq!(want, vec![1, 3]);
    assert_eq!(got, want);
}

#[test]
fn identifiers_that_need_care_run_and_round_trip() {
    for name in [
        "a\nb",
        "a]b",
        "Payload [Data]",
        "a'b",
        "a\\b",
        "a\\]b",
        "tab\there",
        "a[b",
        "]",
        "[",
        "\\",
    ] {
        let schema = Schema::new(vec![ColumnDef::new(name, ColumnType::Text)]);
        let conn = bare();
        conn.execute_batch(&format!(
            "CREATE TABLE f1(line UINTEGER, {} VARCHAR); INSERT INTO f1 VALUES (1,'v'), (2, 'w')",
            timeline_reviewer_query::sql::quote_ident(name)
        ))
        .unwrap();
        let node = FilterNode::Compare {
            cmp: CompareOp::Eq,
            left: Box::new(FilterNode::Column { name: name.into() }),
            right: Box::new(FilterNode::Literal {
                value: Value::Text("v".into()),
            }),
        };
        let v = ViewState {
            filter: Some(node.clone()),
            sort: vec![SortSpec {
                field: name.into(),
                direction: SortDirection::Ascending,
            }],
            ..ViewState::default()
        };
        let p = plan(&v, &cx(&schema)).unwrap();
        assert_eq!(plan_lines(&conn, &p, &p.rows_sql), vec![1], "{name:?}");
        let text = print(&node);
        assert_eq!(parse(&text).unwrap(), node, "{name:?} printed as {text}");
    }
}

#[test]
fn bracketed_names_with_escapes_parse() {
    let col = |s: &str| FilterNode::Column { name: s.into() };
    assert_eq!(parse("[a\\]b]").unwrap(), col("a]b"));
    assert_eq!(
        parse("[Payload \\[Data\\]]").unwrap(),
        col("Payload [Data]")
    );
    assert_eq!(parse("[a\\\\b]").unwrap(), col("a\\b"));
    assert_eq!(parse("[a\\tb]").unwrap(), col("a\tb"));
    assert_eq!(
        parse("[a\\qb]").unwrap(),
        col("a\\qb"),
        "unknown escapes stay as written"
    );
    assert_eq!(parse("[plain name]").unwrap(), col("plain name"));
    // Aggregate brackets (an unescaped inner `[`) still make an Unsupported node.
    assert!(matches!(
        parse("[Categories][[ID] == 7].Exists()").unwrap(),
        FilterNode::Unsupported { .. }
    ));
    assert_eq!(print(&col("a]b")), "[a\\]b]");
    assert_eq!(print(&col("Payload [Data]")), "[Payload \\[Data\\]]");
    assert_eq!(print(&col("a\tb")), "[a\\tb]");
    assert!(
        parse("[a\\]").is_err(),
        "an escaped bracket does not close the name"
    );
}

// ---- numbers ----

#[test]
fn numeric_overflow_is_a_parse_error_and_never_reaches_sql() {
    for src in [
        "[X] < 1e999",
        "[X] > -1e999",
        "[X] < 1e309",
        &format!("[X] < {}", "9".repeat(400)),
        "[X] = 1E+999",
    ] {
        let e = parse(src).expect_err(src);
        assert!(e.message.contains("out of range"), "{src}: {e}");
    }
    // Finite extremes still parse.
    for src in [
        "[X] < 1e308",
        "[X] > 1e-999",
        "[X] < 99999999999999999999",
        "[X] > 1.7976931348623157e308",
    ] {
        assert!(parse(src).is_ok(), "{src}");
    }
    // A tree built in code (not parsed) with inf or NaN binds as a parameter: the SQL has no
    // `inf` identifier, and the comparison runs.
    let schema = Schema::new(vec![ColumnDef::new("X", ColumnType::Double)]);
    let conn = bare();
    conn.execute_batch(
        "CREATE TABLE f1(line UINTEGER, \"X\" DOUBLE); INSERT INTO f1 VALUES (1, 5.0), (2, NULL)",
    )
    .unwrap();
    for (d, want) in [
        (f64::INFINITY, vec![1]),
        (f64::NEG_INFINITY, vec![]),
        (f64::NAN, vec![]),
    ] {
        let node = FilterNode::Compare {
            cmp: CompareOp::Lt,
            left: Box::new(FilterNode::Column { name: "X".into() }),
            right: Box::new(FilterNode::Literal {
                value: Value::Double(d),
            }),
        };
        let p = plan(&view(node), &cx(&schema)).unwrap();
        assert!(
            !p.rows_sql.to_lowercase().contains("inf") && !p.rows_sql.contains("NaN"),
            "{}",
            p.rows_sql
        );
        let r = try_plan_lines(&conn, &p, &p.rows_sql).unwrap();
        // DuckDB orders NaN above everything: `X < NaN` is true for finite X.
        let want = if d.is_nan() { vec![1] } else { want };
        assert_eq!(r, want, "{d}");
    }
}

// ---- NULL semantics ----

#[test]
fn comparison_with_null_is_false_in_both_paths() {
    let schema = Schema::new(vec![
        ColumnDef::new("C", ColumnType::Int64),
        ColumnDef::new("T", ColumnType::Text),
    ]);
    let conn = bare();
    conn.execute_batch(
        "CREATE TABLE f1(line UINTEGER, \"C\" BIGINT, \"T\" VARCHAR); \
         CREATE TABLE t1(line UINTEGER); INSERT INTO f1 VALUES (1, NULL, NULL), (2, 5, 'x'), (3, 7, 'y')",
    )
    .unwrap();
    let ev = Evaluator::new(&schema, Clock::new(0));
    let vals = [
        vec![Value::Null, Value::Null],
        vec![Value::Int64(5), Value::Text("x".into())],
        vec![Value::Int64(7), Value::Text("y".into())],
    ];
    // (criteria, rows it selects). Row 1 is all NULL.
    let cases: &[(&str, &[u32])] = &[
        ("[C] <> 5", &[3]),
        ("[C] <> '5'", &[3]),
        ("[C] != '5'", &[3]),
        ("[C] = 5", &[2]),
        ("Not ([C] = 5)", &[1, 3]),
        ("Not ([C] = '5')", &[1, 3]),
        ("Not ([C] <> 5)", &[1, 2]),
        ("[T] <> 'x'", &[3]),
        ("Not ([T] = 'x')", &[1, 3]),
        ("Not Contains([T], 'x')", &[1, 3]),
        ("Not Contains([C], '5')", &[1, 3]),
        ("[C] Not In (5)", &[1, 3]),
        ("[C] Not Between (1, 6)", &[1, 3]),
        ("[C] <> 5 Or [C] Is Null", &[1, 3]),
    ];
    for (src, want) in cases {
        let ast = parse(src).unwrap();
        let p = plan(&view(ast.clone()), &cx(&schema)).unwrap();
        // Play the engine for display-text leaves.
        for h in &p.hits {
            conn.execute_batch(&format!(
                "DROP TABLE IF EXISTS {0}; CREATE TEMP TABLE {0}(line UINTEGER)",
                h.table
            ))
            .unwrap();
            for (i, r) in vals.iter().enumerate() {
                let hit = h.spec.matches_row(&|c| {
                    let idx = schema.find(&h.spec.columns[c].name).unwrap();
                    display(&r[idx])
                });
                if hit {
                    conn.execute_batch(&format!("INSERT INTO {} VALUES ({})", h.table, i + 1))
                        .unwrap();
                }
            }
        }
        let sql = plan_lines(&conn, &p, &p.rows_sql);
        let rust: Vec<u32> = vals
            .iter()
            .enumerate()
            .filter(|(i, r)| {
                ev.matches(
                    &ast,
                    &Row {
                        values: r,
                        line: *i as u32 + 1,
                        tagged: false,
                    },
                )
            })
            .map(|(i, _)| i as u32 + 1)
            .collect();
        assert_eq!(sql, *want, "SQL {src}");
        assert_eq!(rust, *want, "Rust {src}");
    }
}

// ---- the store's tl_ts macro ----

#[test]
fn store_tl_ts_text_equals_the_planner_copy() {
    use timeline_reviewer_store::{Store, StoreConfig};
    let dir = std::env::temp_dir().join(format!("tlr-query-tlts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::open(&StoreConfig::new(&dir)).unwrap();
    let theirs = store.connect().unwrap();
    let mine = duckdb::Connection::open_in_memory().unwrap();
    mine.execute_batch(timeline_reviewer_query::funcs::STORE_TL_TS_MACRO_SQL)
        .unwrap();
    let def = |c: &duckdb::Connection| -> (String, String) {
        c.query_row(
            "SELECT macro_definition, array_to_string(parameters, ',') FROM duckdb_functions() \
             WHERE function_name = 'tl_ts' AND function_type = 'macro'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    let (a, b) = (def(theirs.raw()), def(&mine));
    assert_eq!(a, b, "store macro text vs STORE_TL_TS_MACRO_SQL");
    assert!(
        a.0.contains("0001-01-01") && a.0.contains("to_microseconds"),
        "{a:?}"
    );
    // And they compute the same values, including the edges.
    for t in [
        0i64,
        1,
        9,
        10,
        621_355_968_000_000_000,
        638_000_000_000_000_000,
        3_155_378_975_999_999_999,
    ] {
        let q = format!("SELECT CAST(tl_ts({t}) AS VARCHAR)");
        let x: String = theirs.raw().query_row(&q, [], |r| r.get(0)).unwrap();
        let y: String = mine.query_row(&q, [], |r| r.get(0)).unwrap();
        assert_eq!(x, y, "{t}");
    }
    drop(theirs);
    store.close();
    let _ = std::fs::remove_dir_all(&dir);
}
