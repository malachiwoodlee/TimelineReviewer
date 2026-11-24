//! timeline-reviewer-engine (SPEC 3.2 to 3.4, 3.14, M9): documents, the load pipeline, store
//! connections, views with generations and the flattened group model, the page builder,
//! search, Find across files, export, tags, layouts, and settings. It implements the frozen
//! `core::engine::Engine` trait; extra capabilities are inherent methods.
//!
//! Module map:
//! - `load`: ingest `open` -> filetypes loader -> one store appender; `Log` events.
//! - `model`: `Doc` (a tab's type, loader, record access, schema, per-tab state).
//! - `view`: `ViewState` -> plan -> hit tables -> row IDs; `Snapshot`, the group model.
//! - `search`: the Rust matcher bitset (tab search) and the aho-corasick pass (Find across files).
//! - `pages`: Arrow pages, the style table, highlights, copy text, tall rows.
//! - `export`: the `RowSource` over a view.
//! - `culture`: the Mac's region from CFLocale. `messages`: the Messages log. `dotnet`: .NET's
//!   text for file errors.

pub mod culture;
pub mod dotnet;
pub mod export;
pub mod load;
pub mod messages;
pub mod model;
pub mod pages;
pub mod search;
pub mod values;
pub mod view;

use messages::Log;
use model::Doc;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use timeline_reviewer_core::engine::{Engine, EventSink};
use timeline_reviewer_core::ipc::{
    ColumnInfo, FetchPageRequest, FetchTallRowsRequest, FileSchema, IpcError, StreamEvent,
    ViewReady,
};
use timeline_reviewer_core::{
    ColumnLayout, ColumnType, FileId, FileIdAllocator, FilterNode, LayoutModel, LayoutSnapshot,
    Message, MessageLevel, ViewState,
};
use timeline_reviewer_ingest::queue::LoadQueue;
use timeline_reviewer_layouts::{BundledLayouts, TleSettings};
use timeline_reviewer_store::{Store, StoreConfig};

pub use pages::StyleEntry;

/// Where the engine keeps its files.
#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// `~/Library/Caches/TimelineReviewer`: the store, snapshots, transcodes.
    pub cache_dir: PathBuf,
    /// The app's data folder: `Layouts/` and `Settings/` live under it (D-22).
    pub app_data_dir: PathBuf,
    /// Folder of bundled `<FileTypeID>.layout` defaults.
    pub bundled_layouts_dir: PathBuf,
    /// Page-builder threads; `None` is cores - 2 (at least 1).
    pub page_threads: Option<usize>,
    /// Overrides `storeMemoryLimitMiB` from the app settings (still at least 512).
    pub store_memory_limit_mib: Option<u64>,
    /// Snapshot a local file into the cache (clone, then copy) when it opens, as amendment 12.7
    /// R-B says (the default). False turns both off, so every tab reads its original in
    /// place under the change guard (R-C): the AC-6.10 test setting, and a diagnostic.
    pub snapshot: bool,
    /// Overrides the startup `volume::is_local` verdict on the cache folder (R-A). `None`
    /// (the default) judges the volume; `Some(false)` reads every cache file with `pread`,
    /// as portable mode does, for the P8 pread measurement and tests.
    pub map_cache_files: Option<bool>,
}

impl EngineConfig {
    pub fn new(cache_dir: impl Into<PathBuf>, app_data_dir: impl Into<PathBuf>) -> Self {
        let app_data_dir = app_data_dir.into();
        Self {
            cache_dir: cache_dir.into(),
            bundled_layouts_dir: app_data_dir.join("Layouts").join("Default"),
            app_data_dir,
            page_threads: None,
            store_memory_limit_mib: None,
            snapshot: true,
            map_cache_files: None,
        }
    }
}

/// App-only settings (`TimelineReviewer_settings.json`, SPEC 3.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppSettings {
    pub store_memory_limit_mib: u64,
}

/// `storeMemoryLimitMiB` has a floor of 512 (a smaller value is raised to it).
pub const MIN_STORE_MEMORY_LIMIT_MIB: u64 = 512;

/// After a failed store write the table is the truth (a bulk replace is one transaction, so it is
/// the old set), and the bitset must say the same: the grid, the saved session, and the tagged-only
/// view all read one or the other.
fn resync_tags(doc: &Doc, conn: &timeline_reviewer_store::Conn) {
    let lines = match conn.tags_lines(doc.id) {
        Ok(lines) => lines,
        Err(e) => {
            doc.note_store_error(&e);
            return;
        }
    };
    let mut t = doc.tags.write().unwrap_or_else(|e| e.into_inner());
    t.iter_mut().for_each(|w| *w = 0);
    for l in lines {
        if let Some(x) = t.get_mut((l / 64) as usize) {
            *x |= 1 << (l % 64);
        }
    }
}

/// A tag change this large rewrites the store's tag table from the bitset instead of running a
/// per-line DELETE ... IN (...) (M20: 4.1 s for 2M lines).
const BULK_TAG_LINES: usize = 65_536;

impl AppSettings {
    /// SPEC 3.9 gives the default (1024) and the floor (a lower value is raised to 512). It is
    /// silent on a value that is not a whole non-negative number, so (decided here, reported
    /// to the owner): a negative or fractional number is still a number, so it is floored to a
    /// whole MiB and raised to 512 when below; anything that is not a number (string, bool,
    /// null, an unparsable file) counts as absent and gets the default.
    pub fn parse(json: &str) -> AppSettings {
        let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
        let default =
            u64::from(timeline_reviewer_core::settings_keys::DEFAULT_STORE_MEMORY_LIMIT_MIB);
        let n = match v.get(timeline_reviewer_core::settings_keys::STORE_MEMORY_LIMIT_MIB) {
            Some(serde_json::Value::Number(n)) => n
                .as_u64()
                // `as` saturates: a negative float becomes 0 (then the floor), a huge one u64::MAX.
                .unwrap_or_else(|| n.as_f64().map_or(default, |f| f.floor() as u64)),
            _ => default,
        };
        AppSettings {
            store_memory_limit_mib: n.max(MIN_STORE_MEMORY_LIMIT_MIB),
        }
    }

    pub fn to_json(self) -> String {
        format!(
            "{{\n  \"storeMemoryLimitMiB\": {}\n}}\n",
            self.store_memory_limit_mib
        )
    }
}

pub(crate) struct LoadState {
    pub queue: LoadQueue,
    pub next_ticket: u64,
    pub serving: u64,
}

/// Where a test delay hook runs (see `Inner::hook`).
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// In `view::build`, right after the build took its generation.
    BuildStart,
    /// In `set_view_state`, after `build` returned and before `install`.
    PreInstall,
    /// In `set_group_expanded` and `set_all_groups_expanded`, between `snapshot` (the base
    /// generation the flags come from) and `reexpand`. The generation passed is the base's.
    PreExpand,
    /// At the top of `set_view_state`, before `begin` takes a generation. Generation 0.
    PreBegin,
    /// In `view::build`, once every hit table is filled and before the rows query.
    HitsBuilt,
}

#[cfg(test)]
pub(crate) type BuildHook = Arc<dyn Fn(Stage, u64) + Send + Sync>;

pub(crate) struct Inner {
    pub cfg: EngineConfig,
    pub store: Store,
    pub pool: rayon::ThreadPool,
    pub ids: FileIdAllocator,
    pub docs: RwLock<HashMap<u64, Arc<Doc>>>,
    pub log: Arc<Log>,
    /// The cache folder is on a local volume, judged once at startup (amendment 12.7 R-A).
    /// Only then does `ingest::open` map a cache file or copy a local file after a failed
    /// clone; otherwise every cache file is read with `pread`, as an original is.
    pub map_cache_files: bool,
    /// The store I/O Error line has been written (R-D: one per run).
    pub store_noted: Arc<AtomicBool>,
    pub load: (Mutex<LoadState>, Condvar),
    pub tle: Mutex<TleSettings>,
    pub app: Mutex<AppSettings>,
    pub bundled: BundledLayouts,
    pub cancels: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    pub zone_note_sent: AtomicBool,
    /// `init` ran (TLE's TLE's startup logs the global rule count once per run).
    pub initialized: AtomicBool,
    /// TLE's `_activeProjectFile`: where a later Save writes.
    pub active_project: Mutex<Option<PathBuf>>,
    /// A tab opened or closed since the session was opened or saved (N-06).
    pub session_dirty: AtomicBool,
    /// The app-only settings changed since they were last written.
    pub app_dirty: AtomicBool,
    /// Test-only delay hook: lets a test hold a build at a `Stage` to order overlapping
    /// builds deterministically.
    #[cfg(test)]
    pub build_hook: Mutex<Option<BuildHook>>,
    /// Test-only: runs in `load::load` after the loader's scan and before the change guard
    /// that follows it, so a test can change the source at that exact point.
    #[cfg(test)]
    pub after_scan_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// Test-only: fault points inside `Doc` passes, shared with every tab (`model::TestHooks`).
    #[cfg(test)]
    pub(crate) test_hooks: Arc<model::TestHooks>,
}

#[cfg(test)]
impl Inner {
    pub(crate) fn hook(&self, stage: Stage, generation: u64) {
        let h = self
            .build_hook
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(h) = h {
            h(stage, generation);
        }
    }
}

#[derive(Clone)]
pub struct EngineImpl {
    inner: Arc<Inner>,
}

fn failed(e: impl std::fmt::Display) -> IpcError {
    IpcError::Failed {
        message: e.to_string(),
    }
}

/// The text of a stopped pass's error (`Doc::guard`), for callers that return a string error.
fn guard_text(e: IpcError) -> String {
    match e {
        IpcError::Failed { message } => message,
        other => format!("{other:?}"),
    }
}

/// The Messages line when the Mac's zone has no Windows mapping (SPEC has no text for it;
/// proposed here and reported to the owner).
pub fn zone_unmapped_message(iana: Option<&str>) -> String {
    format!(
        "Time zone {} has no Windows equivalent: local times use UTC",
        iana.map_or_else(|| "(unknown)".to_string(), |n| format!("\"{n}\""))
    )
}

/// The Messages level for a clamped `storeMemoryLimitMiB` (§12.12). A setting at or below the
/// Settings minimum cannot be lowered in Settings, and Messages opens on Warnings, so the clamp
/// on a small host would reopen the window on every launch: that case is Info. A larger
/// setting is the user's choice to fix: Warning.
pub fn memory_clamp_level(setting: u64) -> MessageLevel {
    if setting <= MIN_STORE_MEMORY_LIMIT_MIB {
        MessageLevel::Info
    } else {
        MessageLevel::Warning
    }
}

impl EngineImpl {
    pub fn new(cfg: EngineConfig) -> Result<Self, IpcError> {
        culture::apply_mac_region();
        let settings_dir = timeline_reviewer_layouts::settings_dir(&cfg.app_data_dir);
        let app = std::fs::read_to_string(settings_dir.join("TimelineReviewer_settings.json"))
            .map(|t| AppSettings::parse(&t))
            .unwrap_or_else(|_| AppSettings::parse("{}"));
        let tle = std::fs::read_to_string(settings_dir.join("TLE_settings.xml"))
            .ok()
            .and_then(|x| TleSettings::parse(&x).ok())
            .unwrap_or_default();
        let mut sc = StoreConfig::new(&cfg.cache_dir);
        sc.memory_limit_mib = cfg
            .store_memory_limit_mib
            .unwrap_or(app.store_memory_limit_mib)
            .max(MIN_STORE_MEMORY_LIMIT_MIB);
        sc.init_sql
            .push(timeline_reviewer_query::MACROS_SQL.to_string());
        sc.init_conn
            .push(Arc::new(timeline_reviewer_query::register_functions));
        let store = Store::open(&sc).map_err(failed)?;
        // R-A: the store's open created the cache folder; judge its volume once. A file the
        // engine creates there is mapped only when this is true.
        let map_cache_files = cfg
            .map_cache_files
            .unwrap_or_else(|| timeline_reviewer_ingest::volume::is_local(&cfg.cache_dir));
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        let threads = cfg
            .page_threads
            .unwrap_or_else(|| cores.saturating_sub(2).max(1));
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("tlr-page-{i}"))
            .build()
            .map_err(failed)?;
        let bundled = BundledLayouts::new(&cfg.bundled_layouts_dir);
        Ok(Self {
            inner: Arc::new(Inner {
                cfg,
                store,
                pool,
                ids: FileIdAllocator::default(),
                docs: RwLock::new(HashMap::new()),
                log: Arc::new(Log::new()),
                map_cache_files,
                store_noted: Arc::new(AtomicBool::new(false)),
                load: (
                    Mutex::new(LoadState {
                        queue: LoadQueue::new(),
                        next_ticket: 0,
                        serving: 0,
                    }),
                    Condvar::new(),
                ),
                tle: Mutex::new(tle),
                app: Mutex::new(app),
                bundled,
                cancels: Mutex::new(HashMap::new()),
                zone_note_sent: AtomicBool::new(false),
                initialized: AtomicBool::new(false),
                active_project: Mutex::new(None),
                session_dirty: AtomicBool::new(false),
                app_dirty: AtomicBool::new(false),
                #[cfg(test)]
                build_hook: Mutex::new(None),
                #[cfg(test)]
                after_scan_hook: Mutex::new(None),
                #[cfg(test)]
                test_hooks: Arc::default(),
            }),
        })
    }

    /// TLE's startup global-rules step (the global rules load): the shell calls this once at
    /// startup, with the sink for Messages lines that belong to no file. Logs
    /// "Global format rules: {Count:N0}", or the warning when the rules file is unreadable. A
    /// second call does nothing. Each tab still reads the file as it opens.
    pub fn init(&self, sink: &dyn EventSink) {
        if self.inner.initialized.swap(true, Ordering::SeqCst) {
            return;
        }
        // TLE deletes every `*.layout` directly in `Layouts/` at launch (L-02); `Default/` and
        // the `.layout.local` files stay.
        let _ = timeline_reviewer_layouts::cleanup_layouts_dir(
            &timeline_reviewer_layouts::layouts_dir(&self.inner.cfg.app_data_dir),
        );
        load::announce_global_rules(&self.inner, sink);
        // `Store::open` clamped `storeMemoryLimitMiB` to this host's ceiling (§12.12): say so once.
        if let Some(c) = self.inner.store.memory_clamp() {
            self.inner
                .log
                .emit(sink, memory_clamp_level(c.setting), c.message.clone(), None);
        }
    }

    fn doc(&self, file: FileId) -> Result<Arc<Doc>, IpcError> {
        self.inner
            .docs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&file.0)
            .cloned()
            .ok_or(IpcError::UnknownFile)
    }

    /// Files queued behind the running load (the wait sheet's "N more waiting").
    pub fn waiting(&self) -> usize {
        self.inner
            .load
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .queue
            .waiting()
    }

    /// A session opened: drop the queue and mark loads in flight stale (X12).
    pub fn clear_for_session_open(&self) {
        let mut st = self.inner.load.0.lock().unwrap_or_else(|e| e.into_inner());
        st.queue.clear_for_session_open();
    }

    /// TLE's `_activeProjectFile` (the session a later Save writes to).
    pub fn active_project_file(&self) -> Option<PathBuf> {
        self.inner
            .active_project
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Remembers the session file a later Save writes to.
    pub fn set_active_project(&self, path: Option<PathBuf>) {
        *self
            .inner
            .active_project
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = path;
    }

    /// Whether a tab opened or closed since the session was opened or saved (N-06). The Quit
    /// prompt "Save session before exiting?" asks this.
    pub fn session_dirty(&self) -> bool {
        self.inner.session_dirty.load(Ordering::SeqCst)
    }

    pub fn set_session_dirty(&self, dirty: bool) {
        self.inner.session_dirty.store(dirty, Ordering::SeqCst);
    }

    /// TLE's session open, as TLE handles each failure.
    /// - Caught (any `SessionError` that is not [`SessionError::is_uncaught`], including a
    ///   failed read): Serilog Error "Could not open session {File}: {Message}" through
    ///   `core::serilog`, and NO state change; the shell shows Messages.
    /// - Uncaught NRE (empty or BOM-only file, `"SessionFiles": null`): in TLE's order, set the
    ///   active project file, clear the load queue, bump the load generation, close all tabs.
    ///   Title and dirty flag are not engine state. TLE's Exceptionless handler then shows a
    ///   modal crash report and the app keeps running; here `SessionFailure::CrashReport`
    ///   carries .NET's message for the shell's alert, and nothing is sent anywhere (D-21).
    pub fn open_session(
        &self,
        path: &Path,
        sink: &dyn EventSink,
    ) -> Result<timeline_reviewer_sessions::Session, SessionFailure> {
        use timeline_reviewer_sessions::SessionError;
        // `File.ReadAllText` decodes without failing (bad bytes become U+FFFD).
        let parsed = match std::fs::read(path) {
            Ok(bytes) => timeline_reviewer_sessions::from_json(&String::from_utf8_lossy(&bytes)),
            Err(source) => Err(SessionError::Io {
                path: path.display().to_string(),
                source,
            }),
        };
        let err = match parsed {
            Ok(mut s) => {
                // LoadProject sets the active project before it parses, so a valid session
                // leaves it set too; the load queue clears and loads in flight go stale. The
                // shell closes the tabs (saving each layout with the grid's state), then clears
                // the changed flag and opens the session's files.
                self.set_active_project(Some(path.to_path_buf()));
                self.clear_for_session_open();
                // Missing files are filtered out before the load, each with a warning (N-05);
                // the rest load, and tags pass by line number.
                s.files.retain(|f| {
                    let found = Path::new(&f.path).exists();
                    if !found {
                        let text = timeline_reviewer_core::serilog::render_for_sink(
                            "File in session not found: {File}",
                            &[f.path.clone().into()],
                        );
                        self.inner.log.emit(sink, MessageLevel::Warning, text, None);
                    }
                    found
                });
                return Ok(s);
            }
            Err(e) => e,
        };
        let message = match &err {
            SessionError::Io { path, source } => dotnet::io_message(path, source),
            other => other.dotnet_message(),
        };
        if !err.is_uncaught() {
            let text = timeline_reviewer_core::serilog::render_for_sink(
                "Could not open session {File}: {Message}",
                &[path.display().to_string().into(), message.clone().into()],
            );
            self.inner.log.emit(sink, MessageLevel::Error, text, None);
            return Err(SessionFailure::Caught { message });
        }
        *self
            .inner
            .active_project
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(path.to_path_buf());
        self.clear_for_session_open();
        let ids: Vec<FileId> = {
            let m = self.inner.docs.read().unwrap_or_else(|e| e.into_inner());
            m.values().map(|d| d.id).collect()
        };
        // CloseAllTabs saves each tab's layout before it closes the tab (L-02).
        for id in ids {
            let _ = self.save_layout(id);
            let _ = self.close_file(id);
        }
        Err(SessionFailure::CrashReport { message })
    }

    /// the Messages window flush: moves pending lines into the window text (20,000-line cap, 2M-character
    /// trim) and returns that text.
    pub fn flush_messages(&self) -> String {
        self.inner.log.flush_window()
    }

    /// The whole Messages log so far.
    pub fn messages(&self) -> Vec<Message> {
        self.inner.log.snapshot()
    }

    pub fn tle_settings(&self) -> TleSettings {
        self.inner
            .tle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Changes the settings in memory only. TLE writes `TLE_settings.xml` once, at exit (SPEC
    /// 3.9), so the shell calls [`Self::write_settings_at_exit`] then. New tabs take the new date
    /// format; open tabs keep theirs (Z-01, X9).
    pub fn update_tle_settings(&self, s: TleSettings) {
        *self.inner.tle.lock().unwrap_or_else(|e| e.into_inner()) = s;
    }

    /// Changes the settings and writes the file now (tests and tools; the shell defers to exit).
    pub fn set_tle_settings(&self, s: TleSettings) -> Result<(), IpcError> {
        self.update_tle_settings(s);
        self.write_tle_settings()
    }

    fn write_tle_settings(&self) -> Result<(), IpcError> {
        let dir = timeline_reviewer_layouts::settings_dir(&self.inner.cfg.app_data_dir);
        std::fs::create_dir_all(&dir).map_err(failed)?;
        let xml = self.tle_settings().to_xml();
        std::fs::write(dir.join("TLE_settings.xml"), xml).map_err(failed)
    }

    pub fn app_settings(&self) -> AppSettings {
        *self.inner.app.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Changes the app-only settings in memory (floor applied); they reach disk at exit, with
    /// `TLE_settings.xml`. Takes effect at the next launch (the store opens once per run).
    pub fn update_app_settings(&self, s: AppSettings) -> AppSettings {
        let s = AppSettings {
            store_memory_limit_mib: s.store_memory_limit_mib.max(MIN_STORE_MEMORY_LIMIT_MIB),
        };
        // Only a real change marks the file for the exit write.
        let mut cur = self.inner.app.lock().unwrap_or_else(|e| e.into_inner());
        if *cur != s {
            *cur = s;
            self.inner.app_dirty.store(true, Ordering::SeqCst);
        }
        s
    }

    /// Changes the app-only settings and writes the file now.
    pub fn set_app_settings(&self, s: AppSettings) -> Result<AppSettings, IpcError> {
        let s = self.update_app_settings(s);
        self.write_app_settings()?;
        Ok(s)
    }

    fn write_app_settings(&self) -> Result<(), IpcError> {
        let dir = timeline_reviewer_layouts::settings_dir(&self.inner.cfg.app_data_dir);
        std::fs::create_dir_all(&dir).map_err(failed)?;
        std::fs::write(
            dir.join("TimelineReviewer_settings.json"),
            self.app_settings().to_json(),
        )
        .map_err(failed)?;
        self.inner.app_dirty.store(false, Ordering::SeqCst);
        Ok(())
    }

    /// The exit write (SPEC 3.9): `TLE_settings.xml` every time, as TLE does; the app-only file
    /// only when something changed it.
    pub fn write_settings_at_exit(&self) -> Result<(), IpcError> {
        self.write_tle_settings()?;
        if self.inner.app_dirty.load(Ordering::SeqCst) {
            self.write_app_settings()?;
        }
        Ok(())
    }

    /// The schema as the UI draws it: Line and Tag first (not for Excel), then the typed
    /// columns in layout order.
    pub fn schema(&self, file: FileId) -> Result<FileSchema, IpcError> {
        Ok(schema_of(&*self.doc(file)?))
    }

    /// The layout's own sort, groups, filter, and find as a `ViewState` to start from.
    pub fn initial_view(&self, file: FileId) -> Result<ViewState, IpcError> {
        let doc = self.doc(file)?;
        let l = doc.layout.lock().unwrap_or_else(|e| e.into_inner());
        let filter: Option<FilterNode> = l
            .filter
            .as_ref()
            .filter(|f| f.enabled)
            .and_then(|f| timeline_reviewer_query::parse(&f.criteria).ok());
        Ok(ViewState {
            filter,
            sort: l.sort.clone(),
            groups: l.groups.clone(),
            find: (!l.find.text.is_empty()).then(|| l.find.clone()),
            tagged_only: false,
            group_summary_sort: Vec::new(),
        })
    }

    /// The caption `TLE_settings.xml` holds as the file type's first pinned column (G-11).
    pub fn first_pinned(&self, file: FileId) -> Result<Option<String>, IpcError> {
        let id = self.layout(file)?.file_type_id.0;
        Ok(self
            .tle_settings()
            .first_pinned_columns
            .into_iter()
            .find(|(k, _)| *k == id)
            .map(|(_, v)| v))
    }

    /// Sets or clears the file type's first pinned column in the settings (written at exit).
    pub fn set_first_pinned(&self, file: FileId, caption: Option<String>) -> Result<(), IpcError> {
        let id = self.layout(file)?.file_type_id.0;
        let mut t = self.inner.tle.lock().unwrap_or_else(|e| e.into_inner());
        t.first_pinned_columns.retain(|(k, _)| *k != id);
        if let Some(c) = caption.filter(|c| !c.is_empty()) {
            t.first_pinned_columns.push((id, c));
        }
        Ok(())
    }

    pub fn layout(&self, file: FileId) -> Result<LayoutModel, IpcError> {
        Ok(self
            .doc(file)?
            .layout
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    /// Sets which columns are visible to `names` (case-insensitive; names the file does not have
    /// are ignored). Search covers the visible columns only (S-05), so the shell calls this when
    /// the user shows or hides a column and then rebuilds the view.
    pub fn set_visible_columns(&self, file: FileId, names: &[String]) -> Result<(), IpcError> {
        let doc = self.doc(file)?;
        let vis: Vec<bool> = doc
            .cols
            .iter()
            .map(|c| names.iter().any(|n| n.eq_ignore_ascii_case(&c.name)))
            .collect();
        // The layout model follows the screen, so a later `set_layout` (a rule edit) or save
        // keeps these columns and does not bring back the loaded visibility.
        {
            let mut layout = doc.layout.lock().unwrap_or_else(|e| e.into_inner());
            // Line and Tag are not search columns; their layout visibility is never the grid's
            // to change (a save would write them hidden and Windows TLE would open without them).
            for l in &mut layout.columns {
                if l.field.eq_ignore_ascii_case("Line") || l.field.eq_ignore_ascii_case("Tag") {
                    continue;
                }
                l.visible = names.iter().any(|n| n.eq_ignore_ascii_case(&l.field));
            }
            let mut next = layout
                .columns
                .iter()
                .map(|c| c.index + 1)
                .max()
                .unwrap_or(0);
            for c in &doc.cols {
                if !layout
                    .columns
                    .iter()
                    .any(|l| l.field.eq_ignore_ascii_case(&c.name))
                {
                    layout.columns.push(ColumnLayout {
                        field: c.name.clone(),
                        visible: names.iter().any(|n| n.eq_ignore_ascii_case(&c.name)),
                        index: next,
                        width: None,
                        pinned: false,
                    });
                    next += 1;
                }
            }
        }
        *doc.visible.write().unwrap_or_else(|e| e.into_inner()) = vis;
        Ok(())
    }

    /// Replaces the layout model (visible columns, format rules) the page builder uses.
    pub fn set_layout(&self, file: FileId, model: LayoutModel) -> Result<(), IpcError> {
        let doc = self.doc(file)?;
        let vis: Vec<bool> = doc
            .cols
            .iter()
            .map(|c| {
                model
                    .columns
                    .iter()
                    .find(|l| l.field.eq_ignore_ascii_case(&c.name))
                    .is_none_or(|l| l.visible)
            })
            .collect();
        *doc.visible.write().unwrap_or_else(|e| e.into_inner()) = vis;
        // Unique/Duplicate rules match nothing until their sets are built (at once when this file
        // already has them); a failed query leaves them matching nothing and Messages says so.
        pages::install_rules(
            &doc,
            &model.format_rules,
            self.aggregate_failure_logger(&doc),
        );
        *doc.layout.lock().unwrap_or_else(|e| e.into_inner()) = model;
        Ok(())
    }

    /// Writes the Messages warning for a Unique/Duplicate set that could not be built, unless the
    /// file has closed since.
    fn aggregate_failure_logger(&self, doc: &Doc) -> pages::AggErrorFn {
        let inner = self.inner.clone();
        let sink = doc.sink.clone();
        let id = doc.id;
        Arc::new(move |e: &IpcError| {
            let open = inner
                .docs
                .read()
                .unwrap_or_else(|x| x.into_inner())
                .contains_key(&id.0);
            if open {
                load::log_aggregate_failure(&inner, &*sink, id, e);
            }
        })
    }

    /// Whether every Unique/Duplicate set the file's rules need has been built, waiting up to
    /// `timeout` (tests and measurements; the app learns of it from `StyleChanged`).
    pub fn wait_aggregates(&self, file: FileId, timeout: std::time::Duration) -> bool {
        let Ok(doc) = self.doc(file) else {
            return false;
        };
        let end = std::time::Instant::now() + timeout;
        loop {
            if pages::aggregates_ready(&doc) {
                return true;
            }
            if std::time::Instant::now() >= end {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Replaces the tab's format rules (Manage Rules and the Highlight Cell Rules dialogs). The
    /// list is the whole rule list as the UI received it, global copies included and in order.
    pub fn set_format_rules(
        &self,
        file: FileId,
        rules: Vec<timeline_reviewer_core::FormatRule>,
    ) -> Result<(), IpcError> {
        let mut model = self.layout(file)?;
        model.format_rules = rules;
        self.set_layout(file, model)
    }

    /// The rules of the global rules file, for the Global format rules window (C-07, C-12).
    pub fn global_format_rules(&self) -> Result<Vec<timeline_reviewer_core::FormatRule>, IpcError> {
        load::global_rules_for_editor(&self.inner)
    }

    /// Saves the global rules and the column list they match against (Save in the window), then
    /// re-applies them to every open tab (TLE raises `Changed`): each tab drops its global copies
    /// and takes the new ones. The column file keeps every column saved before, plus Tag, Line,
    /// and `columns`, so a rule for another file type keeps copying.
    pub fn save_global_format_rules(
        &self,
        rules: Vec<timeline_reviewer_core::FormatRule>,
        columns: Vec<(String, ColumnType)>,
    ) -> Result<(), IpcError> {
        load::save_global_rules(&self.inner, &rules, &columns)?;
        let docs: Vec<Arc<Doc>> = self
            .inner
            .docs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        for doc in docs {
            let mut model = doc.layout.lock().unwrap_or_else(|e| e.into_inner()).clone();
            model.format_rules.retain(|r| !r.global_copy);
            model
                .format_rules
                .extend(load::global_rules_for(&self.inner, &doc.cols));
            pages::install_rules(
                &doc,
                &model.format_rules,
                self.aggregate_failure_logger(&doc),
            );
            *doc.layout.lock().unwrap_or_else(|e| e.into_inner()) = model;
        }
        Ok(())
    }

    /// Saves the tab's layout as `<FileTypeID>.layout.local`. Global format rules (the marked
    /// ones) are removed from the model first, so they never reach the file. Skipped for
    /// Excel and generic CSV (X2). Returns the path written.
    pub fn save_layout(&self, file: FileId) -> Result<Option<PathBuf>, IpcError> {
        self.save_layout_with(file, None)
    }

    /// [`Self::save_layout`] after folding in what only the grid knows (`snapshot`): column
    /// order, visibility, widths, and the Search options. Sort, groups, filter, and find text
    /// come from the view the tab shows. The live layout and the visible columns take the same
    /// values, so a later layout save, search, or reopen agrees with the screen.
    pub fn save_layout_with(
        &self,
        file: FileId,
        snapshot: Option<&LayoutSnapshot>,
    ) -> Result<Option<PathBuf>, IpcError> {
        let doc = self.doc(file)?;
        if doc.is_excel || doc.is_generic {
            return Ok(None);
        }
        if let Some(s) = snapshot {
            self.fold_snapshot(&doc, s);
            // The pinned column goes to `TLE_settings.xml`, not to the layout file.
            self.set_first_pinned(file, s.first_pinned.clone())?;
        }
        // C-07 the global rules removal: every rule tagged at the rule copy (`global_copy`)
        // comes out before the save, whatever its content now; an own rule equal to a global
        // one stays. TLE (SaveLayout) then adds the removed rules back with `FormatRules.Add`,
        // so they end up behind the own rules in the live tab.
        let model = {
            let mut live = doc.layout.lock().unwrap_or_else(|e| e.into_inner());
            let (removed, own): (Vec<_>, Vec<_>) = std::mem::take(&mut live.format_rules)
                .into_iter()
                .partition(|r| r.global_copy);
            let mut saved = live.clone();
            saved.format_rules = own.clone();
            live.format_rules = own.into_iter().chain(removed).collect();
            let (mut rules, _) = pages::compile_rules(&doc.cols, &live.format_rules);
            let mut live_rules = doc.rules.write().unwrap_or_else(|e| e.into_inner());
            pages::attach_cached(&doc, &mut rules);
            *live_rules = rules;
            saved
        };
        let dir = timeline_reviewer_layouts::layouts_dir(&self.inner.cfg.app_data_dir);
        std::fs::create_dir_all(&dir).map_err(failed)?;
        let saved = timeline_reviewer_layouts::save_layout(&dir, &self.inner.bundled, &model)
            .map_err(failed)?;
        Ok(saved.map(|(p, _)| p))
    }

    /// Writes the grid's columns, Search options, and applied view into the live layout.
    fn fold_snapshot(&self, doc: &Doc, s: &LayoutSnapshot) {
        let view = doc
            .snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|v| v.view.clone());
        let mut layout = doc.layout.lock().unwrap_or_else(|e| e.into_inner());
        let is_line_tag = |f: &str| f.eq_ignore_ascii_case("Line") || f.eq_ignore_ascii_case("Tag");
        let old = std::mem::take(&mut layout.columns);
        let mut next = 0u32;
        let mut columns: Vec<ColumnLayout> = Vec::new();
        // Line and Tag lead, as the grid draws them. The grid never shows or hides them, so their
        // visibility is the layout's own; only the width comes from the grid.
        for name in ["Line", "Tag"] {
            let was = old.iter().find(|c| c.field.eq_ignore_ascii_case(name));
            let width = s
                .columns
                .iter()
                .find(|c| c.field.eq_ignore_ascii_case(name))
                .and_then(|c| c.width)
                .or(was.and_then(|c| c.width));
            let visible = was.is_none_or(|c| c.visible);
            let index = if visible { next } else { 0 };
            if visible {
                next += 1;
            }
            columns.push(ColumnLayout {
                field: was.map_or_else(|| name.to_string(), |c| c.field.clone()),
                visible,
                index,
                width,
                pinned: false,
            });
        }
        // Shown data columns take the next indexes, hidden ones follow, as a load assigns them.
        for show in [true, false] {
            for c in s
                .columns
                .iter()
                .filter(|c| c.visible == show && !is_line_tag(&c.field))
            {
                columns.push(ColumnLayout {
                    field: c.field.clone(),
                    visible: show,
                    index: next,
                    width: c.width,
                    pinned: false,
                });
                next += 1;
            }
        }
        // A layout column the grid does not list (not in this file) stays as the layout had it.
        for was in old {
            if !columns
                .iter()
                .any(|c| c.field.eq_ignore_ascii_case(&was.field))
            {
                columns.push(was);
            }
        }
        layout.columns = columns;
        let vis: Vec<bool> = doc
            .cols
            .iter()
            .map(|c| {
                layout
                    .columns
                    .iter()
                    .find(|l| l.field.eq_ignore_ascii_case(&c.name))
                    .is_none_or(|l| l.visible)
            })
            .collect();
        *doc.visible.write().unwrap_or_else(|e| e.into_inner()) = vis;
        layout.find.condition = s.condition;
        layout.find.parser = s.parser;
        if let Some(b) = s.behavior {
            layout.find.mode = b;
            layout.find_behavior = Some(b);
        }
        if let Some(v) = view {
            // A sort or group the engine refuses at open was never applied: the layout's own
            // stays in the file rather than the empty view replacing it.
            let own = ViewState {
                sort: layout.sort.clone(),
                groups: layout.groups.clone(),
                ..ViewState::default()
            };
            let refused = view::resolve_view(doc, own).is_err();
            if !(refused && v.sort.is_empty() && v.groups.is_empty()) {
                layout.sort = v.sort;
                layout.groups = v.groups;
            }
            layout.find.text = v.find.map(|f| f.text).unwrap_or_default();
            layout.filter = match v.filter {
                Some(node) => {
                    // The text the layout already holds stays when it parses to this filter.
                    let same = layout.filter.as_ref().filter(|f| f.enabled).filter(|f| {
                        timeline_reviewer_query::parse(&f.criteria).is_ok_and(|n| n == node)
                    });
                    Some(match same {
                        Some(f) => f.clone(),
                        None => timeline_reviewer_core::LayoutFilter {
                            criteria: timeline_reviewer_query::print(&node),
                            enabled: true,
                        },
                    })
                }
                // A filter the layout holds switched off stays as it is, and so does one the
                // criteria parser rejects (it was never applied, so nothing replaces it).
                None => layout
                    .filter
                    .take()
                    .filter(|f| !f.enabled || timeline_reviewer_query::parse(&f.criteria).is_err()),
            };
        }
    }

    pub fn style_table(&self, file: FileId) -> Result<Vec<StyleEntry>, IpcError> {
        Ok(pages::style_table(&*self.doc(file)?))
    }

    fn snapshot(&self, doc: &Doc, generation: u64) -> Result<Arc<view::Snapshot>, IpcError> {
        let s = doc
            .snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        match s {
            Some(s) if s.generation == generation => Ok(s),
            _ => Err(IpcError::StaleGeneration),
        }
    }

    /// Installs `snap` as the tab's view and emits `ViewReady`, under the snapshot write lock.
    /// A snapshot is discarded (its hit tables dropped, `StaleGeneration` returned) when
    /// - a newer generation was taken since it began (`doc.generation` moved on),
    /// - the installed snapshot is not older than it (an overlapping build finished first), or
    /// - it was derived from `base` (an expand/collapse) and `base` is no longer installed.
    fn install(
        &self,
        doc: &Arc<Doc>,
        snap: view::Snapshot,
        base: Option<u64>,
    ) -> Result<ViewReady, IpcError> {
        let ready = snap.ready();
        // Held through the emit so events leave in install order.
        let _order = doc.emit_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (stale, tables) = {
            let mut slot = doc.snapshot.write().unwrap_or_else(|e| e.into_inner());
            let installed = slot.as_ref().map(|s| s.generation);
            let stale = doc.generation.load(Ordering::SeqCst) != snap.generation
                || installed.is_some_and(|g| g >= snap.generation)
                || base.is_some_and(|b| installed != Some(b));
            if stale {
                (true, snap.hit_tables)
            } else {
                let old = slot.replace(Arc::new(snap));
                (false, old.map(|o| o.hit_tables.clone()).unwrap_or_default())
            }
        };
        if !tables.is_empty() {
            let conn = doc.conn.lock().unwrap_or_else(|e| e.into_inner());
            for t in &tables {
                let _ = conn.execute_batch(&format!("DROP TABLE IF EXISTS temp.{t}"));
            }
        }
        if stale {
            return Err(IpcError::StaleGeneration);
        }
        doc.sink.emit(StreamEvent::ViewReady {
            file_id: doc.id,
            ready,
        });
        Ok(ready)
    }

    /// Opens or closes one group row (a new generation: the flat row count changes).
    pub fn set_group_expanded(
        &self,
        file: FileId,
        generation: u64,
        node: u32,
        expanded: bool,
    ) -> Result<ViewReady, IpcError> {
        let doc = self.doc(file)?;
        let prev = self.snapshot(&doc, generation)?;
        #[cfg(test)]
        self.inner.hook(Stage::PreExpand, generation);
        let mut flags = prev.expanded.clone();
        *flags
            .get_mut(node as usize)
            .ok_or_else(|| failed("no such group"))? = expanded;
        let snap = view::reexpand(&doc, &prev, flags)?;
        self.install(&doc, snap, Some(generation))
    }

    /// `set_group_expanded` for the group row at flat position `row`; a data row or a row past
    /// the end fails.
    pub fn set_group_expanded_at(
        &self,
        file: FileId,
        generation: u64,
        row: u64,
        expanded: bool,
    ) -> Result<ViewReady, IpcError> {
        let doc = self.doc(file)?;
        let prev = self.snapshot(&doc, generation)?;
        let node = prev
            .node_at(row as usize)
            .ok_or_else(|| failed("not a group row"))?;
        self.set_group_expanded(file, generation, node, expanded)
    }

    /// Collapse all (R-05) or expand all: one flag sweep, no query.
    pub fn set_all_groups_expanded(
        &self,
        file: FileId,
        generation: u64,
        expanded: bool,
    ) -> Result<ViewReady, IpcError> {
        let doc = self.doc(file)?;
        let prev = self.snapshot(&doc, generation)?;
        #[cfg(test)]
        self.inner.hook(Stage::PreExpand, generation);
        let flags = vec![expanded; prev.expanded.len()];
        let snap = view::reexpand(&doc, &prev, flags)?;
        self.install(&doc, snap, Some(generation))
    }

    /// `fetch_tall_rows` (checklist item 10): the sparse list for each named `*Zone*` column.
    pub fn fetch_tall_rows(&self, req: FetchTallRowsRequest) -> Result<Vec<u8>, IpcError> {
        let doc = self.doc(req.file_id)?;
        let snap = self.snapshot(&doc, req.generation)?;
        self.inner
            .pool
            .install(|| pages::tall_rows(&doc, &snap, &req))
    }

    /// Tab-separated copy of a rectangle of the view (G-19).
    pub fn copy_text(
        &self,
        file: FileId,
        generation: u64,
        rows: std::ops::Range<u64>,
        columns: &[String],
        headers: bool,
    ) -> Result<String, IpcError> {
        let doc = self.doc(file)?;
        let snap = self.snapshot(&doc, generation)?;
        pages::copy_text(&doc, &snap, rows, columns, headers)
    }

    /// Tags or untags lines; mirrors the store's `t<id>`.
    pub fn set_tags(&self, file: FileId, lines: &[u32], tagged: bool) -> Result<(), IpcError> {
        let doc = self.doc(file)?;
        {
            let mut t = doc.tags.write().unwrap_or_else(|e| e.into_inner());
            for &l in lines {
                let (w, b) = ((l / 64) as usize, l % 64);
                if let Some(x) = t.get_mut(w) {
                    if tagged {
                        *x |= 1 << b;
                    } else {
                        *x &= !(1 << b);
                    }
                }
            }
        }
        let conn = doc.conn.lock().unwrap_or_else(|e| e.into_inner());
        if tagged {
            conn.tags_add(file, lines)
        } else if lines.len() >= BULK_TAG_LINES {
            // A big untag as DELETE ... IN (...) costs seconds (4.1 s for 2M rows); the bitset
            // already holds the answer, so rewrite the table from it.
            conn.tags_replace(
                file,
                &search::lines_of(&doc.tags.read().unwrap_or_else(|e| e.into_inner())),
            )
        } else {
            conn.tags_remove(file, lines)
        }
        .inspect_err(|e| {
            doc.note_store_error(e);
            resync_tags(&doc, &conn);
        })
        .map_err(failed)
    }

    /// Flips the tag of every row of the view in `ranges` (view row indexes of `generation`), each
    /// row on its own as TLE's `Tag = !Tag` does; group rows are skipped. The view's rows resolve to
    /// Lines here, so a select-all on 2M rows sends two numbers over IPC instead of two million
    /// Lines. A stale generation is `StaleGeneration`. Returns the number of rows that changed.
    pub fn toggle_tags(
        &self,
        file: FileId,
        generation: u64,
        ranges: &[(u64, u64)],
    ) -> Result<u64, IpcError> {
        let doc = self.doc(file)?;
        let snap = self.snapshot(&doc, generation)?;
        let mut sorted: Vec<(u64, u64)> = ranges.iter().copied().filter(|r| r.0 <= r.1).collect();
        sorted.sort_unstable();
        // Overlapping ranges would flip a row twice.
        let mut merged: Vec<(u64, u64)> = Vec::with_capacity(sorted.len());
        for (a, b) in sorted {
            match merged.last_mut() {
                Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        let rows = snap.flat.len() as u64;
        if rows == 0 {
            return Ok(0); // an empty view has no row to flip
        }
        let (mut on, mut off) = (Vec::new(), Vec::new());
        {
            let mut t = doc.tags.write().unwrap_or_else(|e| e.into_inner());
            for (a, b) in merged {
                for row in a..=b.min(rows.saturating_sub(1)) {
                    let e = snap.flat[row as usize];
                    if e & view::GROUP_BIT != 0 {
                        continue;
                    }
                    let l = snap.lines[e as usize];
                    let (w, bit) = ((l / 64) as usize, l % 64);
                    if let Some(x) = t.get_mut(w) {
                        if *x >> bit & 1 == 1 {
                            *x &= !(1 << bit);
                            off.push(l);
                        } else {
                            *x |= 1 << bit;
                            on.push(l);
                        }
                    }
                }
            }
        }
        let changed = (on.len() + off.len()) as u64;
        if changed == 0 {
            return Ok(0);
        }
        let conn = doc.conn.lock().unwrap_or_else(|e| e.into_inner());
        let stored = if on.len() + off.len() >= BULK_TAG_LINES {
            let all = search::lines_of(&doc.tags.read().unwrap_or_else(|e| e.into_inner()));
            conn.tags_replace(file, &all)
        } else {
            (|| {
                if !off.is_empty() {
                    conn.tags_remove(file, &off)?;
                }
                if !on.is_empty() {
                    conn.tags_add(file, &on)?;
                }
                Ok(())
            })()
        };
        if let Err(e) = stored {
            doc.note_store_error(&e);
            resync_tags(&doc, &conn);
            return Err(failed(e));
        }
        Ok(changed)
    }

    pub fn tagged_lines(&self, file: FileId) -> Result<Vec<u32>, IpcError> {
        let doc = self.doc(file)?;
        let t = doc.tags.read().unwrap_or_else(|e| e.into_inner());
        Ok(search::lines_of(&t))
    }

    /// Find across files (S-07 to S-10): one multi-pattern pass per file. Excel files come
    /// back with `None` counts (named in the status line, S-08).
    pub fn find_across_files(&self, terms: &[String]) -> Vec<FindResult> {
        let terms = search::clean_terms(terms);
        let docs: Vec<Arc<Doc>> = {
            let m = self.inner.docs.read().unwrap_or_else(|e| e.into_inner());
            let mut v: Vec<_> = m.values().cloned().collect();
            v.sort_by_key(|d| d.id.0);
            v
        };
        let mut out = Vec::new();
        for d in docs {
            let counts = if terms.is_empty() {
                Some(Vec::new())
            } else {
                self.inner.pool.install(|| search::find_in_doc(&d, &terms))
            };
            // `None` from a non-Excel tab means the change guard stopped it (R-C, R-D): the
            // status line gives that its own reason, not the Excel one.
            let stopped =
                counts.is_none() && !d.is_excel && d.source_state() != model::SourceState::Ok;
            out.push(FindResult {
                file: d.id,
                path: d.path.clone(),
                terms: terms.clone(),
                hits: counts,
                stopped,
            });
        }
        out
    }

    /// Exports the view as CSV or XLSX. `columns` are the visible columns in display order.
    #[allow(clippy::too_many_arguments)]
    pub fn export<'a>(
        &self,
        file: FileId,
        generation: u64,
        kind: timeline_reviewer_export::ExportKind,
        path: &Path,
        columns: &[String],
        tagged_only: bool,
        cancel: Option<&'a AtomicBool>,
        progress: Option<&'a mut dyn FnMut(u64)>,
    ) -> Result<timeline_reviewer_export::ExportSummary, timeline_reviewer_export::ExportError>
    {
        self.export_with_total(
            file,
            generation,
            kind,
            path,
            columns,
            tagged_only,
            cancel,
            progress,
            None,
        )
    }

    /// `export`, telling `on_total` how many data rows will be written (collapsed groups
    /// included) before the first one is.
    #[allow(clippy::too_many_arguments)]
    pub fn export_with_total<'a>(
        &self,
        file: FileId,
        generation: u64,
        kind: timeline_reviewer_export::ExportKind,
        path: &Path,
        columns: &[String],
        tagged_only: bool,
        cancel: Option<&'a AtomicBool>,
        progress: Option<&'a mut dyn FnMut(u64)>,
        on_total: Option<&mut dyn FnMut(u64)>,
    ) -> Result<timeline_reviewer_export::ExportSummary, timeline_reviewer_export::ExportError>
    {
        use timeline_reviewer_export::*;
        let doc = self
            .doc(file)
            .map_err(|e| ExportError::Source(e.to_string()))?;
        let snap = self
            .snapshot(&doc, generation)
            .map_err(|e| ExportError::Source(e.to_string()))?;
        let mut src =
            export::ViewRows::new(doc.clone(), snap, columns, tagged_only).with_all_rows();
        if kind == ExportKind::Xlsx {
            src = src.with_group_rows();
        }
        // R-C: the guard runs before the pass and after it. A stopped tab exports nothing, and
        // an export that ends over a changed source is thrown away (the file is removed), so
        // no export holds bytes from a file other than the one that was opened.
        doc.guard()
            .map_err(|e| ExportError::Source(guard_text(e)))?;
        if let Some(f) = on_total {
            f(src.row_count());
        }
        let opts = ExportOptions {
            format: DateTimeFormat::parse(&doc.date_format),
            cancel,
            progress,
            ..ExportOptions::default()
        };
        let summary = match kind {
            ExportKind::Csv => export_csv(&mut src, path, opts),
            ExportKind::Xlsx => export_xlsx(&mut src, path, opts),
        };
        let after = doc.guard();
        match (summary, after) {
            (Ok(s), Ok(())) => Ok(s),
            (_, Err(e)) => {
                let _ = std::fs::remove_file(path);
                Err(ExportError::Source(guard_text(e)))
            }
            (Err(e), Ok(())) => Err(e),
        }
    }

    /// Excel-style popup values of one column with row counts, most frequent first (P11).
    /// `limit` caps the list (the popup shows a capped, searchable list).
    pub fn distinct_values(
        &self,
        file: FileId,
        column: &str,
        limit: usize,
    ) -> Result<Vec<(timeline_reviewer_core::Value, u64)>, IpcError> {
        let doc = self.doc(file)?;
        let column = timeline_reviewer_core::ipc::page_columns::field_name(column);
        let name = doc
            .col_index(column)
            .map(|i| doc.cols[i].name.clone())
            .ok_or_else(|| failed(format!("unknown column {column}")))?;
        let conn = doc.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut v = conn.distinct_counts(file, &name, None).map_err(|e| {
            doc.note_store_error(&e);
            failed(e)
        })?;
        v.truncate(limit);
        Ok(v)
    }

    /// Row count of the file (all rows, no view).
    pub fn row_count(&self, file: FileId) -> Result<u32, IpcError> {
        Ok(self.doc(file)?.rows())
    }

    /// Go to line # (G-16, X10): the view row (the flat index the grid draws) that shows Line
    /// `line`, or `None` when the view does not show it (filtered out, or under a collapsed
    /// group). A linear scan of the view's lines; no query runs. M10 addition (needs the owner's
    /// approval): the frozen API had no way to ask where a Line sits in a sorted view.
    pub fn locate_line(
        &self,
        file: FileId,
        generation: u64,
        line: u32,
    ) -> Result<Option<u64>, IpcError> {
        let doc = self.doc(file)?;
        let snap = self.snapshot(&doc, generation)?;
        let Some(pos) = snap.lines.iter().position(|&l| l == line) else {
            return Ok(None);
        };
        if snap.levels.is_empty() {
            return Ok(Some(pos as u64));
        }
        Ok(snap
            .flat
            .iter()
            .position(|&e| e & view::GROUP_BIT == 0 && e as usize == pos)
            .map(|i| i as u64))
    }

    /// Select next tagged row (T-03, D-9): the view row (the flat index the grid draws) of the first
    /// tagged data row after `after_row` (`None`: from the top), then wrapping to row 0. Group rows
    /// never match. `None` when no row of the view is tagged. The scan walks the view's rows
    /// against the tag bitmap and returns at the first hit, so a tagged row a few rows away costs a
    /// few steps whatever the file's size; the worst case, nothing tagged, is one pass over bits.
    /// Rev 2.7 addition (decision 2026-11-18). A stale generation is `StaleGeneration`.
    pub fn next_tagged(
        &self,
        file: FileId,
        generation: u64,
        after_row: Option<u64>,
    ) -> Result<Option<u64>, IpcError> {
        let doc = self.doc(file)?;
        let snap = self.snapshot(&doc, generation)?;
        let tags = doc.tags.read().unwrap_or_else(|e| e.into_inner());
        let tagged = |row: usize| {
            let e = snap.flat[row];
            if e & view::GROUP_BIT != 0 {
                return false;
            }
            let line = snap.lines[e as usize];
            tags.get((line / 64) as usize)
                .is_some_and(|x| x >> (line % 64) & 1 == 1)
        };
        let n = snap.flat.len();
        let start = after_row
            .map_or(0, |r| (r as usize).saturating_add(1))
            .min(n);
        // From the row after the focus to the end, then from the top through the focus row.
        Ok((start..n)
            .chain(0..start)
            .find(|&r| tagged(r))
            .map(|r| r as u64))
    }

    /// F3 and Shift+F3 in Search mode (S-03): the view row of the next (or previous) row whose
    /// text matches the tab's search, starting beside `from_row` (the first or last row when
    /// `None`) and wrapping. `None` when the view has no highlight search or nothing matches.
    /// The hit set is the cached one the page builder's spans come from, so repeated presses
    /// cost one pass over the view's rows, not a rescan of the file. A stale generation is
    /// `StaleGeneration`.
    pub fn next_match(
        &self,
        file: FileId,
        generation: u64,
        from_row: Option<u64>,
        backward: bool,
    ) -> Result<Option<u64>, IpcError> {
        let doc = self.doc(file)?;
        let snap = self.snapshot(&doc, generation)?;
        let (Some(spec), Some(find)) = (&snap.highlight, &snap.view.find) else {
            return Ok(None);
        };
        if find.mode != timeline_reviewer_core::FindMode::Highlight {
            return Ok(None);
        }
        // A cached set never touches the connection, so F3 does not wait behind a sort-key build or
        // a view build that holds it; only a miss locks it (the typed columns come from the store).
        let bits = match search::cached(&doc, spec) {
            Some(b) => b,
            None => {
                let conn = doc.conn.lock().unwrap_or_else(|e| e.into_inner());
                search::run_spec(&doc, spec, &conn, &|| {
                    doc.generation.load(Ordering::SeqCst) != generation
                })?
            }
        };
        let matches = |row: usize| {
            let e = snap.flat[row];
            e & view::GROUP_BIT == 0 && search::bit(&bits, snap.lines[e as usize])
        };
        let n = snap.flat.len();
        Ok(if backward {
            let end = from_row.map_or(n, |r| (r as usize).min(n));
            (0..end).rev().chain((end..n).rev()).find(|&r| matches(r))
        } else {
            let start = from_row
                .map_or(0, |r| (r as usize).saturating_add(1))
                .min(n);
            (start..n).chain(0..start).find(|&r| matches(r))
        }
        .map(|r| r as u64))
    }

    /// Writes one line to the Messages log and the sink: the shell's own lines ("<title>
    /// ready!", A-15; "Debugging enabled", A-11). M10 addition (needs the owner's approval).
    pub fn log_message(&self, sink: &dyn EventSink, level: MessageLevel, text: String) {
        self.inner.log.emit(sink, level, text, None);
    }

    /// Stops the background sort-key build of every tab, waits for the statement, and returns
    /// once each build is done or cancelled (tests and shutdown).
    pub fn wait_sort_keys(&self, file: FileId, timeout: std::time::Duration) -> bool {
        let Ok(doc) = self.doc(file) else { return true };
        let t0 = std::time::Instant::now();
        while !doc.sk.done.load(Ordering::SeqCst) {
            if t0.elapsed() > timeout {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        true
    }

    fn note_zone_once(&self, sink: &dyn EventSink, file: FileId) {
        let hz = timeline_reviewer_core::wintz::host_zone();
        self.note_host_zone(sink, file, hz.mapped, hz.iana.as_deref());
    }

    /// Emits the unmapped-zone Messages line, once per run. Returns true when it was emitted.
    pub fn note_host_zone(
        &self,
        sink: &dyn EventSink,
        file: FileId,
        mapped: bool,
        iana: Option<&str>,
    ) -> bool {
        if mapped || self.inner.zone_note_sent.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.inner.log.emit(
            sink,
            MessageLevel::Warning,
            zone_unmapped_message(iana),
            Some(file),
        );
        true
    }

    fn spawn_sort_keys(&self, doc: &Arc<Doc>) {
        let d = doc.clone();
        std::thread::Builder::new()
            .name("tlr-sortkeys".into())
            .spawn(move || {
                #[cfg(target_os = "macos")]
                // SAFETY: sets the QoS class of this thread only.
                unsafe {
                    libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
                }
                #[cfg(target_os = "linux")]
                // SAFETY: Linux keeps nice per thread, so who 0 lowers this thread only (C12).
                unsafe {
                    libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                }
                let names: Vec<String> = {
                    let vis = d.visible.read().unwrap_or_else(|e| e.into_inner());
                    d.cols
                        .iter()
                        .zip(vis.iter())
                        .filter(|(c, v)| **v && c.ty == ColumnType::Text)
                        .map(|(c, _)| c.name.clone())
                        .collect()
                };
                for name in names {
                    loop {
                        if d.sk.cancel.load(Ordering::SeqCst) {
                            d.sk.done.store(true, Ordering::SeqCst);
                            return;
                        }
                        while d.sk.pause.load(Ordering::SeqCst)
                            && !d.sk.cancel.load(Ordering::SeqCst)
                        {
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                        let conn = d.conn.lock().unwrap_or_else(|e| e.into_inner());
                        match conn.ensure_sort_key(d.id, &name) {
                            Err(timeline_reviewer_store::StoreError::Interrupted) => continue,
                            Err(e) => {
                                // R-D: a disk fault gets the run-folder line; any other
                                // error is a column the store will not key.
                                d.note_store_error(&e);
                                break;
                            }
                            Ok(_) => break, // built
                        }
                    }
                }
                d.sk.done.store(true, Ordering::SeqCst);
            })
            .ok();
    }
}

/// Why `open_session` did not return a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionFailure {
    /// TLE caught it: "Could not open session {File}: {Message}" is in the Messages log and
    /// nothing changed. The shell shows Messages.
    Caught { message: String },
    /// The NRE escapes `session open`: state was reset (see `open_session`). The shell shows a
    /// modal alert with `message`.
    CrashReport { message: String },
}

/// One Find-across-files result: per-term row counts for a file, or `None` for a skipped one.
/// A skipped file is an Excel file (S-08) unless `stopped` is set: its source changed or
/// failed to read (R-C, R-D), and Messages holds the Error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindResult {
    pub file: FileId,
    pub path: String,
    pub terms: Vec<String>,
    pub hits: Option<Vec<u64>>,
    pub stopped: bool,
}

fn schema_of(doc: &Doc) -> FileSchema {
    let vis = doc.visible.read().unwrap_or_else(|e| e.into_inner());
    let layout = doc.layout.lock().unwrap_or_else(|e| e.into_inner());
    let mut cols: Vec<(u32, ColumnInfo)> = doc
        .cols
        .iter()
        .zip(vis.iter())
        .enumerate()
        .map(|(i, (c, v))| {
            let order = layout
                .columns
                .iter()
                .find(|l| l.field.eq_ignore_ascii_case(&c.name))
                .map_or(10_000 + i as u32, |l| l.index);
            (
                order,
                ColumnInfo {
                    name: c.name.clone(),
                    ty: c.ty,
                    visible: *v,
                },
            )
        })
        .collect();
    cols.sort_by_key(|(o, _)| *o);
    let mut columns: Vec<ColumnInfo> = Vec::new();
    if !doc.is_excel {
        columns.push(ColumnInfo {
            name: "Line".into(),
            ty: ColumnType::UInt64,
            visible: true,
        });
        columns.push(ColumnInfo {
            name: "Tag".into(),
            ty: ColumnType::Bool,
            visible: true,
        });
    }
    columns.extend(cols.into_iter().map(|(_, c)| c));
    FileSchema {
        file_id: doc.id,
        file_type: doc.def.id.0.to_string(),
        columns,
    }
}

impl Engine for EngineImpl {
    fn open_file(&self, path: &str, sink: Arc<dyn EventSink>) -> Result<FileSchema, IpcError> {
        let id = self
            .inner
            .ids
            .allocate()
            .ok_or_else(|| failed("out of file IDs"))?;
        let cancel = Arc::new(AtomicBool::new(false));
        self.inner
            .cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.0, cancel.clone());
        // One load at a time, in open order (O-08, X11).
        let ticket = {
            let mut st = self.inner.load.0.lock().unwrap_or_else(|e| e.into_inner());
            st.queue.enqueue([path]);
            let t = st.next_ticket;
            st.next_ticket += 1;
            t
        };
        let wait_ticket = {
            let mut st = self.inner.load.0.lock().unwrap_or_else(|e| e.into_inner());
            while st.serving != ticket {
                st = self
                    .inner
                    .load
                    .1
                    .wait(st)
                    .unwrap_or_else(|e| e.into_inner());
            }
            st.queue.pop().map(|(_, t, _)| t)
        };
        self.note_zone_once(sink.as_ref(), id);
        let result = load::load(&self.inner, path, &sink, id, &cancel);
        let current = {
            let mut st = self.inner.load.0.lock().unwrap_or_else(|e| e.into_inner());
            let cur = wait_ticket.is_none_or(|t| st.queue.is_current(t));
            st.serving += 1;
            self.inner.load.1.notify_all();
            cur
        };
        self.inner
            .cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id.0);
        let doc = result?;
        if !current {
            self.inner.log.emit(
                sink.as_ref(),
                MessageLevel::Info,
                LoadQueue::stale_message(path),
                Some(id),
            );
            let conn = doc.conn.lock().unwrap_or_else(|e| e.into_inner());
            let _ = conn.drop_file(id);
            return Err(failed("read for the previous session: not opened"));
        }
        let schema = schema_of(&doc);
        self.inner
            .docs
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.0, doc.clone());
        // A tab opened: the session changed (N-06).
        self.set_session_dirty(true);
        self.spawn_sort_keys(&doc);
        pages::start_aggregate_build(&doc, self.aggregate_failure_logger(&doc));
        Ok(schema)
    }

    fn close_file(&self, file: FileId) -> Result<(), IpcError> {
        if let Some(c) = self
            .inner
            .cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&file.0)
        {
            c.store(true, Ordering::SeqCst);
        }
        let doc = self
            .inner
            .docs
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&file.0)
            .ok_or(IpcError::UnknownFile)?;
        // A tab closed: the session changed (N-06).
        self.set_session_dirty(true);
        doc.sk.cancel.store(true, Ordering::SeqCst);
        doc.interrupt.interrupt();
        doc.generation.fetch_add(1, Ordering::SeqCst);
        let conn = doc.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.drop_file(file).map_err(failed)
    }

    fn cancel_ingest(&self, file: FileId) -> Result<(), IpcError> {
        if let Some(c) = self
            .inner
            .cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&file.0)
        {
            c.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    fn set_view_state(&self, file: FileId, view: ViewState) -> Result<ViewReady, IpcError> {
        let doc = self.doc(file)?;
        let view = view::resolve_view(&doc, view)?;
        #[cfg(test)]
        self.inner.hook(Stage::PreBegin, 0);
        let (generation, _build) = view::begin(&doc);
        // Read after `begin`: an expand installed before this build took its generation is
        // in `prev` (its flags carry over), and one that starts later sees the build in flight
        // and fails. Read before `begin`, an expand installed in the gap was lost.
        let prev = doc
            .snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let snap = view::build(&self.inner, &doc, generation, view, prev.as_deref())?;
        #[cfg(test)]
        self.inner.hook(Stage::PreInstall, generation);
        self.install(&doc, snap, None)
    }

    fn fetch_page(&self, req: FetchPageRequest) -> Result<Vec<u8>, IpcError> {
        let doc = self.doc(req.file_id)?;
        let snap = self.snapshot(&doc, req.generation)?;
        pages::build_page(&doc, &snap, &req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_settings_floor_is_512() {
        assert_eq!(AppSettings::parse("{}").store_memory_limit_mib, 1024);
        assert_eq!(
            AppSettings::parse(r#"{"storeMemoryLimitMiB": 100}"#).store_memory_limit_mib,
            512
        );
        assert_eq!(
            AppSettings::parse(r#"{"storeMemoryLimitMiB": 4096}"#).store_memory_limit_mib,
            4096
        );
        assert_eq!(AppSettings::parse("not json").store_memory_limit_mib, 1024);
        let s = AppSettings {
            store_memory_limit_mib: 2048,
        };
        assert_eq!(AppSettings::parse(&s.to_json()), s);
    }

    #[test]
    fn app_settings_invalid_values_clamp() {
        let n = |j: &str| AppSettings::parse(j).store_memory_limit_mib;
        assert_eq!(
            n(r#"{"storeMemoryLimitMiB": -5}"#),
            512,
            "negative is below the floor"
        );
        assert_eq!(n(r#"{"storeMemoryLimitMiB": -1.5}"#), 512);
        assert_eq!(n(r#"{"storeMemoryLimitMiB": 100.9}"#), 512);
        assert_eq!(
            n(r#"{"storeMemoryLimitMiB": 2048.9}"#),
            2048,
            "a fraction is floored"
        );
        assert_eq!(n(r#"{"storeMemoryLimitMiB": 1e3}"#), 1000);
        assert_eq!(
            n(r#"{"storeMemoryLimitMiB": "4096"}"#),
            1024,
            "not a number: default"
        );
        assert_eq!(n(r#"{"storeMemoryLimitMiB": null}"#), 1024);
        assert_eq!(n(r#"{"storeMemoryLimitMiB": true}"#), 1024);
        assert_eq!(n(r#"{"storeMemoryLimitMiB": 1e30}"#), u64::MAX);
    }

    // ---- generation races (review follow-up 4), ordered with the cfg(test) build hook ----

    #[derive(Default)]
    struct Events(Mutex<Vec<StreamEvent>>);

    impl EventSink for Events {
        fn emit(&self, event: StreamEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    impl Events {
        fn ready_generations(&self) -> Vec<u64> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .filter_map(|e| match e {
                    StreamEvent::ViewReady { ready, .. } => Some(ready.generation),
                    _ => None,
                })
                .collect()
        }
    }

    fn grouped(sort_desc: bool) -> ViewState {
        use timeline_reviewer_core::{SortDirection, SortSpec};
        ViewState {
            groups: vec![timeline_reviewer_core::GroupSpec("K".into())],
            sort: if sort_desc {
                vec![SortSpec {
                    field: "V".into(),
                    direction: SortDirection::Descending,
                }]
            } else {
                Vec::new()
            },
            ..ViewState::default()
        }
    }

    fn open_grouped() -> (tempfile::TempDir, EngineImpl, FileId, Arc<Events>) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::new(dir.path().join("cache"), dir.path().join("data"));
        cfg.page_threads = Some(2);
        let e = EngineImpl::new(cfg).unwrap();
        let p = dir.path().join("g.csv");
        std::fs::write(&p, b"K,V\r\na,1\r\nb,2\r\na,3\r\nb,4\r\nc,5\r\n").unwrap();
        let ev = Arc::new(Events::default());
        let id = e
            .open_file(p.to_str().unwrap(), ev.clone())
            .unwrap()
            .file_id;
        (dir, e, id, ev)
    }

    /// Holds the build that takes `generation` at `stage` until the returned sender fires;
    /// the receiver says when it has arrived.
    fn hold(
        e: &EngineImpl,
        at: Stage,
        generation: u64,
    ) -> (std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>) {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let (entered_tx, go_rx) = (Mutex::new(entered_tx), Mutex::new(go_rx));
        *e.inner.build_hook.lock().unwrap() = Some(Arc::new(move |stage, g| {
            if stage == at && g == generation {
                entered_tx.lock().unwrap().send(()).unwrap();
                go_rx.lock().unwrap().recv().unwrap();
            }
        }));
        (go_tx, entered_rx)
    }

    fn sort_by(field: &str, desc: bool) -> ViewState {
        use timeline_reviewer_core::{SortDirection, SortSpec};
        ViewState {
            sort: vec![SortSpec {
                field: field.into(),
                direction: if desc {
                    SortDirection::Descending
                } else {
                    SortDirection::Ascending
                },
            }],
            ..ViewState::default()
        }
    }

    fn lines_of(e: &EngineImpl, id: FileId, generation: u64) -> Vec<u32> {
        let doc = e.doc(id).unwrap();
        e.snapshot(&doc, generation).unwrap().lines.to_vec()
    }

    #[test]
    fn sort_accepts_line_and_tag_by_name_and_by_page_column() {
        use timeline_reviewer_core::ipc::page_columns as pc;
        let (_dir, e, id, _ev) = open_grouped();
        for field in ["Line", "line", pc::LINE] {
            let r = e.set_view_state(id, sort_by(field, true)).unwrap();
            assert_eq!(lines_of(&e, id, r.generation), [5, 4, 3, 2, 1], "{field}");
        }
        e.set_tags(id, &[2, 5], true).unwrap();
        for field in ["Tag", pc::TAG] {
            let r = e.set_view_state(id, sort_by(field, true)).unwrap();
            // Tagged rows first, then by Line.
            assert_eq!(lines_of(&e, id, r.generation), [2, 5, 1, 3, 4], "{field}");
        }
    }

    /// tle-kbu.65.5: F3 on a cached hit set does not take the connection, so a sort-key or view build
    /// holding it cannot stall next-match.
    #[test]
    fn next_match_on_a_cached_set_does_not_wait_for_the_connection() {
        use timeline_reviewer_core::{FindCondition, FindMode, FindParser, FindQuery};
        let (_dir, e, id, _ev) = open_grouped();
        let r = e
            .set_view_state(
                id,
                ViewState {
                    find: Some(FindQuery {
                        text: "a".into(),
                        mode: FindMode::Highlight,
                        condition: FindCondition::Contains,
                        parser: FindParser::Exact,
                    }),
                    ..ViewState::default()
                },
            )
            .unwrap();
        // The first press fills the cache (it may lock the connection).
        let first = e.next_match(id, r.generation, None, false).unwrap();
        assert!(first.is_some());
        let doc = e.doc(id).unwrap();
        let _held = doc.conn.lock().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let e2 = e.clone();
        let g = r.generation;
        std::thread::spawn(move || {
            let _ = tx.send(e2.next_match(id, g, None, false));
        });
        let second = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("next_match waited for the connection although the set was cached");
        assert_eq!(second.unwrap(), first);
    }

    #[test]
    fn an_unknown_sort_or_group_column_is_an_error_not_a_no_op() {
        let (_dir, e, id, _ev) = open_grouped();
        let err = e.set_view_state(id, sort_by("Nope", false)).unwrap_err();
        assert!(
            matches!(&err, IpcError::Failed { message } if message.contains("unknown sort column")),
            "{err:?}"
        );
        let mut v = grouped(false);
        v.groups = vec![timeline_reviewer_core::GroupSpec("Nope".into())];
        let err = e.set_view_state(id, v).unwrap_err();
        assert!(
            matches!(&err, IpcError::Failed { message } if message.contains("unknown group column")),
            "{err:?}"
        );
        let mut v = grouped(false);
        v.groups = vec![timeline_reviewer_core::GroupSpec("__line".into())];
        assert!(e.set_view_state(id, v).is_err(), "Line has no group levels");
    }

    #[test]
    fn a_filter_on_the_page_column_names_reaches_line_and_tag() {
        use timeline_reviewer_core::{CompareOp, FilterNode, Value};
        let (_dir, e, id, _ev) = open_grouped();
        let v = ViewState {
            filter: Some(FilterNode::Compare {
                cmp: CompareOp::Gt,
                left: Box::new(FilterNode::Column {
                    name: "__line".into(),
                }),
                right: Box::new(FilterNode::Literal {
                    value: Value::Int64(3),
                }),
            }),
            ..ViewState::default()
        };
        let r = e.set_view_state(id, v).unwrap();
        assert_eq!(lines_of(&e, id, r.generation), [4, 5]);
    }

    #[test]
    fn expand_during_an_in_flight_view_change_does_not_kill_the_build() {
        let (_dir, e, id, ev) = open_grouped();
        let r1 = e.set_view_state(id, grouped(false)).unwrap();
        let target = r1.generation + 1;
        let (go, entered) = hold(&e, Stage::BuildStart, target);
        let e2 = e.clone();
        let build = std::thread::spawn(move || e2.set_view_state(id, grouped(true)));
        entered.recv().unwrap();
        // The grid still shows generation r1; its expand targets a view being replaced. It
        // must not take a generation (that made the build stale and left the old view up).
        assert_eq!(
            e.set_group_expanded(id, r1.generation, 0, true),
            Err(IpcError::StaleGeneration)
        );
        go.send(()).unwrap();
        let r2 = build.join().unwrap().unwrap();
        assert_eq!(r2.generation, target);
        let doc = e.doc(id).unwrap();
        let installed = doc.snapshot.read().unwrap().clone().unwrap();
        assert_eq!(installed.generation, target);
        assert_eq!(installed.view, grouped(true), "the new view is installed");
        // Expand/collapse then works on the latest view.
        let r3 = e.set_group_expanded(id, r2.generation, 0, true).unwrap();
        assert!(r3.generation > r2.generation);
        assert_eq!(r3.row_count, 3 + 2);
        assert_eq!(
            ev.ready_generations(),
            [r1.generation, target, r3.generation]
        );
    }

    #[test]
    fn an_older_build_that_finishes_last_is_not_installed() {
        let (_dir, e, id, ev) = open_grouped();
        let first = e.doc(id).unwrap().generation.load(Ordering::SeqCst) + 1;
        let (go, entered) = hold(&e, Stage::PreInstall, first);
        let e2 = e.clone();
        let older = std::thread::spawn(move || e2.set_view_state(id, grouped(false)));
        entered.recv().unwrap(); // built, not installed
        let newer = e.set_view_state(id, grouped(true)).unwrap();
        assert_eq!(newer.generation, first + 1);
        go.send(()).unwrap();
        assert_eq!(older.join().unwrap(), Err(IpcError::StaleGeneration));
        let doc = e.doc(id).unwrap();
        let installed = doc.snapshot.read().unwrap().clone().unwrap();
        assert_eq!(
            installed.generation, newer.generation,
            "the UI's view is the engine's"
        );
        assert!(e.snapshot(&doc, newer.generation).is_ok());
        assert_eq!(
            ev.ready_generations(),
            [newer.generation],
            "no event out of order"
        );
    }

    #[test]
    fn a_full_build_installed_between_snapshot_and_reexpand_makes_the_expand_stale() {
        let (_dir, e, id, ev) = open_grouped();
        let r1 = e.set_view_state(id, grouped(false)).unwrap();
        let (go, entered) = hold(&e, Stage::PreExpand, r1.generation);
        let e2 = e.clone();
        let expand = std::thread::spawn(move || e2.set_group_expanded(id, r1.generation, 0, true));
        entered.recv().unwrap(); // snapshot taken, reexpand not yet
        let r2 = e.set_view_state(id, grouped(true)).unwrap();
        go.send(()).unwrap();
        // The expand's flags belong to the view r1 showed; `install`'s base clause drops it.
        assert_eq!(expand.join().unwrap(), Err(IpcError::StaleGeneration));
        let doc = e.doc(id).unwrap();
        let installed = doc.snapshot.read().unwrap().clone().unwrap();
        assert_eq!(installed.generation, r2.generation);
        assert_eq!(installed.view, grouped(true));
        assert_eq!(ev.ready_generations(), [r1.generation, r2.generation]);
    }

    #[test]
    fn an_expand_installed_before_a_build_takes_its_generation_carries_into_it() {
        let (_dir, e, id, _ev) = open_grouped();
        let r1 = e.set_view_state(id, grouped(false)).unwrap();
        assert_eq!(r1.row_count, 3);
        let (go, entered) = hold(&e, Stage::PreBegin, 0);
        let e2 = e.clone();
        let build = std::thread::spawn(move || e2.set_view_state(id, grouped(false)));
        entered.recv().unwrap(); // the build has not taken a generation yet
        let r2 = e.set_group_expanded(id, r1.generation, 0, true).unwrap();
        assert_eq!(r2.row_count, 3 + 2);
        go.send(()).unwrap();
        // The build read `prev` after `begin`, so it sees the expand and keeps its flags.
        let r3 = build.join().unwrap().unwrap();
        assert!(r3.generation > r2.generation);
        assert_eq!(r3.row_count, 3 + 2, "the expand is not lost");
    }

    fn temp_tables(doc: &Doc) -> Vec<String> {
        let conn = doc.conn.lock().unwrap();
        let mut t: Vec<String> = conn
            .query_rows(
                "SELECT table_name FROM duckdb_tables() WHERE temporary",
                &[ColumnType::Text],
            )
            .unwrap()
            .into_iter()
            .map(|r| format!("{:?}", r[0]))
            .collect();
        t.sort();
        t
    }

    #[test]
    fn a_build_that_goes_stale_after_its_hit_tables_leaves_none_behind() {
        use timeline_reviewer_core::{FindCondition, FindMode, FindParser, FindQuery};
        let (_dir, e, id, _ev) = open_grouped();
        let doc = e.doc(id).unwrap();
        let with_find = ViewState {
            find: Some(FindQuery {
                text: "a".into(),
                mode: FindMode::Filter,
                condition: FindCondition::Contains,
                parser: FindParser::Mixed,
            }),
            ..grouped(false)
        };
        let before = temp_tables(&doc);
        for _ in 0..5 {
            let target = doc.generation.load(Ordering::SeqCst) + 1;
            let (go, entered) = hold(&e, Stage::HitsBuilt, target);
            let (e1, v) = (e.clone(), with_find.clone());
            let stale = std::thread::spawn(move || e1.set_view_state(id, v));
            entered.recv().unwrap(); // the hit table is filled
            let e2 = e.clone();
            let newer = std::thread::spawn(move || e2.set_view_state(id, grouped(false)));
            while doc.generation.load(Ordering::SeqCst) <= target {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            go.send(()).unwrap();
            assert_eq!(stale.join().unwrap(), Err(IpcError::StaleGeneration));
            newer.join().unwrap().unwrap();
            assert_eq!(temp_tables(&doc), before, "no leftover hit table");
        }
    }

    #[test]
    fn a_second_expand_from_the_same_generation_is_stale() {
        let (_dir, e, id, _ev) = open_grouped();
        let r = e.set_view_state(id, grouped(false)).unwrap();
        e.set_group_expanded(id, r.generation, 0, true).unwrap();
        assert_eq!(
            e.set_group_expanded(id, r.generation, 1, true),
            Err(IpcError::StaleGeneration)
        );
    }

    #[test]
    fn load_failure_names_the_users_path_and_logs_the_line() {
        let (_dir, e, id, _ev) = open_grouped();
        let sink = Events::default();
        let err = load::report_load_failure(
            &e.inner,
            &sink,
            id,
            "/Users/me/evidence/a.csv",
            "Could not find file '/Users/me/evidence/a.csv'.".into(),
        );
        let IpcError::Failed { message } = err else {
            panic!("expected Failed")
        };
        assert!(message.contains("/Users/me/evidence/a.csv"), "{message}");
        let want = timeline_reviewer_core::serilog::render_for_sink(
            "Error loading file {FileName}: {Msg}",
            &[
                "/Users/me/evidence/a.csv".into(),
                "Could not find file '/Users/me/evidence/a.csv'.".into(),
            ],
        );
        assert_eq!(message, want);
        let logged = e.messages();
        let last = logged.last().unwrap();
        assert_eq!(
            (last.level, last.text.as_str()),
            (MessageLevel::Error, want.as_str())
        );
    }

    #[test]
    fn unmapped_zone_message_names_the_zone() {
        assert_eq!(
            zone_unmapped_message(Some("Mars/Olympus")),
            "Time zone \"Mars/Olympus\" has no Windows equivalent: local times use UTC"
        );
    }

    fn duplicate_rule() -> timeline_reviewer_core::FormatRule {
        timeline_reviewer_core::FormatRule {
            name: "Dup".into(),
            column: "K".into(),
            column_apply_to: None,
            apply_to_row: true,
            enabled: true,
            kind: timeline_reviewer_core::FORMAT_RULE_KIND_DUPLICATE.into(),
            expression: None,
            appearance: timeline_reviewer_core::Appearance::default(),
            global_copy: false,
        }
    }

    /// The Duplicate/Unique set build yields to a view build that wants the connection (the key
    /// build's pause flag) instead of re-locking at once after being interrupted.
    #[test]
    fn the_aggregate_build_waits_while_a_view_build_has_the_pause_flag() {
        let (_dir, e, id, _ev) = open_grouped();
        let doc = e.doc(id).unwrap();
        doc.sk.pause.store(true, Ordering::SeqCst);
        pages::install_rules(&doc, &[duplicate_rule()], Arc::new(|_| {}));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(
            !pages::aggregates_ready(&doc),
            "the set build must not run while a view build holds the pause"
        );
        doc.sk.pause.store(false, Ordering::SeqCst);
        assert!(e.wait_aggregates(id, std::time::Duration::from_secs(30)));
    }

    /// A build that is waiting when the file closes ends without building and without telling
    /// Messages anything.
    #[test]
    fn a_set_build_waiting_when_the_file_closes_ends_silently() {
        let (_dir, e, id, _ev) = open_grouped();
        let doc = e.doc(id).unwrap();
        let errors = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = errors.clone();
        doc.sk.pause.store(true, Ordering::SeqCst);
        pages::install_rules(
            &doc,
            &[duplicate_rule()],
            Arc::new(move |_| {
                seen.fetch_add(1, Ordering::SeqCst);
            }),
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
        doc.sk.cancel.store(true, Ordering::SeqCst);
        assert!(e.wait_aggregates(id, std::time::Duration::from_secs(30)));
        assert_eq!(errors.load(Ordering::SeqCst), 0);
        assert!(doc.agg_sets.lock().unwrap().is_empty(), "nothing was built");
    }

    // ---- tle-ry9.19: the source-state guard and R-A (amendment 12.7 R-A, R-C, R-D) ----

    /// An engine whose tabs read their originals in place: no clone, no copy.
    fn in_place_engine() -> (tempfile::TempDir, EngineImpl) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::new(dir.path().join("cache"), dir.path().join("data"));
        cfg.page_threads = Some(2);
        cfg.snapshot = false;
        let e = EngineImpl::new(cfg).unwrap();
        (dir, e)
    }

    fn rows_csv(n: usize) -> Vec<u8> {
        let mut v = b"id,name\n".to_vec();
        for i in 1..=n {
            v.extend_from_slice(format!("{i},orig-{i}\n").as_bytes());
        }
        v
    }

    /// Error-level Messages lines that contain `needle`.
    fn errors_with(e: &EngineImpl, needle: &str) -> usize {
        e.messages()
            .iter()
            .filter(|m| m.level == MessageLevel::Error && m.text.contains(needle))
            .count()
    }

    #[test]
    fn a_change_during_the_load_fails_the_load_with_the_rc_text() {
        let (dir, e) = in_place_engine();
        let p = dir.path().join("live.csv");
        std::fs::write(&p, rows_csv(50)).unwrap();
        let grow = p.clone();
        // The file grows after the scan read it and before the guard that follows the scan.
        *e.inner.after_scan_hook.lock().unwrap() = Some(Arc::new(move || {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&grow)
                .unwrap();
            f.write_all(b"51,appended\n").unwrap();
        }));
        let r = e.open_file(p.to_str().unwrap(), Arc::new(Events::default()));
        let want = model::changed_text("live.csv");
        assert_eq!(
            r.err(),
            Some(IpcError::Failed {
                message: want.clone()
            })
        );
        assert!(e.inner.docs.read().unwrap().is_empty(), "no tab was opened");
        assert_eq!(
            errors_with(&e, &want),
            1,
            "one Messages Error: {:?}",
            e.messages()
        );
        assert_eq!(
            e.messages()
                .iter()
                .filter(|m| m.level == MessageLevel::Error)
                .count(),
            1
        );
    }

    #[test]
    fn a_failed_read_stops_the_tab_as_lost_with_one_error_and_no_blank_row() {
        let (dir, e) = in_place_engine();
        let p = dir.path().join("pulled.csv");
        std::fs::write(&p, rows_csv(200)).unwrap();
        let id = e
            .open_file(p.to_str().unwrap(), Arc::new(Events::default()))
            .unwrap()
            .file_id;
        let doc = e.doc(id).unwrap();
        assert_eq!(doc.source_state(), model::SourceState::Ok);
        assert!(doc.record(5).is_some());
        // The medium stops answering: a read inside the open-time length comes back short.
        // (Read the record before the guard sees the new size.) A cached block would serve its
        // open-time bytes until the guard runs, so the cache is cleared first: this test is
        // about the uncached read failing.
        doc.opened.backing.clear_cache();
        let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.set_len(10).unwrap();
        assert!(doc.record(150).is_none());
        assert_eq!(doc.source_state(), model::SourceState::Lost);
        assert_eq!(errors_with(&e, "could not be read from disk"), 1);
        // Every later read is refused, and says nothing more.
        assert!(doc.record(3).is_none());
        assert!(doc.materialize(3).is_none());
        assert_eq!(errors_with(&e, "could not be read from disk"), 1);
        let Err(IpcError::Failed { message }) = doc.guard() else {
            panic!("a Lost tab fails its guard")
        };
        assert!(
            message.contains("'pulled.csv' could not be read from disk"),
            "{message}"
        );
        assert!(
            message.contains("Close the tab and open the file again."),
            "{message}"
        );
        // A page is an error, never a page of blank rows.
        let ready = e.set_view_state(id, ViewState::default()).unwrap();
        let page = e.fetch_page(FetchPageRequest {
            file_id: id,
            generation: ready.generation,
            start: 0,
            count: 10,
            columns: vec!["name".into()],
        });
        assert_eq!(page, Err(IpcError::Failed { message }));
        assert_eq!(
            e.messages()
                .iter()
                .filter(|m| m.level == MessageLevel::Error)
                .count(),
            1,
            "one Error for the whole stop"
        );
    }

    #[test]
    fn a_store_io_error_gets_one_error_that_names_the_run_folder() {
        let (dir, e, id, _ev) = open_grouped();
        let doc = e.doc(id).unwrap();
        // A query error that is not the disk's says nothing here.
        doc.note_store_error(&timeline_reviewer_store::StoreError::Interrupted);
        assert_eq!(errors_with(&e, "store"), 0);
        let io =
            || timeline_reviewer_store::StoreError::Io(std::io::Error::other("input/output error"));
        doc.note_store_error(&io());
        doc.note_store_error(&io());
        let run = dir.path().join("cache");
        let want = model::store_io_text(&run, "io: input/output error");
        assert_eq!(errors_with(&e, &want), 1, "{:?}", e.messages());
        assert!(want.contains(&run.display().to_string()));
    }

    #[test]
    fn the_cache_is_mapped_only_when_its_folder_is_local() {
        let (dir, e, id, _ev) = open_grouped();
        assert_eq!(
            e.inner.map_cache_files,
            timeline_reviewer_ingest::volume::is_local(&dir.path().join("cache"))
        );
        let doc = e.doc(id).unwrap();
        if doc.opened.snapshot != timeline_reviewer_ingest::Snapshot::InPlace {
            assert_eq!(doc.opened.backing.is_mapped(), e.inner.map_cache_files);
        }
    }

    #[test]
    fn the_null_row_line_counts_the_rows() {
        assert_eq!(
            load::null_rows_text("/x/a.csv", 1),
            "1 row of 'a.csv' could not be converted when the file loaded, and shows empty."
        );
        assert_eq!(
            load::null_rows_text("/x/a.csv", 3),
            "3 rows of 'a.csv' could not be converted when the file loaded, and show empty."
        );
    }

    // ---- tle-ry9.35: a change inside a pass, between its before-guard and its after-guard ----

    /// Runs `f` once, in the first source read of the next pass (`model::TestHooks::record`).
    fn arm(e: &EngineImpl, f: impl Fn() + Send + Sync + 'static) {
        *e.inner.test_hooks.record.lock().unwrap() = Some(Arc::new(f));
    }

    /// True while the armed hook has not run: the pass never reached a source read.
    fn still_armed(e: &EngineImpl) -> bool {
        e.inner.test_hooks.record.lock().unwrap().is_some()
    }

    /// The file grows by a row, so its size moves and the guard sees it.
    fn grow(p: &Path) -> impl Fn() + Send + Sync + 'static {
        let p = p.to_path_buf();
        move || {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
            f.write_all(b"999,appended\n").unwrap();
        }
    }

    /// An in-place tab on `n` rows, with its default view ready.
    fn mid_pass_tab(n: usize, name: &str) -> (tempfile::TempDir, EngineImpl, FileId, u64, PathBuf) {
        let (dir, e) = in_place_engine();
        let p = dir.path().join(name);
        std::fs::write(&p, rows_csv(n)).unwrap();
        let id = e
            .open_file(p.to_str().unwrap(), Arc::new(Events::default()))
            .unwrap()
            .file_id;
        let ready = e.set_view_state(id, ViewState::default()).unwrap();
        (dir, e, id, ready.generation, p)
    }

    #[test]
    fn a_change_in_the_middle_of_a_page_build_shows_no_row() {
        let (_dir, e, id, generation, p) = mid_pass_tab(200, "mid-page.csv");
        arm(&e, grow(&p));
        let r = e.fetch_page(FetchPageRequest {
            file_id: id,
            generation,
            start: 0,
            count: 50,
            columns: vec!["name".into()],
        });
        assert!(!still_armed(&e), "the build read source bytes");
        let want = model::changed_text("mid-page.csv");
        assert_eq!(
            r,
            Err(IpcError::Failed {
                message: want.clone()
            })
        );
        assert_eq!(errors_with(&e, &want), 1, "{:?}", e.messages());
    }

    #[test]
    fn a_change_in_the_middle_of_a_search_drops_the_result() {
        let (_dir, e, id, _generation, p) = mid_pass_tab(200, "mid-search.csv");
        arm(&e, grow(&p));
        let find = ViewState {
            find: Some(timeline_reviewer_core::FindQuery {
                text: "orig-1".into(),
                mode: timeline_reviewer_core::FindMode::Filter,
                condition: timeline_reviewer_core::FindCondition::Contains,
                parser: timeline_reviewer_core::FindParser::Exact,
            }),
            ..ViewState::default()
        };
        let r = e.set_view_state(id, find);
        assert!(!still_armed(&e), "the search read source bytes");
        let want = model::changed_text("mid-search.csv");
        assert_eq!(
            r.err(),
            Some(IpcError::Failed {
                message: want.clone()
            })
        );
        assert_eq!(errors_with(&e, &want), 1, "{:?}", e.messages());
    }

    #[test]
    fn a_change_in_the_middle_of_find_across_files_names_the_tab_as_stopped() {
        let (_dir, e, _id, _generation, p) = mid_pass_tab(200, "mid-find.csv");
        arm(&e, grow(&p));
        let r = e.find_across_files(&["orig-1".into()]);
        assert!(!still_armed(&e), "the pass read source bytes");
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].hits, None, "no count from a changed source");
        assert!(r[0].stopped, "a stopped tab is not an Excel file");
        // Asked again, the stopped tab is still reported as stopped, with no new Error.
        let again = e.find_across_files(&["orig-1".into()]);
        assert!(again[0].stopped);
        assert_eq!(errors_with(&e, "changed on disk"), 1);
    }

    #[test]
    fn a_change_in_the_middle_of_an_export_fails_it_and_leaves_no_file() {
        let (dir, e, id, generation, p) = mid_pass_tab(200, "mid-export.csv");
        arm(&e, grow(&p));
        let out = dir.path().join("out.csv");
        let r = e.export(
            id,
            generation,
            timeline_reviewer_export::ExportKind::Csv,
            &out,
            &["name".to_string()],
            false,
            None,
            None,
        );
        assert!(!still_armed(&e), "the export read source bytes");
        let want = model::changed_text("mid-export.csv");
        assert!(
            matches!(&r, Err(timeline_reviewer_export::ExportError::Source(m)) if m == &want),
            "{r:?}"
        );
        assert!(!out.exists(), "the stopped export left no file");
        assert_eq!(errors_with(&e, &want), 1, "{:?}", e.messages());
    }

    #[test]
    fn a_change_during_the_row_pass_of_a_load_gives_one_stop_error_and_no_conversion_line() {
        let (dir, e) = in_place_engine();
        let p = dir.path().join("mid-load.csv");
        std::fs::write(&p, rows_csv(200)).unwrap();
        let cut = p.clone();
        // The first source read of the row pass finds the file cut short: the read fails, and
        // so does every record after it, which the pass counts as bad.
        arm(&e, move || {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&cut)
                .unwrap()
                .set_len(10)
                .unwrap();
        });
        let r = e.open_file(p.to_str().unwrap(), Arc::new(Events::default()));
        assert!(!still_armed(&e), "the row pass read source bytes");
        assert!(matches!(r, Err(IpcError::Failed { .. })), "{r:?}");
        assert!(e.inner.docs.read().unwrap().is_empty(), "no tab was opened");
        let errors: Vec<String> = e
            .messages()
            .into_iter()
            .filter(|m| m.level == MessageLevel::Error)
            .map(|m| m.text)
            .collect();
        assert_eq!(errors.len(), 1, "one stop Error, no more: {errors:?}");
        assert!(
            !errors[0].contains("could not be converted"),
            "the stop is the cause, not a conversion fault: {errors:?}"
        );
    }

    #[test]
    fn a_record_that_will_not_convert_loads_as_an_empty_row_with_one_counted_error() {
        let (dir, e) = in_place_engine();
        let p = dir.path().join("badrows.csv");
        std::fs::write(&p, rows_csv(200)).unwrap();
        // No shipped loader fails a record its scan accepted (the scan converts each one), so
        // the fault is injected at `Doc::materialize`; the load path around it is real.
        *e.inner.test_hooks.bad_lines.lock().unwrap() = vec![3, 7];
        let r = e.open_file(p.to_str().unwrap(), Arc::new(Events::default()));
        *e.inner.test_hooks.bad_lines.lock().unwrap() = Vec::new();
        let id = r
            .expect("a conversion fault does not fail the load")
            .file_id;
        assert_eq!(
            e.row_count(id).unwrap(),
            200,
            "the bad rows are stored empty"
        );
        let want = load::null_rows_text(p.to_str().unwrap(), 2);
        assert!(want.starts_with("2 rows of 'badrows.csv' could not be converted"));
        assert_eq!(errors_with(&e, &want), 1, "{:?}", e.messages());
        assert_eq!(
            e.messages()
                .iter()
                .filter(|m| m.level == MessageLevel::Error)
                .count(),
            1
        );
        assert_eq!(e.doc(id).unwrap().source_state(), model::SourceState::Ok);
    }
}
