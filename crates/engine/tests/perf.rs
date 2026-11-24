//! M9 performance and search-correctness runs on a generated MFT fixture (SPEC 4.6).
//! All tests are `#[ignore]`d; run them with
//! `TLR_FIXTURE=<mft csv> TLR_GENERATOR_VERSION=<n> cargo xtask heavy -- cargo test -p timeline-reviewer-engine --release --test perf -- --ignored --nocapture --test-threads=1`.
//! Every number prints with `uptime`'s load average, and a JSON line records the generator
//! version (M9 acceptance 8).

mod common;

use common::*;
use rayon::prelude::*;
use std::time::Instant;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::ipc::FetchPageRequest;
use timeline_reviewer_core::{
    FileId, FilterNode, FindCondition, FindMode, FindParser, FindQuery, GroupSpec, SortDirection,
    SortSpec, Value, ViewState, fold,
};
use timeline_reviewer_engine::EngineImpl;

/// The generated MFT fixture. An unset `TLR_FIXTURE` fails the run: these tests are only run
/// on purpose (`--ignored`), and a silent early return reported green without checking anything.
fn fixture() -> std::path::PathBuf {
    std::env::var_os("TLR_FIXTURE")
        .map(Into::into)
        .expect("TLR_FIXTURE is not set: point it at the generated MFT CSV (see the module doc)")
}

fn load_avg() -> f64 {
    let mut a = [0f64; 3];
    // SAFETY: getloadavg writes up to 3 doubles into `a`.
    unsafe { libc::getloadavg(a.as_mut_ptr(), 3) };
    a[0]
}

fn gen_version() -> String {
    std::env::var("TLR_GENERATOR_VERSION").unwrap_or_else(|_| "unknown".into())
}

fn report(name: &str, ms: f64, target: &str) {
    println!(
        "PERF {name}: {ms:.1} ms (target {target}); load {:.2}; generator v{}",
        load_avg(),
        gen_version()
    );
    println!(
        "{{\"bench\":\"{name}\",\"ms\":{ms:.1},\"load1\":{:.2},\"generator_version\":\"{}\"}}",
        load_avg(),
        gen_version()
    );
}

fn find(text: &str) -> ViewState {
    ViewState {
        find: Some(FindQuery {
            text: text.into(),
            mode: FindMode::Filter,
            condition: FindCondition::Contains,
            parser: FindParser::Exact,
        }),
        ..ViewState::default()
    }
}

fn open(e: &EngineImpl, p: &std::path::Path) -> (FileId, f64) {
    let t = Instant::now();
    let id = e
        .open_file(p.to_str().unwrap(), std::sync::Arc::new(VecSink::default()))
        .unwrap()
        .file_id;
    (id, t.elapsed().as_secs_f64() * 1000.0)
}

fn new_engine(dir: &tempfile::TempDir) -> EngineImpl {
    let mut cfg = timeline_reviewer_engine::EngineConfig::new(
        dir.path().join("cache"),
        dir.path().join("data"),
    );
    // TLR_PERF_PREAD=1: read every cache file with pread, as portable mode does (R-A).
    if std::env::var_os("TLR_PERF_PREAD").is_some_and(|v| v == "1") {
        cfg.map_cache_files = Some(false);
        println!("PERF mode: map_cache_files=false (pread)");
    }
    EngineImpl::new(cfg).unwrap()
}

/// `phys_footprint` of this process in MB (`proc_pid_rusage`, the number the spec asks for).
#[cfg(target_os = "macos")]
fn footprint_mb() -> u64 {
    // SAFETY: proc_pid_rusage fills a rusage_info_v2 for our own pid.
    unsafe {
        let mut ri: libc::rusage_info_v2 = std::mem::zeroed();
        let rc = libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V2,
            (&mut ri as *mut libc::rusage_info_v2).cast(),
        );
        if rc == 0 {
            ri.ri_phys_footprint / (1024 * 1024)
        } else {
            0
        }
    }
}

/// What `footprint_mb` measures, for the PERF lines.
#[cfg(target_os = "macos")]
const FOOTPRINT_LABEL: &str = "phys_footprint";
#[cfg(target_os = "linux")]
const FOOTPRINT_LABEL: &str = "RssAnon (VmRSS where the kernel lacks RssAnon)";

/// Linux has no `phys_footprint`; anonymous resident memory (`RssAnon` in /proc/self/status) is
/// the nearest number. Kernels without `RssAnon` fall back to `VmRSS`, which also counts mapped
/// file pages.
#[cfg(target_os = "linux")]
fn footprint_mb() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = |key: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
    };
    kb("RssAnon:")
        .or_else(|| kb("VmRSS:"))
        .map_or(0, |kb| kb / 1024)
}

/// Polls the footprint (`FOOTPRINT_LABEL`) every 50 ms and keeps the maximum.
struct FootprintSampler {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    peak: std::sync::Arc<std::sync::atomic::AtomicU64>,
    handle: std::thread::JoinHandle<()>,
}

impl FootprintSampler {
    fn start() -> Self {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let peak = std::sync::Arc::new(AtomicU64::new(0));
        let (s, p) = (stop.clone(), peak.clone());
        let handle = std::thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                p.fetch_max(footprint_mb(), Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });
        Self { stop, peak, handle }
    }

    fn stop(self) -> (u64, u64) {
        use std::sync::atomic::Ordering;
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.handle.join();
        (self.peak.load(Ordering::Relaxed), footprint_mb())
    }
}

fn p95(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 * 0.95).ceil() as usize).clamp(1, v.len()) - 1]
}

#[test]
#[ignore]
fn p3_load_and_p17_pages_and_p6_sorts_and_p10_groups() {
    let p = fixture();
    let sampler = FootprintSampler::start();
    let dir = tempfile::tempdir().unwrap();
    let e = new_engine(&dir);
    let (id, ms) = open(&e, &p);
    report("P3 load 2M MFT", ms, "<= 15000 ms");
    let schema = e.schema(id).unwrap();
    let cols: Vec<&str> = schema.columns.iter().map(|c| c.name.as_str()).collect();
    println!("columns: {}", cols.len());
    let r = e.set_view_state(id, ViewState::default()).unwrap();
    // P17: 256 rows x all columns, Rust page build + Arrow encode, p95 of 20.
    let req = |start| FetchPageRequest {
        file_id: id,
        generation: r.generation,
        start,
        count: 256,
        columns: cols.iter().map(|c| c.to_string()).collect(),
    };
    let times: Vec<f64> = (0..20u64)
        .map(|k| {
            let t = Instant::now();
            let b = e.fetch_page(req(k * 50_000)).unwrap();
            assert!(!b.is_empty());
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    report(
        "P17 page 256x35 build+encode p95",
        p95(times),
        "<= 4 ms Rust build",
    );
    // P6: sort integer / timestamp / text; first text sort waits for its key.
    let sort = |f: &str| ViewState {
        sort: vec![SortSpec {
            field: f.into(),
            direction: SortDirection::Ascending,
        }],
        ..ViewState::default()
    };
    let by = |n: &str| {
        schema
            .columns
            .iter()
            .find(|c| c.name == n)
            .map(|c| c.name.clone())
    };
    let t = Instant::now();
    assert!(e.wait_sort_keys(id, std::time::Duration::from_secs(900)));
    report(
        "background sort-key build for the visible text columns (after load)",
        t.elapsed().as_secs_f64() * 1000.0,
        "background",
    );
    let numeric = by("FileSize");
    let ticks = by("Created0x10");
    let text = by("ParentPath");
    let low_card = by("Extension").unwrap();
    for (label, col) in [("integer", numeric), ("timestamp", ticks)] {
        if let Some(c) = col {
            let t = Instant::now();
            e.set_view_state(id, sort(&c)).unwrap();
            report(
                &format!("P6 sort {label} ({c})"),
                t.elapsed().as_secs_f64() * 1000.0,
                "<= 500 ms",
            );
        }
    }
    if let Some(c) = text {
        let t = Instant::now();
        e.set_view_state(id, sort(&c)).unwrap();
        report(
            &format!("P6 first text sort ({c}), may include the key build"),
            t.elapsed().as_secs_f64() * 1000.0,
            "key build waits",
        );
        assert!(e.wait_sort_keys(id, std::time::Duration::from_secs(900)));
        let t = Instant::now();
        e.set_view_state(id, sort(&c)).unwrap();
        report(
            &format!("P6 repeat text sort ({c})"),
            t.elapsed().as_secs_f64() * 1000.0,
            "<= 500 ms",
        );
        // P10: group by one text column with counts, then collapse and expand all.
        let t = Instant::now();
        let g = e
            .set_view_state(
                id,
                ViewState {
                    groups: vec![GroupSpec(low_card.clone())],
                    ..ViewState::default()
                },
            )
            .unwrap();
        report(
            &format!("P10 group by {low_card}: {} groups", g.group_count),
            t.elapsed().as_secs_f64() * 1000.0,
            "<= 500 ms",
        );
        let t = Instant::now();
        let ex = e.set_all_groups_expanded(id, g.generation, true).unwrap();
        report(
            "P10 expand all",
            t.elapsed().as_secs_f64() * 1000.0,
            "<= 100 ms",
        );
        let t = Instant::now();
        e.set_all_groups_expanded(id, ex.generation, false).unwrap();
        report(
            "P10 collapse all",
            t.elapsed().as_secs_f64() * 1000.0,
            "<= 100 ms",
        );
        // Sort by Summary (the group chip menu): the groups ordered by their Count, which the row order follows
        // through a window count. Reported, not part of P10.
        let t = Instant::now();
        let s = e
            .set_view_state(
                id,
                ViewState {
                    groups: vec![GroupSpec(low_card.clone())],
                    group_summary_sort: vec![timeline_reviewer_core::SummarySort {
                        field: low_card.clone(),
                        direction: SortDirection::Descending,
                    }],
                    ..ViewState::default()
                },
            )
            .unwrap();
        report(
            &format!(
                "P10 group by {low_card} sorted by Count: {} groups",
                s.group_count
            ),
            t.elapsed().as_secs_f64() * 1000.0,
            "reported",
        );
        // P11: popup values.
        let t = Instant::now();
        let v = e.distinct_values(id, &low_card, 100_000).unwrap();
        report(
            &format!("P11 distinct values of {low_card}: {}", v.len()),
            t.elapsed().as_secs_f64() * 1000.0,
            "<= 500 ms",
        );
        // The shipped popup path (`column_values`): the first open builds the sorted list, a keystroke
        // narrows the cached list.
        for col in ["FullPath", "ParentPath", "FileName"] {
            let Some(name) = by(col) else { continue };
            let t = Instant::now();
            let v = e.column_values(id, &name, None, 2000).unwrap();
            report(
                &format!(
                    "P11 column_values first open of {name}: {} distinct",
                    v.total
                ),
                t.elapsed().as_secs_f64() * 1000.0,
                "first open of a high-cardinality column: report",
            );
            let t = Instant::now();
            let v = e.column_values(id, &name, Some("exe"), 2000).unwrap();
            report(
                &format!("P11 column_values keystroke on {name}: {} match", v.total),
                t.elapsed().as_secs_f64() * 1000.0,
                "<= 500 ms",
            );
        }
    }
    // P13: tag 10,000 rows.
    let lines: Vec<u32> = (1..=10_000).collect();
    let t = Instant::now();
    e.set_tags(id, &lines, true).unwrap();
    report(
        "P13 tag 10,000 rows",
        t.elapsed().as_secs_f64() * 1000.0,
        "<= 100 ms",
    );
    let (peak, now) = sampler.stop();
    println!(
        "PERF P3 memory: peak {FOOTPRINT_LABEL} {peak} MB (target <= 1500 MB), at end {now} MB"
    );
}

#[test]
#[ignore]
fn p3_p16_cancel_stops_the_old_query() {
    let p = fixture();
    let dir = tempfile::tempdir().unwrap();
    let e = new_engine(&dir);
    let (id, _) = open(&e, &p);
    assert!(e.wait_sort_keys(id, std::time::Duration::from_secs(900)));
    let schema = e.schema(id).unwrap();
    let text = "ParentPath".to_string();
    let _ = &schema;
    // A slow view: a descending sort with a group on the same column.
    let slow = ViewState {
        sort: vec![SortSpec {
            field: text.clone(),
            direction: SortDirection::Descending,
        }],
        groups: vec![GroupSpec(text)],
        ..ViewState::default()
    };
    let e2 = e.clone();
    let h = std::thread::spawn(move || {
        let t = Instant::now();
        let r = e2.set_view_state(id, slow);
        (r, t.elapsed())
    });
    std::thread::sleep(std::time::Duration::from_millis(30));
    let t = Instant::now();
    let r = e.set_view_state(id, ViewState::default()).unwrap();
    let new_ms = t.elapsed().as_secs_f64() * 1000.0;
    let (old, old_elapsed) = h.join().unwrap();
    println!(
        "P16 old query result {:?} after {:?}; new view took {new_ms:.1} ms ({} rows)",
        old.as_ref().map(|_| "ok").map_err(|e| format!("{e:?}")),
        old_elapsed,
        r.row_count
    );
    report(
        "P16 newer view returned (old stopped or finished)",
        new_ms,
        "old stops <= 100 ms after the newer view starts",
    );
}

/// Naive oracle: the display text of every visible cell, folded, `contains`.
fn oracle(
    e: &EngineImpl,
    id: FileId,
    path: &std::path::Path,
    fmt: &str,
    terms: &[&str],
) -> Vec<u64> {
    let _ = e;
    // Re-load typed values with the filetypes loader independently of the engine's Doc.
    let first =
        timeline_reviewer_filetypes::matcher::read_first_line(path.to_str().unwrap()).unwrap();
    let def = timeline_reviewer_filetypes::matcher::builtin().match_first_line(&first);
    let loader = timeline_reviewer_filetypes::loader_for(
        def,
        path.to_str().unwrap(),
        first.trim_start_matches('\u{feff}'),
    )
    .unwrap();
    let mut idx = timeline_reviewer_core::RecordIndex::default();
    let mut sink = timeline_reviewer_filetypes::loader::VecSink::default();
    loader
        .scan(
            &timeline_reviewer_core::SourceFile {
                path: path.to_str().unwrap().into(),
                size: 0,
                mtime: 0,
            },
            def,
            &mut idx,
            &mut sink,
        )
        .unwrap();
    let data = std::fs::read(path).unwrap();
    let dtf = timeline_reviewer_export::DateTimeFormat::parse(fmt);
    let kinds: Vec<timeline_reviewer_export::DateKind> = def
        .columns
        .iter()
        .map(|c| match c.time_policy {
            Some(timeline_reviewer_filetypes::model::TimePolicy::ToUtc)
            | Some(timeline_reviewer_filetypes::model::TimePolicy::ToUtcFromLocal) => {
                timeline_reviewer_export::DateKind::Utc
            }
            Some(timeline_reviewer_filetypes::model::TimePolicy::AssumeUniversalLocal) => {
                timeline_reviewer_export::DateKind::Local
            }
            _ => timeline_reviewer_export::DateKind::Unspecified,
        })
        .collect();
    let folded: Vec<String> = terms.iter().map(|t| fold::fold(t)).collect();
    let n = idx.len() as u32;
    let _ = id;
    (1..=n)
        .collect::<Vec<_>>()
        .par_chunks(8192)
        .map(|chunk| {
            let mut counts = vec![0u64; terms.len()];
            for &line in chunk {
                let start = idx.offset_of(line).unwrap() as usize;
                let end = idx.offset_of(line + 1).map_or(data.len(), |o| o as usize);
                let mut rec = &data[start..end];
                while let Some((&b, rest)) = rec.split_last() {
                    if b == b'\n' || b == b'\r' {
                        rec = rest
                    } else {
                        break;
                    }
                }
                let mut row = timeline_reviewer_core::RowValues::default();
                loader
                    .materialize(
                        timeline_reviewer_core::RecordRef { line, bytes: rec },
                        def,
                        &mut row,
                    )
                    .unwrap();
                let cells: Vec<String> = row
                    .0
                    .iter()
                    .enumerate()
                    .filter(|(_, v)| !matches!(v, Value::Null))
                    .map(|(i, v)| {
                        fold::fold(&timeline_reviewer_export::display_text_kind(
                            v, &dtf, kinds[i],
                        ))
                    })
                    .collect();
                for (ti, t) in folded.iter().enumerate() {
                    if cells.iter().any(|c| c.contains(t.as_str())) {
                        counts[ti] += 1;
                    }
                }
            }
            counts
        })
        .reduce(
            || vec![0u64; terms.len()],
            |mut a, b| {
                a.iter_mut().zip(b).for_each(|(x, y)| *x += y);
                a
            },
        )
}

fn engine_counts(e: &EngineImpl, id: FileId, terms: &[&str]) -> Vec<(u64, f64)> {
    terms
        .iter()
        .map(|t| {
            let start = Instant::now();
            let r = e.set_view_state(id, find(t)).unwrap();
            (r.row_count, start.elapsed().as_secs_f64() * 1000.0)
        })
        .collect()
}

fn run_oracle(label: &str, fmt: &str, terms: &[&str]) {
    let p = fixture();
    let dir = tempfile::tempdir().unwrap();
    let e = new_engine(&dir);
    let mut s = e.tle_settings();
    s.date_time_format = fmt.into();
    e.set_tle_settings(s).unwrap(); // the tab below opens after the change (Z-01)
    let (id, _) = open(&e, &p);
    let got = engine_counts(&e, id, terms);
    let want = oracle(&e, id, &p, fmt, terms);
    for ((t, (g, ms)), w) in terms.iter().zip(&got).zip(&want) {
        println!("ORACLE {label} term {t:?}: engine {g}, oracle {w}, {ms:.0} ms (first run)");
    }
    assert_eq!(got.iter().map(|g| g.0).collect::<Vec<_>>(), want, "{label}");
    assert!(
        want.iter().any(|&w| w > 0),
        "{label}: at least one term must hit"
    );
    // P8: a second run of each term (search cache cleared by a different spec in between).
    let mut worst: f64 = 0.0;
    for t in terms {
        let ms = {
            e.set_view_state(id, find("zzzz-no-hit-zzzz")).unwrap();
            let s = Instant::now();
            e.set_view_state(id, find(t)).unwrap();
            s.elapsed().as_secs_f64() * 1000.0
        };
        worst = worst.max(ms);
        report(&format!("P8 {label} term {t:?}"), ms, "<= 1000 ms");
    }
    println!("P8 {label} worst {worst:.0} ms");
}

#[test]
#[ignore]
fn p8_search_hit_set_equals_the_display_text_oracle_default_format() {
    run_oracle(
        "default format",
        "yyyy-MM-dd HH:mm:ss",
        &[
            "system32", "windows", "exe", "1024", "2015-06", "-01-0", "12:3", "03:", "00:00:00",
            "dll",
        ],
    );
}

#[test]
#[ignore]
fn p8_search_hit_set_equals_the_display_text_oracle_after_a_format_change() {
    run_oracle(
        "changed format",
        "dd MMM yyyy h:mm tt",
        &[
            "system32", "windows", "jun 2015", "PM", "12:3", "15 jun", "am", "1024", "exe", "mar",
        ],
    );
}

/// `zzz` (UTC offset) and `K` (kind marker) are the format letters whose output depends on the
/// column's time policy and the host zone; the oracle must agree with the engine on them.
#[test]
#[ignore]
fn p8_search_hit_set_equals_the_display_text_oracle_with_zzz_and_k() {
    run_oracle(
        "zzz and K format",
        "yyyy-MM-dd HH:mm:ss zzz K",
        &[
            // `s -0`, `s +0`, `s +1` match the zzz offset after the seconds, whatever the host zone.
            "system32", "windows", "1024", "2015-06", "6 -0", "6 +0", "6 +1", "0:00", "z", "dll",
        ],
    );
}

#[test]
#[ignore]
fn p8_push_1_9m_hits_plus_semijoin_with_sort_and_group() {
    let p = fixture();
    let dir = tempfile::tempdir().unwrap();
    let e = new_engine(&dir);
    let (id, _) = open(&e, &p);
    assert!(e.wait_sort_keys(id, std::time::Duration::from_secs(900)));
    let num = "FileSize".to_string();
    let grp = "Extension".to_string();
    // A term nearly every row holds, so ~1.9M hits.
    let term = "1";
    let base = find(term);
    let r0 = e.set_view_state(id, base.clone()).unwrap();
    println!("hits for {term:?}: {}", r0.row_count);
    let mut v = base;
    v.sort = vec![SortSpec {
        field: num,
        direction: SortDirection::Ascending,
    }];
    v.groups = vec![GroupSpec(grp)];
    // The bitset is cached for this spec, so this run is push + semi-join + sort + group-by.
    let t = Instant::now();
    let r = e.set_view_state(id, v).unwrap();
    report(
        &format!("push {} hits + semi-join + sort + group-by", r0.row_count),
        t.elapsed().as_secs_f64() * 1000.0,
        "<= 200 ms",
    );
    let _ = (
        FilterNode::Column {
            name: String::new(),
        },
        r,
    );
}

/// P9: Find across files, 21 terms over a 1.5M-row L2T file (`bench gen l2t`). `TLR_FIXTURE_L2T`
/// names it; without it the test falls back to `TLR_FIXTURE`, whatever file that is.
#[test]
#[ignore]
fn p9_find_across_files_21_terms() {
    let p = std::env::var_os("TLR_FIXTURE_L2T")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(fixture);
    let dir = tempfile::tempdir().unwrap();
    let e = new_engine(&dir);
    let (id, ms) = open(&e, &p);
    report("P9 fixture load (not the P9 number)", ms, "n/a");
    let terms: Vec<String> = [
        "svchost",
        "powershell",
        "4624",
        "4625",
        "logon",
        "system32",
        "microsoft",
        "windows",
        "admin",
        "error",
        "failed",
        "success",
        "kernel",
        "security",
        "service",
        "2015-06",
        "12:3",
        "explorer",
        "cmd.exe",
        "network",
        "update",
    ]
    .iter()
    .map(|t| t.to_string())
    .collect();
    assert_eq!(terms.len(), 21);
    let t = Instant::now();
    let res = e.find_across_files(&terms);
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    let hits = res[0].hits.clone().unwrap();
    println!("P9 hits per term: {hits:?} (file {id:?})");
    assert!(hits.iter().any(|&h| h > 0));
    report("P9 find across files, 21 terms", ms, "<= 5000 ms");
    assert!(ms <= 5000.0, "P9 missed: {ms:.0} ms against 5,000 ms");
}

/// P14: export 1M rows to CSV and XLSX from a synthetic row source (no fixture).
#[test]
#[ignore]
fn p14_export_1m_rows_csv_and_xlsx() {
    use timeline_reviewer_export::{ExportColumn, ExportError, ExportOptions, RowSource};
    struct Synth {
        cols: Vec<ExportColumn>,
        n: u64,
        at: u64,
        vals: Vec<Value>,
    }
    impl RowSource for Synth {
        fn columns(&self) -> &[ExportColumn] {
            &self.cols
        }
        fn row_count(&self) -> u64 {
            self.n
        }
        fn next_row(&mut self) -> Result<Option<&[Value]>, ExportError> {
            if self.at >= self.n {
                return Ok(None);
            }
            let i = self.at;
            self.at += 1;
            for (c, v) in self.vals.iter_mut().enumerate() {
                *v = match c % 5 {
                    0 => Value::Text(format!("C:\\Windows\\System32\\file{}.dll", i % 9973)),
                    1 => Value::Int64((i * 7 + c as u64) as i64),
                    2 => Value::Ticks(timeline_reviewer_core::Ticks(
                        633_000_000_000_000_000 + (i as i64) * 10_000_000,
                    )),
                    3 => Value::Bool(i.is_multiple_of(2)),
                    _ => Value::Text(format!("row {i} col {c}")),
                };
            }
            Ok(Some(&self.vals))
        }
    }
    let mk = || {
        let cols: Vec<ExportColumn> = (0..35)
            .map(|c| {
                ExportColumn::new(
                    format!("Col{c}"),
                    match c % 5 {
                        0 | 4 => timeline_reviewer_core::ColumnType::Text,
                        1 => timeline_reviewer_core::ColumnType::Int64,
                        2 => timeline_reviewer_core::ColumnType::Ticks,
                        _ => timeline_reviewer_core::ColumnType::Bool,
                    },
                )
            })
            .collect();
        Synth {
            vals: vec![Value::Null; cols.len()],
            cols,
            n: 1_000_000,
            at: 0,
        }
    };
    let dir = tempfile::tempdir().unwrap();
    let t = Instant::now();
    timeline_reviewer_export::export_csv(
        &mut mk(),
        &dir.path().join("o.csv"),
        ExportOptions::default(),
    )
    .unwrap();
    report(
        "P14 export 1M rows CSV (35 cols)",
        t.elapsed().as_secs_f64() * 1000.0,
        "<= 10000 ms",
    );
    let t = Instant::now();
    timeline_reviewer_export::export_xlsx(
        &mut mk(),
        &dir.path().join("o.xlsx"),
        ExportOptions::default(),
    )
    .unwrap();
    report(
        "P14 export 1M rows XLSX (35 cols)",
        t.elapsed().as_secs_f64() * 1000.0,
        "<= 30000 ms",
    );
}

/// Cost of one timestamp display (the digit/date search hot path).
#[test]
#[ignore]
fn p8_micro_format_cost() {
    use timeline_reviewer_export::{DateKind, DateTimeFormat, display_text_kind};
    let f = DateTimeFormat::parse("yyyy-MM-dd HH:mm:ss");
    let v = Value::Ticks(timeline_reviewer_core::Ticks(633_000_000_000_000_000));
    for kind in [DateKind::Unspecified, DateKind::Utc, DateKind::Local] {
        let t = Instant::now();
        let mut n = 0usize;
        for i in 0..1_000_000i64 {
            let v = match &v {
                Value::Ticks(t) => {
                    Value::Ticks(timeline_reviewer_core::Ticks(t.0 + i * 10_000_000))
                }
                x => x.clone(),
            };
            n += display_text_kind(&v, &f, kind).len();
        }
        println!(
            "MICRO format {kind:?}: {:.2} us/call ({n})",
            t.elapsed().as_secs_f64()
        );
    }
}

/// Repeats one digit-term search so a sampler can profile it.
#[test]
#[ignore]
fn p8_profile_digit_term() {
    let p = fixture();
    let dir = tempfile::tempdir().unwrap();
    let e = new_engine(&dir);
    let (id, _) = open(&e, &p);
    for k in 0..6 {
        e.set_view_state(id, find("zzzz-no-hit-zzzz")).unwrap();
        let s = Instant::now();
        e.set_view_state(id, find(&format!("10{}", 24 + k)))
            .unwrap();
        println!(
            "PROFILE run {k}: {:.0} ms",
            s.elapsed().as_secs_f64() * 1000.0
        );
    }
}
