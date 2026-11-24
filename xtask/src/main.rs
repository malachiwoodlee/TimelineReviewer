//! `cargo xtask disk-check | clean-heavy | heavy | check-registry | gen-filetypes` (SPEC §4.7, §4.8, §3.5.4).

mod filetype_gen;
mod heavy;
mod paths;
mod procs;
mod registry;
mod wintz_gen;

use clap::{Parser, Subcommand};
use heavy::HeavyLock;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicI32, Ordering};

/// `disk-check` warns when the shared target dir grows past this (SPEC §4.7); the
/// `TLR_TARGET_WARN_GB` env var overrides it so tests need not write 8 GB.
const TARGET_WARN_GB: f64 = 8.0;

/// `clean-heavy` also deletes `target/*/deps` files not modified in this many days;
/// `TLR_TARGET_STALE_DAYS` overrides it. Cargo rebuilds anything it finds missing.
const STALE_DEPS_DAYS: u64 = 7;

/// Headroom kept free beyond a step's own budget (SPEC §4.7).
const HEADROOM_GB: f64 = 3.0;

#[derive(Parser)]
#[command(name = "xtask")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Fail when free space is below `--need` GB plus 3 GB.
    DiskCheck {
        #[arg(long)]
        need: f64,
    },
    /// Delete incremental, release, per-architecture and fixture directories; print sizes.
    /// Refuses while the heavy lock is held or a TimelineReviewer process runs.
    CleanHeavy {
        /// Delete anyway, after printing what will go and which processes were found.
        /// Scripts never pass this.
        #[arg(long)]
        force: bool,
        /// Print the plan and delete nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Run a command while holding heavy.lock.
    Heavy {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
    },
    /// Fail when a package manifest, lockfile or .npmrc names a registry other than the required one
    /// (public npm, or the one in TLR_REQUIRED_REGISTRY) or holds a literal auth token.
    CheckRegistry {
        /// Tree to scan (default: the workspace root).
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Regenerate the file-type table, its JSON twin and the acknowledgements from the pinned
    /// TLEFilePlugins snapshot.
    GenFiletypes {
        /// Write nothing; exit non-zero on any difference from the checked-in outputs.
        #[arg(long)]
        check: bool,
        /// Read the TLEFilePlugins snapshot from this directory (default: third_party/TLEFilePlugins).
        #[arg(long)]
        source: Option<PathBuf>,
    },
    /// Regenerate crates/core/src/wintz_data.rs (Windows-shaped time zone rules) from the
    /// vendored tzdata and CLDR.
    GenWintz {
        /// Write nothing; exit non-zero on any difference from the checked-in output.
        #[arg(long)]
        check: bool,
        /// The `zic` that compiles the tzdata (default: `zic` on PATH).
        #[arg(long, default_value = "zic")]
        zic: String,
    },
}

/// Kilobytes used by a path, from `du -sk` (0 when missing).
fn du_kb(p: &Path) -> u64 {
    if !p.exists() {
        return 0;
    }
    Command::new("du")
        .args(["-sk"])
        .arg(p)
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.split_whitespace().next().and_then(|n| n.parse().ok()))
        .unwrap_or(0)
}

/// Free gigabytes on the volume holding `p`, from `df -k`.
fn free_gb(p: &Path) -> Option<f64> {
    let probe = if p.exists() {
        p.to_path_buf()
    } else {
        paths::dev_cache()
    };
    let probe = if probe.exists() {
        probe
    } else {
        PathBuf::from("/")
    };
    let out = Command::new("df").args(["-k"]).arg(&probe).output().ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let line = text.lines().nth(1)?;
    let avail_kb: f64 = line.split_whitespace().nth(3)?.parse().ok()?;
    Some(avail_kb / 1024.0 / 1024.0)
}

fn gb(kb: u64) -> f64 {
    kb as f64 / 1024.0 / 1024.0
}

fn disk_check(need: f64) -> ExitCode {
    let target = match paths::target_dir() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("disk-check: {e}");
            return ExitCode::from(2);
        }
    };
    let Some(free) = free_gb(&target) else {
        eprintln!("disk-check: could not read free space");
        return ExitCode::from(2);
    };
    let required = need + HEADROOM_GB;
    println!(
        "target dir: {} ({:.2} GB used)",
        target.display(),
        gb(du_kb(&target))
    );
    let used = gb(du_kb(&target));
    let warn_at = std::env::var("TLR_TARGET_WARN_GB")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(TARGET_WARN_GB);
    if used > warn_at {
        eprintln!(
            "disk-check: WARN, target dir is {used:.2} GB (over {warn_at} GB); \
             running clean-heavy (it refuses while another build holds heavy.lock)"
        );
        // A refusal is not a failure here: the cap is enforced the next time nobody builds.
        if clean_heavy(false, false) != ExitCode::SUCCESS {
            eprintln!(
                "disk-check: WARN, clean-heavy did not finish; target dir stays over the cap"
            );
        }
    }
    println!(
        "free: {free:.2} GB; need {need:.2} GB + {HEADROOM_GB:.0} GB headroom = {required:.2} GB"
    );
    if free < required {
        eprintln!("disk-check: FAIL, not enough free space");
        return ExitCode::FAILURE;
    }
    println!("disk-check: ok");
    ExitCode::SUCCESS
}

/// Owner pid of a fixture subfolder named `<worktree>-<pid>`.
fn fixture_owner(name: &str) -> Option<u32> {
    name.rsplit_once('-')?.1.parse().ok()
}

struct Plan {
    delete: Vec<PathBuf>,
    kept: Vec<(PathBuf, String)>,
    /// Stale `deps` files, removed one by one and reported as a total.
    stale: Vec<PathBuf>,
}

/// Files directly under `target/*/deps` whose mtime is older than the stale-days limit,
/// skipping anything under a directory already planned for deletion.
fn stale_deps(target: &Path, planned: &[PathBuf]) -> Vec<PathBuf> {
    let days = std::env::var("TLR_TARGET_STALE_DAYS")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(STALE_DEPS_DAYS as f64);
    let limit = std::time::Duration::from_secs_f64(days * 86_400.0);
    let now = std::time::SystemTime::now();
    let mut out = Vec::new();
    let Ok(profiles) = std::fs::read_dir(target) else {
        return out;
    };
    for profile in profiles.flatten() {
        let deps = profile.path().join("deps");
        if planned.iter().any(|p| deps.starts_with(p)) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(&deps) else {
            continue;
        };
        for f in files.flatten() {
            let old = f
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|age| age > limit);
            if old {
                out.push(f.path());
            }
        }
    }
    out
}

/// Drops every path that lies under another planned path (`release` swallows
/// `release/incremental`), so nothing is removed or counted twice.
fn drop_nested(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for p in &paths {
        if !paths.iter().any(|q| q != p && p.starts_with(q)) && !out.contains(p) {
            out.push(p.clone());
        }
    }
    out
}

fn plan(target: &Path, force: bool) -> Plan {
    let mut delete: Vec<PathBuf> = vec![
        target.join("release"),
        target.join("universal-apple-darwin"),
    ];
    for triple in ["aarch64-apple-darwin", "x86_64-apple-darwin"] {
        delete.push(target.join(triple));
    }
    if let Ok(rd) = std::fs::read_dir(target) {
        for e in rd.flatten() {
            delete.push(e.path().join("incremental"));
        }
    }
    delete.retain(|p| p.exists());
    delete = drop_nested(delete);
    let stale = stale_deps(target, &delete);
    let mut kept = Vec::new();
    if let Ok(rd) = std::fs::read_dir(paths::fixtures_dir()) {
        for e in rd.flatten() {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            match fixture_owner(&name) {
                _ if force => delete.push(path),
                Some(pid) if !procs::pid_alive(pid) => delete.push(path),
                Some(pid) => kept.push((path, format!("owner pid {pid} is still running"))),
                None => kept.push((path, "no owner pid in the name".to_owned())),
            }
        }
    }
    Plan {
        delete: drop_nested(delete),
        kept,
        stale,
    }
}

fn clean_heavy(force: bool, dry_run: bool) -> ExitCode {
    let target = match paths::target_dir() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("clean-heavy: {e}");
            return ExitCode::from(2);
        }
    };
    let worktrees = paths::worktrees();
    let lock = HeavyLock::try_acquire("xtask clean-heavy");
    let found = procs::blockers(&worktrees, &target);

    let mut refuse = false;
    if let Err(h) = &lock {
        eprintln!("clean-heavy: heavy.lock is held by {}", h.describe());
        refuse = true;
    }
    for p in &found {
        eprintln!("clean-heavy: running process {} {}", p.pid, p.command);
        refuse = true;
    }
    if refuse && !force {
        eprintln!("clean-heavy: refusing; nothing was deleted. Wait for them, or pass --force.");
        return ExitCode::FAILURE;
    }
    if refuse {
        eprintln!("clean-heavy: --force given; deleting despite the holder and processes above");
    }

    let plan = plan(&target, force);
    let fixtures = paths::fixtures_dir();
    let before = du_kb(&target) + du_kb(&fixtures);
    for d in &plan.delete {
        println!("will delete {} ({:.2} GB)", d.display(), gb(du_kb(d)));
    }
    for (d, why) in &plan.kept {
        println!("keeping {} ({why})", d.display());
    }
    let stale_kb: u64 = plan
        .stale
        .iter()
        .filter_map(|p| p.metadata().ok())
        .map(|m| m.len() / 1024)
        .sum();
    if !plan.stale.is_empty() {
        println!(
            "will delete {} stale deps files ({:.2} GB)",
            plan.stale.len(),
            gb(stale_kb)
        );
    }
    if dry_run {
        println!("dry run: nothing deleted");
        return ExitCode::SUCCESS;
    }
    let mut failed = false;
    for f in &plan.stale {
        let r = if f.is_dir() {
            std::fs::remove_dir_all(f)
        } else {
            std::fs::remove_file(f)
        };
        match r {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                eprintln!("could not remove {}: {e}", f.display());
                failed = true;
            }
        }
    }
    for d in &plan.delete {
        match std::fs::remove_dir_all(d) {
            Ok(()) => println!("removed {}", d.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                println!("already gone {}", d.display());
            }
            Err(e) => {
                eprintln!("could not remove {}: {e}", d.display());
                failed = true;
            }
        }
    }
    let after = du_kb(&target) + du_kb(&fixtures);
    println!(
        "target + fixtures: {:.2} GB before, {:.2} GB after",
        gb(before),
        gb(after)
    );
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

static CHILD: AtomicI32 = AtomicI32::new(0);

extern "C" fn forward_signal(sig: libc::c_int) {
    let child = CHILD.load(Ordering::Relaxed);
    if child > 0 {
        // SAFETY: kill is async-signal-safe.
        unsafe { libc::kill(child, sig) };
    }
}

/// Runs `command` while holding heavy.lock. The child inherits the lock descriptor, so the
/// lock lasts as long as the command even if xtask is killed. Ctrl-C reaches the child through
/// the terminal's process group; xtask ignores it and waits, then releases the lock.
fn heavy(command: &[String]) -> ExitCode {
    let text = command.join(" ");
    let lock = match HeavyLock::acquire_blocking(&text) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("heavy: {e}");
            return ExitCode::from(2);
        }
    };
    let fd = lock.raw_fd();
    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..]);
    if fd.is_some() {
        // Nested acquirers in the child see this and skip the lock (heavy::ENV_LOCK_HELD).
        cmd.env(heavy::ENV_LOCK_HELD, std::process::id().to_string());
    }
    // SAFETY: only async-signal-safe libc calls (fcntl, signal) run between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if let Some(fd) = fd {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
            }
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        });
    }
    // SAFETY: installing handlers before spawning; the handler only calls kill.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(
            libc::SIGTERM,
            forward_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGHUP,
            forward_signal as *const () as libc::sighandler_t,
        );
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("heavy: cannot run `{text}`: {e}");
            return ExitCode::from(127);
        }
    };
    CHILD.store(i32::try_from(child.id()).unwrap_or(0), Ordering::Relaxed);
    let status = child.wait();
    drop(lock);
    match status {
        Ok(s) => {
            use std::os::unix::process::ExitStatusExt;
            let code = s
                .code()
                .or_else(|| s.signal().map(|n| 128 + n))
                .unwrap_or(1);
            ExitCode::from(u8::try_from(code).unwrap_or(1))
        }
        Err(e) => {
            eprintln!("heavy: wait failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn check_registry(root: Option<PathBuf>) -> ExitCode {
    let root = match root {
        Some(r) => r,
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".."),
    };
    let problems = registry::check(&root);
    if problems.is_empty() {
        println!("check-registry: ok ({})", root.display());
        ExitCode::SUCCESS
    } else {
        for p in &problems {
            eprintln!("check-registry: {p}");
        }
        ExitCode::FAILURE
    }
}

fn gen_filetypes(check: bool, source: Option<PathBuf>) -> ExitCode {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    match filetype_gen::run(&root, check, source.as_deref()) {
        Ok(r) => {
            println!(
                "gen-filetypes: ok{} ({r:?})",
                if check { " (check)" } else { "" }
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("gen-filetypes: {e}");
            ExitCode::FAILURE
        }
    }
}

fn gen_wintz(check: bool, zic: &str) -> ExitCode {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    match wintz_gen::run(&root, check, zic) {
        Ok(n) => {
            println!(
                "gen-wintz: ok{} ({n} bytes, {})",
                if check { " (check)" } else { "" },
                wintz_gen::OUT
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("gen-wintz: {e}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    match Cli::parse().cmd {
        Cmd::DiskCheck { need } => disk_check(need),
        Cmd::CleanHeavy { force, dry_run } => clean_heavy(force, dry_run),
        Cmd::Heavy { command } => heavy(&command),
        Cmd::CheckRegistry { root } => check_registry(root),
        Cmd::GenFiletypes { check, source } => gen_filetypes(check, source),
        Cmd::GenWintz { check, zic } => gen_wintz(check, &zic),
    }
}
