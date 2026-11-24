// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! Scan-time measurement on a generated typed fixture (M9 perf lever, 3b). Ignored; run with
//! `TLR_FIXTURE=<mft csv> cargo xtask heavy -- cargo test -p timeline-reviewer-filetypes --release --test perf_scan -- --ignored --nocapture`.
//! Prints the scan time, the row count, and the load average.

use timeline_reviewer_core::{RecordIndex, SourceFile};
use timeline_reviewer_filetypes::loader::VecSink;

fn load_avg() -> f64 {
    let mut a = [0f64; 3];
    // SAFETY: getloadavg writes up to 3 doubles into `a`.
    unsafe { libc::getloadavg(a.as_mut_ptr(), 3) };
    a[0]
}

#[test]
#[ignore]
fn scan_time_on_the_typed_fixture() {
    let Some(path) = std::env::var_os("TLR_FIXTURE") else {
        eprintln!("TLR_FIXTURE not set; skipping");
        return;
    };
    let path = path.to_str().unwrap().to_string();
    let opened = timeline_reviewer_filetypes::open(&path).unwrap();
    println!("type: {}", opened.def.id.0);
    let size = std::fs::metadata(&path).unwrap().len();
    let src = SourceFile {
        path: path.clone(),
        size,
        mtime: 0,
    };
    // The sequential half alone: finding record boundaries.
    let t = std::time::Instant::now();
    let mut n = 0u64;
    timeline_reviewer_filetypes::csv::for_each_record(
        &path,
        b',',
        timeline_reviewer_filetypes::csv::CsvMode::Standard,
        |_, _| {
            n += 1;
            true
        },
    )
    .unwrap();
    println!(
        "PERF boundaries only: {:.0} ms, {n} records; load {:.2}",
        t.elapsed().as_secs_f64() * 1000.0,
        load_avg()
    );
    for run in 0..3 {
        let mut index = RecordIndex::default();
        let mut sink = VecSink::default();
        let t = std::time::Instant::now();
        opened
            .loader
            .scan(&src, opened.def, &mut index, &mut sink)
            .unwrap();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        println!(
            "PERF scan run {run}: {ms:.0} ms, {} rows, {} messages, {size} bytes; load {:.2}",
            index.len(),
            sink.0.len(),
            load_avg()
        );
    }
}
