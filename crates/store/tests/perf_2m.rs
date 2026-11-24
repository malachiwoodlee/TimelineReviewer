//! M3 acceptance 5 (P6, P7, P10, P11) and P16/P13 on a 2M-row, 35-column MFT-shaped table.
//! Ignored by default; run in release under the heavy lock:
//!   cargo xtask disk-check --need 4
//!   cargo xtask heavy -- cargo test --release -p timeline-reviewer-store --test perf_2m \
//!       -- --ignored --nocapture --test-threads=1

mod common;

use arrow::array::{
    ArrayRef, BooleanBuilder, Int64Builder, RecordBatch, StringBuilder, UInt32Array,
};
use common::TestDir;
use std::sync::Arc;
use std::time::{Duration, Instant};
use timeline_reviewer_core::{ColumnType, FileId, SortDirection, SortSpec, Value, ViewState};
use timeline_reviewer_query::{Clock, PlanContext, Schema, plan};
use timeline_reviewer_store::{ColumnDef, Conn, Store, StoreConfig, StoreError, arrow_schema};

const ROWS: u64 = 2_000_000;
const BATCH: u64 = 65_536;
const F: FileId = FileId(1);
const RUNS: usize = 10;

#[derive(Clone, Copy)]
enum K {
    S,
    I,
    B,
    T,
}

// Same 35 columns and kinds as the M0 spike's MFT shape.
const COLS: [(&str, K); 35] = [
    ("EntryNumber", K::I),
    ("SequenceNumber", K::I),
    ("InUse", K::B),
    ("ParentEntryNumber", K::I),
    ("ParentSequenceNumber", K::I),
    ("ParentPath", K::S),
    ("FileName", K::S),
    ("Extension", K::S),
    ("FileSize", K::I),
    ("ReferenceCount", K::I),
    ("ReparseTarget", K::S),
    ("IsDirectory", K::B),
    ("HasAds", K::B),
    ("IsAds", K::B),
    ("SiLessThanFn", K::B),
    ("USecZeros", K::B),
    ("Copied", K::B),
    ("SiFlags", K::S),
    ("NameType", K::S),
    ("Created0x10", K::T),
    ("Created0x30", K::T),
    ("LastModified0x10", K::T),
    ("LastModified0x30", K::T),
    ("LastRecordChange0x10", K::T),
    ("LastRecordChange0x30", K::T),
    ("LastAccess0x10", K::T),
    ("LastAccess0x30", K::T),
    ("UpdateSequenceNumber", K::I),
    ("LogfileSequenceNumber", K::I),
    ("SecurityId", K::I),
    ("ObjectIdFileDroid", K::S),
    ("LoggedUtilStream", K::S),
    ("ZoneIdContents", K::S),
    ("FullPath", K::S),
    ("Notes", K::S),
];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const DIRS: [&str; 12] = [
    "Windows",
    "System32",
    "Program Files",
    "Users",
    "AppData",
    "Local",
    "Temp",
    "Microsoft",
    "WinSxS",
    "Drivers",
    "ProgramData",
    "Documents",
];
const WORDS: [&str; 20] = [
    "kernel",
    "update",
    "setup",
    "report",
    "config",
    "driver",
    "service",
    "cache",
    "index",
    "store",
    "backup",
    "module",
    "policy",
    "client",
    "helper",
    "installer",
    "debug",
    "trace",
    "session",
    "audit",
];
const EXTS: [&str; 10] = [
    ".dll", ".exe", ".txt", ".log", ".dat", ".tmp", ".sys", ".xml", ".json", "",
];
const FLAGS: [&str; 6] = [
    "Archive",
    "Archive|Hidden",
    "Archive|System|Hidden",
    "Directory",
    "Archive|Compressed",
    "ReadOnly|Archive",
];

// 2005-01-01 and 2026-12-31 in .NET ticks.
const T2005: i64 = 632_700_192_000_000_000;
const T_SPAN: i64 = 22 * 365 * 864_000_000_000;

fn batch(cols: &[ColumnDef], first: u64, n: u64) -> RecordBatch {
    let mut line = Vec::with_capacity(n as usize);
    let mut arrays: Vec<ArrayRef> = Vec::new();
    for i in 0..n {
        line.push((first + i) as u32);
    }
    arrays.push(Arc::new(UInt32Array::from(line)));
    for (ci, (_, k)) in COLS.iter().enumerate() {
        match k {
            K::S => {
                let mut b = StringBuilder::new();
                for i in 0..n {
                    let row = first + i;
                    let mut r = Rng(row.wrapping_mul(0xD6E8_FEB8_6659_FD93) ^ (ci as u64) << 56);
                    let word = WORDS[r.below(20) as usize];
                    // FileName: 20 words x 400 numbers x 10 extensions = 80,000 distinct.
                    let name = format!("{word}{}{}", r.below(400), EXTS[r.below(10) as usize]);
                    let mut path = String::from(".\\");
                    let mut pr = Rng(row / 7 + 1); // rows share parents
                    for k in 0..(2 + pr.below(5)) {
                        if k > 0 {
                            path.push('\\');
                        }
                        path.push_str(DIRS[pr.below(12) as usize]);
                        path.push_str(&pr.below(30).to_string());
                    }
                    match ci {
                        5 => b.append_value(&path),
                        6 => b.append_value(&name),
                        7 => b.append_value(EXTS[r.below(10) as usize]),
                        17 => b.append_value(FLAGS[r.below(6) as usize]),
                        18 => b.append_value(
                            ["DosWindows", "Windows", "Dos", "Posix"][r.below(4) as usize],
                        ),
                        33 => b.append_value(format!("{path}\\{name}")),
                        10 | 30 | 31 | 32 | 34 => {
                            if r.below(100) < 95 {
                                b.append_null();
                            } else {
                                b.append_value(format!("{word}-{:x}", r.next()));
                            }
                        }
                        _ => b.append_null(),
                    }
                }
                arrays.push(Arc::new(b.finish()));
            }
            K::I => {
                let mut b = Int64Builder::new();
                for i in 0..n {
                    let row = first + i;
                    let mut r = Rng(row.wrapping_mul(0xD6E8_FEB8_6659_FD93) ^ (ci as u64) << 56);
                    b.append_value(match ci {
                        0 => row as i64,
                        1 | 4 => 1 + r.below(30) as i64,
                        3 => r.below(500_000) as i64,
                        8 => r.below(90_000) as i64, // < 100,000 distinct
                        9 => 1 + r.below(3) as i64,
                        29 => r.below(1000) as i64,
                        _ => r.below(1 << 40) as i64,
                    });
                }
                arrays.push(Arc::new(b.finish()));
            }
            K::B => {
                let mut b = BooleanBuilder::new();
                for i in 0..n {
                    let mut r =
                        Rng((first + i).wrapping_mul(0xD6E8_FEB8_6659_FD93) ^ (ci as u64) << 56);
                    b.append_value(r.below(100) < if ci == 2 { 90 } else { 10 });
                }
                arrays.push(Arc::new(b.finish()));
            }
            K::T => {
                let mut b = Int64Builder::new();
                for i in 0..n {
                    let mut r =
                        Rng((first + i).wrapping_mul(0xD6E8_FEB8_6659_FD93) ^ (ci as u64) << 56);
                    if r.below(100) < 2 {
                        b.append_null();
                    } else {
                        // 100 ns precision: the 7th digit is random.
                        b.append_value(T2005 + (r.next() % T_SPAN as u64) as i64);
                    }
                }
                arrays.push(Arc::new(b.finish()));
            }
        }
    }
    RecordBatch::try_new(arrow_schema(cols), arrays).unwrap()
}

fn p95(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[((v.len() as f64 * 0.95).ceil() as usize).max(1) - 1]
}

fn timed(mut f: impl FnMut()) -> Vec<f64> {
    (0..RUNS)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect()
}

fn uptime() -> String {
    std::process::Command::new("uptime")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

fn maxrss_mib() -> f64 {
    // SAFETY: getrusage fills a zeroed struct.
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    ru.ru_maxrss as f64 / (1024.0 * 1024.0) // bytes on macOS
}

fn mft_cols() -> Vec<ColumnDef> {
    COLS.iter()
        .map(|(n, k)| {
            ColumnDef::new(
                *n,
                match k {
                    K::S => ColumnType::Text,
                    K::I => ColumnType::Int64,
                    K::B => ColumnType::Bool,
                    K::T => ColumnType::Ticks,
                },
            )
        })
        .collect()
}

/// Opens a store and ingests the 2M-row MFT-shaped table through the single appender.
fn load_2m(dir: &TestDir) -> (Store, Conn, Vec<ColumnDef>) {
    let mut cfg = StoreConfig::new(dir.cache());
    // The planner's text sorts call `tl_sortkey`.
    cfg.init_conn = vec![Arc::new(timeline_reviewer_query::register_functions)];
    load_2m_with(cfg)
}

/// The SQL the planner emits for a sort-only view of the MFT table: the P6 benchmarks time
/// this `rows_sql` (`ORDER BY tl_sortkey("c") ASC NULLS FIRST, line`, or the `__sk_` column
/// once materialized), not a hand-written ORDER BY.
fn planned_rows_sql(sort: &[(&str, SortDirection)], sort_keys: &[&str]) -> String {
    let schema = Schema::new(
        mft_cols()
            .iter()
            .map(|c| timeline_reviewer_query::ColumnDef::new(&c.name, c.ty))
            .collect(),
    );
    let view = ViewState {
        sort: sort
            .iter()
            .map(|(f, d)| SortSpec {
                field: (*f).into(),
                direction: *d,
            })
            .collect(),
        ..ViewState::default()
    };
    let p = plan(
        &view,
        &PlanContext {
            file: F,
            generation: 1,
            schema: &schema,
            clock: Clock::new(0),
            date_format: "yyyy-MM-dd HH:mm:ss.fffffff",
            custom_sort: &[],
            sort_keys,
        },
    )
    .unwrap();
    assert!(p.params.is_empty(), "a sort-only plan binds nothing");
    p.rows_sql
}

fn load_2m_with(cfg: StoreConfig) -> (Store, Conn, Vec<ColumnDef>) {
    let cols = mft_cols();
    let store = Store::open(&cfg).unwrap();
    let conn = store.connect().unwrap();
    conn.create_file(F, &cols).unwrap();
    let t = Instant::now();
    let mut w = conn.begin_ingest(F).unwrap();
    let mut first = 1u64;
    while first <= ROWS {
        let n = BATCH.min(ROWS - first + 1);
        w.append(batch(&cols, first, n)).unwrap();
        first += n;
    }
    assert_eq!(w.finish().unwrap(), ROWS);
    let ingest_s = t.elapsed().as_secs_f64();
    let db_mib = std::fs::metadata(store.db_path()).unwrap().len() as f64 / 1048576.0;
    println!(
        "ingest {ROWS} rows: {ingest_s:.1} s (incl. generation), db {db_mib:.0} MiB, maxrss {:.0} MiB",
        maxrss_mib()
    );
    println!("load: {}", uptime());
    assert_eq!(conn.row_count(F).unwrap(), ROWS);
    (store, conn, cols)
}

#[test]
#[ignore = "2M-row benchmark; run in release under `cargo xtask heavy`"]
fn p_targets_2m_mft() {
    let dir = TestDir::new("perf");
    let (store, conn, _cols) = load_2m(&dir);

    let mut results: Vec<(String, f64, f64)> = Vec::new();
    let mut rec = |name: &str, target_ms: f64, v: Vec<f64>| {
        let p = p95(v);
        println!("{name}: p95 {p:.0} ms (target <= {target_ms:.0})");
        results.push((name.to_owned(), p, target_ms));
    };

    // P6: sort any column, row IDs back in Rust, ties broken by line.
    for col in [
        "FileName",
        "FileSize",
        "Created0x10",
        "LastModified0x10",
        "ParentPath",
    ] {
        let sql = planned_rows_sql(&[(col, SortDirection::Ascending)], &[]);
        println!("P6 plan: {sql}");
        let mut last = Vec::new();
        let v = timed(|| last = conn.row_ids(&sql).unwrap());
        assert_eq!(last.len() as u64, ROWS);
        rec(&format!("P6 sort {col}"), 500.0, v);
    }
    // Multi-sort (not a P-target by itself; reported).
    let multi = planned_rows_sql(
        &[
            ("Extension", SortDirection::Ascending),
            ("Created0x10", SortDirection::Descending),
        ],
        &[],
    );
    let v = timed(|| {
        conn.row_ids(&multi).unwrap();
    });
    println!(
        "multi-sort Extension,Created0x10 DESC: p95 {:.0} ms",
        p95(v)
    );

    // P7: Contains on text columns.
    for (col, needle) in [
        ("FileName", "kernel"),
        ("ParentPath", "system32"),
        ("FullPath", "update1"),
    ] {
        let sql = format!("SELECT line FROM f1 WHERE contains(lower(\"{col}\"), '{needle}')");
        let mut last = Vec::new();
        let v = timed(|| last = conn.row_ids(&sql).unwrap());
        assert!(
            !last.is_empty() && last.windows(2).all(|w| w[0] < w[1]),
            "{col}: hits in line order"
        );
        println!("  {col} contains '{needle}': {} hits", last.len());
        rec(&format!("P7 contains {col}"), 300.0, v);
    }

    // P10: group by one column with counts.
    for col in [
        "Extension",
        "SiFlags",
        "FileName",
        "SecurityId",
        "ParentEntryNumber",
    ] {
        let mut last = Vec::new();
        let v = timed(|| last = conn.group_counts(F, &[col], None).unwrap());
        let total: i64 = last
            .iter()
            .map(|r| {
                if let Some(Value::Int64(c)) = r.last() {
                    *c
                } else {
                    0
                }
            })
            .sum();
        assert_eq!(total as u64, ROWS);
        println!("  group {col}: {} groups", last.len());
        rec(&format!("P10 group {col}"), 500.0, v);
    }

    // P11: popup values, columns with <= 100,000 distinct values.
    for col in ["FileName", "FileSize", "Extension", "SecurityId"] {
        let mut last = Vec::new();
        let v = timed(|| last = conn.distinct_counts(F, col, None).unwrap());
        assert!(last.len() <= 100_000);
        println!("  distinct {col}: {} values", last.len());
        rec(&format!("P11 distinct {col}"), 500.0, v);
    }

    // P13: tag 10,000 rows (store side).
    let ten_k: Vec<u32> = (0..10_000).map(|i| 1 + i * 199).collect();
    let v = timed(|| {
        conn.tags_clear(F).unwrap();
        conn.tags_add(F, &ten_k).unwrap();
    });
    rec("P13 tag 10k (clear+add)", 100.0, v);

    // P16: interrupt a query that cannot finish on its own (a 400M-row hash sort, the one
    // `interrupt_returns_within_100ms` uses), so every run measures a real interrupt on a
    // fast or idle machine. The delay varies from 150 ms (after the query is running)
    // through the sort's later phases; every run must come back Interrupted.
    let mut lat = Vec::new();
    for run in 0..RUNS {
        // Conn is Send, not Sync: the worker thread owns its connection for the query.
        let worker = store.connect().unwrap();
        let handle = worker.interrupt_handle();
        let q = std::thread::spawn(move || run_endless_sort(worker));
        std::thread::sleep(Duration::from_millis(150 + 60 * run as u64));
        let t0 = Instant::now();
        handle.interrupt();
        let (res, done) = q.join().unwrap();
        assert!(
            matches!(res, Err(StoreError::Interrupted)),
            "run {run}: the endless sort must be interrupted, got {res:?}"
        );
        lat.push(done.duration_since(t0).as_secs_f64() * 1000.0);
    }
    assert_eq!(lat.len(), RUNS);
    println!("P16 interrupt latencies (ms): {lat:.1?}");
    rec("P16 interrupt", 100.0, lat);
    // The connection works after an interrupt.
    assert_eq!(conn.row_count(F).unwrap(), ROWS);

    println!("peak maxrss {:.0} MiB; load: {}", maxrss_mib(), uptime());
    let misses: Vec<_> = results.iter().filter(|(_, p, t)| p > t).collect();
    assert!(misses.is_empty(), "P-target misses: {misses:?}");
}

fn run_endless_sort(conn: Conn) -> (Result<usize, StoreError>, Instant) {
    let r = conn
        .row_ids("SELECT i::UINTEGER FROM range(400000000) t(i) ORDER BY hash(i)")
        .map(|v| v.len());
    (r, Instant::now())
}

/// P7 as the engine runs it (SPEC 3.4.2, M9 acceptance 6): push ~1.9M search-hit lines into
/// `s<id>_g<gen>`, then the semi-join with a sort and a group-by over the 2M-row table.
/// The shape matches the SEARCH-BENCH `d_join` run (sort by a numeric column with line as
/// tie-break, group by a low-cardinality text column). Target: push + query <= 200 ms p95.
#[test]
#[ignore = "2M-row benchmark; run in release under `cargo xtask heavy`"]
fn p7_hit_push_and_semijoin_2m() {
    let dir = TestDir::new("p7");
    let (_store, conn, _cols) = load_2m(&dir);

    // ~1.9M hits in line order: every line except each 20th (1,900,000 of 2,000,000).
    let hits: Vec<u32> = (1..=ROWS as u32).filter(|l| l % 20 != 0).collect();
    assert_eq!(hits.len(), 1_900_000);

    let (mut push, mut query, mut total) = (Vec::new(), Vec::new(), Vec::new());
    let (mut n_sorted, mut n_groups) = (0usize, 0usize);
    // One warm-up run so the first push doesn't pay for page-cache and allocator warm-up.
    for run in 0..=RUNS {
        let generation = run as u64 + 1;
        let t = Instant::now();
        let name = conn.hits_push(F, generation, &hits).unwrap();
        let push_ms = t.elapsed().as_secs_f64() * 1000.0;

        let t = Instant::now();
        let ids = conn
            .row_ids(&format!(
                "SELECT line FROM f1 SEMI JOIN {name} USING (line) ORDER BY \"FileSize\" NULLS LAST, line"
            ))
            .unwrap();
        let groups = conn
            .query_rows(
                &format!(
                    "SELECT \"Extension\", count(*) FROM f1 SEMI JOIN {name} USING (line) GROUP BY \"Extension\""
                ),
                &[ColumnType::Text, ColumnType::Int64],
            )
            .unwrap()
            .len();
        let q_ms = t.elapsed().as_secs_f64() * 1000.0;
        conn.hits_drop(F, generation).unwrap();
        n_sorted = ids.len();
        n_groups = groups;
        if run > 0 {
            push.push(push_ms);
            query.push(q_ms);
            total.push(push_ms + q_ms);
        }
    }
    assert_eq!(n_sorted, hits.len());
    println!(
        "P7 real path: {} hit lines pushed, {n_sorted} rows sorted, {n_groups} groups",
        hits.len()
    );
    println!(
        "P7 push {:.0} ms p95, semi-join+sort+group-by {:.0} ms p95, total {:.0} ms p95 (target <= 200)",
        p95(push.clone()),
        p95(query.clone()),
        p95(total.clone())
    );
    println!("P7 runs total (ms): {total:.0?}");
    println!("load: {}", uptime());
    let p = p95(total);
    assert!(
        p <= 200.0,
        "P7 push + semi-join + sort + group-by p95 {p:.0} ms > 200 ms"
    );
}

/// P6 with a materialized sort key (`Conn::ensure_sort_key`): the worst case, FullPath, sorted
/// by `tl_sortkey(col)` each time versus the cached `__sk_FullPath` column. Reports the first
/// sort including materialization, repeat sorts, and the memory and disk cost.
#[test]
#[ignore = "2M-row benchmark; run in release under `cargo xtask heavy`"]
fn p6_materialized_sort_key_2m() {
    let dir = TestDir::new("perf-sk");
    let mut cfg = StoreConfig::new(dir.cache());
    cfg.init_conn = vec![Arc::new(timeline_reviewer_query::register_functions)];
    // `SK_LIMIT_MIB=<n>` reruns the benchmark under a tighter `storeMemoryLimitMiB`.
    if let Some(n) = std::env::var("SK_LIMIT_MIB")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        cfg.memory_limit_mib = n;
    }
    let limit_mib = cfg.memory_limit_mib;
    let (store, conn, _cols) = load_2m_with(cfg);
    let size_mib = |s: &Store| std::fs::metadata(s.db_path()).unwrap().len() as f64 / 1048576.0;
    let db_mib = |c: &Conn| {
        let r = c
            .query_rows(
                "SELECT database_size, memory_usage FROM pragma_database_size()",
                &[ColumnType::Text, ColumnType::Text],
            )
            .unwrap();
        format!("{r:?}")
    };
    println!("start: {}", uptime());
    println!(
        "before: db file {:.0} MiB, {}, maxrss {:.0} MiB, limit {limit_mib} MiB",
        size_mib(&store),
        db_mib(&conn),
        maxrss_mib()
    );

    let fn_sql = planned_rows_sql(&[("FullPath", SortDirection::Ascending)], &[]);
    assert!(fn_sql.contains("tl_sortkey(\"FullPath\") ASC NULLS FIRST, line"));
    let mut last = Vec::new();
    let v = timed(|| last = conn.row_ids(&fn_sql).unwrap());
    assert_eq!(last.len() as u64, ROWS);
    println!(
        "sort by tl_sortkey(FullPath): runs {v:.0?} ms, p95 {:.0}",
        p95(v.clone())
    );
    let expect = last.clone();

    let t = Instant::now();
    let sk = conn.ensure_sort_key(F, "FullPath").unwrap();
    let mat_ms = t.elapsed().as_secs_f64() * 1000.0;
    println!(
        "materialize {sk}: {mat_ms:.0} ms; db file {:.0} MiB, {}, maxrss {:.0} MiB",
        size_mib(&store),
        db_mib(&conn),
        maxrss_mib()
    );
    let sk_sql = planned_rows_sql(&[("FullPath", SortDirection::Ascending)], &["FullPath"]);
    assert!(
        sk_sql.contains(&format!("\"{sk}\" ASC NULLS FIRST, line")),
        "{sk_sql}"
    );
    let t = Instant::now();
    last = conn.row_ids(&sk_sql).unwrap();
    println!(
        "first sort after materialization: {:.0} ms (first sort incl. materialization {:.0} ms)",
        t.elapsed().as_secs_f64() * 1000.0,
        mat_ms + t.elapsed().as_secs_f64() * 1000.0
    );
    assert_eq!(last, expect, "materialized order equals tl_sortkey order");
    let v = timed(|| last = conn.row_ids(&sk_sql).unwrap());
    assert_eq!(last, expect);
    println!(
        "repeat sorts by {sk}: runs {v:.0?} ms, p95 {:.0} (target <= 500)",
        p95(v.clone())
    );
    println!(
        "after: db file {:.0} MiB, {}, maxrss {:.0} MiB",
        size_mib(&store),
        db_mib(&conn),
        maxrss_mib()
    );
    println!("end: {}", uptime());
}
