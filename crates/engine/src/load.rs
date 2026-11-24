//! The load pipeline (checklist item 3): ingest `open` (clonefile snapshot, D-26) ->
//! filetypes match and loader on the ingest-transcoded UTF-8 source -> ONE store appender per
//! file, in line order. Messages go through `core::serilog` text and out as `Log` events.

use crate::Inner;
use crate::messages::{FtBuffer, is_bad_data};
use crate::model::*;
use crate::pages::compile_rules;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Instant;
use timeline_reviewer_core::engine::EventSink;
use timeline_reviewer_core::ipc::{IpcError, StreamEvent};
use timeline_reviewer_core::serilog;
use timeline_reviewer_core::{FileId, Message, MessageLevel, RecordIndex};
use timeline_reviewer_export::DateTimeFormat;
use timeline_reviewer_filetypes::generic::GenericLoader;
use timeline_reviewer_filetypes::loader::RecordLoader;
use timeline_reviewer_filetypes::model::{FileTypeDef, HandParsedId, LoaderKind};
use timeline_reviewer_filetypes::{loader_for_input, matcher};
use timeline_reviewer_ingest::encoding::Encoding;
use timeline_reviewer_ingest::{
    DelimiterMode, IngestError, OpenOptions, Snapshot, SourceHandle, loading_message, open_handle,
};
use timeline_reviewer_layouts::{LayoutSource, resolve_layout};
use timeline_reviewer_store::{BatchBuilder, ColumnDef, StoreError, safe_column_names};

/// Rows per Arrow batch (SPEC 3.2).
pub const BATCH_ROWS: u32 = 65_536;

fn failed(m: impl Into<String>) -> IpcError {
    IpcError::Failed { message: m.into() }
}

/// Sigcheck types read Windows-1252 when there is no BOM; the header is ASCII, so the raw
/// first line is enough to tell. It is read from the held descriptor the open will use, never
/// from the path (amendment 12.7 R-B).
fn default_encoding_for(source: &SourceHandle) -> Encoding {
    let bytes = source.first_line_bytes(8192).unwrap_or_default();
    let first = String::from_utf8_lossy(&bytes);
    match matcher::builtin()
        .match_first_line(first.trim_start_matches('\u{feff}'))
        .loader
    {
        LoaderKind::HandParsed(HandParsedId::Sigcheck | HandParsedId::SigcheckTroy) => {
            Encoding::Windows1252
        }
        _ => Encoding::Utf8,
    }
}

struct Throttle(Mutex<Instant>);

impl Throttle {
    fn new() -> Self {
        Self(Mutex::new(
            Instant::now() - std::time::Duration::from_secs(1),
        ))
    }

    /// True at most every 100 ms (progress is at most 10 Hz).
    fn due(&self) -> bool {
        let mut t = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if t.elapsed().as_millis() >= 100 {
            *t = Instant::now();
            true
        } else {
            false
        }
    }
}

pub(crate) fn load(
    inner: &Arc<Inner>,
    path: &str,
    sink: &Arc<dyn EventSink>,
    id: FileId,
    cancel: &AtomicBool,
) -> Result<Arc<Doc>, IpcError> {
    let p = Path::new(path);
    let t0 = Instant::now();
    let trace = |phase: &str| {
        if std::env::var_os("TLR_LOAD_TRACE").is_some() {
            eprintln!(
                "load {:>8.0} ms  {phase}",
                t0.elapsed().as_secs_f64() * 1000.0
            );
        }
    };
    let throttle = Throttle::new();
    let buffered: Mutex<Vec<Message>> = Mutex::new(Vec::new());
    let progress = |done: u64, total: u64| {
        if throttle.due() {
            sink.emit(StreamEvent::IngestProgress {
                file_id: id,
                rows: 0,
                bytes_done: done,
                bytes_total: total,
            });
        }
    };
    let on_msg = |m: Message| buffered.lock().unwrap_or_else(|e| e.into_inner()).push(m);
    let flush = |generic: bool| {
        let mut b = buffered.lock().unwrap_or_else(|e| e.into_inner());
        for m in b.drain(..) {
            if !generic && is_bad_data(&m) {
                continue; // only Generic CSV logs per-field bad data
            }
            inner.log.emit(sink.as_ref(), m.level, m.text, Some(id));
        }
    };
    // The one open of the source (amendment 12.7 R-B). The encoding sniff, `open`, the
    // first-line read, the loader's header read, and the loader's scan below all use this
    // descriptor (or one `open` holds on the file it indexed). Nothing reopens `path`.
    let handle = match SourceHandle::open(p) {
        Ok(h) => h,
        Err(e) => {
            // `open` writes the Loading line for a handle it opens; here it never ran.
            on_msg(loading_message(p));
            flush(true);
            return Err(report_open_failure(inner, sink.as_ref(), id, path, &e));
        }
    };
    let mut oo = OpenOptions::new(inner.cfg.cache_dir.clone());
    oo.delimiter = DelimiterMode::Generic;
    oo.cancel = Some(cancel);
    oo.default_encoding = default_encoding_for(&handle);
    oo.progress = Some(&progress);
    oo.message_sink = Some(&on_msg);
    // R-A: map a cache file only when the cache folder is on a local volume (judged once at
    // startup), and copy a local file after a failed clone only then too.
    oo.map_cache_files = inner.map_cache_files;
    if !inner.cfg.snapshot {
        oo.clone_source = false;
        oo.snapshot_copy_max = 0;
    }
    let opened = match open_handle(handle, &oo) {
        Ok(o) => o,
        Err(e) => {
            flush(true);
            return Err(report_open_failure(inner, sink.as_ref(), id, path, &e));
        }
    };
    trace("ingest open (clone, scan)");
    trace(&format!(
        "snapshot={} mapped={}",
        match opened.snapshot {
            Snapshot::Clone => "clone",
            Snapshot::Copy => "copy",
            Snapshot::InPlace => "in-place",
        },
        opened.backing.is_mapped()
    ));
    if cancel.load(Ordering::Relaxed) {
        return Err(failed("cancelled"));
    }
    // Past the snapshot, TLE's file open catch logs "Error loading file {FileName}: {Msg}"
    // (Error) with the path the user opened, and the load fails with that
    // same text. I/O errors read as .NET's (`dotnet::io_message`).
    let fail_text = |msg: String| report_load_failure(inner, sink.as_ref(), id, path, msg);
    let fail_io = |e: std::io::Error| fail_text(crate::dotnet::io_message(path, &e));
    // The name only decides the `.tsv` rule: nothing is opened by it.
    let working = opened.working.to_string_lossy().into_owned();
    let first = opened.first_line().map_err(fail_io)?;
    let def: &'static FileTypeDef = if opened.is_excel {
        matcher::builtin().generic()
    } else {
        matcher::builtin().match_first_line(&first)
    };
    let is_generic = matches!(def.loader, LoaderKind::Generic);
    flush(is_generic);

    // The loader. Generic CSV merges duplicate headers (last wins, in the first one's place)
    // and drops blanks BEFORE the store's `safe_columns` (checklist item 3).
    // Both loader steps read the held descriptor through a reader that ends at the open-time
    // length (G2). The header read gets its own reader, and the scan another.
    let (loader, col_names): (Box<dyn RecordLoader>, Vec<String>) = if is_generic {
        let mut input = opened.working_reader().map_err(fail_io)?;
        let g = GenericLoader::open_input(&working, &mut input).map_err(fail_io)?;
        let names = g.columns().to_vec();
        (Box::new(g), names)
    } else {
        let mut input = opened.working_reader().map_err(fail_io)?;
        let l = loader_for_input(
            def,
            &working,
            &mut input,
            first.trim_start_matches('\u{feff}'),
        )
        .map_err(fail_io)?;
        (l, def.columns.iter().map(|c| c.name.to_string()).collect())
    };

    // R-C: the guard runs before the scan reads the source and after it. A change in between
    // fails the load; the rows the scan indexed are not used.
    check_source(inner, sink.as_ref(), id, path, &opened)?;
    let mut index = RecordIndex::default();
    let mut ft = FtBuffer::default();
    let mut input = opened.working_reader().map_err(fail_io)?;
    // Messages name the path the user opened: the scan reads the descriptor, not a name.
    loader
        .scan_input(path, &mut input, def, &mut index, &mut ft)
        .map_err(|e| {
            fail_text(match e {
                timeline_reviewer_filetypes::loader::IngestError::Io { message, .. } => message,
                other => other.to_string(),
            })
        })?;
    trace("filetypes scan");
    #[cfg(test)]
    if let Some(h) = inner
        .after_scan_hook
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        h();
    }
    check_source(inner, sink.as_ref(), id, path, &opened)?;
    for m in ft.0 {
        inner.log.emit(sink.as_ref(), m.level, m.text, Some(id));
    }
    // the plugin check comes after the catch block, so it follows a partial failure too.
    inner.log.emit(
        sink.as_ref(),
        MessageLevel::Info,
        serilog::render_for_sink(serilog::FOUND_PLUGIN_TEMPLATE, &[def.description.into()]),
        Some(id),
    );
    if cancel.load(Ordering::Relaxed) {
        return Err(failed("cancelled"));
    }

    // Typed columns.
    let names = safe_column_names(&col_names);
    let cols: Vec<ColMeta> = if is_generic {
        names
            .iter()
            .map(|n| ColMeta {
                name: n.clone(),
                ty: timeline_reviewer_core::ColumnType::Text,
                kind: timeline_reviewer_export::DateKind::Unspecified,
                zone: n.contains("Zone"),
            })
            .collect()
    } else {
        def.columns
            .iter()
            .zip(&names)
            .map(|(c, n)| ColMeta {
                name: n.clone(),
                ty: c.ty,
                kind: date_kind_for(c.time_policy),
                zone: c.ty == timeline_reviewer_core::ColumnType::Text && n.contains("Zone"),
            })
            .collect()
    };
    let store_cols: Vec<ColumnDef> = cols
        .iter()
        .map(|c| ColumnDef::new(c.name.clone(), c.ty))
        .collect();
    if store_cols.is_empty() {
        return Err(failed("the file has no columns"));
    }

    // Layout (X2: none for Excel and generic CSV).
    let is_excel = opened.is_excel;
    let layout_enabled = !is_generic && !is_excel;
    let ftid = def.id.to_core();
    let mut layout = timeline_reviewer_core::LayoutModel::plain(ftid.clone());
    let mut custom_sort = Vec::new();
    if layout_enabled {
        let resolved = resolve_layout(
            &timeline_reviewer_layouts::layouts_dir(&inner.cfg.app_data_dir),
            &inner.bundled,
            &ftid,
            &names,
        );
        match resolved {
            Ok(r) => {
                for m in &r.messages {
                    inner
                        .log
                        .emit(sink.as_ref(), MessageLevel::Warning, m.clone(), Some(id));
                }
                if let Some(imp) = &r.imported {
                    for m in &imp.messages {
                        inner
                            .log
                            .emit(sink.as_ref(), MessageLevel::Info, m.clone(), Some(id));
                    }
                    custom_sort = imp
                        .column_extras
                        .iter()
                        .filter(|e| e.sort_mode.as_deref() == Some("Custom"))
                        .map(|e| e.field.trim_start_matches("col").to_string())
                        .collect();
                }
                let _ = LayoutSource::Plain;
                layout = r.model;
            }
            Err(e) => inner.log.emit(
                sink.as_ref(),
                MessageLevel::Warning,
                format!("Could not use layout: {e}"),
                Some(id),
            ),
        }
    }
    // Unknown layout columns are ignored (the BrowsingHistoryView exception).
    let visible: Vec<bool> = cols
        .iter()
        .map(|c| {
            layout
                .columns
                .iter()
                .find(|l| {
                    l.field.eq_ignore_ascii_case(&c.name)
                        || l.field
                            .trim_start_matches("col")
                            .eq_ignore_ascii_case(&c.name)
                })
                .is_none_or(|l| l.visible)
        })
        .collect();
    // C-07: global rules after the layout's own, for the columns this file has (the rule copy),
    // each marked `global_copy` (TLE's `Tag = Marker`) so a save removes exactly these
    // (`RemoveFrom`). the global rules load logs once per run, at startup (`EngineImpl::init`).
    layout.format_rules.extend(global_rules_for(inner, &cols));
    let (rules, style_seeds) = compile_rules(&cols, &layout.format_rules);

    let date_format = inner
        .tle
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .date_time_format
        .clone();
    let conn = inner
        .store
        .connect()
        .map_err(|e| store_failed(inner, sink.as_ref(), id, &e))?;
    conn.create_file(id, &store_cols)
        .map_err(|e| store_failed(inner, sink.as_ref(), id, &e))?;
    let interrupt = conn.interrupt_handle();
    let rows = index.len() as u32;
    let doc = Doc {
        id,
        path: path.to_string(),
        def,
        loader,
        shape: rec_shape(def),
        opened,
        index,
        cols,
        is_excel,
        is_generic,
        fmt: DateTimeFormat::parse(&date_format),
        date_format,
        layout: Mutex::new(layout),
        visible: RwLock::new(visible),
        custom_sort,
        generation: AtomicU64::new(0),
        conn: Mutex::new(conn),
        interrupt,
        snapshot: RwLock::new(None),
        search_cache: Mutex::new(HashMap::new()),
        tags: RwLock::new(vec![0u64; rows as usize / 64 + 1]),
        sk: Arc::new(SortKeyCtl::default()),
        rules: RwLock::new(rules),
        agg_sets: Mutex::new(HashMap::new()),
        agg_building: Mutex::new(std::collections::HashSet::new()),
        styles: Mutex::new(crate::pages::StylePool::seeded(style_seeds)),
        inflight: AtomicU32::new(0),
        gen_lock: Mutex::new(()),
        emit_lock: Mutex::new(()),
        zone_cache: Mutex::new(HashMap::new()),
        values_cache: Mutex::new(HashMap::new()),
        sink: sink.clone(),
        source: AtomicU8::new(0),
        stop: OnceLock::new(),
        log: inner.log.clone(),
        run_dir: inner.cfg.cache_dir.clone(),
        store_noted: inner.store_noted.clone(),
        #[cfg(test)]
        hooks: inner.test_hooks.clone(),
    };
    trace("store tables created");
    ingest_rows(inner, &doc, &store_cols, sink, &throttle, cancel)?;
    trace("materialize + append");
    // R-C, R-D: the pass read every record. A source that changed or failed while it ran
    // fails the load, whatever the rows say: the store holds nothing the tab may show.
    if let Err(e) = doc.guard() {
        let conn = doc.conn.lock().unwrap_or_else(|e| e.into_inner());
        let _ = conn.drop_file(id);
        return Err(e);
    }
    // Unique/Duplicate rules from the layout match nothing until their value sets are built; the
    // caller starts that build once the file is registered, so the open does not wait for it.
    Ok(Arc::new(doc))
}

/// Messages warning for a Unique/Duplicate format rule whose value query failed: the rule
/// matches nothing.
pub(crate) fn log_aggregate_failure(inner: &Inner, sink: &dyn EventSink, id: FileId, e: &IpcError) {
    let message = match e {
        IpcError::Failed { message } => message.clone(),
        other => format!("{other:?}"),
    };
    let text = serilog::render_for_sink(
        "Could not evaluate the Unique/Duplicate format rules: {Message}",
        &[message.into()],
    );
    inner.log.emit(sink, MessageLevel::Warning, text, Some(id));
}

/// The Messages line and the error for a failed open. A source that moved while `open` worked
/// on it gets the R-C text (amendment 12.7), not TLE's load-error line.
fn report_open_failure(
    inner: &Inner,
    sink: &dyn EventSink,
    id: FileId,
    path: &str,
    e: &IngestError,
) -> IpcError {
    let text = match e {
        IngestError::Changed { .. } => changed_text(&display_name(path)),
        other => other.tle_message(path),
    };
    inner.log.emit(sink, e.level(), text.clone(), Some(id));
    failed(text)
}

/// The load-time guard (R-C): a fresh `fstat` of the held source against the open-time stamp.
/// On a change (or an `fstat` that fails) it writes the one Messages Error and fails the load
/// with the same text.
fn check_source(
    inner: &Inner,
    sink: &dyn EventSink,
    id: FileId,
    path: &str,
    opened: &timeline_reviewer_ingest::Opened,
) -> Result<(), IpcError> {
    let name = display_name(path);
    let text = match opened.source_changed() {
        Ok(false) => return Ok(()),
        Ok(true) => changed_text(&name),
        Err(e) => lost_text(&name, &e.to_string()),
    };
    inner
        .log
        .emit(sink, MessageLevel::Error, text.clone(), Some(id));
    Err(failed(text))
}

/// A store call failed before the tab existed. An I/O failure writes the one Messages Error
/// that names the run folder (R-D).
fn store_failed(inner: &Inner, sink: &dyn EventSink, id: FileId, e: &StoreError) -> IpcError {
    if is_store_io(e) && !inner.store_noted.swap(true, Ordering::AcqRel) {
        inner.log.emit(
            sink,
            MessageLevel::Error,
            store_io_text(&inner.cfg.cache_dir, &e.to_string()),
            Some(id),
        );
    }
    failed(e.to_string())
}

/// R-D's line for rows the load had to store empty.
pub(crate) fn null_rows_text(path: &str, rows: u64) -> String {
    let name = display_name(path);
    let (noun, verb) = if rows == 1 {
        ("row", "shows")
    } else {
        ("rows", "show")
    };
    format!(
        "{rows} {noun} of '{name}' could not be converted when the file loaded, and {verb} empty."
    )
}

/// The Messages line for a failure after the snapshot, and the error the open returns: both
/// carry TLE's text with the path the user opened (not the cache snapshot).
pub(crate) fn report_load_failure(
    inner: &Inner,
    sink: &dyn EventSink,
    id: FileId,
    path: &str,
    msg: String,
) -> IpcError {
    let text = serilog::render_for_sink(
        "Error loading file {FileName}: {Msg}",
        &[path.into(), msg.into()],
    );
    inner
        .log
        .emit(sink, MessageLevel::Error, text.clone(), Some(id));
    failed(text)
}

/// Materializes every record and appends it, in line order, through the file's one appender.
fn ingest_rows(
    inner: &Inner,
    doc: &Doc,
    store_cols: &[ColumnDef],
    sink: &Arc<dyn EventSink>,
    throttle: &Throttle,
    cancel: &AtomicBool,
) -> Result<(), IpcError> {
    let rows = doc.rows();
    let conn = doc.conn.lock().unwrap_or_else(|e| e.into_inner());
    let store_fail = |e: StoreError| {
        doc.note_store_error(&e);
        failed(e.to_string())
    };
    let mut writer = conn.begin_ingest(doc.id).map_err(store_fail)?;
    let window = inner.pool.current_num_threads().max(1) * 2;
    let total_bytes = doc.opened.backing.len();
    let trace = std::env::var_os("TLR_LOAD_TRACE").is_some();
    // The one appender runs on its own thread, in line order, while the pool builds the next
    // window of batches (the append is the slow side, so the build hides behind it).
    type Built = Vec<Result<(arrow::array::RecordBatch, u64), String>>;
    let (tx, rx) = std::sync::mpsc::sync_channel::<Built>(2);
    let mut bad = 0u64;
    let mut t_build = 0.0f64;
    let (n, t_append, t_finish) = std::thread::scope(|scope| {
        // The producer runs on a scoped thread (the appender is not `Send`, so it stays here).
        let producer = scope.spawn(move || -> (Option<IpcError>, f64) {
            let mut t_build = 0.0f64;
            let mut next = 1u32;
            while next <= rows {
                if cancel.load(Ordering::Relaxed) {
                    return (Some(failed("cancelled")), t_build);
                }
                let ranges: Vec<(u32, u32)> = (0..window as u32)
                    .map(|k| next.saturating_add(k * BATCH_ROWS))
                    .take_while(|&a| a <= rows)
                    .map(|a| (a, a.saturating_add(BATCH_ROWS - 1).min(rows)))
                    .collect();
                let tb = Instant::now();
                let built: Built = inner.pool.install(|| {
                    ranges
                        .par_iter()
                        .map(|&(a, b)| {
                            let mut bb =
                                BatchBuilder::new(store_cols).map_err(|e| e.to_string())?;
                            let mut bad = 0u64;
                            let null_row = timeline_reviewer_core::RowValues(vec![
                                timeline_reviewer_core::Value::Null;
                                store_cols.len()
                            ]);
                            for line in a..=b {
                                match doc.materialize(line) {
                                    Some(r) => bb.push(line, &r).map_err(|e| e.to_string())?,
                                    None => {
                                        // The scan accepted this record, so it should convert.
                                        bad += 1;
                                        bb.push(line, &null_row).map_err(|e| e.to_string())?;
                                    }
                                }
                            }
                            Ok((bb.finish().map_err(|e| e.to_string())?, bad))
                        })
                        .collect()
                });
                t_build += tb.elapsed().as_secs_f64();
                if tx.send(built).is_err() {
                    break; // the appender failed; its error is returned below
                }
                next = ranges.last().map_or(rows + 1, |r| r.1 + 1);
                if throttle.due() {
                    let last = next - 1;
                    sink.emit(StreamEvent::IngestProgress {
                        file_id: doc.id,
                        rows: u64::from(last),
                        bytes_done: doc.index.offset_of(last).unwrap_or(total_bytes),
                        bytes_total: total_bytes,
                    });
                }
            }
            (None, t_build)
        });
        let mut t_append = 0.0;
        let mut append_err: Option<IpcError> = None;
        'recv: for built in rx {
            let ta = Instant::now();
            for b in built {
                let step = b.map_err(failed).and_then(|(batch, nbad)| {
                    bad += nbad;
                    writer.append(batch).map_err(store_fail)
                });
                if let Err(e) = step {
                    append_err = Some(e);
                    break 'recv;
                }
            }
            t_append += ta.elapsed().as_secs_f64();
        }
        // On an append error the receiver drops here, the producer's next send fails, and it stops.
        let (produce_err, tb) = producer
            .join()
            .unwrap_or((Some(failed("builder panicked")), 0.0));
        t_build = tb;
        if let Some(e) = append_err.or(produce_err) {
            return Err(e);
        }
        let tf = Instant::now();
        let n = writer.finish().map_err(store_fail)?;
        Ok((n, t_append, tf.elapsed().as_secs_f64()))
    })?;
    if trace {
        eprintln!(
            "load: build {t_build:.1}s (parallel, overlapped), append {t_append:.1}s, finish {t_finish:.1}s, null rows {bad}"
        );
    }
    // R-D: the scan accepted every one of these records, so a row that would not convert is
    // a fault in the load, not a blank to leave unsaid. It is stored as an empty row, and the
    // count is reported. The guard runs first: a record() or materialize() that failed because
    // the source changed or could not be read also counts as bad, and that stop (one Messages
    // Error, and the load fails) is the cause, not a conversion fault.
    if bad > 0 && doc.guard().is_ok() {
        inner.log.emit(
            sink.as_ref(),
            MessageLevel::Error,
            null_rows_text(&doc.path, bad),
            Some(doc.id),
        );
    }
    sink.emit(StreamEvent::IngestProgress {
        file_id: doc.id,
        rows: n,
        bytes_done: total_bytes,
        bytes_total: total_bytes,
    });
    Ok(())
}

/// The parsed rules file and the field names `GlobalFormatRules.columns.txt` lists.
type GlobalFile = (timeline_reviewer_layouts::ImportedLayout, Vec<String>);

/// the global rules load and copy.
/// TLE builds a dummy `GridView` with one column per line of `GlobalFormatRules.columns.txt`
/// (a line is `FieldName<TAB>TypeFullName`: exactly two tab-separated parts, the first not
/// empty; the column is named `col<FieldName>`) and calls `RestoreLayoutFromXml` on
/// `GlobalFormatRules.xml` with only `StoreFormatRules` on, i.e. the DevExpress layout
/// serializer on a layout document holding just `FormatRules`. At startup (TLE's startup) it
/// logs `Information "Global format rules: {Count:N0}"` with the dummy view's rule count, or
/// `Warning "Could not read the global format rules in {File}: {Message}"`
/// ([`announce_global_rules`]). Each tab then copies every rule after the layout's own, when
/// the rule copy finds its columns: a null `Column` or `ColumnApplyTo` skips that check (the lookup by
/// field name is skipped when the property is null), so a rule with no
/// column is kept; one whose column is set must exist in the tab (by field name).
///
/// UNVERIFIED (Q8): whether `RestoreLayoutFromXml` drops a rule whose column is not in the
/// dummy view (so the logged count would exclude it). The count here is every rule in the
/// file that parses.
fn read_global_rules(inner: &Inner) -> Option<Result<GlobalFile, (PathBuf, String)>> {
    let dir = timeline_reviewer_layouts::settings_dir(&inner.cfg.app_data_dir);
    let file = dir.join("GlobalFormatRules.xml");
    let xml = std::fs::read_to_string(&file).ok()?;
    let doc = match timeline_reviewer_layouts::XtraDoc::parse(&xml) {
        Ok(d) => d,
        Err(e) => return Some(Err((file, e.to_string()))),
    };
    let imported = timeline_reviewer_layouts::import_doc(
        &doc,
        timeline_reviewer_core::FileTypeId("Global".into()),
    );
    let known: Vec<String> = std::fs::read_to_string(dir.join("GlobalFormatRules.columns.txt"))
        .map(|t| {
            t.lines()
                .map(|l| l.split('\t').collect::<Vec<_>>())
                .filter(|p| p.len() == 2 && !p[0].is_empty())
                .map(|p| p[0].to_string())
                .collect()
        })
        .unwrap_or_default();
    Some(Ok((imported, known)))
}

/// The startup Messages line for the global rules file (see [`read_global_rules`]); nothing
/// when the file does not exist.
pub(crate) fn announce_global_rules(inner: &Inner, sink: &dyn EventSink) {
    match read_global_rules(inner) {
        None => {}
        Some(Err((file, message))) => {
            let text = serilog::render_for_sink(
                "Could not read the global format rules in {File}: {Message}",
                &[file.display().to_string().into(), message.into()],
            );
            inner.log.emit(sink, MessageLevel::Warning, text, None);
        }
        Some(Ok((imported, _))) => {
            let n = imported.model.format_rules.len() as u64;
            inner.log.emit(
                sink,
                MessageLevel::Info,
                serilog::render_for_sink("Global format rules: {Count:N0}", &[n.into()]),
                None,
            );
        }
    }
}

/// The global rules a tab with `cols` copies, each marked `global_copy`. Tag and Line are
/// columns of every tab, so a rule on either always copies.
pub(crate) fn global_rules_for(
    inner: &Inner,
    cols: &[ColMeta],
) -> Vec<timeline_reviewer_core::FormatRule> {
    let Some(Ok((imported, known))) = read_global_rules(inner) else {
        return Vec::new();
    };
    let has = |name: &str| {
        (name.eq_ignore_ascii_case("tag")
            || name.eq_ignore_ascii_case("line")
            || cols.iter().any(|c| c.name.eq_ignore_ascii_case(name)))
            && (known.is_empty() || known.iter().any(|k| k.eq_ignore_ascii_case(name)))
    };
    // An empty `column` is TLE's null `Column` (the importer's default when `ColumnName` is absent).
    imported
        .model
        .format_rules
        .into_iter()
        .filter(|r| {
            (r.column.is_empty() || has(&r.column))
                && r.column_apply_to
                    .as_deref()
                    .is_none_or(|a| a.is_empty() || has(a))
        })
        .map(|r| timeline_reviewer_core::FormatRule {
            global_copy: true,
            ..r
        })
        .collect()
}

/// The rules of the global rules file as the Global format rules window edits them: every rule
/// the file holds, unmarked. Empty when the file does not exist.
pub(crate) fn global_rules_for_editor(
    inner: &Inner,
) -> Result<Vec<timeline_reviewer_core::FormatRule>, IpcError> {
    match read_global_rules(inner) {
        None => Ok(Vec::new()),
        Some(Ok((imported, _))) => Ok(imported.model.format_rules),
        Some(Err((file, message))) => Err(failed(format!(
            "Could not read the global format rules in {}: {message}",
            file.display()
        ))),
    }
}

/// Writes the global rules file (a layout document holding only `FormatRules`) and its column
/// list (`FieldName<TAB>TypeFullName` per line), in the app's `Settings` folder.
pub(crate) fn save_global_rules(
    inner: &Inner,
    rules: &[timeline_reviewer_core::FormatRule],
    columns: &[(String, timeline_reviewer_core::ColumnType)],
) -> Result<(), IpcError> {
    use timeline_reviewer_core::ColumnType as T;
    let dir = timeline_reviewer_layouts::settings_dir(&inner.cfg.app_data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| failed(e.to_string()))?;
    let mut model = timeline_reviewer_core::LayoutModel::plain(timeline_reviewer_core::FileTypeId(
        "Global".into(),
    ));
    model.format_rules = rules
        .iter()
        .cloned()
        .map(|r| timeline_reviewer_core::FormatRule {
            global_copy: false,
            ..r
        })
        .collect();
    let mut doc = timeline_reviewer_layouts::blank_doc();
    timeline_reviewer_layouts::apply_model(&mut doc, &model);
    std::fs::write(dir.join("GlobalFormatRules.xml"), doc.to_xml())
        .map_err(|e| failed(e.to_string()))?;
    // The column list keeps what an earlier save listed (a rule for another file type's column),
    // then Tag and Line, then the open files' columns; each name once.
    let path = dir.join("GlobalFormatRules.columns.txt");
    let mut lines: Vec<(String, String)> = std::fs::read_to_string(&path)
        .map(|t| {
            t.lines()
                .filter_map(|l| l.split_once('\t'))
                .filter(|(n, _)| !n.is_empty())
                .map(|(n, ty)| (n.to_string(), ty.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let net = |ty: &T| match ty {
        T::Text => "System.String",
        T::Int64 => "System.Int64",
        T::UInt64 => "System.UInt64",
        T::Double => "System.Double",
        T::Bool => "System.Boolean",
        T::Ticks => "System.DateTime",
        T::Duration => "System.TimeSpan",
    };
    let fixed = [
        ("Tag".to_string(), T::Bool),
        ("Line".to_string(), T::UInt64),
    ];
    for (name, ty) in fixed.iter().chain(columns.iter()) {
        if !lines.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
            lines.push((name.clone(), net(ty).to_string()));
        }
    }
    let list: String = lines.iter().map(|(n, t)| format!("{n}\t{t}\r\n")).collect();
    std::fs::write(path, list).map_err(|e| failed(e.to_string()))
}
