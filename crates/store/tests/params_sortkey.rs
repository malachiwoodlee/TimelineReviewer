//! Bound parameters on every SQL entry point the planner feeds (a plan with a literal binds
//! `$1..$n`), and the lazily materialized sort-key column (P6).

mod common;

use common::TestDir;
use std::sync::Arc;
use timeline_reviewer_core::{ColumnType, FileId, Line, RowValues, Value, ViewState};
use timeline_reviewer_query::{Clock, Plan, PlanContext, Schema, parse, plan, register_functions};
use timeline_reviewer_store::{
    BatchBuilder, ColumnDef, Conn, Param, SORT_KEY_PREFIX, Store, StoreConfig, StoreError,
    file_table,
};

const F: FileId = FileId(1);
const FMT: &str = "yyyy-MM-dd HH:mm:ss.fffffff";
const NAMES: [&str; 6] = ["alpha", "Beta", "gamma", "Émile", "straße", "ZETA"];

fn open(dir: &TestDir) -> Store {
    let mut cfg = StoreConfig::new(dir.cache());
    cfg.init_conn = vec![Arc::new(register_functions)];
    Store::open(&cfg).unwrap()
}

fn cols() -> Vec<ColumnDef> {
    vec![
        ColumnDef::new("Name", ColumnType::Text),
        ColumnDef::new("Size", ColumnType::Int64),
    ]
}

fn load(conn: &Conn, n: u32) {
    let cols = cols();
    conn.create_file(F, &cols).unwrap();
    let mut b = BatchBuilder::new(&cols).unwrap();
    for l in 1..=n {
        let name = if l % 10 == 0 {
            Value::Null
        } else {
            Value::Text(NAMES[(l % 6) as usize].into())
        };
        let row = RowValues(vec![name, Value::Int64(i64::from(l % 7))]);
        b.push(l, &row).unwrap();
    }
    let mut w = conn.begin_ingest(F).unwrap();
    w.append(b.finish().unwrap()).unwrap();
    w.finish().unwrap();
}

fn make_plan(view: &ViewState) -> Plan {
    make_plan_with(view, &[])
}

fn make_plan_with(view: &ViewState, sort_keys: &[&str]) -> Plan {
    let schema = Schema::new(vec![
        timeline_reviewer_query::ColumnDef::new("Name", ColumnType::Text),
        timeline_reviewer_query::ColumnDef::new("Size", ColumnType::Int64),
    ]);
    plan(
        view,
        &PlanContext {
            file: F,
            generation: 1,
            schema: &schema,
            clock: Clock::new(0),
            date_format: FMT,
            custom_sort: &[],
            sort_keys,
        },
    )
    .unwrap()
}

fn size_filter() -> ViewState {
    ViewState {
        filter: Some(parse("[Size] > 4").unwrap()),
        ..ViewState::default()
    }
}

#[test]
fn a_plan_with_a_literal_binds_through_every_entry_point() {
    let dir = TestDir::new("params");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    load(&conn, 100);
    let p = make_plan(&size_filter());
    assert!(!p.params.is_empty(), "the literal must be a parameter");
    let expect: Vec<Line> = (1..=100).filter(|l| l % 7 > 4).collect();

    // Without parameters DuckDB refuses the plan's SQL.
    let err = conn.row_ids(&p.rows_sql).unwrap_err();
    assert!(
        err.to_string().contains("parameters"),
        "unexpected error: {err}"
    );

    let ids = conn.row_ids_with(&p.rows_sql, &p.duck_params()).unwrap();
    assert_eq!(ids, expect);
    let n = conn
        .scalar_u64_with(&p.count_sql, &p.duck_params())
        .unwrap();
    assert_eq!(n, expect.len() as u64);

    let rows = conn
        .query_rows_with(
            &format!("SELECT count(*) FROM {} WHERE \"Size\" > $1", file_table(F)),
            &[Param::BigInt(4)],
            &[ColumnType::Int64],
        )
        .unwrap();
    assert_eq!(rows, vec![vec![Value::Int64(expect.len() as i64)]]);

    let distinct = conn
        .distinct_counts_with(F, "Size", Some("\"Size\" > $1"), &[Param::BigInt(4)])
        .unwrap();
    let sizes: Vec<_> = distinct.iter().map(|(v, _)| v.clone()).collect();
    assert!(sizes.iter().all(|v| matches!(v, Value::Int64(5 | 6))));
    assert_eq!(
        distinct.iter().map(|(_, c)| c).sum::<u64>(),
        expect.len() as u64
    );

    let groups = conn
        .group_counts_with(F, &["Size"], Some("\"Size\" > $1"), &[Param::BigInt(4)])
        .unwrap();
    assert_eq!(groups.len(), 2);

    // The no-parameter forms still work, and an empty slice is the same call.
    assert_eq!(
        conn.row_ids("SELECT line FROM f1 WHERE line <= 3")
            .unwrap()
            .len(),
        3
    );
}

fn ordered(conn: &Conn, key: &str) -> Vec<Line> {
    conn.row_ids(&format!(
        "SELECT line FROM {} ORDER BY {key} ASC NULLS FIRST, line",
        file_table(F)
    ))
    .unwrap()
}

#[test]
fn ensure_sort_key_materializes_once_and_orders_like_tl_sortkey() {
    let dir = TestDir::new("sortkey");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    load(&conn, 200);
    assert_eq!(conn.sort_key_column(F, "Name"), None);

    let sk = conn.ensure_sort_key(F, "Name").unwrap();
    assert_eq!(sk, format!("{SORT_KEY_PREFIX}Name"));
    assert_eq!(
        conn.sort_key_column(F, "name").as_deref(),
        Some(sk.as_str())
    );
    assert_eq!(conn.ensure_sort_key(F, "NAME").unwrap(), sk, "cached");

    let by_column = ordered(&conn, &format!("\"{sk}\""));
    let by_function = ordered(&conn, "tl_sortkey(\"Name\")");
    assert_eq!(by_column, by_function);
    assert_eq!(by_column.len(), 200);

    // The column is not part of the file's declared columns, and other connections see it.
    assert_eq!(conn.columns(F).unwrap().len(), 2);
    let other = store.connect().unwrap();
    assert_eq!(ordered(&other, &format!("\"{sk}\"")), by_column);
}

#[test]
fn sort_key_rejects_non_text_unknown_and_colliding_columns() {
    let dir = TestDir::new("sortkey-bad");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    load(&conn, 10);
    assert!(matches!(
        conn.ensure_sort_key(F, "Size"),
        Err(StoreError::Schema(_))
    ));
    assert!(matches!(
        conn.ensure_sort_key(F, "Nope"),
        Err(StoreError::Schema(_))
    ));

    let g = FileId(2);
    let cols = vec![
        ColumnDef::new("Name", ColumnType::Text),
        ColumnDef::new("__SK_name", ColumnType::Text),
    ];
    conn.create_file(g, &cols).unwrap();
    let mut b = BatchBuilder::new(&cols).unwrap();
    let row = RowValues(vec![Value::Text("a".into()), Value::Text("b".into())]);
    b.push(1, &row).unwrap();
    let mut w = conn.begin_ingest(g).unwrap();
    w.append(b.finish().unwrap()).unwrap();
    w.finish().unwrap();
    assert!(matches!(
        conn.ensure_sort_key(g, "Name"),
        Err(StoreError::Schema(_))
    ));
    // A failed call leaves the connection usable and nothing cached.
    assert_eq!(conn.sort_key_column(g, "Name"), None);
    assert_eq!(conn.row_count(g).unwrap(), 1);
}

/// The key is one pass over the rows present, so it is refused while an appender is open and
/// before the file has any rows. Both checks run from a second connection, as the engine's
/// sort would.
#[test]
fn ensure_sort_key_refuses_while_ingesting_and_before_any_rows() {
    let dir = TestDir::new("sortkey-ingest");
    let store = open(&dir);
    let loader = store.connect().unwrap();
    let other = store.connect().unwrap();
    let cols = cols();
    loader.create_file(F, &cols).unwrap();

    // No rows yet.
    let err = other.ensure_sort_key(F, "Name").unwrap_err();
    assert!(
        matches!(err, StoreError::SortKeyNotReady { .. }),
        "unexpected: {err}"
    );
    assert!(err.to_string().contains("no rows"), "{err}");
    assert_eq!(other.sort_key_column(F, "Name"), None);

    // Rows appended but the appender still open.
    let mut b = BatchBuilder::new(&cols).unwrap();
    b.push(
        1,
        &RowValues(vec![Value::Text("a".into()), Value::Int64(1)]),
    )
    .unwrap();
    let mut w = loader.begin_ingest(F).unwrap();
    w.append(b.finish().unwrap()).unwrap();
    let err = other.ensure_sort_key(F, "Name").unwrap_err();
    assert!(
        matches!(err, StoreError::SortKeyNotReady { .. }),
        "unexpected: {err}"
    );
    assert!(err.to_string().contains("appender"), "{err}");
    assert_eq!(other.sort_key_column(F, "Name"), None);

    // Once ingest finishes the same call succeeds and the table has no stray column.
    w.finish().unwrap();
    let sk = other.ensure_sort_key(F, "Name").unwrap();
    assert_eq!(sk, format!("{SORT_KEY_PREFIX}Name"));
    assert_eq!(other.row_count(F).unwrap(), 1);
}

#[test]
fn sort_key_goes_with_the_file() {
    let dir = TestDir::new("sortkey-drop");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    load(&conn, 20);
    conn.ensure_sort_key(F, "Name").unwrap();
    conn.drop_file(F).unwrap();
    assert_eq!(conn.sort_key_column(F, "Name"), None);
    // A reload starts without it, and can materialize again.
    load(&conn, 20);
    assert_eq!(conn.sort_key_column(F, "Name"), None);
    conn.ensure_sort_key(F, "Name").unwrap();
}

/// The engine's loop: plan, materialize what the plan asks for, plan again with the keys the
/// store reports. A parameterized plan gives the same rows either way.
#[test]
fn plan_materialize_replan_round_trip() {
    use timeline_reviewer_core::{SortDirection, SortSpec};
    let dir = TestDir::new("roundtrip");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    load(&conn, 300);
    let view = ViewState {
        sort: vec![SortSpec {
            field: "Name".into(),
            direction: SortDirection::Descending,
        }],
        ..size_filter()
    };
    let first = make_plan(&view);
    assert_eq!(first.materialize, vec!["Name".to_string()]);
    let before = conn
        .row_ids_with(&first.rows_sql, &first.duck_params())
        .unwrap();

    for col in &first.materialize {
        conn.ensure_sort_key(F, col).unwrap();
    }
    let keys: Vec<String> = ["Name", "Size"]
        .iter()
        .filter(|c| conn.sort_key_column(F, c).is_some())
        .map(|c| (*c).to_string())
        .collect();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let second = make_plan_with(&view, &keys);
    assert!(second.materialize.is_empty());
    assert!(second.rows_sql.contains("__sk_Name"));
    let after = conn
        .row_ids_with(&second.rows_sql, &second.duck_params())
        .unwrap();
    assert_eq!(before, after);
    assert!(!before.is_empty());
}
