//! Heavy acceptance runs, ignored by default (SPEC §4.6, §4.7). They read fixtures that
//! `timeline-reviewer-bench gen` wrote, named by environment variable, and run one per process:
//!
//! ```text
//! cargo xtask heavy -- cargo run -p timeline-reviewer-bench -- gen mft --rows 2000000 --out $F/mft.csv
//! cargo xtask heavy -- cargo run -p timeline-reviewer-bench -- gen xlsx --out $F/sheet.xlsx
//! TLR_MFT_FIXTURE=$F/mft.csv   cargo xtask heavy -- cargo test -p timeline-reviewer-ingest --release \
//!     --test perf -- --ignored --exact --nocapture mft_2m_index_within_5s
//! TLR_XLSX_FIXTURE=$F/sheet.xlsx cargo xtask heavy -- cargo test -p timeline-reviewer-ingest --release \
//!     --test perf -- --ignored --exact --nocapture xlsx_1048576_rows_peak_memory_within_1gb
//! ```

mod common;
use common::*;
use std::path::PathBuf;
use std::time::Instant;
use timeline_reviewer_ingest::scan::{ScanOptions, scan};
use timeline_reviewer_ingest::{IngestError, OpenOptions, Origin, open};

fn fixture(var: &str) -> PathBuf {
    PathBuf::from(
        std::env::var_os(var).unwrap_or_else(|| panic!("set {var} to a generated fixture")),
    )
}

/// Peak resident set size of this process so far, in bytes (macOS reports bytes).
fn peak_rss_bytes() -> u64 {
    // SAFETY: getrusage fills the zeroed struct for RUSAGE_SELF.
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) }, 0);
    ru.ru_maxrss as u64
}

#[test]
#[ignore = "needs TLR_MFT_FIXTURE (2M-row MFT CSV from bench gen)"]
fn mft_2m_index_within_5s() {
    let path = fixture("TLR_MFT_FIXTURE");
    let f = std::fs::File::open(&path).unwrap();
    // SAFETY: read-only map of a fixture nobody else writes.
    let map = unsafe { memmap2::Mmap::map(&f) }.unwrap();
    let mut times = Vec::new();
    for _ in 0..10 {
        let t = Instant::now();
        let s = scan(&map, &ScanOptions::new(b',')).unwrap();
        times.push(t.elapsed().as_secs_f64());
        assert_eq!(s.index.len(), 2_000_000);
        assert_eq!(s.header.len(), 35);
        assert_eq!(s.ragged_rows, 0);
    }
    times.sort_by(f64::total_cmp);
    // p95 over 10 runs is the slowest run.
    eprintln!(
        "scan of {} bytes: sorted times {times:.2?}, p95 {:.2}s",
        map.len(),
        times[9]
    );
    assert!(times[9] <= 5.0, "p95 {:.2}s exceeds 5 s", times[9]);

    // The full open path (encoding sniff, delimiter, scan) on the same file.
    let c = cache();
    let t = Instant::now();
    let o = open(&path, &OpenOptions::new(c.path())).unwrap();
    eprintln!(
        "open(): {:.2}s, {} records, origin {:?}",
        t.elapsed().as_secs_f64(),
        o.index.len(),
        o.origin
    );
    assert_eq!(o.origin, Origin::Local);
}

#[test]
#[ignore = "needs TLR_XLSX_FIXTURE (1,048,576-row XLSX from bench gen)"]
fn xlsx_1048576_rows_peak_memory_within_1gb() {
    let path = fixture("TLR_XLSX_FIXTURE");
    let c = cache();
    let before = peak_rss_bytes();
    let t = Instant::now();
    let o = match open(&path, &OpenOptions::new(c.path())) {
        Ok(o) => o,
        Err(IngestError::Excel(e)) => panic!("excel: {e}"),
        Err(e) => panic!("{e}"),
    };
    let peak = peak_rss_bytes();
    eprintln!(
        "xlsx -> tsv + index: {:.1}s, {} data rows, peak RSS {:.0} MiB (before {:.0} MiB), tsv {} bytes",
        t.elapsed().as_secs_f64(),
        o.index.len(),
        peak as f64 / 1048576.0,
        before as f64 / 1048576.0,
        o.byte_len()
    );
    // 1,048,576 sheet rows = header + 1,048,575 data rows.
    assert_eq!(o.index.len(), 1_048_575);
    assert_eq!(o.header[0], "EntryNumber");
    assert_eq!(field(&o, 1_048_575, 0), "1048575");
    assert!(peak <= 1 << 30, "peak RSS {peak} bytes exceeds 1 GiB");
}

/// Writes `n` copies of `chunk` to `path` (a 1 MiB chunk keeps the writer small).
fn write_repeated(path: &std::path::Path, head: &[u8], chunk: &[u8], n: usize) {
    use std::io::Write;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    f.write_all(head).unwrap();
    for _ in 0..n {
        f.write_all(chunk).unwrap();
    }
    f.flush().unwrap();
}

/// A 400 MiB file whose last record opens a quote that never closes: the record swallows the
/// rest of the file. The scan must cost offsets, not bytes. Run alone, in release:
///
/// ```text
/// cargo xtask heavy -- cargo test -p timeline-reviewer-ingest --release --test perf -- \
///     --ignored --exact --nocapture unbalanced_quote_400mib_peak_rss_under_200mib
/// ```
#[test]
#[ignore = "writes a 400 MiB fixture; needs >= 10 GiB free; run alone"]
fn unbalanced_quote_400mib_peak_rss_under_200mib() {
    let (src, cache_dir) = (cache(), cache());
    let p = src.path().join("unbalanced.csv");
    let mut head = b"id,name,note\n".to_vec();
    for i in 1..=1000 {
        head.extend_from_slice(format!("{i},row{i},fine\n").as_bytes());
    }
    head.extend_from_slice(b"1001,open,\"");
    let line = b"line of text that is never quoted again, with commas, and more text\n";
    let chunk: Vec<u8> = line.iter().copied().cycle().take(1 << 20).collect();
    write_repeated(&p, &head, &chunk, 400);
    let size = std::fs::metadata(&p).unwrap().len();
    assert!(size > 400 << 20);
    let before = peak_rss_bytes();
    let t = Instant::now();
    let o = open(&p, &OpenOptions::new(cache_dir.path())).unwrap();
    let scan_s = t.elapsed().as_secs_f64();
    assert_eq!(o.index.len(), 1001);
    // Page time: the giant record is read capped and parsed.
    let rec = o.record(1001).unwrap();
    assert_eq!(rec.len(), timeline_reviewer_ingest::scan::MAX_RECORD_BYTES);
    let mut sc = timeline_reviewer_ingest::scan::Scratch::new(o.delimiter);
    sc.parse(&rec);
    assert_eq!(sc.nfields(), 3);
    assert_eq!(field(&o, 1000, 1), "row1000");
    let peak = peak_rss_bytes();
    eprintln!(
        "unbalanced quote: {size} bytes opened in {scan_s:.2}s, peak RSS {:.0} MiB (before {:.0} MiB)",
        peak as f64 / 1048576.0,
        before as f64 / 1048576.0
    );
    assert!(
        peak < 200 << 20,
        "peak RSS {peak} bytes is not under 200 MiB"
    );
}

/// `clonefile(2)` of a 1 GB file: the open's snapshot cost. Prints the timings.
///
/// ```text
/// cargo xtask heavy -- cargo test -p timeline-reviewer-ingest --release --test perf -- \
///     --ignored --exact --nocapture clonefile_1gb_timing
/// ```
#[test]
#[ignore = "writes a 1 GB fixture; needs >= 10 GiB free; run alone"]
fn clonefile_1gb_timing() {
    let (src, cache_dir) = (cache(), cache());
    let p = src.path().join("one-gb.csv");
    let row = b"1,some,fixture,text,for,the,clone,timing,test,0123456789abcdef\n";
    let chunk: Vec<u8> = row.iter().copied().cycle().take(1 << 20).collect();
    write_repeated(&p, b"a,b,c,d,e,f,g,h,i,j\n", &chunk, 1000);
    let size = std::fs::metadata(&p).unwrap().len();
    assert!(size >= 1_000_000_000);
    let dst = cache_dir.path().join("clone.csv");
    let mut times = Vec::new();
    for i in 0..5 {
        let d = dst.with_extension(format!("{i}"));
        let t = Instant::now();
        let held = std::fs::File::open(&p).unwrap();
        timeline_reviewer_ingest::source::clone_file(&held, &d).unwrap();
        times.push(t.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(std::fs::metadata(&d).unwrap().len(), size);
        std::fs::remove_file(&d).unwrap();
    }
    eprintln!("clonefile of {size} bytes: {times:.2?} ms");
    let t = Instant::now();
    let o = open(&p, &OpenOptions::new(cache_dir.path())).unwrap();
    eprintln!(
        "full open (clone + sniff + delimiter + scan): {:.2}s, snapshot {:?}, {} records, peak RSS {:.0} MiB",
        t.elapsed().as_secs_f64(),
        o.snapshot,
        o.index.len(),
        peak_rss_bytes() as f64 / 1048576.0
    );
    assert_eq!(o.snapshot, timeline_reviewer_ingest::Snapshot::Clone);
    assert!(
        times.iter().all(|&ms| ms < 1000.0),
        "clone took over a second"
    );
}
