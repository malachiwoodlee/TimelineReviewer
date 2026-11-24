//! The heavy lock (SPEC §4.7): an advisory `flock` on `heavy.lock` that every heavy step holds,
//! so a second heavy step waits instead of competing for memory. The file records the holder.

use crate::paths;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Who holds the lock, as recorded in the lock file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    pub worktree: String,
    pub command: String,
    pub started_unix: u64,
}

impl Holder {
    pub fn current(command: &str) -> Self {
        Self {
            pid: std::process::id(),
            worktree: std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            command: command.replace('\n', " "),
            started_unix: now_unix(),
        }
    }

    fn encode(&self) -> String {
        format!(
            "pid={}\nworktree={}\ncommand={}\nstarted={}\n",
            self.pid, self.worktree, self.command, self.started_unix
        )
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut h = Holder::default();
        let mut seen_pid = false;
        for line in text.lines() {
            match line.split_once('=') {
                Some(("pid", v)) => {
                    h.pid = v.parse().ok()?;
                    seen_pid = true;
                }
                Some(("worktree", v)) => h.worktree = v.to_owned(),
                Some(("command", v)) => h.command = v.to_owned(),
                Some(("started", v)) => h.started_unix = v.parse().ok()?,
                _ => {}
            }
        }
        seen_pid.then_some(h)
    }

    pub fn describe(&self) -> String {
        let ago = now_unix().saturating_sub(self.started_unix);
        format!(
            "pid {} (worktree {}, command `{}`, started {ago}s ago)",
            self.pid, self.worktree, self.command
        )
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Holds `heavy.lock` until dropped. Dropping releases it, including during a panic unwind;
/// the OS also releases it when the process dies.
pub struct HeavyLock {
    /// `None` for a nested acquirer that rides on its ancestor's lock.
    file: Option<File>,
}

/// `xtask heavy` sets this to its own pid in the child's environment. A nested acquirer that
/// sees it, with that pid alive and recorded as the holder of a lock that is really held, skips
/// acquiring, so `xtask heavy -- xtask heavy -- cmd` cannot deadlock on itself.
pub const ENV_LOCK_HELD: &str = "TLR_HEAVY_LOCK_HELD";

/// True when `pid` is a proper ancestor of `me` in the process table `all` (its parent, the
/// parent's parent, and so on). `me` itself does not count.
pub fn is_proper_ancestor(all: &[crate::procs::Proc], me: u32, pid: u32) -> bool {
    pid != me && crate::procs::ancestors(all, me).contains(&pid)
}

/// True when `TLR_HEAVY_LOCK_HELD` names a live ancestor of this process that holds the lock at
/// `path`. The world-readable lock file names the holder, so the variable alone proves nothing:
/// a process outside the holder's tree could copy the pid from the file. Walking the parent chain
/// closes that.
///
/// `Err` when the variable is set and plausible but the process list cannot be read: the caller
/// must fail, not wait on a lock it could never be sure it holds.
pub fn held_by_ancestor(path: &Path) -> Result<bool, String> {
    held_by_ancestor_with(
        path,
        std::env::var(ENV_LOCK_HELD).ok(),
        crate::procs::try_list_processes,
    )
}

fn held_by_ancestor_with(
    path: &Path,
    env: Option<String>,
    list: impl FnOnce() -> Result<Vec<crate::procs::Proc>, String>,
) -> Result<bool, String> {
    let Some(pid) = env.and_then(|v| v.parse::<u32>().ok()) else {
        return Ok(false);
    };
    if !crate::procs::pid_alive(pid) || read_holder(path).map(|h| h.pid) != Some(pid) {
        return Ok(false);
    }
    if !is_proper_ancestor(&list()?, std::process::id(), pid) {
        return Ok(false);
    }
    let Ok(file) = open_lock_file(path) else {
        return Ok(false);
    };
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            Ok(false)
        }
        Err(_) => Ok(true),
    }
}

fn open_lock_file(path: &Path) -> std::io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

/// Reads the holder recorded in the lock file at `path`, if any.
pub fn read_holder(path: &Path) -> Option<Holder> {
    let mut text = String::new();
    File::open(path).ok()?.read_to_string(&mut text).ok()?;
    Holder::parse(&text)
}

impl HeavyLock {
    /// Takes the lock without waiting. `Err(holder)` when someone else holds it (the holder is
    /// a default value with pid 0 if the file names nobody).
    pub fn try_acquire_at(path: &Path, command: &str) -> Result<Self, Box<Holder>> {
        let file = open_lock_file(path).map_err(|e| {
            Box::new(Holder {
                command: format!("cannot open {}: {e}", path.display()),
                ..Holder::default()
            })
        })?;
        match file.try_lock() {
            Ok(()) => {
                let mut lock = Self { file: Some(file) };
                lock.record(command);
                Ok(lock)
            }
            Err(TryLockError::WouldBlock) => Err(Box::new(read_holder(path).unwrap_or_default())),
            Err(TryLockError::Error(e)) => Err(Box::new(Holder {
                command: format!("lock error on {}: {e}", path.display()),
                ..Holder::default()
            })),
        }
    }

    pub fn try_acquire(command: &str) -> Result<Self, Box<Holder>> {
        let path = paths::heavy_lock_path();
        match held_by_ancestor(&path) {
            Ok(true) => return Ok(Self { file: None }),
            Ok(false) => {}
            Err(e) => {
                return Err(Box::new(Holder {
                    command: format!("cannot check the lock holder: {e}"),
                    ..Holder::default()
                }));
            }
        }
        Self::try_acquire_at(&path, command)
    }

    /// Waits for the lock, printing the holder once and every 30 s.
    pub fn acquire_blocking(command: &str) -> Result<Self, String> {
        let path = paths::heavy_lock_path();
        if held_by_ancestor(&path)? {
            return Ok(Self { file: None });
        }
        let mut waited = 0u64;
        loop {
            match Self::try_acquire_at(&path, command) {
                Ok(lock) => return Ok(lock),
                Err(h) if h.pid == 0 && h.started_unix == 0 && h.command.starts_with("cannot") => {
                    return Err(h.command);
                }
                Err(h) => {
                    if waited.is_multiple_of(30) {
                        eprintln!("heavy lock held by {}; waiting", h.describe());
                    }
                    std::thread::sleep(Duration::from_secs(1));
                    waited += 1;
                }
            }
        }
    }

    fn record(&mut self, command: &str) {
        let text = Holder::current(command).encode();
        if let Some(f) = self.file.as_mut() {
            let _ = f.set_len(0);
            let _ = f.rewind();
            let _ = f.write_all(text.as_bytes());
            let _ = f.flush();
        }
    }

    /// Raw descriptor, so `heavy` can let its child inherit the lock; `None` when nested.
    pub fn raw_fd(&self) -> Option<i32> {
        use std::os::fd::AsRawFd;
        self.file.as_ref().map(AsRawFd::as_raw_fd)
    }
}

impl Drop for HeavyLock {
    fn drop(&mut self) {
        if let Some(f) = &self.file {
            let _ = f.set_len(0);
            let _ = f.unlock();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_lock(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tlr-xtask-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("heavy.lock")
    }

    #[test]
    fn second_acquire_fails_and_names_the_holder() {
        let path = temp_lock("second");
        let first = HeavyLock::try_acquire_at(&path, "cargo build").unwrap();
        let holder = HeavyLock::try_acquire_at(&path, "other").err().unwrap();
        assert_eq!(holder.pid, std::process::id());
        assert_eq!(holder.command, "cargo build");
        drop(first);
        assert!(HeavyLock::try_acquire_at(&path, "again").is_ok());
    }

    #[test]
    fn a_panic_releases_the_lock() {
        let path = temp_lock("panic");
        let p = path.clone();
        let result = std::panic::catch_unwind(move || {
            let _lock = HeavyLock::try_acquire_at(&p, "doomed").unwrap();
            panic!("boom");
        });
        assert!(result.is_err());
        assert!(HeavyLock::try_acquire_at(&path, "after panic").is_ok());
    }

    fn proc(pid: u32, ppid: u32) -> crate::procs::Proc {
        crate::procs::Proc {
            pid,
            ppid,
            command: String::new(),
        }
    }

    #[test]
    fn only_a_real_ancestor_counts() {
        // 1 -> 5 -> 9 -> 12 (me); 7 is a sibling branch under 5.
        let all = [proc(1, 0), proc(5, 1), proc(9, 5), proc(12, 9), proc(7, 5)];
        assert!(is_proper_ancestor(&all, 12, 9));
        assert!(is_proper_ancestor(&all, 12, 1));
        assert!(
            !is_proper_ancestor(&all, 12, 7),
            "a sibling is not an ancestor"
        );
        assert!(
            !is_proper_ancestor(&all, 12, 12),
            "a process is not its own ancestor"
        );
        assert!(
            !is_proper_ancestor(&all, 12, 4242),
            "an unknown pid is not an ancestor"
        );
    }

    #[test]
    fn a_live_process_outside_the_parent_chain_is_not_an_ancestor() {
        // A live child of this test is a real process the lock file could name, but it sits
        // below us, not above, so its pid in TLR_HEAVY_LOCK_HELD must not skip the lock.
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let me = std::process::id();
        let all = crate::procs::list_processes();
        assert!(
            all.iter().any(|p| p.pid == child.id()),
            "child is in the table"
        );
        assert!(!is_proper_ancestor(&all, me, child.id()));
        // The real parent chain does hold ancestors of this process.
        assert!(is_proper_ancestor(&all, child.id(), me));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn an_unreadable_process_list_is_an_error_not_a_wait() {
        let path = temp_lock("nops");
        let _lock = HeavyLock::try_acquire_at(&path, "holder").unwrap();
        let me = std::process::id().to_string();
        // The lock names a live holder, so the ancestor walk is reached and needs the list.
        let r = held_by_ancestor_with(&path, Some(me), || Err("no ps".into()));
        assert_eq!(r, Err("no ps".to_owned()));
        // No variable: no list needed, no error.
        let r = held_by_ancestor_with(&path, None, || Err("no ps".into()));
        assert_eq!(r, Ok(false));
    }

    #[test]
    fn holder_round_trips() {
        let h = Holder {
            pid: 42,
            worktree: "/w".into(),
            command: "x y".into(),
            started_unix: 7,
        };
        assert_eq!(Holder::parse(&h.encode()), Some(h));
    }
}
