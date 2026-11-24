//! timeline-reviewer-bench: data generators (M2, M9) and the runner for the engine perf tests.

#[path = "gen/mod.rs"]
mod datagen;

use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Parser)]
#[command(name = "timeline-reviewer-bench")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Write a generated fixture.
    Gen {
        #[command(subcommand)]
        kind: GenKind,
    },
    /// Run one engine perf test (SPEC §4.6) under the heavy lock: checks free disk (>= 10 GiB),
    /// prints `uptime`, generates the fixture, runs the ignored test in release, prints
    /// `uptime` again, and deletes the fixture. Run it from the workspace root.
    Perf {
        #[command(subcommand)]
        test: PerfTest,
    },
}

#[derive(Subcommand)]
enum PerfTest {
    /// P3: open the 2M-row MFT file fully loaded (also P6 sorts, P10 groups, P17 pages).
    P3(PerfArgs),
    /// P8: tab search in Filter mode, 2M rows x 35 columns, word and digit/date terms.
    P8(PerfArgs),
    /// P4: open a 1.5M-row L2T (Plaso L2TCsv) file fully loaded, with its memory after load.
    P4(PerfArgs),
    /// P9: find across files, 21 terms over a 1.5M-row L2T file.
    P9(PerfArgs),
    /// P14: export 1M rows to CSV and XLSX (a synthetic row source, so no fixture).
    P14(PerfArgs),
}

#[derive(clap::Args)]
struct PerfArgs {
    /// Rows to generate (default: 2,000,000 for P3/P8, 1,500,000 for P9).
    #[arg(long)]
    rows: Option<u64>,
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Test-name filter passed to `cargo test` (default: `p3_`, `p8_`, `p9_`, `p14_`).
    #[arg(long)]
    filter: Option<String>,
    /// Keep the fixture afterwards.
    #[arg(long)]
    keep: bool,
}

#[derive(Subcommand)]
enum GenKind {
    /// MFT-shaped CSV, 35 columns, about 500 bytes a row (the "2M MFT file" of SPEC §4.6).
    Mft {
        #[arg(long, default_value_t = 2_000_000)]
        rows: u64,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        /// Output path. Default: the per-owner fixture directory (SPEC §4.7).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Single-sheet XLSX. 1048575 rows plus the header is Excel's limit.
    Xlsx {
        #[arg(long, default_value_t = 1_048_575)]
        rows: u64,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// log2timeline (Plaso L2TCsv) CSV, 17 columns, about 600 bytes a row (the "L2T file" of P4 and P9).
    L2t {
        #[arg(long, default_value_t = 1_500_000)]
        rows: u64,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// EvtxECmd-shaped CSV, 27 columns, JSON Payload, about 900 bytes a row.
    Evtx {
        #[arg(long, default_value_t = 2_000_000)]
        rows: u64,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

/// `<dev cache>/fixtures/<worktree>-<owner pid>/`. The owner is the calling shell (our parent),
/// the way `cargo xtask clean-heavy` reads the folder name (SPEC §4.7).
fn fixture_dir() -> PathBuf {
    let cache = std::env::var_os("TLR_DEV_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("HOME not set"))
                .join("Library/Caches/TimelineReviewer-dev")
        });
    let wt = std::env::current_dir()
        .ok()
        .and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "worktree".into());
    // SAFETY: getppid has no preconditions.
    let owner = unsafe { libc::getppid() };
    cache.join("fixtures").join(format!("{wt}-{owner}"))
}

fn resolve(out: Option<PathBuf>, default_name: String) -> std::io::Result<PathBuf> {
    let p = out.unwrap_or_else(|| fixture_dir().join(default_name));
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    Ok(p)
}

fn report(kind: &str, path: &Path, rows: u64, seed: u64, started: Instant) {
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    println!(
        "generated {kind}: {} rows, {bytes} bytes, seed {seed}, generator v{}, {:.1}s\n{}",
        rows,
        datagen::GENERATOR_VERSION,
        started.elapsed().as_secs_f64(),
        path.display()
    );
}

/// Free bytes on the volume holding `path` (or its nearest existing parent).
fn free_bytes(path: &Path) -> std::io::Result<u64> {
    let mut p = path;
    while !p.exists() {
        p = p.parent().unwrap_or(Path::new("/"));
    }
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` a valid out-pointer.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(st.f_bavail as u64 * st.f_frsize as u64)
}

const MIN_FREE_BYTES: u64 = 10 << 30;

fn uptime() {
    let _ = std::process::Command::new("uptime").status();
}

fn perf(test: PerfTest) -> std::io::Result<()> {
    let (name, default_rows, l2t, args) = match test {
        PerfTest::P3(a) => ("p3", 2_000_000, false, a),
        PerfTest::P4(a) => ("p4", 1_500_000, true, a),
        PerfTest::P8(a) => ("p8", 2_000_000, false, a),
        PerfTest::P9(a) => ("p9", 1_500_000, true, a),
        PerfTest::P14(a) => ("p14", 0, false, a),
    };
    let dir = fixture_dir();
    let free = free_bytes(&dir)?;
    if free < MIN_FREE_BYTES {
        return Err(std::io::Error::other(format!(
            "only {:.1} GiB free; perf runs need at least 10 GiB",
            free as f64 / (1u64 << 30) as f64
        )));
    }
    println!(
        "== {name}: {:.1} GiB free; load before:",
        free as f64 / (1u64 << 30) as f64
    );
    uptime();
    let rows = args.rows.unwrap_or(default_rows);
    let mut fixture = None;
    if name != "p14" {
        let path = resolve(None, format!("{name}-{rows}.csv"))?;
        let mut w = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&path)?);
        if l2t {
            datagen::l2t::generate(&mut w, rows, args.seed)?;
        } else {
            datagen::mft::generate(&mut w, rows, args.seed)?;
        }
        std::io::Write::flush(&mut w)?;
        drop(w);
        fixture = Some(path);
    }
    let filter = args.filter.unwrap_or_else(|| format!("{name}_"));
    let mut cmd = std::process::Command::new("cargo");
    cmd.args([
        "xtask",
        "heavy",
        "--",
        "cargo",
        "test",
        "-p",
        "timeline-reviewer-engine",
    ])
    .args([
        "--release",
        "--test",
        "perf",
        "--",
        "--ignored",
        "--nocapture",
    ])
    .args(["--test-threads=1", &filter])
    .env(
        "TLR_GENERATOR_VERSION",
        datagen::GENERATOR_VERSION.to_string(),
    );
    if let Some(f) = &fixture {
        cmd.env("TLR_FIXTURE", f);
    }
    let status = cmd.status();
    println!("== {name}: load after:");
    uptime();
    if !args.keep {
        let _ = std::fs::remove_dir_all(&dir);
    }
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(std::io::Error::other(format!("perf test failed: {s}"))),
        Err(e) => Err(e),
    }
}

fn main() -> std::io::Result<()> {
    let kind = match Cli::parse().cmd {
        Cmd::Gen { kind } => kind,
        Cmd::Perf { test } => return perf(test),
    };
    let t0 = Instant::now();
    match kind {
        GenKind::Mft { rows, seed, out } => {
            let path = resolve(out, format!("mft-{rows}.csv"))?;
            let mut w = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&path)?);
            datagen::mft::generate(&mut w, rows, seed)?;
            std::io::Write::flush(&mut w)?;
            report("mft", &path, rows, seed, t0);
        }
        GenKind::L2t { rows, seed, out } => {
            let path = resolve(out, format!("l2t-{rows}.csv"))?;
            let mut w = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&path)?);
            datagen::l2t::generate(&mut w, rows, seed)?;
            std::io::Write::flush(&mut w)?;
            report("l2t", &path, rows, seed, t0);
        }
        GenKind::Evtx { rows, seed, out } => {
            let path = resolve(out, format!("evtx-{rows}.csv"))?;
            let mut w = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&path)?);
            datagen::evtx::generate(&mut w, rows, seed)?;
            std::io::Write::flush(&mut w)?;
            report("evtx", &path, rows, seed, t0);
        }
        GenKind::Xlsx { rows, seed, out } => {
            let path = resolve(out, format!("sheet-{rows}.xlsx"))?;
            datagen::xlsx::generate_xlsx(&path, rows, seed).map_err(std::io::Error::other)?;
            report("xlsx", &path, rows, seed, t0);
        }
    }
    Ok(())
}
