//! The DuckDB database for one app run, and the per-worker connections that use it
//! (SPEC 3.3, 3.4.2).

use crate::batch::{ColumnDef, arrow_schema, duck_type, validate_columns};
use crate::error::{Result, StoreError};
use crate::sql::{file_table, hit_prefix, hit_table, ident, tag_table};
use arrow::array::{Array, ArrayRef, AsArray, RecordBatch, UInt32Array};
use arrow::compute::cast;
use arrow::datatypes::{DataType, Float64Type, Int64Type, UInt32Type, UInt64Type};
use duckdb::{Appender, Connection};
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use timeline_reviewer_core::{ColumnType, FileId, Line, Ticks, Value};

pub use duckdb::InterruptHandle;

/// Process-wide registry of store directories in use, so a second `Store::open` on the same
/// directory fails and a stale file with our own (reused) pid is told apart from a live one.
static OPEN_DIRS: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

/// Directories the store creates.
const DIR_MODE: u32 = 0o700;
/// Files the store owns (database, WAL, spill files).
const FILE_MODE: u32 = 0o600;
/// Lowest accepted `memory_limit_mib`: below this DuckDB cannot run a sort.
pub const MIN_MEMORY_LIMIT_MIB: u64 = 256;
/// Rows per Arrow batch when pushing hit lines or tag lines.
const LINE_CHUNK: usize = 262_144;

/// A connection-init hook: Rust code run on every connection the store creates, right after
/// `init_sql`. The engine uses it to register the query crate's scalar functions
/// (`timeline_reviewer_query::register_functions`), which SQL text cannot install.
/// Prefix of a materialized sort-key column (`__sk_<column>`), see [`Conn::ensure_sort_key`].
pub const SORT_KEY_PREFIX: &str = "__sk_";

/// A bound query parameter: what `Plan::duck_params` returns.
pub type Param = duckdb::types::Value;

pub type InitConn = Arc<dyn Fn(&Connection) -> duckdb::Result<()> + Send + Sync>;

#[derive(Clone)]
pub struct StoreConfig {
    /// The cache directory (`~/Library/Caches/TimelineReviewer`). Created mode 0700.
    pub dir: PathBuf,
    /// Settings key `storeMemoryLimitMiB` (default 1024).
    pub memory_limit_mib: u64,
    /// `SET threads`; `None` means cores - 1 (at least 1).
    pub threads: Option<usize>,
    /// SQL run on every connection the store creates (the root connection and each
    /// [`Store::connect`] clone), in order, so the engine can install helpers such as the
    /// query crate's `MACROS_SQL`. Statements run once per connection, so they must be
    /// idempotent (`CREATE OR REPLACE MACRO`); `TEMP` macros work because they run on
    /// each clone. A failing statement fails `open` or `connect`.
    pub init_sql: Vec<String>,
    /// Rust hooks run on every connection after `init_sql`, in order: the root connection and
    /// each [`Store::connect`] clone. A hook must be idempotent (a clone of the root shares its
    /// catalog, so objects a hook registered on the root already exist). A hook that returns
    /// an error fails `open` or `connect`.
    pub init_conn: Vec<InitConn>,
}

impl std::fmt::Debug for StoreConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoreConfig")
            .field("dir", &self.dir)
            .field("memory_limit_mib", &self.memory_limit_mib)
            .field("threads", &self.threads)
            .field("init_sql", &self.init_sql)
            .field(
                "init_conn",
                &format_args!("[{} hook(s)]", self.init_conn.len()),
            )
            .finish()
    }
}

impl StoreConfig {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            memory_limit_mib: 1024,
            threads: None,
            init_sql: Vec::new(),
            init_conn: Vec::new(),
        }
    }
}

/// Memory the process can use, in MiB, or `None` when the OS won't say. macOS: physical
/// memory (`hw.memsize`). Linux: physical RAM capped by the smallest cgroup limit from the
/// process's own cgroup up to the mount root. Other targets: `None`, so only the minimum is
/// enforced.
#[cfg(target_os = "macos")]
pub fn physical_ram_mib() -> Option<u64> {
    let mut bytes: u64 = 0;
    let mut len = std::mem::size_of::<u64>();
    // SAFETY: the name is NUL-terminated and `bytes`/`len` describe a writable u64.
    let rc = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut bytes).cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && bytes > 0).then_some(bytes / (1024 * 1024))
}

/// See the macOS variant: Linux reads sysconf (or `/proc/meminfo`) and the cgroup limit.
#[cfg(target_os = "linux")]
pub fn physical_ram_mib() -> Option<u64> {
    linux_available_mib()
}

/// See the macOS variant: no known memory query on this target.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn physical_ram_mib() -> Option<u64> {
    None
}

/// `MemTotal` from `/proc/meminfo` text, in bytes. The kernel prints it in kB (1024 bytes).
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn parse_meminfo_total_bytes(text: &str) -> Option<u64> {
    let rest = text.lines().find_map(|l| l.strip_prefix("MemTotal:"))?;
    let mut parts = rest.split_whitespace();
    let kb: u64 = parts.next()?.parse().ok()?;
    match parts.next() {
        Some(unit) if unit.eq_ignore_ascii_case("kb") => kb.checked_mul(1024),
        _ => None,
    }
}

/// A cgroup memory limit file's content in bytes. `None` for cgroup v2's `max` (no limit)
/// and for anything that is not a number. cgroup v1's "no limit" is a huge number, which
/// [`cap_ram_mib`] ignores because physical RAM is smaller.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn parse_cgroup_limit_bytes(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

/// Physical RAM in bytes, capped by the smaller of the cgroup limits that are set, in MiB.
/// `None` when RAM is unknown or zero.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn cap_ram_mib(ram_bytes: Option<u64>, limits: &[Option<u64>]) -> Option<u64> {
    let ram = ram_bytes.filter(|&b| b > 0)?;
    let capped = limits
        .iter()
        .flatten()
        .copied()
        .filter(|&l| l > 0)
        .fold(ram, u64::min);
    Some(capped / (1024 * 1024))
}

/// Splits a cgroup path (`/a/b/c`) into the paths from the leaf up to the root: `/a/b/c`,
/// `/a/b`, `/a`, then the empty string for the mount root. A path that is relative or has a
/// `..` component is not trusted: only the mount root is returned, so a hostile path cannot
/// climb out of the mount or land on a sibling cgroup. `.` components and empty ones drop.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn cgroup_levels(path: &str) -> Vec<String> {
    if (!path.is_empty() && !path.starts_with('/')) || path.split('/').any(|p| p == "..") {
        return vec![String::new()];
    }
    let parts: Vec<&str> = path
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    (0..=parts.len())
        .rev()
        .map(|n| {
            parts[..n]
                .iter()
                .fold(String::new(), |acc, p| acc + "/" + p)
        })
        .collect()
}

/// `hierarchical_memory_limit` from a cgroup v1 `memory.stat`, in bytes.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn parse_hierarchical_limit_bytes(text: &str) -> Option<u64> {
    let rest = text
        .lines()
        .find_map(|l| l.strip_prefix("hierarchical_memory_limit "))?;
    rest.trim().parse().ok()
}

/// The cgroup limits that apply to this process, in bytes: every `memory.max` (v2) and
/// `memory.limit_in_bytes` (v1) from the process's own cgroup up to the mount root, plus the
/// v1 `hierarchical_memory_limit` of the leaf. The path comes from `/proc/self/cgroup` (the
/// v2 `0::` line, the v1 `memory:` line). A v1 "no limit" is a huge number that
/// [`cap_ram_mib`] ignores. `read` returns a file's text, or `None` when it is absent; tests
/// inject it.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn cgroup_limits_bytes(read: &dyn Fn(&str) -> Option<String>) -> Vec<u64> {
    let mut v2_path = String::new();
    let mut v1_path = String::new();
    for line in read("/proc/self/cgroup").unwrap_or_default().lines() {
        let mut f = line.splitn(3, ':');
        let (_id, controllers, path) = (f.next(), f.next(), f.next());
        match (controllers, path) {
            (Some(""), Some(p)) => v2_path = p.to_string(),
            (Some(c), Some(p)) if c.split(',').any(|x| x == "memory") => v1_path = p.to_string(),
            _ => {}
        }
    }
    let mut limits = Vec::new();
    for level in cgroup_levels(&v2_path) {
        let file = format!("/sys/fs/cgroup{level}/memory.max");
        limits.extend(read(&file).and_then(|t| parse_cgroup_limit_bytes(&t)));
    }
    for level in cgroup_levels(&v1_path) {
        let file = format!("/sys/fs/cgroup/memory{level}/memory.limit_in_bytes");
        limits.extend(read(&file).and_then(|t| parse_cgroup_limit_bytes(&t)));
    }
    let leaf = cgroup_levels(&v1_path).swap_remove(0);
    let stat = format!("/sys/fs/cgroup/memory{leaf}/memory.stat");
    limits.extend(read(&stat).and_then(|t| parse_hierarchical_limit_bytes(&t)));
    limits
}

/// Linux: RAM from `sysconf`, else `/proc/meminfo`; capped by the smallest cgroup limit
/// ([`cgroup_limits_bytes`]). Examiners run in VMs and containers, where the cgroup limit is
/// the real ceiling.
#[cfg(target_os = "linux")]
fn linux_available_mib() -> Option<u64> {
    // SAFETY: sysconf takes a plain constant and has no preconditions.
    let (pages, page_size) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    let from_sysconf = (pages > 0 && page_size > 0)
        .then(|| {
            u64::try_from(pages)
                .ok()?
                .checked_mul(u64::try_from(page_size).ok()?)
        })
        .flatten();
    let ram = from_sysconf.or_else(|| {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| parse_meminfo_total_bytes(&t))
    });
    let limits: Vec<Option<u64>> = cgroup_limits_bytes(&|p| std::fs::read_to_string(p).ok())
        .into_iter()
        .map(Some)
        .collect();
    cap_ram_mib(ram, &limits)
}

/// What the memory limit is compared against, in the clamp warning.
#[cfg(target_os = "macos")]
const MEMORY_LIMIT_SUBJECT: &str = "this Mac's physical memory";
#[cfg(not(target_os = "macos"))]
const MEMORY_LIMIT_SUBJECT: &str = "this machine's memory limit (RAM or cgroup)";

/// Headroom kept for the app and its webview: a quarter of the ceiling, at least 512 MiB.
fn memory_margin_mib(ceiling: u64) -> u64 {
    (ceiling / 4).max(512)
}

/// The limit DuckDB runs with: the setting, or the ceiling minus [`memory_margin_mib`] when the
/// setting is above that, never below [`MIN_MEMORY_LIMIT_MIB`]. The `Option` is the Messages
/// clamp when the setting was clamped. `ceiling` is `None` when the OS won't say.
fn effective_memory_limit(setting: u64, ceiling: Option<u64>) -> (u64, Option<MemoryClamp>) {
    let Some(ceiling) = ceiling else {
        return (setting, None);
    };
    let cap = ceiling
        .saturating_sub(memory_margin_mib(ceiling))
        .max(MIN_MEMORY_LIMIT_MIB);
    if setting <= cap {
        return (setting, None);
    }
    let message = format!(
        "storeMemoryLimitMiB {setting} is too high for {MEMORY_LIMIT_SUBJECT} ({ceiling} MiB): \
         using {cap} MiB this run. The saved setting is unchanged."
    );
    let clamp = MemoryClamp {
        setting,
        ceiling,
        effective: cap,
        message,
    };
    (cap, Some(clamp))
}

/// `Store::open` lowered `storeMemoryLimitMiB` to fit this host (§12.12). The caller picks the
/// Messages level: the store crate has no notion of one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryClamp {
    /// The saved setting, unchanged on disk.
    pub setting: u64,
    /// The host ceiling in MiB (RAM, or the smallest cgroup limit).
    pub ceiling: u64,
    /// The limit DuckDB runs with.
    pub effective: u64,
    /// Messages text naming the setting, the ceiling and the effective limit.
    pub message: String,
}

/// Checks `storeMemoryLimitMiB` is at least [`MIN_MEMORY_LIMIT_MIB`]. A value above the host's
/// ceiling is clamped by [`effective_memory_limit`], not rejected.
fn check_memory_limit(mib: u64) -> Result<()> {
    if mib < MIN_MEMORY_LIMIT_MIB {
        return Err(StoreError::Config(format!(
            "storeMemoryLimitMiB {mib} is below the minimum of {MIN_MEMORY_LIMIT_MIB} MiB"
        )));
    }
    Ok(())
}

struct Shared {
    /// Column definitions per open file table.
    tables: Mutex<HashMap<u64, Arc<Vec<ColumnDef>>>>,
    /// Files with an appender open.
    ingesting: Mutex<HashSet<u64>>,
    /// Materialized sort-key columns per file: folded source column name -> `__sk_<column>`.
    sort_keys: Mutex<HashMap<u64, HashMap<String, String>>>,
    /// Serializes [`Conn::ensure_sort_key`] per file, so two sorts of one column fill it once.
    /// Held across the fill; lookups only take `sort_keys`, so they never wait on it. One lock
    /// per file, not one for the store (M20): a fill on a 2M-row file no longer holds up a sort
    /// key on another file, while two fills on one table still run one after the other (they
    /// both ALTER and UPDATE that table).
    sort_key_build: Mutex<HashMap<u64, Arc<Mutex<()>>>>,
    /// The files this store owns, for [`OwnFiles::harden`].
    own: OwnFiles,
}

/// The store's own paths: `store-<pid>.duckdb`, its WAL, and the temp (spill) directory.
/// Nothing else in the cache directory (evidence copies) is ever touched.
struct OwnFiles {
    db: PathBuf,
    wal: PathBuf,
    tmp: PathBuf,
}

impl OwnFiles {
    fn new(db: PathBuf, tmp: PathBuf) -> Self {
        let mut wal = db.clone().into_os_string();
        wal.push(".wal");
        Self {
            db,
            wal: PathBuf::from(wal),
            tmp,
        }
    }

    /// Files 0600, directories 0700, for the database, WAL, and everything under the temp
    /// directory. Missing paths are skipped.
    fn harden(&self) {
        chmod_tree(&self.db);
        chmod_tree(&self.wal);
        chmod_tree(&self.tmp);
    }
}

/// The app-wide database. Deleting its files on drop (or `close`) is part of the contract;
/// drop every [`Conn`] first.
pub struct Store {
    root: Mutex<Connection>,
    shared: Arc<Shared>,
    dir: PathBuf,
    init_sql: Arc<Vec<String>>,
    init_conn: Arc<Vec<InitConn>>,
    closed: bool,
    memory_limit_mib: u64,
    memory_clamp: Option<MemoryClamp>,
}

fn pid_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// `store-<pid>.<rest>` -> pid.
fn store_file_pid(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("store-")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() || !rest[digits.len()..].starts_with('.') {
        return None;
    }
    digits.parse().ok()
}

fn remove_any(p: &Path) {
    if p.is_dir() {
        let _ = std::fs::remove_dir_all(p);
    } else {
        let _ = std::fs::remove_file(p);
    }
}

/// Sets 0600 on files and 0700 on directories under `p`, not following symlinks.
fn chmod_tree(p: &Path) {
    let Ok(md) = std::fs::symlink_metadata(p) else {
        return;
    };
    if md.file_type().is_symlink() {
        return;
    }
    let mode = if md.is_dir() { DIR_MODE } else { FILE_MODE };
    if md.permissions().mode() & 0o7777 != mode {
        let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode));
    }
    if md.is_dir()
        && let Ok(rd) = std::fs::read_dir(p)
    {
        for e in rd.flatten() {
            chmod_tree(&e.path());
        }
    }
}

/// Serializes the save/set/restore in [`with_private_umask`]. Two overlapping calls without
/// it can save each other's 0077 as the "old" mask and leave the process at 0077 for good.
static UMASK_LOCK: Mutex<()> = Mutex::new(());

/// Runs `f` with the process umask at 0077, so files DuckDB creates start 0600. The umask
/// is process-wide: another thread creating a file in this window gets a stricter mode,
/// never a looser one. Calls are serialized (so the restore is exact) and the mask is
/// restored even if `f` panics.
fn with_private_umask<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(libc::mode_t);
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: restores the mask saved by the guard's creator.
            unsafe { libc::umask(self.0) };
        }
    }
    let _lock = UMASK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: umask only swaps the process file-creation mask.
    let _restore = Restore(unsafe { libc::umask(0o077) });
    f()
}

fn run_init_sql(conn: &Connection, init: &[String], hooks: &[InitConn]) -> Result<()> {
    for sql in init {
        conn.execute_batch(sql)?;
    }
    for hook in hooks {
        hook(conn)?;
    }
    Ok(())
}

impl Store {
    /// Opens this run's database in `cfg.dir`: validates the memory limit, creates the
    /// directory mode 0700, deletes files left by crashed runs, creates
    /// `store-<pid>.duckdb` mode 0600, applies the memory limit, thread count, and temp
    /// directory, then runs `cfg.init_sql` and `cfg.init_conn` (SPEC 3.4.2).
    pub fn open(cfg: &StoreConfig) -> Result<Store> {
        check_memory_limit(cfg.memory_limit_mib)?;
        let dir = cfg.dir.clone();
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(DIR_MODE)
            .create(&dir)?;
        // The directory itself only (never its contents: evidence copies live there).
        if std::fs::metadata(&dir)?.permissions().mode() & 0o7777 != DIR_MODE {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(DIR_MODE))?;
        }

        let key = std::fs::canonicalize(&dir)?;
        {
            let mut open = OPEN_DIRS.lock().unwrap();
            if !open.insert(key.clone()) {
                return Err(StoreError::AlreadyOpen(dir.display().to_string()));
            }
        }
        match Self::open_registered(cfg, dir) {
            Ok(s) => Ok(s),
            Err(e) => {
                OPEN_DIRS.lock().unwrap().remove(&key);
                Err(e)
            }
        }
    }

    fn open_registered(cfg: &StoreConfig, dir: PathBuf) -> Result<Store> {
        let (memory_limit_mib, memory_clamp) =
            effective_memory_limit(cfg.memory_limit_mib, physical_ram_mib());
        // Crash recovery: delete store files whose owning process is gone. The registry
        // check in `open` means our own pid's files here are leftovers from a reused pid.
        let me = std::process::id();
        for e in std::fs::read_dir(&dir)?.flatten() {
            let name = e.file_name();
            let Some(pid) = name.to_str().and_then(store_file_pid) else {
                continue;
            };
            if pid == me || !pid_alive(pid) {
                remove_any(&e.path());
            }
        }

        let own = OwnFiles::new(
            dir.join(format!("store-{me}.duckdb")),
            dir.join(format!("store-{me}.tmp")),
        );
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(DIR_MODE)
            .create(&own.tmp)?;
        // DuckDB rejects an empty pre-created file, so it creates the file itself. Under
        // a 0077 umask it starts 0600; `harden` below then covers the WAL and any file
        // the umask didn't reach.
        let conn = with_private_umask(|| Connection::open(&own.db))?;
        let threads = cfg.threads.unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map_or(1, usize::from)
                .saturating_sub(1)
                .max(1)
        });
        // The bundled DuckDB defaults to downloading and loading known extensions on demand. The
        // app makes no network requests, so both stay off for every connection (they are
        // database-wide settings, shared by `connect`'s clones).
        with_private_umask(|| {
            conn.execute_batch(&format!(
                "SET autoinstall_known_extensions = false; SET autoload_known_extensions = false;\
                 SET memory_limit = '{}MiB'; SET threads = {}; SET temp_directory = {};\
                 CREATE OR REPLACE MACRO tl_ts(t) AS \
                 (TIMESTAMP '0001-01-01 00:00:00' + to_microseconds(t // 10));",
                memory_limit_mib,
                threads,
                crate::sql::literal(&own.tmp.to_string_lossy()),
            ))
        })?;
        own.harden();
        let store = Store {
            root: Mutex::new(conn),
            shared: Arc::new(Shared {
                tables: Mutex::default(),
                ingesting: Mutex::default(),
                sort_keys: Mutex::default(),
                sort_key_build: Mutex::default(),
                own,
            }),
            dir,
            init_sql: Arc::new(cfg.init_sql.clone()),
            init_conn: Arc::new(cfg.init_conn.clone()),
            closed: false,
            memory_limit_mib,
            memory_clamp,
        };
        // On failure `store` drops here and deletes its files.
        run_init_sql(
            &store.root.lock().unwrap(),
            &store.init_sql,
            &store.init_conn,
        )?;
        store.harden();
        Ok(store)
    }

    /// The memory limit DuckDB runs with, in MiB: the setting, or less when it was clamped.
    pub fn memory_limit_mib(&self) -> u64 {
        self.memory_limit_mib
    }

    /// Set when `open` clamped `storeMemoryLimitMiB` to the host's ceiling. The engine logs
    /// it once at startup.
    pub fn memory_clamp(&self) -> Option<&MemoryClamp> {
        self.memory_clamp.as_ref()
    }

    pub fn db_path(&self) -> &Path {
        &self.shared.own.db
    }

    /// Sets 0600 on this run's files (database, WAL, spill files) and 0700 on its temp
    /// directory, and touches nothing else in the cache directory. `open` calls it, and
    /// so do all the [`Conn`] methods that write (DDL, ingest `append` and `finish`, tag and
    /// hit-table writes, `drop_file`), so callers need not. Read queries (`row_ids`,
    /// `query_rows`, and the helpers on them) do not: they write neither the database nor
    /// the WAL, and a sort's spill files live in the 0700 temp directory (unreachable to
    /// other users) and are deleted when the query ends, so there is nothing to harden
    /// afterward (`query_paths_leave_no_spill_files_behind` pins that).
    pub fn harden(&self) {
        self.shared.own.harden();
    }

    /// A new connection (`try_clone` of the app-wide one) for one store worker, with
    /// `StoreConfig::init_sql` and `init_conn` already run on it.
    pub fn connect(&self) -> Result<Conn> {
        let c = self.root.lock().unwrap().try_clone()?;
        run_init_sql(&c, &self.init_sql, &self.init_conn)?;
        Ok(Conn {
            inner: c,
            shared: self.shared.clone(),
        })
    }

    /// Closes the database and deletes its files.
    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        // Replace the root connection with an in-memory one so the file handle closes.
        if let Ok(mem) = Connection::open_in_memory() {
            *self.root.lock().unwrap() = mem;
        }
        let own = &self.shared.own;
        remove_any(&own.db);
        remove_any(&own.wal);
        remove_any(&own.tmp);
        if let Ok(key) = std::fs::canonicalize(&self.dir) {
            OPEN_DIRS.lock().unwrap().remove(&key);
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// One worker's connection. Hit tables are TEMP, so they exist only on the connection that
/// created them: create, fill, query, and drop them on the same `Conn`.
pub struct Conn {
    inner: Connection,
    shared: Arc<Shared>,
}

/// Maps an Arrow column to core `Value`s by declared column type.
fn column_values(arr: &ArrayRef, ty: ColumnType) -> Result<Vec<Value>> {
    let want = match ty {
        ColumnType::Text => DataType::Utf8,
        ColumnType::Int64 | ColumnType::Ticks | ColumnType::Duration => DataType::Int64,
        ColumnType::UInt64 => DataType::UInt64,
        ColumnType::Double => DataType::Float64,
        ColumnType::Bool => DataType::Boolean,
    };
    let arr = if arr.data_type() == &want {
        arr.clone()
    } else {
        cast(arr, &want)?
    };
    let n = arr.len();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        if arr.is_null(i) {
            out.push(Value::Null);
            continue;
        }
        out.push(match ty {
            ColumnType::Text => Value::Text(arr.as_string::<i32>().value(i).to_owned()),
            ColumnType::Int64 => Value::Int64(arr.as_primitive::<Int64Type>().value(i)),
            ColumnType::Ticks => Value::Ticks(Ticks(arr.as_primitive::<Int64Type>().value(i))),
            ColumnType::Duration => Value::Duration(arr.as_primitive::<Int64Type>().value(i)),
            ColumnType::UInt64 => Value::UInt64(arr.as_primitive::<UInt64Type>().value(i)),
            ColumnType::Double => Value::Double(arr.as_primitive::<Float64Type>().value(i)),
            ColumnType::Bool => Value::Bool(arr.as_boolean().value(i)),
        });
    }
    Ok(out)
}

impl Conn {
    /// The handle another thread calls to stop this connection's running query. The query
    /// returns `StoreError::Interrupted` (P16: within 100 ms).
    pub fn interrupt_handle(&self) -> Arc<InterruptHandle> {
        self.inner.interrupt_handle()
    }

    /// The underlying connection, for SQL the store has no helper for.
    pub fn raw(&self) -> &Connection {
        &self.inner
    }

    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        self.exec(sql)
    }

    /// Runs a write on this connection, then hardens the store's files. DuckDB creates the
    /// WAL (and recreates it after a CHECKPOINT) under the process umask, so every write
    /// path goes through here instead of `self.inner.execute_batch`.
    fn exec(&self, sql: &str) -> Result<()> {
        let r = self.inner.execute_batch(sql);
        self.shared.own.harden();
        Ok(r?)
    }

    pub fn columns(&self, file: FileId) -> Result<Arc<Vec<ColumnDef>>> {
        self.shared
            .tables
            .lock()
            .unwrap()
            .get(&file.0)
            .cloned()
            .ok_or(StoreError::UnknownFile(file.0))
    }

    /// Creates `f<id>(line UINTEGER, typed columns...)` and `t<id>(line UINTEGER PRIMARY KEY)`.
    pub fn create_file(&self, file: FileId, cols: &[ColumnDef]) -> Result<()> {
        validate_columns(cols)?;
        let mut ddl = format!("CREATE TABLE {}(line UINTEGER", file_table(file));
        for c in cols {
            ddl.push_str(&format!(", {} {}", ident(&c.name), duck_type(c.ty)));
        }
        ddl.push_str(&format!(
            "); CREATE TABLE {}(line UINTEGER PRIMARY KEY);",
            tag_table(file)
        ));
        self.exec(&ddl)?;
        self.shared
            .tables
            .lock()
            .unwrap()
            .insert(file.0, Arc::new(cols.to_vec()));
        Ok(())
    }

    /// Drops the file's `f`, `t`, and (on this connection) `s` tables. Hit tables on other
    /// connections go away when those connections call [`Conn::hits_drop_file`] or close.
    pub fn drop_file(&self, file: FileId) -> Result<()> {
        self.hits_drop_file(file)?;
        self.exec(&format!(
            "DROP TABLE IF EXISTS {}; DROP TABLE IF EXISTS {};",
            file_table(file),
            tag_table(file)
        ))?;
        self.shared.tables.lock().unwrap().remove(&file.0);
        self.shared.ingesting.lock().unwrap().remove(&file.0);
        self.shared.sort_keys.lock().unwrap().remove(&file.0);
        Ok(())
    }

    /// The materialized sort-key column for a text column (`__sk_<column>`, a BLOB holding
    /// `tl_sortkey(column)`), or `None` if [`Conn::ensure_sort_key`] has not run for it. The
    /// planner orders by this column when present, else by `tl_sortkey(column)` (P6).
    pub fn sort_key_column(&self, file: FileId, column: &str) -> Option<String> {
        self.shared
            .sort_keys
            .lock()
            .unwrap()
            .get(&file.0)?
            .get(&column.to_ascii_lowercase())
            .cloned()
    }

    /// Materializes the sort key of one text column the first time it is sorted, and returns
    /// the column's name. The column is added with `ALTER TABLE ... ADD COLUMN` and filled
    /// from `tl_sortkey(column)` in one transaction, then cached for the file; it goes away
    /// with the file (`drop_file`). Needs `tl_sortkey` on this connection (the query crate's
    /// `register_functions`, through `StoreConfig::init_conn`).
    ///
    /// Costs one pass over the column, plus about the column's key bytes in the database
    /// file (memory and disk both follow `storeMemoryLimitMiB` and the spill directory like
    /// any other write). Fails with `Schema` for an unknown or non-text column, or when the
    /// file already has a real column named `__sk_<column>`; the caller then sorts by
    /// `tl_sortkey(column)` instead. Fails with `SortKeyNotReady` while the file has an
    /// open appender (ingesting) or holds no rows; call it once ingest has finished.
    pub fn ensure_sort_key(&self, file: FileId, column: &str) -> Result<String> {
        if let Some(name) = self.sort_key_column(file, column) {
            return Ok(name);
        }
        let file_lock = self
            .shared
            .sort_key_build
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(file.0)
            .or_default()
            .clone();
        let _building = file_lock.lock().unwrap_or_else(|e| e.into_inner());
        // Another sort may have filled it while this one waited for the build lock.
        if let Some(name) = self.sort_key_column(file, column) {
            return Ok(name);
        }
        // The key is one pass over the rows present, and an appender's later rows would have
        // none, so wait for ingest to finish (and the file to hold rows).
        if self.shared.ingesting.lock().unwrap().contains(&file.0) {
            return Err(StoreError::SortKeyNotReady {
                file: file.0,
                reason: "ingest is still running (an appender is open)",
            });
        }
        if self.row_count(file)? == 0 {
            return Err(StoreError::SortKeyNotReady {
                file: file.0,
                reason: "the file has no rows yet",
            });
        }
        let cols = self.columns(file)?;
        let def = cols
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(column))
            .ok_or_else(|| StoreError::Schema(format!("unknown column `{column}`")))?;
        if def.ty != ColumnType::Text {
            return Err(StoreError::Schema(format!(
                "column `{column}` is not text; only text columns have a sort key"
            )));
        }
        let sk = format!("{SORT_KEY_PREFIX}{}", def.name);
        if cols.iter().any(|c| c.name.eq_ignore_ascii_case(&sk)) {
            return Err(StoreError::Schema(format!(
                "column `{sk}` already exists and would collide with the sort key"
            )));
        }
        let (t, q, s) = (file_table(file), ident(&def.name), ident(&sk));
        self.exec(&format!(
            "BEGIN; ALTER TABLE {t} ADD COLUMN {s} BLOB; UPDATE {t} SET {s} = tl_sortkey({q}); COMMIT;"
        ))
        .inspect_err(|_| {
            // A failed batch leaves its transaction open; roll it back so the connection
            // stays usable.
            let _ = self.inner.execute_batch("ROLLBACK");
        })?;
        self.shared
            .sort_keys
            .lock()
            .unwrap()
            .entry(file.0)
            .or_default()
            .insert(def.name.to_ascii_lowercase(), sk.clone());
        Ok(sk)
    }

    /// Opens the file's single appender. A second call for the same file fails with
    /// `AppenderOpen` until the first writer finishes or drops, and with `TableNotEmpty`
    /// once the table holds rows: line order is enforced per writer, so a table is
    /// ingested once (SPEC 3.4.2 loads each file through one appender; a reload drops the
    /// file and creates it again).
    pub fn begin_ingest(&self, file: FileId) -> Result<IngestWriter<'_>> {
        let cols = self.columns(file)?;
        if !self.shared.ingesting.lock().unwrap().insert(file.0) {
            return Err(StoreError::AppenderOpen(file.0));
        }
        // The guard frees the slot again if the emptiness check fails.
        let guard = IngestGuard {
            shared: self.shared.clone(),
            file: file.0,
        };
        if self.row_count(file)? > 0 {
            return Err(StoreError::TableNotEmpty(file.0));
        }
        let appender = self.inner.appender(&file_table(file))?;
        Ok(IngestWriter {
            appender: Some(appender),
            schema: arrow_schema(&cols),
            last_line: None,
            rows: 0,
            shared: self.shared.clone(),
            _guard: guard,
        })
    }

    pub fn row_count(&self, file: FileId) -> Result<u64> {
        self.scalar_u64(&format!("SELECT count(*) FROM {}", file_table(file)))
    }

    /// First column of the first row as `u64` (counts).
    pub fn scalar_u64(&self, sql: &str) -> Result<u64> {
        self.scalar_u64_with(sql, &[])
    }

    /// [`Conn::scalar_u64`] with bound parameters (`$1..$n`), e.g. a plan's `count_sql`.
    pub fn scalar_u64_with(&self, sql: &str, params: &[Param]) -> Result<u64> {
        let v: i64 = self
            .inner
            .query_row(sql, duckdb::params_from_iter(params), |r| r.get(0))?;
        Ok(v as u64)
    }

    /// Runs a query whose first column is `line` and returns the lines in result order:
    /// the ordered row IDs a view snapshot holds.
    pub fn row_ids(&self, sql: &str) -> Result<Vec<Line>> {
        self.row_ids_with(sql, &[])
    }

    /// [`Conn::row_ids`] with bound parameters (`$1..$n`), e.g. a plan's `rows_sql` and
    /// `Plan::duck_params`.
    pub fn row_ids_with(&self, sql: &str, params: &[Param]) -> Result<Vec<Line>> {
        let mut stmt = self.inner.prepare(sql)?;
        let mut out: Vec<Line> = Vec::new();
        for batch in stmt.query_arrow(duckdb::params_from_iter(params))? {
            let col = batch.column(0);
            let col = if col.data_type() == &DataType::UInt32 {
                col.clone()
            } else {
                cast(col, &DataType::UInt32)?
            };
            out.extend_from_slice(col.as_primitive::<UInt32Type>().values());
        }
        Ok(out)
    }

    /// Every row of one column as Arrow batches of `(line UInt32, column)`, in whatever order the
    /// scan produces them (use `line`). Search reads the typed columns from here instead of parsing
    /// the source text again (M20): the table holds the values ingest converted.
    pub fn column_batches(&self, file: FileId, column: &str) -> Result<Vec<RecordBatch>> {
        let sql = format!("SELECT line, {} FROM {}", ident(column), file_table(file));
        let mut stmt = self.inner.prepare(&sql)?;
        Ok(stmt.query_arrow(duckdb::params![])?.collect())
    }

    /// Runs a query and returns its rows as typed values. `types` gives each output
    /// column's declared type (use `Int64` for `count(*)`).
    pub fn query_rows(&self, sql: &str, types: &[ColumnType]) -> Result<Vec<Vec<Value>>> {
        self.query_rows_with(sql, &[], types)
    }

    /// [`Conn::query_rows`] with bound parameters (`$1..$n`), e.g. a plan's `group_sql`.
    pub fn query_rows_with(
        &self,
        sql: &str,
        params: &[Param],
        types: &[ColumnType],
    ) -> Result<Vec<Vec<Value>>> {
        let mut stmt = self.inner.prepare(sql)?;
        let mut out: Vec<Vec<Value>> = Vec::new();
        for batch in stmt.query_arrow(duckdb::params_from_iter(params))? {
            append_rows(&mut out, &batch, types)?;
        }
        Ok(out)
    }

    fn column_type(&self, file: FileId, name: &str) -> Result<ColumnType> {
        let cols = self.columns(file)?;
        cols.iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
            .map(|c| c.ty)
            .ok_or_else(|| StoreError::Schema(format!("unknown column `{name}`")))
    }

    /// Distinct values of one column with counts, most frequent first, ties by value
    /// (the Excel-style popup, F-xx). NULL is one of the values.
    pub fn distinct_counts(
        &self,
        file: FileId,
        column: &str,
        where_sql: Option<&str>,
    ) -> Result<Vec<(Value, u64)>> {
        self.distinct_counts_with(file, column, where_sql, &[])
    }

    /// [`Conn::distinct_counts`] whose `where_sql` binds `$1..$n` to `params`.
    pub fn distinct_counts_with(
        &self,
        file: FileId,
        column: &str,
        where_sql: Option<&str>,
        params: &[Param],
    ) -> Result<Vec<(Value, u64)>> {
        let ty = self.column_type(file, column)?;
        let c = ident(column);
        let w = where_sql.map_or(String::new(), |w| format!(" WHERE {w}"));
        let sql = format!(
            "SELECT {c}, count(*) FROM {}{w} GROUP BY {c} ORDER BY 2 DESC, 1 NULLS FIRST",
            file_table(file)
        );
        let rows = self.query_rows_with(&sql, params, &[ty, ColumnType::Int64])?;
        Ok(rows
            .into_iter()
            .map(|mut r| {
                let n = match r.pop() {
                    Some(Value::Int64(n)) => n as u64,
                    _ => 0,
                };
                (r.pop().unwrap_or(Value::Null), n)
            })
            .collect())
    }

    /// The non-NULL values of one column that occur more than once (the Duplicate Rules set).
    pub fn duplicate_values(&self, file: FileId, column: &str) -> Result<Vec<Value>> {
        let ty = self.column_type(file, column)?;
        let c = ident(column);
        let sql = format!(
            "SELECT {c} FROM {} WHERE {c} IS NOT NULL GROUP BY {c} HAVING count(*) > 1",
            file_table(file)
        );
        Ok(self
            .query_rows_with(&sql, &[], &[ty])?
            .into_iter()
            .filter_map(|mut r| r.pop())
            .collect())
    }

    /// Group-by with counts over one or more columns, ordered by the group keys ascending
    /// (NULLs first). Each row is the key values followed by `Value::Int64(count)`.
    pub fn group_counts(
        &self,
        file: FileId,
        columns: &[&str],
        where_sql: Option<&str>,
    ) -> Result<Vec<Vec<Value>>> {
        self.group_counts_with(file, columns, where_sql, &[])
    }

    /// [`Conn::group_counts`] whose `where_sql` binds `$1..$n` to `params`.
    pub fn group_counts_with(
        &self,
        file: FileId,
        columns: &[&str],
        where_sql: Option<&str>,
        params: &[Param],
    ) -> Result<Vec<Vec<Value>>> {
        let mut types = Vec::new();
        let mut keys = Vec::new();
        for c in columns {
            types.push(self.column_type(file, c)?);
            keys.push(ident(c));
        }
        types.push(ColumnType::Int64);
        let list = keys.join(", ");
        let order = keys
            .iter()
            .map(|k| format!("{k} ASC NULLS FIRST"))
            .collect::<Vec<_>>()
            .join(", ");
        let w = where_sql.map_or(String::new(), |w| format!(" WHERE {w}"));
        let sql = format!(
            "SELECT {list}, count(*) FROM {}{w} GROUP BY {list} ORDER BY {order}",
            file_table(file)
        );
        self.query_rows_with(&sql, params, &types)
    }

    // ---- tags (SPEC 3.4.2) ----

    fn stage_lines(&self, lines: &[Line]) -> Result<()> {
        self.exec("CREATE TEMP TABLE IF NOT EXISTS tag_in(line UINTEGER); DELETE FROM tag_in;")?;
        self.push_lines("tag_in", lines)
    }

    /// Adds lines to the tag set. Lines already tagged are ignored.
    pub fn tags_add(&self, file: FileId, lines: &[Line]) -> Result<()> {
        self.stage_lines(lines)?;
        self.exec(&format!(
            "INSERT INTO {} SELECT DISTINCT line FROM tag_in ON CONFLICT DO NOTHING; DELETE FROM tag_in;",
            tag_table(file)
        ))?;
        Ok(())
    }

    pub fn tags_remove(&self, file: FileId, lines: &[Line]) -> Result<()> {
        self.stage_lines(lines)?;
        self.exec(&format!(
            "DELETE FROM {} WHERE line IN (SELECT line FROM tag_in); DELETE FROM tag_in;",
            tag_table(file)
        ))?;
        Ok(())
    }

    pub fn tags_clear(&self, file: FileId) -> Result<()> {
        // DELETE FROM on the primary-keyed table walks its index row by row (4 s for 2M tags); the
        // table is a bare set of Lines, so dropping and creating it again empties it at once.
        let t = tag_table(file);
        self.exec(&format!(
            "DROP TABLE IF EXISTS {t}; CREATE TABLE {t}(line UINTEGER PRIMARY KEY);"
        ))?;
        Ok(())
    }

    /// Replaces the tag set (session restore, and every bulk tag change). One transaction: drop,
    /// create, and fill commit together, so a failed fill leaves the old tags in place.
    pub fn tags_replace(&self, file: FileId, lines: &[Line]) -> Result<()> {
        self.stage_lines(lines)?;
        let r = self.replace_tags_from("SELECT DISTINCT line FROM tag_in", file);
        let _ = self.exec("DELETE FROM tag_in");
        r
    }

    /// The transaction behind [`Conn::tags_replace`], filled by `select_sql` (one `line` column).
    fn replace_tags_from(&self, select_sql: &str, file: FileId) -> Result<()> {
        let t = tag_table(file);
        self.exec(&format!(
            "BEGIN; DROP TABLE IF EXISTS {t}; CREATE TABLE {t}(line UINTEGER PRIMARY KEY); \
             INSERT INTO {t} {select_sql}; COMMIT;"
        ))
        .inspect_err(|_| {
            // A failed batch leaves its transaction open; roll it back (the DROP too) so the
            // old table and its tags survive and the connection stays usable.
            let _ = self.inner.execute_batch("ROLLBACK");
        })
    }

    /// Test hook: [`Conn::tags_replace`] with a caller-supplied fill, to force a failure after the DROP.
    #[doc(hidden)]
    pub fn tags_replace_with_sql_for_test(&self, file: FileId, select_sql: &str) -> Result<()> {
        self.replace_tags_from(select_sql, file)
    }

    /// Tagged lines in ascending order.
    pub fn tags_lines(&self, file: FileId) -> Result<Vec<Line>> {
        self.row_ids(&format!(
            "SELECT line FROM {} ORDER BY line",
            tag_table(file)
        ))
    }

    pub fn tags_count(&self, file: FileId) -> Result<u64> {
        self.scalar_u64(&format!("SELECT count(*) FROM {}", tag_table(file)))
    }

    // ---- search hit tables (SPEC 3.4.2) ----

    /// Appends lines to a TEMP table of this connection (catalog `temp`).
    fn push_lines(&self, table: &str, lines: &[Line]) -> Result<()> {
        let mut app = self
            .inner
            .appender_to_catalog_and_db(table, "temp", "main")?;
        let arrow_schema = Arc::new(arrow::datatypes::Schema::new(vec![
            arrow::datatypes::Field::new("line", DataType::UInt32, false),
        ]));
        for chunk in lines.chunks(LINE_CHUNK) {
            let batch = RecordBatch::try_new(
                arrow_schema.clone(),
                vec![Arc::new(UInt32Array::from(chunk.to_vec())) as ArrayRef],
            )?;
            app.append_record_batch(batch)?;
        }
        app.flush()?;
        self.shared.own.harden();
        Ok(())
    }

    /// Creates `TEMP s<id>_g<generation>(line UINTEGER)` on this connection and returns its
    /// name. Fails if it already exists.
    pub fn hits_create(&self, file: FileId, generation: u64) -> Result<String> {
        let name = hit_table(file, generation);
        self.exec(&format!("CREATE TEMP TABLE {name}(line UINTEGER)"))?;
        Ok(name)
    }

    /// Appends hit lines to a hit table created on this connection.
    pub fn hits_append(&self, table: &str, lines: &[Line]) -> Result<()> {
        self.push_lines(table, lines)
    }

    /// Creates the generation's hit table and fills it: the engine's push of a search
    /// result bitset before a sort, group, count, or Filter-mode view.
    pub fn hits_push(&self, file: FileId, generation: u64, lines: &[Line]) -> Result<String> {
        let name = self.hits_create(file, generation)?;
        self.hits_append(&name, lines)?;
        Ok(name)
    }

    pub fn hits_drop(&self, file: FileId, generation: u64) -> Result<()> {
        self.exec(&format!(
            "DROP TABLE IF EXISTS temp.{}",
            hit_table(file, generation)
        ))?;
        Ok(())
    }

    /// Drops every hit table of the file on this connection.
    pub fn hits_drop_file(&self, file: FileId) -> Result<()> {
        self.hits_drop_where(file, |_| true)
    }

    /// Drops the file's hit tables for generations older than `keep` on this connection.
    pub fn hits_drop_older(&self, file: FileId, keep: u64) -> Result<()> {
        let prefix = hit_prefix(file);
        self.hits_drop_where(file, move |name| {
            name.strip_prefix(&prefix)
                .and_then(|g| g.parse::<u64>().ok())
                .is_some_and(|g| g < keep)
        })
    }

    fn hits_drop_where(&self, file: FileId, pick: impl Fn(&str) -> bool) -> Result<()> {
        let prefix = hit_prefix(file);
        let mut stmt = self.inner.prepare(
            "SELECT table_name FROM duckdb_tables() WHERE temporary AND starts_with(table_name, ?)",
        )?;
        let names: Vec<String> = stmt
            .query_map([prefix.as_str()], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<_, _>>()?;
        for n in names.into_iter().filter(|n| pick(n)) {
            self.exec(&format!("DROP TABLE IF EXISTS temp.{}", ident(&n)))?;
        }
        Ok(())
    }
}

fn append_rows(out: &mut Vec<Vec<Value>>, batch: &RecordBatch, types: &[ColumnType]) -> Result<()> {
    if batch.num_columns() != types.len() {
        return Err(StoreError::Schema(format!(
            "query returned {} columns, caller declared {}",
            batch.num_columns(),
            types.len()
        )));
    }
    let cols: Vec<Vec<Value>> = batch
        .columns()
        .iter()
        .zip(types)
        .map(|(a, t)| column_values(a, *t))
        .collect::<Result<_>>()?;
    for i in 0..batch.num_rows() {
        out.push(cols.iter().map(|c| c[i].clone()).collect());
    }
    Ok(())
}

struct IngestGuard {
    shared: Arc<Shared>,
    file: u64,
}

impl Drop for IngestGuard {
    fn drop(&mut self) {
        self.shared.ingesting.lock().unwrap().remove(&self.file);
    }
}

/// The one appender for a file. Batches must carry the file's schema (`arrow_schema`) and
/// arrive in strictly increasing `line` order.
pub struct IngestWriter<'a> {
    appender: Option<Appender<'a>>,
    schema: arrow::datatypes::SchemaRef,
    last_line: Option<u32>,
    rows: u64,
    shared: Arc<Shared>,
    _guard: IngestGuard,
}

impl IngestWriter<'_> {
    pub fn schema(&self) -> arrow::datatypes::SchemaRef {
        self.schema.clone()
    }

    pub fn rows(&self) -> u64 {
        self.rows
    }

    pub fn append(&mut self, batch: RecordBatch) -> Result<()> {
        if batch.schema().fields() != self.schema.fields() {
            return Err(StoreError::Schema(format!(
                "batch schema {:?} does not match the table {:?}",
                batch.schema().fields(),
                self.schema.fields()
            )));
        }
        if batch.num_rows() == 0 {
            return Ok(());
        }
        let lines = batch.column(0).as_primitive::<UInt32Type>();
        let mut prev = self.last_line;
        for &l in lines.values() {
            if let Some(p) = prev
                && l <= p
            {
                return Err(StoreError::OutOfOrder {
                    previous: p,
                    line: l,
                });
            }
            prev = Some(l);
        }
        let n = batch.num_rows() as u64;
        self.appender
            .as_mut()
            .expect("appender open until finish")
            .append_record_batch(batch)?;
        // A full appender buffer flushes to the WAL here, which may create it.
        self.shared.own.harden();
        self.last_line = prev;
        self.rows += n;
        Ok(())
    }

    /// Flushes and closes the appender; returns the rows written.
    pub fn finish(mut self) -> Result<u64> {
        if let Some(mut a) = self.appender.take() {
            a.flush()?;
        }
        // The flush created or grew the database and WAL.
        self.shared.own.harden();
        Ok(self.rows)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        cap_ram_mib, cgroup_levels, cgroup_limits_bytes, effective_memory_limit,
        parse_cgroup_limit_bytes, parse_hierarchical_limit_bytes, parse_meminfo_total_bytes,
        with_private_umask,
    };
    use std::collections::HashMap;
    use std::sync::{Arc, Barrier};

    fn limits(files: &[(&str, &str)]) -> Vec<u64> {
        let m: HashMap<String, String> = files
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        let mut v = cgroup_limits_bytes(&|p| m.get(p).cloned());
        v.sort_unstable();
        v
    }

    const MIB: u64 = 1024 * 1024;

    #[test]
    fn cgroup_levels_run_leaf_to_root() {
        assert_eq!(cgroup_levels("/a/b/c"), ["/a/b/c", "/a/b", "/a", ""]);
        assert_eq!(cgroup_levels("/"), [""]);
        assert_eq!(cgroup_levels(""), [""]);
        assert_eq!(cgroup_levels("/a/./b/c/"), ["/a/b/c", "/a/b", "/a", ""]);
    }

    #[test]
    fn cgroup_levels_trust_only_the_root_for_dotdot_and_relative_paths() {
        assert_eq!(cgroup_levels("/a/../b/c"), [""]);
        assert_eq!(cgroup_levels("/../../../../etc"), [""]);
        assert_eq!(cgroup_levels("a/b"), [""]);
        assert_eq!(cgroup_levels("../x"), [""]);
    }

    #[test]
    fn cgroup_v1_dotdot_path_never_reads_outside_the_mount() {
        let seen = std::cell::RefCell::new(Vec::<String>::new());
        let read = |p: &str| -> Option<String> {
            seen.borrow_mut().push(p.to_string());
            (p == "/proc/self/cgroup").then(|| "4:memory:/../../../../etc\n".to_string())
        };
        assert!(cgroup_limits_bytes(&read).is_empty());
        let seen = seen.into_inner();
        assert!(
            seen.iter()
                .all(|p| !p.contains("..") && !p.contains("/etc")),
            "{seen:?}"
        );
        assert!(
            seen.contains(&"/sys/fs/cgroup/memory/memory.stat".to_string()),
            "{seen:?}"
        );
    }

    #[test]
    fn cgroup_dotdot_or_relative_path_reads_only_the_root_level() {
        for line in ["0::/a/../b\n", "0::b/c\n"] {
            let got = limits(&[
                ("/proc/self/cgroup", line),
                ("/sys/fs/cgroup/memory.max", "1073741824\n"),
                ("/sys/fs/cgroup/a/memory.max", "1048576\n"),
                ("/sys/fs/cgroup/b/memory.max", "1048576\n"),
                ("/sys/fs/cgroup/b/c/memory.max", "1048576\n"),
            ]);
            assert_eq!(got, [1024 * MIB], "{line}");
        }
    }

    #[test]
    fn cgroup_v2_takes_every_level_from_the_leaf_to_the_mount_root() {
        let got = limits(&[
            ("/proc/self/cgroup", "0::/docker/abc/leaf\n"),
            ("/sys/fs/cgroup/docker/abc/leaf/memory.max", "629145600\n"),
            ("/sys/fs/cgroup/docker/abc/memory.max", "1073741824\n"),
            ("/sys/fs/cgroup/docker/memory.max", "max\n"),
        ]);
        assert_eq!(got, [600 * MIB, 1024 * MIB]);
        assert_eq!(
            cap_ram_mib(
                Some(8192 * MIB),
                &got.iter().map(|&b| Some(b)).collect::<Vec<_>>()
            ),
            Some(600)
        );
    }

    #[test]
    fn cgroup_v2_private_namespace_reads_the_mount_root() {
        let got = limits(&[
            ("/proc/self/cgroup", "0::/\n"),
            ("/sys/fs/cgroup/memory.max", "805306368\n"),
        ]);
        assert_eq!(got, [768 * MIB]);
    }

    #[test]
    fn cgroup_v2_limit_on_an_ancestor_of_the_leaf_counts() {
        let got = limits(&[
            (
                "/proc/self/cgroup",
                "0::/user.slice/user-1000.slice/app.scope\n",
            ),
            ("/sys/fs/cgroup/user.slice/memory.max", "2147483648\n"),
        ]);
        assert_eq!(got, [2048 * MIB]);
    }

    #[test]
    fn cgroup_v1_uses_the_memory_controller_line_and_hierarchical_limit() {
        let proc = "12:cpu,cpuacct:/x\n4:memory:/docker/abc\n1:name=systemd:/x\n";
        let got = limits(&[
            ("/proc/self/cgroup", proc),
            (
                "/sys/fs/cgroup/memory/docker/abc/memory.limit_in_bytes",
                "9223372036854771712\n",
            ),
            (
                "/sys/fs/cgroup/memory/docker/memory.limit_in_bytes",
                "1073741824\n",
            ),
            (
                "/sys/fs/cgroup/memory/memory.limit_in_bytes",
                "9223372036854771712\n",
            ),
            (
                "/sys/fs/cgroup/memory/docker/abc/memory.stat",
                "cache 0\nhierarchical_memory_limit 1073741824\n",
            ),
        ]);
        assert_eq!(got.iter().copied().min(), Some(1024 * MIB));
    }

    #[test]
    fn cgroup_without_proc_or_files_yields_no_limits() {
        assert!(limits(&[]).is_empty());
        assert!(limits(&[("/proc/self/cgroup", "garbage\n")]).is_empty());
    }

    #[test]
    fn hierarchical_limit_is_parsed() {
        assert_eq!(
            parse_hierarchical_limit_bytes("rss 1\nhierarchical_memory_limit 4096\n"),
            Some(4096)
        );
        assert_eq!(parse_hierarchical_limit_bytes("rss 1\n"), None);
    }

    #[test]
    fn memory_limit_clamps_to_the_ceiling_minus_a_margin() {
        // Ceiling 768: margin is max(192, 512) = 512, so the cap is 256.
        let (eff, w) = effective_memory_limit(1024, Some(768));
        assert_eq!(eff, 256);
        let c = w.unwrap();
        assert_eq!((c.setting, c.ceiling, c.effective), (1024, 768, 256));
        let w = c.message;
        assert!(
            w.contains("1024") && w.contains("768") && w.contains("256"),
            "{w}"
        );
        // Ceiling 1024: cap 512.
        assert_eq!(effective_memory_limit(1024, Some(1024)).0, 512);
        // Ceiling 600: cap would be 88; the floor holds it at 256.
        assert_eq!(effective_memory_limit(1024, Some(600)).0, 256);
        // Ceiling 8192: margin 2048, cap 6144.
        assert_eq!(effective_memory_limit(8192, Some(8192)).0, 6144);
        assert_eq!(effective_memory_limit(6144, Some(8192)), (6144, None));
        // Unknown ceiling or a setting under the cap: no change, no warning.
        assert_eq!(effective_memory_limit(1024, None), (1024, None));
        assert_eq!(effective_memory_limit(512, Some(16384)), (512, None));
    }

    #[test]
    fn meminfo_total_is_read_in_bytes() {
        let t = "MemTotal:       16384000 kB\nMemFree:  100 kB\n";
        assert_eq!(parse_meminfo_total_bytes(t), Some(16_384_000 * 1024));
        assert_eq!(parse_meminfo_total_bytes("MemFree: 1 kB\n"), None);
        assert_eq!(parse_meminfo_total_bytes("MemTotal: abc kB\n"), None);
        assert_eq!(parse_meminfo_total_bytes("MemTotal: 5\n"), None);
        assert_eq!(parse_meminfo_total_bytes(""), None);
    }

    #[test]
    fn cgroup_limit_parses_number_and_max() {
        assert_eq!(parse_cgroup_limit_bytes("1073741824\n"), Some(1 << 30));
        assert_eq!(parse_cgroup_limit_bytes("max\n"), None);
        assert_eq!(parse_cgroup_limit_bytes(""), None);
        assert_eq!(parse_cgroup_limit_bytes("junk"), None);
    }

    #[test]
    fn cgroup_limit_caps_ram_only_when_smaller() {
        let gib = 1u64 << 30;
        assert_eq!(cap_ram_mib(Some(8 * gib), &[]), Some(8192));
        assert_eq!(cap_ram_mib(Some(8 * gib), &[None, None]), Some(8192));
        assert_eq!(
            cap_ram_mib(Some(8 * gib), &[Some(2 * gib), None]),
            Some(2048)
        );
        // cgroup v1 "no limit" is a huge number.
        assert_eq!(
            cap_ram_mib(Some(8 * gib), &[None, Some(9_223_372_036_854_771_712)]),
            Some(8192)
        );
        // The smallest limit wins.
        assert_eq!(
            cap_ram_mib(Some(8 * gib), &[Some(4 * gib), Some(gib)]),
            Some(1024)
        );
        assert_eq!(cap_ram_mib(None, &[Some(gib)]), None);
        assert_eq!(cap_ram_mib(Some(0), &[]), None);
    }

    /// Many threads enter `with_private_umask` at once. Unserialized, one saves another's
    /// 0077 as the "old" mask and the process stays at 0077 afterward. This is the only test
    /// in the lib test binary, so nothing else touches the umask while it runs.
    #[test]
    fn concurrent_private_umask_restores_the_original_mask() {
        // SAFETY: test-only; sets a known starting mask.
        let start = unsafe { libc::umask(0o022) };
        let n = 16;
        let barrier = Arc::new(Barrier::new(n));
        let threads: Vec<_> = (0..n)
            .map(|_| {
                let b = barrier.clone();
                std::thread::spawn(move || {
                    b.wait();
                    for _ in 0..20 {
                        with_private_umask(|| {
                            // SAFETY: reads the mask by swapping it back at once.
                            let inside = unsafe { libc::umask(0o077) };
                            assert_eq!(inside, 0o077, "mask inside the window");
                            std::thread::sleep(std::time::Duration::from_micros(200));
                        });
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        // SAFETY: reads the final mask, then restores the pre-test one.
        let end = unsafe { libc::umask(start) };
        assert_eq!(end, 0o022, "umask after concurrent opens");
    }
}
