//! File-mode hardening: database, WAL, and temp files stay 0600/0700 (SPEC 4.7, M3 acceptance 6).
//!
//! Own test binary, like `umask.rs`. `Store::open` and DDL run under a temporary 0077 umask
//! (`with_private_umask`); in a shared binary a concurrent test could leave that mask in
//! place while DuckDB creates the WAL, and hide a missing `harden`. Here the process umask
//! is 0022 and one test runs at a time, so a missing `harden` shows up as a 0644 WAL.

mod common;

use common::TestDir;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use timeline_reviewer_core::{ColumnType, FileId, Line, RowValues, Ticks, Value};
use timeline_reviewer_store::{BatchBuilder, ColumnDef, Conn, Store, StoreConfig};

const F: FileId = FileId(1);

static SERIAL: Mutex<()> = Mutex::new(());

/// Runs the test alone, under a 0022 process umask (the usual shell default).
fn serial() -> MutexGuard<'static, ()> {
    let g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: no other test in this binary runs while the guard is held.
    unsafe { libc::umask(0o022) };
    g
}

fn open(dir: &TestDir) -> Store {
    Store::open(&StoreConfig::new(dir.cache())).unwrap()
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

fn mode(p: &std::path::Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn own_files_are_0600_dirs_0700_and_deleted_on_close() {
    let _serial = serial();
    let dir = TestDir::new("modes");
    // Open with a pre-existing, too-open directory: the store tightens it.
    std::fs::create_dir_all(dir.cache()).unwrap();
    std::fs::set_permissions(dir.cache(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let cfg = StoreConfig::new(dir.cache());
    let store = Store::open(&cfg).unwrap();
    // Straight after open, before any write, the database file is already private.
    assert_eq!(mode(store.db_path()), 0o600);
    let conn = store.connect().unwrap();
    let (cols, rows) = sample(100);
    ingest(&conn, F, &cols, &rows);
    assert_eq!(mode(store.db_path()), 0o600);
    let mut wal = store.db_path().as_os_str().to_owned();
    wal.push(".wal");
    if std::path::Path::new(&wal).exists() {
        assert_eq!(mode(std::path::Path::new(&wal)), 0o600, "WAL");
    }
    // A spill-sized sort so temp files exist, under a tiny limit. No explicit `harden`:
    // the production paths (open, DDL, ingest finish, queries) apply it themselves.
    spill(&conn);

    assert_eq!(mode(&dir.cache()), 0o700);
    let db = store.db_path().to_path_buf();
    assert_eq!(mode(&db), 0o600);
    let mut seen = 0;
    let mut stack = vec![dir.cache()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let want = if e.path().is_dir() { 0o700 } else { 0o600 };
            assert_eq!(mode(&e.path()), want, "{}", e.path().display());
            seen += 1;
            if e.path().is_dir() {
                stack.push(e.path());
            }
        }
    }
    assert!(
        seen >= 2,
        "expected the db file and the temp dir, saw {seen}"
    );

    drop(conn);
    store.close();
    let left: Vec<_> = std::fs::read_dir(dir.cache())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert!(left.is_empty(), "left behind: {left:?}");
    // The directory can host a new store afterward.
    open(&dir).close();
}

#[test]
fn harden_leaves_unrelated_files_in_the_cache_dir_alone() {
    let _serial = serial();
    use std::os::unix::fs::MetadataExt;
    let dir = TestDir::new("scope");
    std::fs::create_dir_all(dir.cache()).unwrap();
    let evidence = dir.cache().join("evidence-copy.evtx");
    std::fs::write(&evidence, b"evidence").unwrap();
    std::fs::set_permissions(&evidence, std::fs::Permissions::from_mode(0o644)).unwrap();
    let sub = dir.cache().join("evidence-dir");
    std::fs::create_dir(&sub).unwrap();
    std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let snap = |p: &std::path::Path| {
        let m = std::fs::metadata(p).unwrap();
        (m.permissions().mode() & 0o7777, m.ctime(), m.ctime_nsec())
    };
    let (e0, s0) = (snap(&evidence), snap(&sub));
    // Let a coarse ctime clock tick, so a stray chmod would show.
    std::thread::sleep(Duration::from_millis(20));

    let store = open(&dir);
    let conn = store.connect().unwrap();
    let (cols, rows) = sample(100);
    ingest(&conn, F, &cols, &rows);
    spill(&conn);
    store.harden();
    store.harden();

    assert_eq!(snap(&evidence), e0, "evidence file mode or ctime changed");
    assert_eq!(snap(&sub), s0, "evidence dir mode or ctime changed");
    assert_eq!(mode(store.db_path()), 0o600);
    drop(conn);
    store.close();
    assert!(
        evidence.exists() && sub.exists(),
        "close must not delete evidence"
    );
}

/// Every file under the store's cache directory is 0600 and every directory 0700.
fn assert_private_tree(root: &std::path::Path) -> usize {
    let mut seen = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let is_dir = e.path().is_dir();
            let want = if is_dir { 0o700 } else { 0o600 };
            assert_eq!(mode(&e.path()), want, "{}", e.path().display());
            seen += 1;
            if is_dir {
                stack.push(e.path());
            }
        }
    }
    seen
}

fn wal_path(store: &Store) -> std::path::PathBuf {
    let mut wal = store.db_path().as_os_str().to_owned();
    wal.push(".wal");
    wal.into()
}

#[test]
fn wal_stays_0600_after_checkpoint_then_tag_writes_and_drop_file() {
    let _serial = serial();
    let dir = TestDir::new("walmode");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    let (cols, rows) = sample(50);
    ingest(&conn, F, &cols, &rows);
    let wal = wal_path(&store);

    // `raw` skips the store's own harden, so each CHECKPOINT leaves the next write to
    // recreate the WAL under the process umask (0644 here).
    let checkpoint = || conn.raw().execute_batch("CHECKPOINT").unwrap();

    checkpoint();
    conn.tags_add(F, &[1, 2, 3]).unwrap();
    assert!(wal.exists(), "tags_add must have written a WAL");
    assert_eq!(mode(&wal), 0o600, "WAL after CHECKPOINT + tags_add");

    checkpoint();
    conn.tags_remove(F, &[2]).unwrap();
    assert_eq!(mode(&wal), 0o600, "WAL after CHECKPOINT + tags_remove");

    checkpoint();
    conn.tags_replace(F, &[7, 8]).unwrap();
    assert_eq!(mode(&wal), 0o600, "WAL after CHECKPOINT + tags_replace");

    checkpoint();
    conn.tags_clear(F).unwrap();
    assert_eq!(mode(&wal), 0o600, "WAL after CHECKPOINT + tags_clear");

    checkpoint();
    conn.drop_file(F).unwrap();
    assert!(wal.exists(), "drop_file must have written a WAL");
    assert_eq!(mode(&wal), 0o600, "WAL after CHECKPOINT + drop_file");

    assert_private_tree(dir.cache().as_path());
}

#[test]
fn wal_stays_0600_after_checkpoint_then_ingest_append() {
    let _serial = serial();
    let dir = TestDir::new("walingest");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    // Enough rows that the appender flushes to the WAL before `finish`.
    let (cols, rows) = sample(600_000);
    conn.create_file(F, &cols).unwrap();
    conn.raw().execute_batch("CHECKPOINT").unwrap();
    let mut w = conn.begin_ingest(F).unwrap();
    let mut b = BatchBuilder::new(&cols).unwrap();
    for (line, r) in &rows {
        b.push(*line, r).unwrap();
    }
    w.append(b.finish().unwrap()).unwrap();
    // Before `finish`: the append alone must already leave the WAL private.
    let wal = wal_path(&store);
    assert!(wal.exists(), "a large append must have created the WAL");
    assert_eq!(mode(&wal), 0o600, "WAL after append, before finish");
    w.finish().unwrap();
    assert_private_tree(dir.cache().as_path());
}

/// Why the read paths (`row_ids`, `query_rows`) do not harden: a sort that spills keeps its
/// files in the 0700 temp directory and deletes them before the query returns, so a harden
/// afterward would find nothing. If DuckDB ever kept spill files past the query, this fails
/// and those paths need `harden` back.
#[test]
fn query_paths_leave_no_spill_files_behind() {
    let _serial = serial();
    let dir = TestDir::new("queryspill");
    let store = open(&dir);
    let conn = store.connect().unwrap();
    // `raw` skips the store's harden.
    conn.raw()
        .execute_batch("SET memory_limit = '128MiB'; SET threads = 2")
        .unwrap();
    let mut tmp = store.db_path().to_path_buf();
    tmp.set_extension("tmp");
    assert_eq!(mode(&tmp), 0o700, "spill directory is private");
    let files_in_tmp = || {
        let mut n = 0;
        let mut stack = vec![tmp.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                if e.path().is_dir() {
                    stack.push(e.path());
                } else {
                    n += 1;
                }
            }
        }
        n
    };
    let ids = conn
        .row_ids("SELECT i::UINTEGER FROM range(30000000) t(i) ORDER BY hash(i) OFFSET 29999900")
        .unwrap();
    assert_eq!(ids.len(), 100);
    assert_eq!(files_in_tmp(), 0, "after row_ids");
    let rows = conn
        .query_rows(
            "SELECT i FROM range(30000000) t(i) ORDER BY hash(i) OFFSET 29999999",
            &[ColumnType::Int64],
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(files_in_tmp(), 0, "after query_rows");
    assert_eq!(mode(&tmp), 0o700);
}
