//! Finds running TimelineReviewer processes that make deleting shared files unsafe (SPEC §4.7).
//!
//! A process counts when it is `cargo`, `rustc`, `timeline-reviewer-bench`, or
//! `timeline-reviewer` AND its working directory or arguments point into a project worktree or
//! the shared target dir; or when any process's arguments or executable point into the target
//! dir. The caller's own process chain (xtask, the `cargo xtask` wrapper, the shell) is ignored.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub command: String,
}

pub const WATCHED_NAMES: [&str; 4] = [
    "cargo",
    "rustc",
    "timeline-reviewer-bench",
    "timeline-reviewer",
];
const INTERPRETERS: [&str; 7] = ["sh", "bash", "zsh", "node", "python", "python3", "env"];

fn basename(token: &str) -> &str {
    token.rsplit('/').next().unwrap_or(token)
}

/// The program name of a command line: argv0's basename, or the script's when argv0 is an
/// interpreter.
pub fn program_name(command: &str) -> &str {
    let mut tokens = command.split_whitespace();
    let first = tokens.next().map(basename).unwrap_or("");
    if INTERPRETERS.contains(&first) {
        for t in tokens {
            if !t.starts_with('-') {
                return basename(t);
            }
        }
    }
    first
}

pub fn parse_ps(text: &str) -> Vec<Proc> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let (pid, rest) = line.split_once(char::is_whitespace)?;
            let rest = rest.trim_start();
            let (ppid, command) = rest.split_once(char::is_whitespace)?;
            Some(Proc {
                pid: pid.parse().ok()?,
                ppid: ppid.parse().ok()?,
                command: command.trim().to_owned(),
            })
        })
        .collect()
}

/// Turns `ps` output into the process table; an empty table (no output, or nothing parsed) is an
/// error, since the running process itself is always in it.
pub fn procs_from_ps_output(text: Option<String>) -> Result<Vec<Proc>, String> {
    let procs = text.map(|t| parse_ps(&t)).unwrap_or_default();
    if procs.is_empty() {
        return Err("cannot read the process list from /bin/ps".to_owned());
    }
    Ok(procs)
}

/// The process table, read with `/bin/ps` by full path (a `ps` earlier on PATH is not trusted).
pub fn try_list_processes() -> Result<Vec<Proc>, String> {
    let out = Command::new("/bin/ps")
        .args(["-axww", "-o", "pid=,ppid=,command="])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok());
    procs_from_ps_output(out)
}

pub fn list_processes() -> Vec<Proc> {
    try_list_processes().unwrap_or_default()
}

/// Working directories of `pids`, from `lsof -d cwd`.
pub fn cwds(pids: &[u32]) -> HashMap<u32, PathBuf> {
    let mut out = HashMap::new();
    if pids.is_empty() {
        return out;
    }
    let list = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let Ok(o) = Command::new("lsof")
        .args(["-a", "-d", "cwd", "-Fpn", "-p", &list])
        .output()
    else {
        return out;
    };
    let mut current = None;
    for line in String::from_utf8_lossy(&o.stdout).lines() {
        if let Some(p) = line.strip_prefix('p') {
            current = p.parse::<u32>().ok();
        } else if let (Some(n), Some(pid)) = (line.strip_prefix('n'), current) {
            out.insert(pid, PathBuf::from(n));
        }
    }
    out
}

fn mentions(command: &str, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|r| command.contains(&*r.to_string_lossy()))
}

/// `me` and every ancestor of `me`.
pub fn ancestors(all: &[Proc], me: u32) -> Vec<u32> {
    let by_pid: HashMap<u32, &Proc> = all.iter().map(|p| (p.pid, p)).collect();
    let mut chain = vec![me];
    let mut cur = me;
    while let Some(p) = by_pid.get(&cur) {
        if p.ppid == 0 || chain.contains(&p.ppid) {
            break;
        }
        chain.push(p.ppid);
        cur = p.ppid;
    }
    chain
}

/// Processes that block a destructive command.
pub fn blockers(worktrees: &[PathBuf], target: &Path) -> Vec<Proc> {
    let all = list_processes();
    let skip = ancestors(&all, std::process::id());
    let mut roots: Vec<PathBuf> = worktrees.to_vec();
    roots.push(target.to_path_buf());
    let target_only = [target.to_path_buf()];

    let candidates: Vec<&Proc> = all.iter().filter(|p| !skip.contains(&p.pid)).collect();
    let watched: Vec<u32> = candidates
        .iter()
        .filter(|p| WATCHED_NAMES.contains(&program_name(&p.command)))
        .map(|p| p.pid)
        .collect();
    let dirs = cwds(&watched);

    candidates
        .into_iter()
        .filter(|p| {
            if watched.contains(&p.pid) {
                mentions(&p.command, &roots)
                    || dirs
                        .get(&p.pid)
                        .is_some_and(|d| crate::paths::is_under(d, &roots))
            } else {
                mentions(&p.command, &target_only)
            }
        })
        .cloned()
        .collect()
}

/// True when a process with this pid exists.
pub fn pid_alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only checks that the process exists.
    let r = unsafe { libc::kill(pid, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreadable_process_list_is_an_error() {
        assert!(procs_from_ps_output(None).is_err());
        assert!(procs_from_ps_output(Some(String::new())).is_err());
        assert!(procs_from_ps_output(Some("garbage\n".into())).is_err());
        assert_eq!(
            procs_from_ps_output(Some("1 0 /sbin/launchd\n".into()))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn the_real_process_list_is_readable() {
        assert!(
            try_list_processes()
                .unwrap()
                .iter()
                .any(|p| p.pid == std::process::id())
        );
    }

    #[test]
    fn parses_ps_and_names_programs() {
        let procs = parse_ps("  10     1 /bin/sh /tmp/wt/cargo build\n 11 10 /usr/bin/rustc --x\n");
        assert_eq!(procs.len(), 2);
        assert_eq!(program_name(&procs[0].command), "cargo");
        assert_eq!(program_name(&procs[1].command), "rustc");
        assert_eq!(program_name("/opt/homebrew/bin/cargo run"), "cargo");
        assert_eq!(program_name("/bin/zsh -c foo"), "foo");
    }

    #[test]
    fn ancestor_chain_stops_at_init() {
        let all = parse_ps("1 0 launchd\n5 1 zsh\n9 5 cargo xtask\n12 9 xtask\n");
        assert_eq!(ancestors(&all, 12), vec![12, 9, 5, 1]);
    }
}
