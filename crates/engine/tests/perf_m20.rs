//! M20 measurements that `perf.rs` (M9) does not cover: P4, P7, P11 on every text column, select-all
//! tagging on 2M rows, and P15. All `#[ignore]`d; run them with
//! `TLR_FIXTURE=<mft 2M csv> TLR_FIXTURE_L2T=<l2t 1.5M csv> TLR_FIXTURE_10K=<mft 10k csv> TLR_GENERATOR_VERSION=<n>
//!  cargo xtask heavy -- cargo test -p timeline-reviewer-engine --release --test perf_m20 -- --ignored --nocapture --test-threads=1`.
//! Every number prints with the load average, like `perf.rs`.

use std::time::Instant;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::ipc::FetchPageRequest;
use timeline_reviewer_core::{
    Appearance, ColumnType, FORMAT_RULE_KIND_DUPLICATE, FORMAT_RULE_KIND_UNIQUE, FileId,
    FilterNode, FormatRule, Value, ViewState,
};
use timeline_reviewer_engine::EngineImpl;

#[path = "common/mod.rs"]
mod common;
use common::VecSink;

fn env_path(name: &str) -> std::path::PathBuf {
    std::env::var_os(name)
        .map(Into::into)
        .unwrap_or_else(|| panic!("{name} is not set (see the module doc)"))
}

fn load_avg() -> f64 {
    let mut a = [0f64; 3];
    // SAFETY: getloadavg writes up to 3 doubles into `a`.
    unsafe { libc::getloadavg(a.as_mut_ptr(), 3) };
    a[0]
}

fn report(name: &str, ms: f64, target: &str) {
    println!(
        "PERF {name}: {ms:.1} ms (target {target}); load {:.2}; generator v{}",
        load_avg(),
        std::env::var("TLR_GENERATOR_VERSION").unwrap_or_else(|_| "unknown".into())
    );
}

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

fn p95(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 * 0.95).ceil() as usize).clamp(1, v.len()) - 1]
}

fn new_engine(dir: &tempfile::TempDir) -> EngineImpl {
    let cfg = timeline_reviewer_engine::EngineConfig::new(
        dir.path().join("cache"),
        dir.path().join("data"),
    );
    EngineImpl::new(cfg).unwrap()
}

fn open(e: &EngineImpl, p: &std::path::Path) -> (FileId, f64) {
    let t = Instant::now();
    let id = e
        .open_file(p.to_str().unwrap(), std::sync::Arc::new(VecSink::default()))
        .unwrap()
        .file_id;
    (id, t.elapsed().as_secs_f64() * 1000.0)
}

/// Polls the footprint (`FOOTPRINT_LABEL`) every 50 ms and keeps the maximum.
struct Peak {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    peak: std::sync::Arc<std::sync::atomic::AtomicU64>,
    h: std::thread::JoinHandle<()>,
}

impl Peak {
    fn start() -> Self {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let peak = std::sync::Arc::new(AtomicU64::new(0));
        let (s, p) = (stop.clone(), peak.clone());
        let h = std::thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                p.fetch_max(footprint_mb(), Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });
        Self { stop, peak, h }
    }
    fn stop(self) -> u64 {
        use std::sync::atomic::Ordering;
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.h.join();
        self.peak.load(Ordering::Relaxed)
    }
}

/// P4: open a 1.5M-row L2T file fully loaded (sort keys built), peak and after-load memory.
#[test]
#[ignore]
fn p4_load_1_5m_l2t() {
    let p = env_path("TLR_FIXTURE_L2T");
    let sampler = Peak::start();
    let dir = tempfile::tempdir().unwrap();
    let e = new_engine(&dir);
    let (id, ms) = open(&e, &p);
    report("P4 load 1.5M L2T (open_file returns)", ms, "<= 15000 ms");
    let t = Instant::now();
    assert!(e.wait_sort_keys(id, std::time::Duration::from_secs(900)));
    report(
        "P4 background sort-key build after load",
        t.elapsed().as_secs_f64() * 1000.0,
        "background",
    );
    let r = e.set_view_state(id, ViewState::default()).unwrap();
    let schema = e.schema(id).unwrap();
    println!(
        "P4 file type {}, {} rows, {} columns",
        schema.file_type,
        r.row_count,
        schema.columns.len()
    );
    // Settle, then read the footprint after load (the P4 memory target).
    std::thread::sleep(std::time::Duration::from_secs(2));
    let after = footprint_mb();
    let peak = sampler.stop();
    println!(
        "PERF P4 memory: peak {FOOTPRINT_LABEL} {peak} MB, after load {after} MB (target <= 800 MB after load); load {:.2}",
        load_avg()
    );
}

/// P7: auto filter row Contains on 2M rows, a text column and typed columns (the engine matcher).
#[test]
#[ignore]
fn p7_auto_filter_contains() {
    let p = env_path("TLR_FIXTURE");
    let dir = tempfile::tempdir().unwrap();
    let e = new_engine(&dir);
    let (id, _) = open(&e, &p);
    assert!(e.wait_sort_keys(id, std::time::Duration::from_secs(900)));
    let schema = e.schema(id).unwrap();
    let contains = |col: &str, text: &str| ViewState {
        filter: Some(FilterNode::Function {
            name: "Contains".into(),
            args: vec![
                FilterNode::Column { name: col.into() },
                FilterNode::Literal {
                    value: Value::Text(text.into()),
                },
            ],
        }),
        ..ViewState::default()
    };
    let cols: Vec<(String, ColumnType)> = schema
        .columns
        .iter()
        .map(|c| (c.name.clone(), c.ty))
        .collect();
    for (name, label, terms) in [
        ("ParentPath", "text", ["system", "temp", "users", "x", "1"]),
        ("FileName", "text", ["exe", "dll", "a", "sys", "tmp"]),
        ("FileSize", "integer", ["1", "22", "333", "4", "55"]),
        (
            "Created0x10",
            "timestamp",
            ["2015", "2010-03", "12:3", "2021", "07-1"],
        ),
    ] {
        let Some((n, _)) = cols.iter().find(|(c, _)| c == name) else {
            println!("P7 skip {name}: no such column");
            continue;
        };
        let times: Vec<f64> = terms
            .iter()
            .map(|t| {
                let s = Instant::now();
                let r = e.set_view_state(id, contains(n, t)).unwrap();
                let ms = s.elapsed().as_secs_f64() * 1000.0;
                println!(
                    "  P7 {label} {n} Contains {t:?}: {} rows, {ms:.0} ms",
                    r.row_count
                );
                ms
            })
            .collect();
        report(
            &format!("P7 auto filter Contains on {label} column {n}, p95 of 5 terms"),
            p95(times),
            "<= 300 ms",
        );
    }
}

/// P11: the popup on every text column: first open (builds the cached sorted list) and a keystroke,
/// with the distinct count, so the columns with <= 100,000 distinct values can be read off.
#[test]
#[ignore]
fn p11_popup_on_every_text_column() {
    let p = env_path("TLR_FIXTURE");
    let dir = tempfile::tempdir().unwrap();
    let e = new_engine(&dir);
    let (id, _) = open(&e, &p);
    assert!(e.wait_sort_keys(id, std::time::Duration::from_secs(900)));
    let schema = e.schema(id).unwrap();
    for c in schema.columns.iter().filter(|c| c.ty == ColumnType::Text) {
        let t = Instant::now();
        let v = e.column_values(id, &c.name, None, 2000).unwrap();
        let first = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        let k = e.column_values(id, &c.name, Some("e"), 2000).unwrap();
        let key = t.elapsed().as_secs_f64() * 1000.0;
        println!(
            "P11 {:<22} {:>9} distinct  first open {first:>8.1} ms  keystroke {key:>7.1} ms ({} match); load {:.2}",
            c.name,
            v.total,
            k.total,
            load_avg()
        );
    }
}

/// Select-all then Cmd+T on 2M rows: `set_tags` with every line, and the same to untag.
#[test]
#[ignore]
fn p13_select_all_tag_2m() {
    let p = env_path("TLR_FIXTURE");
    let dir = tempfile::tempdir().unwrap();
    let e = new_engine(&dir);
    let (id, _) = open(&e, &p);
    let r = e.set_view_state(id, ViewState::default()).unwrap();
    let n = r.row_count as u32;
    let lines: Vec<u32> = (1..=n).collect();
    let t = Instant::now();
    e.set_tags(id, &lines, true).unwrap();
    report(
        &format!("select-all tag {n} rows (set_tags)"),
        t.elapsed().as_secs_f64() * 1000.0,
        "report",
    );
    let t = Instant::now();
    let tagged = e.tagged_lines(id).unwrap();
    report(
        &format!("tagged_lines after select-all ({} lines)", tagged.len()),
        t.elapsed().as_secs_f64() * 1000.0,
        "report",
    );
    let t = Instant::now();
    e.set_tags(id, &lines, false).unwrap();
    report(
        &format!("select-all untag {n} rows"),
        t.elapsed().as_secs_f64() * 1000.0,
        "report",
    );
}

/// P15: 300 files of 10,000 rows open at once: memory, and the engine side of a tab switch
/// (`set_view_state` plus the first page) at p95.
#[test]
#[ignore]
fn p15_300_files_of_10k_rows() {
    let src = env_path("TLR_FIXTURE_10K");
    let files = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let e = new_engine(&dir);
    let sampler = Peak::start();
    let t = Instant::now();
    let mut ids = Vec::new();
    for k in 0..300 {
        let p = files.path().join(format!("f{k:03}.csv"));
        std::fs::copy(&src, &p).unwrap();
        ids.push(open(&e, &p).0);
    }
    report(
        "P15 open 300 files of 10k rows",
        t.elapsed().as_secs_f64() * 1000.0,
        "n/a",
    );
    std::thread::sleep(std::time::Duration::from_secs(2));
    let after = footprint_mb();
    let mut switch = Vec::new();
    for round in 0..3 {
        for (i, &id) in ids.iter().enumerate() {
            if (i + round) % 3 != 0 {
                continue;
            }
            let schema = e.schema(id).unwrap();
            let t = Instant::now();
            let r = e.set_view_state(id, ViewState::default()).unwrap();
            let b = e
                .fetch_page(FetchPageRequest {
                    file_id: id,
                    generation: r.generation,
                    start: 0,
                    count: 80,
                    columns: schema.columns.iter().map(|c| c.name.clone()).collect(),
                })
                .unwrap();
            assert!(!b.is_empty());
            switch.push(t.elapsed().as_secs_f64() * 1000.0);
        }
    }
    let peak = sampler.stop();
    report(
        &format!(
            "P15 tab switch (set_view_state + first page), p95 of {}",
            switch.len()
        ),
        p95(switch),
        "<= 100 ms",
    );
    println!(
        "PERF P15 memory: peak {FOOTPRINT_LABEL} {peak} MB, after opening {after} MB (target <= 2500 MB); load {:.2}",
        load_avg()
    );
}

/// tle-kbu.65.2: `set_layout` with a Duplicate and a Unique rule on 2M real rows, on a low-cardinality
/// column and on the highest-cardinality one (FileName, about 1.9M distinct values: the worst case
/// for the `GROUP BY ... HAVING count(*) > 1` set), then the first page after it.
#[test]
#[ignore]
fn dup_unique_rule_build_on_2m_rows() {
    let p = env_path("TLR_FIXTURE");
    let dir = tempfile::tempdir().unwrap();
    let e = new_engine(&dir);
    let (id, _) = open(&e, &p);
    let r = e.set_view_state(id, ViewState::default()).unwrap();
    let schema = e.schema(id).unwrap();
    let cols: Vec<String> = schema.columns.iter().map(|c| c.name.clone()).collect();
    for column in ["Extension", "FileName"] {
        let mk = |kind: &str| FormatRule {
            name: format!("{kind} {column}"),
            column: column.into(),
            column_apply_to: None,
            apply_to_row: false,
            enabled: true,
            kind: kind.into(),
            expression: None,
            appearance: Appearance {
                background: Some("#FF0000".into()),
                ..Appearance::default()
            },
            global_copy: false,
        };
        let mut m = e.layout(id).unwrap();
        m.format_rules = vec![mk(FORMAT_RULE_KIND_DUPLICATE), mk(FORMAT_RULE_KIND_UNIQUE)];
        let t = Instant::now();
        e.set_layout(id, m).unwrap();
        report(
            &format!("Duplicate + Unique rules on {column}: set_layout returns"),
            t.elapsed().as_secs_f64() * 1000.0,
            "<= 50 ms (the set builds in the background)",
        );
        // The set is ready when the background build ends: the cost the call used to carry itself.
        assert!(e.wait_aggregates(id, std::time::Duration::from_secs(600)));
        report(
            &format!("Duplicate + Unique rules on {column}: sets ready after set_layout"),
            t.elapsed().as_secs_f64() * 1000.0,
            "report (what set_layout waited for when the build was synchronous)",
        );
        let t = Instant::now();
        let b = e
            .fetch_page(FetchPageRequest {
                file_id: id,
                generation: r.generation,
                start: 0,
                count: 256,
                columns: cols.clone(),
            })
            .unwrap();
        assert!(!b.is_empty());
        report(
            &format!("first page after the rules on {column}"),
            t.elapsed().as_secs_f64() * 1000.0,
            "report",
        );
    }
}
