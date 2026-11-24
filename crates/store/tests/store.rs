//! M3 acceptance tests 1, 2, 3, 4 (small), 6, plus the ingest and hit-table contracts.

mod common;

use common::TestDir;
use std::time::{Duration, Instant};
use timeline_reviewer_core::{ColumnType, FileId, Line, RowValues, Ticks, Value};
use timeline_reviewer_store::{
    BatchBuilder, ColumnDef, Conn, Store, StoreConfig, StoreError, file_table, hit_table,
};

fn open(dir: &TestDir) -> Store {
    Store::open(&StoreConfig::new(dir.cache())).unwrap()
}

const F: FileId = FileId(1);

fn all_types() -> Vec<ColumnDef> {
    vec![
        ColumnDef::new("Text", ColumnType::Text),
        ColumnDef::new("Int", ColumnType::Int64),
        ColumnDef::new("UInt", ColumnType::UInt64),
        ColumnDef::new("Dbl", ColumnType::Double),
        ColumnDef::new("Flag", ColumnType::Bool),
        ColumnDef::new("When", ColumnType::Ticks),
        ColumnDef::new("Span", ColumnType::Duration),
    ]
}

fn ingest(conn: &Conn, file: FileId, cols: &[ColumnDef], rows: &[(Line, RowValues)]) {
    conn.create_file(file, cols).unwrap();
    let mut b = BatchBuilder::new(cols).unwrap();
    for (l, r) in rows {
        b.push(*l, r).unwrap();
    }
    let mut w = conn.begin_ingest(file).unwrap();
    w.append(b.finish().unwrap()).unwrap();
    w.finish().unwrap();
}

// ---- acceptance 1: every column type in 3.4.3 ----

#[test]
fn every_column_type_round_trips_typed_values() {
    let dir = TestDir::new("types");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    // 100 ns precision is the point: the 7th fractional digit survives.
    let ticks_7th = 638_975_232_001_234_567_i64;
    let filetime_zero = 504_911_232_000_000_000_i64; // 1601-01-01
    let rows = vec![
        (
            1,
            RowValues(vec![
                Value::Text("héllo, \"quoted\"\nnewline".into()),
                Value::Int64(i64::MIN),
                Value::UInt64(u64::MAX),
                Value::Double(0.1 + 0.2),
                Value::Bool(true),
                Value::Ticks(Ticks(ticks_7th)),
                Value::Duration(-864_000_000_000),
            ]),
        ),
        (
            2,
            RowValues(vec![
                Value::Text(String::new()),
                Value::Int64(i64::MAX),
                Value::UInt64(0),
                Value::Double(f64::NEG_INFINITY),
                Value::Bool(false),
                Value::Ticks(Ticks(0)),
                Value::Duration(0),
            ]),
        ),
        (
            3,
            RowValues(vec![
                Value::Null,
                Value::Null,
                Value::Null,
                Value::Null,
                Value::Null,
                Value::Ticks(Ticks(filetime_zero)),
                Value::Null,
            ]),
        ),
    ];
    ingest(&conn, F, &all_types(), &rows);

    // DuckDB column types match the table in 3.4.3.
    let types: Vec<String> = conn
        .raw()
        .prepare("SELECT column_type FROM (DESCRIBE f1) ORDER BY ALL")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut want = vec![
        "UINTEGER", "VARCHAR", "BIGINT", "UBIGINT", "DOUBLE", "BOOLEAN", "BIGINT", "BIGINT",
    ];
    want.sort_unstable();
    assert_eq!(types, want);

    let tys: Vec<ColumnType> = all_types().iter().map(|c| c.ty).collect();
    let got = conn
        .query_rows(
            "SELECT Text, Int, UInt, Dbl, Flag, \"When\", Span FROM f1 ORDER BY line",
            &tys,
        )
        .unwrap();
    let want: Vec<Vec<Value>> = rows.iter().map(|(_, r)| r.0.clone()).collect();
    assert_eq!(got, want);

    // Ticks stay exact in SQL, and tl_ts converts for calendar functions.
    let one: i64 = conn
        .raw()
        .query_row("SELECT \"When\" FROM f1 WHERE line = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(one % 10, 7);
    let (y, y0): (i64, i64) = conn
        .raw()
        .query_row(
            "SELECT year(tl_ts(\"When\")), (SELECT year(tl_ts(\"When\")) FROM f1 WHERE line = 3) FROM f1 WHERE line = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((y, y0), (2025, 1601));
    assert_eq!(conn.row_count(F).unwrap(), 3);
}

/// D-1 (rev 2.3): a non-nullable column holds its type default (0, false, 0 ticks) for empty
/// input, a nullable column holds NULL. The store keeps the two apart in sort, filter,
/// group, and distinct, because the ingest decides and the store stores what it is given.
#[test]
fn type_default_and_null_stay_distinct() {
    let dir = TestDir::new("d1");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    let cols = vec![
        ColumnDef::new("N", ColumnType::Int64),
        ColumnDef::new("B", ColumnType::Bool),
        ColumnDef::new("T", ColumnType::Ticks),
        ColumnDef::new("S", ColumnType::Text),
    ];
    let dflt = RowValues(vec![
        Value::Int64(0),
        Value::Bool(false),
        Value::Ticks(Ticks(0)),
        Value::Text(String::new()),
    ]);
    let nulls = RowValues(vec![Value::Null; 4]);
    let rows = vec![(1, dflt.clone()), (2, nulls.clone()), (3, dflt), (4, nulls)];
    ingest(&conn, F, &cols, &rows);
    for c in ["N", "B", "T", "S"] {
        let nulls = conn
            .scalar_u64(&format!("SELECT count(*) FROM f1 WHERE {c} IS NULL"))
            .unwrap();
        assert_eq!(nulls, 2, "{c}: NULL rows");
        let zero = match c {
            "N" | "T" => "0",
            "B" => "false",
            _ => "''",
        };
        let d = conn
            .scalar_u64(&format!("SELECT count(*) FROM f1 WHERE {c} = {zero}"))
            .unwrap();
        assert_eq!(d, 2, "{c}: default rows (NULL never equals the default)");
        let groups = conn.group_counts(F, &[c], None).unwrap();
        assert_eq!(groups.len(), 2, "{c}: default and NULL are two groups");
        let dc = conn.distinct_counts(F, c, None).unwrap();
        assert_eq!(dc.len(), 2);
        assert!(dc.iter().any(|(v, n)| *v == Value::Null && *n == 2));
        // Sort: explicit NULLS FIRST puts NULL rows ahead of the defaults; the planner
        // must always write the null placement (DuckDB's default differs).
        let ids = conn
            .row_ids(&format!(
                "SELECT line FROM f1 ORDER BY {c} ASC NULLS FIRST, line"
            ))
            .unwrap();
        assert_eq!(ids, vec![2, 4, 1, 3], "{c}");
    }
}

#[test]
fn builder_rejects_type_mismatch_and_bad_schemas() {
    let cols = all_types();
    let mut b = BatchBuilder::new(&cols).unwrap();
    let mut row = vec![Value::Null; 7];
    row[1] = Value::Text("not an int".into());
    let err = b.push(1, &RowValues(row)).unwrap_err();
    assert!(matches!(err, StoreError::TypeMismatch { .. }), "{err}");
    assert!(b.is_empty(), "failed push leaves the builder unchanged");
    assert!(b.push(1, &RowValues(vec![Value::Null])).is_err());

    let dup = [
        ColumnDef::new("A", ColumnType::Text),
        ColumnDef::new("a", ColumnType::Int64),
    ];
    assert!(BatchBuilder::new(&dup).is_err());
    let reserved = [ColumnDef::new("Line", ColumnType::Text)];
    assert!(BatchBuilder::new(&reserved).is_err());
}

#[test]
fn one_appender_per_file_in_line_order() {
    let dir = TestDir::new("appender");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    let cols = vec![ColumnDef::new("n", ColumnType::Int64)];
    conn.create_file(F, &cols).unwrap();

    let mk = |lines: &[Line]| {
        let mut b = BatchBuilder::new(&cols).unwrap();
        for l in lines {
            b.push(*l, &RowValues(vec![Value::Int64(i64::from(*l))]))
                .unwrap();
        }
        b.finish().unwrap()
    };
    let mut w = conn.begin_ingest(F).unwrap();
    // A second appender, even on another connection, is refused.
    let other = store.connect().unwrap();
    assert!(matches!(
        other.begin_ingest(F),
        Err(StoreError::AppenderOpen(1))
    ));
    w.append(mk(&[1, 2, 3])).unwrap();
    // Overlap with the previous batch and a descending batch are refused.
    assert!(matches!(
        w.append(mk(&[3, 4])),
        Err(StoreError::OutOfOrder {
            previous: 3,
            line: 3
        })
    ));
    assert!(matches!(
        w.append(mk(&[9, 5])),
        Err(StoreError::OutOfOrder { .. })
    ));
    w.append(mk(&[4, 5])).unwrap();
    assert_eq!(w.finish().unwrap(), 5);
    // After finish the table holds rows, so a second writer is refused (it could not keep
    // `line` increasing), and the refusal does not leak the appender slot.
    for _ in 0..2 {
        assert!(matches!(
            other.begin_ingest(F),
            Err(StoreError::TableNotEmpty(1))
        ));
    }

    // Physical order equals line order.
    let ids = conn.row_ids("SELECT line FROM f1 ORDER BY rowid").unwrap();
    assert_eq!(ids, vec![1, 2, 3, 4, 5]);
}

// ---- acceptance 2: handwritten SQL ----

fn sample(n: u32) -> (Vec<ColumnDef>, Vec<(Line, RowValues)>) {
    let cols = vec![
        ColumnDef::new("Name", ColumnType::Text),
        ColumnDef::new("Size", ColumnType::Int64),
        ColumnDef::new("When", ColumnType::Ticks),
    ];
    let names = ["alpha", "beta", "gamma", "delta"];
    let rows = (1..=n)
        .map(|l| {
            let name = if l % 10 == 0 {
                Value::Null
            } else {
                Value::Text(names[(l % 4) as usize].into())
            };
            (
                l,
                RowValues(vec![
                    name,
                    Value::Int64(i64::from(l % 7)),
                    Value::Ticks(Ticks(i64::from(l) * 10_000_000)),
                ]),
            )
        })
        .collect();
    (cols, rows)
}

#[test]
fn handwritten_sql_sort_filter_group_distinct() {
    let dir = TestDir::new("sql");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    let (cols, rows) = sample(1000);
    ingest(&conn, F, &cols, &rows);
    let t = file_table(F);

    let size = |l: Line| i64::from(l % 7);
    let name = |l: Line| -> Option<&'static str> {
        (!l.is_multiple_of(10)).then(|| ["alpha", "beta", "gamma", "delta"][(l % 4) as usize])
    };

    // Sort descending on an integer, ties by line.
    let got = conn
        .row_ids(&format!("SELECT line FROM {t} ORDER BY Size DESC, line"))
        .unwrap();
    let mut want: Vec<Line> = (1..=1000).collect();
    want.sort_by_key(|l| (std::cmp::Reverse(size(*l)), *l));
    assert_eq!(got, want);

    // Multi-sort: text ascending (NULLs first), then ticks descending.
    let got = conn
        .row_ids(&format!(
            "SELECT line FROM {t} ORDER BY Name ASC NULLS FIRST, \"When\" DESC"
        ))
        .unwrap();
    let mut want: Vec<Line> = (1..=1000).collect();
    want.sort_by(|a, b| name(*a).cmp(&name(*b)).then(b.cmp(a)));
    assert_eq!(got, want);

    // Filters: text contains (case-insensitive), numeric range, IS NULL, ticks range.
    let got = conn
        .row_ids(&format!(
            "SELECT line FROM {t} WHERE contains(lower(Name), 'alp') AND Size BETWEEN 2 AND 4 ORDER BY line"
        ))
        .unwrap();
    let want: Vec<Line> = (1..=1000)
        .filter(|l| name(*l) == Some("alpha") && (2..=4).contains(&size(*l)))
        .collect();
    assert_eq!(got, want);
    assert!(!want.is_empty());
    let got = conn
        .row_ids(&format!(
            "SELECT line FROM {t} WHERE Name IS NULL ORDER BY line"
        ))
        .unwrap();
    assert_eq!(got, (1..=100).map(|i| i * 10).collect::<Vec<Line>>());
    let got = conn
        .scalar_u64(&format!(
            "SELECT count(*) FROM {t} WHERE \"When\" >= 50000000000 AND \"When\" < 51000000000"
        ))
        .unwrap();
    assert_eq!(got, 0); // lines are 1..=1000, so ticks never reach 5000 s
    let got = conn
        .scalar_u64(&format!(
            "SELECT count(*) FROM {t} WHERE \"When\" >= 5000000000 AND \"When\" < 6000000000"
        ))
        .unwrap();
    assert_eq!(got, 100);

    // Group with counts, two keys.
    let got = conn.group_counts(F, &["Name", "Size"], None).unwrap();
    let mut want = std::collections::BTreeMap::new();
    for l in 1..=1000u32 {
        *want.entry((name(l), size(l))).or_insert(0i64) += 1;
    }
    let want: Vec<Vec<Value>> = want
        .into_iter()
        .map(|((n, s), c)| {
            vec![
                n.map_or(Value::Null, |n| Value::Text(n.into())),
                Value::Int64(s),
                Value::Int64(c),
            ]
        })
        .collect();
    assert_eq!(got, want);
    // Group under a filter.
    let got = conn
        .group_counts(F, &["Size"], Some("Name = 'beta'"))
        .unwrap();
    assert_eq!(
        got.iter()
            .map(|r| match r.last() {
                Some(Value::Int64(c)) => *c,
                _ => -1,
            })
            .sum::<i64>(),
        (1..=1000u32).filter(|l| name(*l) == Some("beta")).count() as i64
    );

    // Distinct values with counts, most frequent first, NULL included.
    let got = conn.distinct_counts(F, "Name", None).unwrap();
    assert_eq!(got.iter().map(|(_, c)| c).sum::<u64>(), 1000);
    assert!(got.windows(2).all(|w| w[0].1 >= w[1].1));
    assert!(got.iter().any(|(v, c)| *v == Value::Null && *c == 100));
    let beta = got
        .iter()
        .find(|(v, _)| *v == Value::Text("beta".into()))
        .unwrap();
    assert_eq!(
        beta.1,
        (1..=1000u32).filter(|l| name(*l) == Some("beta")).count() as u64
    );
    // Filtered distinct, and a ticks column keeps its type.
    let got = conn.distinct_counts(F, "When", Some("line <= 3")).unwrap();
    assert_eq!(got.len(), 3);
    assert!(matches!(got[0].0, Value::Ticks(_)));
}

// ---- acceptance 3: tags ----

#[test]
fn tags_round_trip() {
    let dir = TestDir::new("tags");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    let (cols, rows) = sample(100);
    ingest(&conn, F, &cols, &rows);

    assert_eq!(conn.tags_lines(F).unwrap(), Vec::<Line>::new());
    conn.tags_add(F, &[5, 3, 5, 99]).unwrap();
    assert_eq!(conn.tags_lines(F).unwrap(), vec![3, 5, 99]);
    conn.tags_add(F, &[3, 4]).unwrap(); // already-tagged lines are ignored
    assert_eq!(conn.tags_lines(F).unwrap(), vec![3, 4, 5, 99]);
    conn.tags_remove(F, &[4, 50]).unwrap();
    assert_eq!(conn.tags_lines(F).unwrap(), vec![3, 5, 99]);

    // "Tag is checked" takes part in SQL filters and sorts.
    let tagged = conn
        .row_ids("SELECT f.line FROM f1 f SEMI JOIN t1 USING (line) ORDER BY f.line DESC")
        .unwrap();
    assert_eq!(tagged, vec![99, 5, 3]);
    let first = conn
        .row_ids("SELECT line FROM f1 ORDER BY line IN (SELECT line FROM t1) DESC, line LIMIT 4")
        .unwrap();
    assert_eq!(first, vec![3, 5, 99, 1]);

    // Session restore replaces the set; another connection sees it (tags are not TEMP).
    conn.tags_replace(F, &[10, 20, 30]).unwrap();
    let other = store.connect().unwrap();
    assert_eq!(other.tags_lines(F).unwrap(), vec![10, 20, 30]);
    assert_eq!(other.tags_count(F).unwrap(), 3);
    conn.tags_clear(F).unwrap();
    assert_eq!(other.tags_count(F).unwrap(), 0);

    // Bulk: 10,000 lines.
    let many: Vec<Line> = (1..=10_000).collect();
    conn.tags_add(F, &many).unwrap();
    assert_eq!(conn.tags_count(F).unwrap(), 10_000);
}

/// tle-kbu.65.7: replacing the tag set is one transaction. A fill that fails after the DROP and
/// CREATE leaves the old tags (and the table) in place, and the connection stays usable.
#[test]
fn tags_replace_is_atomic_when_the_fill_fails() {
    let dir = TestDir::new("tags_atomic");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    let (cols, rows) = sample(100);
    ingest(&conn, F, &cols, &rows);
    conn.tags_add(F, &[3, 5, 99]).unwrap();
    // 'x' does not cast to UINTEGER: the INSERT fails after the table was dropped and created.
    assert!(
        conn.tags_replace_with_sql_for_test(F, "SELECT CAST('x' AS UINTEGER)")
            .is_err()
    );
    assert_eq!(conn.tags_lines(F).unwrap(), vec![3, 5, 99]);
    // Still usable, and a good replace commits.
    conn.tags_replace(F, &[7, 8]).unwrap();
    assert_eq!(conn.tags_lines(F).unwrap(), vec![7, 8]);
}

// ---- hit tables (3.4.2) ----

#[test]
fn hit_tables_are_per_generation_temp_and_semi_join() {
    let dir = TestDir::new("hits");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    let (cols, rows) = sample(1000);
    ingest(&conn, F, &cols, &rows);

    let g1 = conn.hits_push(F, 1, &[7, 3, 900, 3]).unwrap();
    assert_eq!(g1, hit_table(F, 1));
    // The planner's join shape: SEMI JOIN s<id>_g<gen> USING (line).
    let got = conn
        .row_ids(&format!(
            "SELECT line FROM f1 SEMI JOIN {g1} USING (line) ORDER BY Size DESC, line"
        ))
        .unwrap();
    // Duplicate hit lines don't duplicate rows (semi join).
    assert_eq!(got.len(), 3);
    let mut want = vec![7u32, 3, 900];
    want.sort_by_key(|l| (std::cmp::Reverse(l % 7), *l));
    assert_eq!(got, want);

    // A newer generation exists beside the old one, so an in-flight old query keeps its table.
    let g2 = conn.hits_push(F, 2, &[1, 2]).unwrap();
    assert_eq!(
        conn.scalar_u64(&format!(
            "SELECT count(*) FROM f1 SEMI JOIN {g1} USING (line)"
        ))
        .unwrap(),
        3
    );
    assert_eq!(
        conn.scalar_u64(&format!(
            "SELECT count(*) FROM f1 SEMI JOIN {g2} USING (line)"
        ))
        .unwrap(),
        2
    );
    // Appending in several calls adds to the same table.
    conn.hits_append(&g2, &[4]).unwrap();
    assert_eq!(
        conn.scalar_u64(&format!("SELECT count(*) FROM {g2}"))
            .unwrap(),
        3
    );

    // TEMP: other connections never see it.
    let other = store.connect().unwrap();
    assert!(
        other
            .scalar_u64(&format!("SELECT count(*) FROM {g1}"))
            .is_err()
    );

    // Creating the same generation twice fails; drop then re-create works.
    assert!(conn.hits_create(F, 1).is_err());
    conn.hits_drop_older(F, 2).unwrap();
    assert!(
        conn.scalar_u64(&format!("SELECT count(*) FROM {g1}"))
            .is_err()
    );
    assert_eq!(
        conn.scalar_u64(&format!("SELECT count(*) FROM {g2}"))
            .unwrap(),
        3
    );
    conn.hits_drop(F, 2).unwrap();
    assert!(
        conn.scalar_u64(&format!("SELECT count(*) FROM {g2}"))
            .is_err()
    );
    conn.hits_push(F, 2, &[]).unwrap();

    // Large push: 1.9M lines.
    let big: Vec<Line> = (1..=1_900_000).collect();
    let g3 = conn.hits_push(F, 3, &big).unwrap();
    assert_eq!(
        conn.scalar_u64(&format!("SELECT count(*) FROM {g3}"))
            .unwrap(),
        1_900_000
    );

    // Closing the file drops f, t, and this connection's s tables.
    conn.drop_file(F).unwrap();
    for t in ["f1", "t1", "s1_g2", "s1_g3"] {
        assert!(
            conn.scalar_u64(&format!("SELECT count(*) FROM {t}"))
                .is_err(),
            "{t}"
        );
    }
    assert!(matches!(conn.columns(F), Err(StoreError::UnknownFile(1))));
    // The file id can be reused after a close.
    ingest(&conn, F, &cols, &rows);
    assert_eq!(conn.row_count(F).unwrap(), 1000);
}

// ---- acceptance 4: interrupt (small; the 2M-row run is in perf_2m) ----

#[test]
fn interrupt_returns_within_100ms() {
    let dir = TestDir::new("interrupt");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    let handle = conn.interrupt_handle();
    let (tx, rx) = std::sync::mpsc::channel();
    let t = std::thread::spawn(move || {
        tx.send(()).unwrap();
        // A sort far too big to finish quickly.
        let r = conn.row_ids("SELECT i::UINTEGER FROM range(400000000) t(i) ORDER BY hash(i)");
        (r, Instant::now())
    });
    rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(500)); // let the query get going
    let t0 = Instant::now();
    handle.interrupt();
    let (res, done) = t.join().unwrap();
    let elapsed = done.duration_since(t0);
    assert!(matches!(res, Err(StoreError::Interrupted)), "{res:?}");
    assert!(elapsed <= Duration::from_millis(100), "took {elapsed:?}");
    println!("interrupt latency: {elapsed:?}");
}

/// An external sort big enough to spill under a 128 MiB limit.
fn spill(conn: &Conn) {
    conn.execute_batch("SET memory_limit = '128MiB'; SET threads = 2")
        .unwrap();
    let rows = conn
        .query_rows(
            "SELECT i FROM range(30000000) t(i) ORDER BY hash(i) OFFSET 29999999",
            &[ColumnType::Int64],
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
}

// ---- acceptance 6: 0700, delete on close, crash recovery ----

#[test]
fn second_store_in_one_directory_is_refused() {
    let dir = TestDir::new("twice");
    let a = open(&dir);
    assert!(matches!(
        Store::open(&StoreConfig::new(dir.cache())),
        Err(StoreError::AlreadyOpen(_))
    ));
    drop(a);
    open(&dir).close();
}

#[test]
fn crash_child() {
    // Runs only as the child of `next_launch_deletes_crash_leftovers`.
    let Ok(cache) = std::env::var("STORE_CRASH_DIR") else {
        return;
    };
    let store = Store::open(&StoreConfig::new(cache)).unwrap();
    let conn = store.connect().unwrap();
    let (cols, rows) = sample(100);
    ingest(&conn, F, &cols, &rows);
    spill(&conn);
    println!("READY");
    std::process::abort(); // no destructors: a crash
}

#[test]
fn next_launch_deletes_crash_leftovers() {
    let dir = TestDir::new("crash");
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_child", "--nocapture", "--test-threads=1"])
        .env("STORE_CRASH_DIR", dir.cache())
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("READY"),
        "{out:?}"
    );
    assert!(!out.status.success(), "child must die by abort");

    let names = |d: &std::path::Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    let before = names(&dir.cache());
    assert!(
        before
            .iter()
            .any(|n| n.starts_with("store-") && n.ends_with(".duckdb")),
        "crash left no db file: {before:?}"
    );

    // A live owner's files are kept: borrow the pid of a running process.
    let mut sleeper = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let live = dir.cache().join(format!("store-{}.duckdb", sleeper.id()));
    std::fs::write(&live, b"x").unwrap();

    let store = open(&dir);
    let after = names(&dir.cache());
    let mine = format!("store-{}.", std::process::id());
    for n in &before {
        assert!(!after.contains(n), "crashed run's {n} survived: {after:?}");
    }
    assert!(live.exists(), "a live process's file must not be deleted");
    for n in &after {
        assert!(
            n.starts_with(&mine) || n == live.file_name().unwrap().to_str().unwrap(),
            "unexpected {n}"
        );
    }
    let _ = sleeper.kill();
    let _ = sleeper.wait();
    store.close();
}

// ---- follow-ups: interrupt matching, ingest refusal, harden scope, validation, init_sql ----

#[test]
fn only_a_real_interrupt_maps_to_interrupted() {
    let dir = TestDir::new("errmap");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    let cols = vec![ColumnDef::new("INTERRUPTS_not", ColumnType::Int64)];
    conn.create_file(F, &cols).unwrap();

    // The word INTERRUPT inside user text or an identifier is an ordinary error.
    let e = conn
        .execute_batch("SELECT 'INTERRUPT'::BIGINT")
        .unwrap_err();
    assert!(matches!(e, StoreError::Duck(_)), "{e:?}");
    let e = conn.row_ids("SELECT \"INTERRUPTS\" FROM f1").unwrap_err();
    assert!(matches!(e, StoreError::Duck(_)), "{e:?}");
    let e = conn
        .query_rows("SELECT 'INTERRUPT'::BIGINT", &[ColumnType::Int64])
        .unwrap_err();
    assert!(matches!(e, StoreError::Duck(_)), "{e:?}");

    // A real interrupt (the sort from `interrupt_returns_within_100ms`) is Interrupted.
    let handle = conn.interrupt_handle();
    let t = std::thread::spawn(move || {
        conn.row_ids("SELECT i::UINTEGER FROM range(400000000) t(i) ORDER BY hash(i)")
    });
    std::thread::sleep(Duration::from_millis(500));
    handle.interrupt();
    let r = t.join().unwrap();
    assert!(matches!(r, Err(StoreError::Interrupted)), "{r:?}");
}

#[test]
fn second_writer_on_a_table_with_rows_is_refused() {
    let dir = TestDir::new("reingest");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    let (cols, rows) = sample(10);
    // Empty table: fine, and an abandoned writer that wrote nothing leaves it reusable.
    conn.create_file(F, &cols).unwrap();
    drop(conn.begin_ingest(F).unwrap());
    ingest_into(&conn, F, &cols, &rows);
    assert!(matches!(
        conn.begin_ingest(F),
        Err(StoreError::TableNotEmpty(1))
    ));
    assert_eq!(conn.row_count(F).unwrap(), 10);
    // Drop and recreate is the reload path.
    conn.drop_file(F).unwrap();
    conn.create_file(F, &cols).unwrap();
    ingest_into(&conn, F, &cols, &rows);
    assert_eq!(conn.row_count(F).unwrap(), 10);
}

fn ingest_into(conn: &Conn, file: FileId, cols: &[ColumnDef], rows: &[(Line, RowValues)]) {
    let mut b = BatchBuilder::new(cols).unwrap();
    for (l, r) in rows {
        b.push(*l, r).unwrap();
    }
    let mut w = conn.begin_ingest(file).unwrap();
    w.append(b.finish().unwrap()).unwrap();
    w.finish().unwrap();
}

#[test]
fn column_names_compare_like_duckdb_identifiers() {
    // DuckDB folds ASCII only: `A`/`a` collide, `É`/`é` are two columns.
    let dir = TestDir::new("fold");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    let accents = [
        ColumnDef::new("\u{c9}", ColumnType::Text),
        ColumnDef::new("\u{e9}", ColumnType::Int64),
    ];
    BatchBuilder::new(&accents).unwrap();
    conn.create_file(F, &accents).unwrap();
    // DuckDB itself agrees: those names are distinct, ASCII twins are not.
    assert!(
        conn.execute_batch("CREATE TABLE x(\"a\" INT, \"A\" INT)")
            .is_err()
    );
    let ascii = [
        ColumnDef::new("Name", ColumnType::Text),
        ColumnDef::new("NAME", ColumnType::Text),
    ];
    assert!(BatchBuilder::new(&ascii).is_err());
    assert!(BatchBuilder::new(&[ColumnDef::new("LINE", ColumnType::Text)]).is_err());
}

#[test]
fn safe_column_names_rename_line_and_duplicates() {
    use timeline_reviewer_store::safe_column_names;
    assert_eq!(
        safe_column_names(&["Line", "Name", "name", "Line_2", "LINE", "x"]),
        vec!["Line_3", "Name", "name_2", "Line_2", "LINE_4", "x"]
    );
    // The app's own Tag column is reserved like Line.
    assert_eq!(
        safe_column_names(&["Line", "Tag", "Name", "TAG", "Tag_2"]),
        vec!["Line_2", "Tag_3", "Name", "TAG_4", "Tag_2"]
    );
    let out = safe_column_names(&["a", "A", "a_2"]);
    assert_eq!(out, vec!["a", "A_3", "a_2"]);
    let cols: Vec<_> = out
        .iter()
        .map(|n| ColumnDef::new(n.clone(), ColumnType::Text))
        .collect();
    BatchBuilder::new(&cols).unwrap();
}

#[test]
fn memory_limit_is_validated() {
    let dir = TestDir::new("memlimit");
    let mut cfg = StoreConfig::new(dir.cache());
    for bad in [0, 1, 255] {
        cfg.memory_limit_mib = bad;
        assert!(
            matches!(Store::open(&cfg), Err(StoreError::Config(_))),
            "{bad} must be rejected"
        );
    }
    // A rejected config leaves no store behind, and the directory still opens.
    cfg.memory_limit_mib = timeline_reviewer_store::MIN_MEMORY_LIMIT_MIB;
    let store = Store::open(&cfg).unwrap();
    assert_eq!(store.memory_limit_mib(), 256);
    store.close();
}

#[test]
fn memory_limit_above_the_ceiling_is_clamped_with_a_warning() {
    let dir = TestDir::new("memclamp");
    let ram = timeline_reviewer_store::physical_ram_mib().expect("physical memory query");
    let mut cfg = StoreConfig::new(dir.cache());
    for over in [ram + 1, ram, u64::MAX] {
        cfg.memory_limit_mib = over;
        let store = Store::open(&cfg).expect("an over-ceiling limit clamps, it does not fail");
        let eff = store.memory_limit_mib();
        assert!(eff < over && eff >= timeline_reviewer_store::MIN_MEMORY_LIMIT_MIB);
        let w = &store.memory_clamp().expect("one clamp").message;
        assert!(
            w.contains(&over.to_string()) && w.contains(&eff.to_string()),
            "{w}"
        );
        store.close();
    }
    // A limit under the cap opens unchanged and silent.
    cfg.memory_limit_mib = timeline_reviewer_store::MIN_MEMORY_LIMIT_MIB;
    let store = Store::open(&cfg).unwrap();
    assert!(store.memory_clamp().is_none());
    store.close();
}

#[test]
fn init_sql_runs_on_every_connection() {
    let dir = TestDir::new("init");
    let mut cfg = StoreConfig::new(dir.cache());
    cfg.init_sql = vec![
        "CREATE OR REPLACE TEMP MACRO tl_plus1(x) AS x + 1".into(),
        "CREATE OR REPLACE TEMP MACRO tl_twice(x) AS tl_plus1(tl_plus1(x))".into(),
    ];
    let store = Store::open(&cfg).unwrap();
    // TEMP macros are per connection, so each clone proves the SQL ran on it.
    for _ in 0..3 {
        let c = store.connect().unwrap();
        let rows = c
            .query_rows("SELECT tl_twice(40)", &[ColumnType::Int64])
            .unwrap();
        assert_eq!(rows, vec![vec![Value::Int64(42)]]);
    }
    drop(store);

    // A failing statement fails open and leaves nothing behind.
    cfg.init_sql = vec!["SELECT * FROM no_such_table".into()];
    assert!(matches!(Store::open(&cfg), Err(StoreError::Duck(_))));
    let left: Vec<_> = std::fs::read_dir(dir.cache()).unwrap().flatten().collect();
    assert!(left.is_empty(), "left behind: {left:?}");
}

#[test]
fn init_conn_hooks_run_on_the_root_and_every_connection() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = TestDir::new("initconn");
    let calls = Arc::new(AtomicUsize::new(0));
    let mut cfg = StoreConfig::new(dir.cache());
    cfg.init_sql = vec!["CREATE OR REPLACE TEMP MACRO tl_plus1(x) AS x + 1".into()];
    let counter = calls.clone();
    cfg.init_conn = vec![
        Arc::new(move |c: &timeline_reviewer_store::Connection| {
            counter.fetch_add(1, Ordering::SeqCst);
            // Runs after init_sql (it uses the macro) and on this very connection (TEMP).
            c.execute_batch("CREATE OR REPLACE TEMP MACRO tl_hook(x) AS tl_plus1(x) * 2")
        }),
        Arc::new(|c: &timeline_reviewer_store::Connection| {
            c.execute_batch("CREATE OR REPLACE TEMP MACRO tl_hook2(x) AS tl_hook(x) + 1")
        }),
    ];
    let store = Store::open(&cfg).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1, "root connection");
    for n in 2..=4 {
        let c = store.connect().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), n, "connect #{}", n - 1);
        let rows = c
            .query_rows("SELECT tl_hook2(20)", &[ColumnType::Int64])
            .unwrap();
        assert_eq!(rows, vec![vec![Value::Int64(43)]]);
    }
    drop(store);

    // A hook error fails open and leaves nothing behind.
    cfg.init_conn = vec![Arc::new(|c: &timeline_reviewer_store::Connection| {
        c.execute_batch("SELECT * FROM no_such_table")
    })];
    assert!(matches!(Store::open(&cfg), Err(StoreError::Duck(_))));
    let left: Vec<_> = std::fs::read_dir(dir.cache()).unwrap().flatten().collect();
    assert!(left.is_empty(), "left behind: {left:?}");

    // A hook that fails only on a clone fails `connect`, not `open`.
    let seen = Arc::new(AtomicUsize::new(0));
    let s2 = seen.clone();
    cfg.init_conn = vec![Arc::new(move |_: &timeline_reviewer_store::Connection| {
        if s2.fetch_add(1, Ordering::SeqCst) == 0 {
            Ok(())
        } else {
            Err(duckdb::Error::InvalidParameterName("hook refuses".into()))
        }
    })];
    let store = Store::open(&cfg).unwrap();
    assert!(matches!(store.connect(), Err(StoreError::Duck(_))));
    // The Debug impl counts hooks instead of printing closures.
    assert!(format!("{cfg:?}").contains("1 hook(s)"));
}

#[test]
fn safe_column_names_drop_blank_headers_like_tle() {
    use timeline_reviewer_store::{safe_column_names, safe_columns};
    // TLE (GenericCsv.cs:99-122) leaves a blank-named column out of the row (SPEC O-16).
    assert_eq!(safe_column_names(&["", "a", ""]), vec!["a"]);
    assert_eq!(
        safe_columns(&["", "a", " \t", "A"]),
        vec![None, Some("a".into()), None, Some("A_2".into())]
    );
    // Blank headers claim no name, so they never force a rename.
    assert_eq!(safe_column_names(&["", "", "x"]), vec!["x"]);
    let out = safe_column_names(&["", "a", ""]);
    let cols: Vec<_> = out
        .iter()
        .map(|n| ColumnDef::new(n.clone(), ColumnType::Text))
        .collect();
    let dir = TestDir::new("blankhdr");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    conn.create_file(F, &cols).unwrap();
    assert_eq!(conn.columns(F).unwrap().len(), 1);
    // All-blank headers leave no columns, which create_file rejects as before.
    assert!(safe_column_names(&["", " "]).is_empty());
}
