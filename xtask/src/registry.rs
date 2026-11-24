//! `cargo xtask check-registry`: JavaScript packages come from one registry, and no file holds a
//! token. The required registry is the public npm registry unless `TLR_REQUIRED_REGISTRY` names
//! another one (a private mirror). When it names one, any checked file that names the public
//! registry fails; when it is unset, `.npmrc` (optional) may only set the public registry.

use std::path::{Path, PathBuf};

pub const PUBLIC_REGISTRY: &str = "https://registry.npmjs.org/";
/// Names a private registry that replaces the public one for this check.
pub const ENV_REQUIRED_REGISTRY: &str = "TLR_REQUIRED_REGISTRY";
const PUBLIC_HOST: &str = "registry.npmjs.org";

/// The registry URL the check requires, with a trailing slash.
pub fn required_registry() -> String {
    let mut r = std::env::var(ENV_REQUIRED_REGISTRY)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| PUBLIC_REGISTRY.to_owned());
    if !r.ends_with('/') {
        r.push('/');
    }
    r
}

/// Directories the scan skips: dependencies, build output, reference inputs, and the throwaway
/// M0 spike (it has its own workspace and is deleted after the gate).
const SKIP_DIRS: [&str; 9] = [
    "node_modules",
    "target",
    ".git",
    "rea",
    "TimelineExplorer",
    "third_party",
    "ThirdParty",
    "spikes",
    "porting-notes",
];
const CHECKED_FILES: [&str; 4] = [
    ".npmrc",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "package.json",
];

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                walk(&path, out);
            }
        } else if CHECKED_FILES.contains(&name.as_str()) {
            out.push(path);
        }
    }
}

/// Returns one message per violation under `root`.
pub fn check(root: &Path) -> Vec<String> {
    let required = required_registry();
    let private_mode = required != PUBLIC_REGISTRY;
    let mut files = Vec::new();
    walk(root, &mut files);
    files.sort();
    let mut problems = Vec::new();
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        let shown = f.strip_prefix(root).unwrap_or(f).display();
        let is_npmrc = f.file_name().is_some_and(|n| n == ".npmrc");
        for (i, line) in text.lines().enumerate() {
            if private_mode && line.contains(PUBLIC_HOST) {
                problems.push(format!(
                    "{shown}:{}: names {PUBLIC_HOST} but {ENV_REQUIRED_REGISTRY} requires {required}",
                    i + 1
                ));
            }
            if is_npmrc {
                if let Some((_, value)) = line.split_once("_authToken=")
                    && !value.trim().starts_with("${")
                {
                    problems.push(format!("{shown}:{}: holds a literal auth token", i + 1));
                }
                if let Some(value) = line.trim().strip_prefix("registry=") {
                    let mut v = value.trim().to_owned();
                    if !v.ends_with('/') {
                        v.push('/');
                    }
                    if v != required {
                        problems.push(format!("{shown}:{}: registry must be {required}", i + 1));
                    }
                }
            }
        }
    }
    problems
}
