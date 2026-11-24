//! P7 (SPEC section 5): the auto filter row's text Contains on 2M rows, with the SQL the
//! planner writes now: `contains(tl_fold(col), tl_fold($1))`, `tl_fold` being the Rust UDF.
//! Target <= 300 ms (p95 of 10 runs). Ignored by default; run in release under the heavy lock:
//!   cargo xtask disk-check --need 4
//!   cargo xtask heavy -- cargo test --release -p timeline-reviewer-query --test perf_p7 \
//!       -- --ignored --nocapture --test-threads=1
//! The table follows the store's perf fixture (`crates/store/tests/perf_2m.rs`): 2M rows,
//! FileName from 20 words x 400 numbers x 10 extensions, ParentPath of 2 to 6 shared
//! components, FullPath = ParentPath\FileName. It is built by one SQL statement on a store
//! connection (the same `Store::connect`, `init_sql`, and `init_conn` path the app uses).

use std::time::Instant;
use timeline_reviewer_core::{ColumnType, FileId, FilterNode, ViewState};
use timeline_reviewer_query::{
    Clock, ColumnDef, PlanContext, Schema, parse, plan, register_functions,
};
use timeline_reviewer_store::{Store, StoreConfig};

const ROWS: u64 = 2_000_000;
const RUNS: usize = 10;

fn p95(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[((v.len() as f64 * 0.95).ceil() as usize).max(1) - 1]
}

fn uptime() -> String {
    std::process::Command::new("uptime")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

#[test]
#[ignore = "2M-row benchmark; run in release under `cargo xtask heavy`"]
fn p7_contains_on_2m_rows_through_the_udf() {
    let dir = std::env::temp_dir().join(format!("tlr-query-p7-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = StoreConfig::new(&dir);
    cfg.init_sql = vec![timeline_reviewer_query::MACROS_SQL.to_string()];
    cfg.init_conn = vec![std::sync::Arc::new(register_functions)];
    let store = Store::open(&cfg).unwrap();
    let conn = store.connect().unwrap();
    let t = Instant::now();
    conn.raw()
        .execute_batch(&format!(
            "CREATE TABLE f1 AS \
             SELECT i::UINTEGER AS line, \
               list_extract(['kernel','update','setup','report','config','driver','service','cache','index','store','backup','module','policy','client','helper','installer','debug','trace','session','audit'], 1 + (hash(i, 1) % 20)::INT) \
                 || (hash(i, 2) % 400)::VARCHAR \
                 || list_extract(['.dll','.exe','.txt','.log','.dat','.tmp','.sys','.xml','.json',''], 1 + (hash(i, 3) % 10)::INT) AS \"FileName\", \
               '.\\' || array_to_string(list_transform(range(2 + (hash(i // 7, 9) % 5)::INT), \
                   k -> list_extract(['Windows','System32','Program Files','Users','AppData','Local','Temp','Microsoft','WinSxS','Drivers','ProgramData','Documents'], 1 + (hash(i // 7, k) % 12)::INT) \
                        || (hash(i // 7, k + 100) % 30)::VARCHAR), '\\') AS \"ParentPath\", \
               NULL::VARCHAR AS \"FullPath\" \
             FROM range(1, {}) t(i); \
             UPDATE f1 SET \"FullPath\" = \"ParentPath\" || '\\' || \"FileName\"",
            ROWS + 1
        ))
        .unwrap();
    let n: i64 = conn
        .raw()
        .query_row("SELECT count(*) FROM f1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n as u64, ROWS);
    println!(
        "built {ROWS} rows in {:.1} s; {}",
        t.elapsed().as_secs_f64(),
        uptime()
    );

    let schema = Schema::new(vec![
        ColumnDef::new("FileName", ColumnType::Text),
        ColumnDef::new("ParentPath", ColumnType::Text),
        ColumnDef::new("FullPath", ColumnType::Text),
    ]);
    let cx = PlanContext {
        file: FileId(1),
        generation: 1,
        schema: &schema,
        clock: Clock::new(638_000_000_000_000_000),
        date_format: "yyyy-MM-dd HH:mm:ss",
        custom_sort: &[],
        sort_keys: &[],
    };
    let run = |label: &str, filter: FilterNode, target: Option<f64>| -> f64 {
        let p = plan(
            &ViewState {
                filter: Some(filter),
                ..ViewState::default()
            },
            &cx,
        )
        .unwrap();
        let mut hits = 0usize;
        let mut ms = Vec::new();
        for _ in 0..RUNS {
            let t = Instant::now();
            let mut stmt = conn.raw().prepare(&p.rows_sql).unwrap();
            let rows: Vec<u32> = stmt
                .query_map(duckdb::params_from_iter(p.duck_params()), |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            ms.push(t.elapsed().as_secs_f64() * 1000.0);
            hits = rows.len();
            assert!(rows.windows(2).all(|w| w[0] < w[1]), "hits in line order");
        }
        let v = p95(ms);
        println!(
            "{label}: {hits} hits, p95 {v:.0} ms{}",
            target.map_or(String::new(), |t| format!(" (target <= {t:.0})"))
        );
        v
    };
    let mut worst: f64 = 0.0;
    for (col, needle) in [
        ("FileName", "kernel"),
        ("ParentPath", "system32"),
        ("FullPath", "update1"),
    ] {
        let v = run(
            &format!("P7 Contains({col}, '{needle}')"),
            parse(&format!("Contains([{col}], '{needle}')")).unwrap(),
            Some(300.0),
        );
        worst = worst.max(v);
    }
    // Not P7 targets; for the report: other text comparisons through the same UDF path.
    run(
        "StartsWith(FileName, 'ker')",
        parse("StartsWith([FileName], 'ker')").unwrap(),
        None,
    );
    run(
        "FileName = 'kernel1.dll'",
        parse("[FileName] = 'kernel1.dll'").unwrap(),
        None,
    );
    run(
        "FileName Like 'kernel%.dll'",
        parse("[FileName] Like 'kernel%.dll'").unwrap(),
        None,
    );
    // Sort cost (the P6 target is 500 ms for a text column).
    // The first is the planner's own `rows_sql` (`tl_sortkey("FileName") ASC NULLS FIRST,
    // line`); the second is the raw byte order it replaced, kept for comparison.
    let planned = plan(
        &ViewState {
            sort: vec![timeline_reviewer_core::SortSpec {
                field: "FileName".into(),
                direction: timeline_reviewer_core::SortDirection::Ascending,
            }],
            ..ViewState::default()
        },
        &cx,
    )
    .unwrap();
    assert!(
        planned
            .rows_sql
            .contains("tl_sortkey(\"FileName\") ASC NULLS FIRST, line")
    );
    for (label, sql) in [
        (
            "sort FileName by planned rows_sql",
            planned.rows_sql.clone(),
        ),
        (
            "sort FileName by bytes (old)",
            "SELECT line FROM f1 ORDER BY \"FileName\", line".to_string(),
        ),
    ] {
        let mut ms = Vec::new();
        for _ in 0..RUNS {
            let t = Instant::now();
            let mut stmt = conn.raw().prepare(&sql).unwrap();
            let n = stmt.query_map([], |r| r.get::<_, u32>(0)).unwrap().count();
            assert_eq!(n as u64, ROWS);
            ms.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        println!("{label}: p95 {:.0} ms", p95(ms));
    }
    println!("end: {}", uptime());
    drop(conn);
    store.close();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(worst <= 300.0, "P7 worst p95 {worst:.0} ms > 300 ms");
}
