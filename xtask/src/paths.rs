//! Where things live: the shared target dir, the dev cache, and the project worktrees.
//!
//! Nothing here reads `$HOME` for the target dir: `cargo metadata` reports the directory cargo
//! itself uses, so `.cargo/config.toml` stays the single source of truth (SPEC §4.7).

use std::path::{Path, PathBuf};
use std::process::Command;

/// Overrides the dev cache directory (heavy.lock, fixtures). Tests set it, together with
/// `ENV_DEV_CACHE_TEST=1`: without that opt-in the override is ignored, so a stray or hostile
/// `TLR_DEV_CACHE` cannot point a normal `cargo xtask heavy` at a private lock.
pub const ENV_DEV_CACHE: &str = "TLR_DEV_CACHE";
/// The opt-in that makes `ENV_DEV_CACHE` count. Only tests and their scratch harnesses set it.
pub const ENV_DEV_CACHE_TEST: &str = "TLR_DEV_CACHE_TEST";
/// Overrides the worktree list, `:`-separated. Tests set it.
pub const ENV_WORKTREES: &str = "TLR_WORKTREES";

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").expect("HOME not set"))
}

/// `~/Library/Caches/TimelineReviewer-dev`: heavy.lock and fixtures live here (SPEC §4.7).
pub fn dev_cache() -> PathBuf {
    let opted_in = std::env::var_os(ENV_DEV_CACHE_TEST).is_some_and(|v| v == "1");
    std::env::var_os(ENV_DEV_CACHE)
        .filter(|_| opted_in)
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join("Library/Caches/TimelineReviewer-dev"))
}

pub fn heavy_lock_path() -> PathBuf {
    dev_cache().join("heavy.lock")
}

pub fn fixtures_dir() -> PathBuf {
    dev_cache().join("fixtures")
}

struct Metadata {
    target_directory: PathBuf,
    workspace_root: PathBuf,
}

fn cargo_metadata() -> Result<Metadata, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .output()
        .map_err(|e| format!("cannot run cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("bad cargo metadata: {e}"))?;
    let field = |k: &str| {
        v[k].as_str()
            .map(PathBuf::from)
            .ok_or_else(|| format!("cargo metadata has no {k}"))
    };
    Ok(Metadata {
        target_directory: field("target_directory")?,
        workspace_root: field("workspace_root")?,
    })
}

/// The shared target dir: `CARGO_TARGET_DIR` when set, else what `cargo metadata` reports.
pub fn target_dir() -> Result<PathBuf, String> {
    if let Some(d) = std::env::var_os("CARGO_TARGET_DIR") {
        return Ok(PathBuf::from(d));
    }
    cargo_metadata().map(|m| m.target_directory)
}

/// Root of the project worktree this xtask was built from.
fn workspace_root() -> Result<PathBuf, String> {
    cargo_metadata().map(|m| m.workspace_root)
}

/// Every worktree of this project: the `TLR_WORKTREES` override, else the workspace root plus
/// `git worktree list` (read-only).
pub fn worktrees() -> Vec<PathBuf> {
    if let Some(v) = std::env::var_os(ENV_WORKTREES) {
        return std::env::split_paths(&v)
            .filter(|p| !p.as_os_str().is_empty())
            .collect();
    }
    let mut out: Vec<PathBuf> = Vec::new();
    if let Ok(root) = workspace_root() {
        let listed = Command::new("git")
            .current_dir(&root)
            .args(["worktree", "list", "--porcelain"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .unwrap_or_default();
        for line in listed.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                out.push(PathBuf::from(p));
            }
        }
        if !out.contains(&root) {
            out.push(root);
        }
    }
    out
}

pub fn is_under(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|r| path.starts_with(r))
}
