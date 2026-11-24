//! Portable mode and the Linux startup plan (linux-appimage spec §4.8, §12).
//!
//! Everything here is plain logic over injected inputs (an env map, a probe closure, a pid test)
//! and compiles on every host, so the Mac's `cargo test` covers it. `platform::linux` is the thin
//! shell that feeds it the real process and applies the result.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use super::fdops;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// The app's folder name under a data or cache root (the name never comes from the bundle id).
pub const APP_FOLDER: &str = "TimelineReviewer";
/// Per-run folders live here beside the AppImage in portable mode (D-32).
pub const TEMP_FOLDER: &str = "TimelineReviewer-temp";
/// The redirected host-library folders, under the run folder.
const XDG_SUBDIRS: [&str; 3] = ["cache", "data", "state"];
/// Linux `statfs` magic for vfat (FAT12/16/32): `MSDOS_SUPER_MAGIC`.
const MSDOS_SUPER_MAGIC: i64 = 0x4d44;

/// What the plan reads from the process, captured once so tests can pass their own.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    pub env: HashMap<String, OsString>,
    /// The running binary's real path (`std::env::current_exe`).
    pub exe: Option<PathBuf>,
    pub pid: u32,
    pub uid: u32,
}

impl Inputs {
    pub fn from_process() -> Inputs {
        #[cfg(unix)]
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        let uid = unsafe { libc::geteuid() };
        #[cfg(not(unix))]
        let uid = 0;
        Inputs {
            env: std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v)))
                .collect(),
            exe: std::env::current_exe().ok(),
            pid: std::process::id(),
            uid,
        }
    }

    /// A variable's value when it is set and not empty.
    fn var(&self, key: &str) -> Option<&OsString> {
        self.env.get(key).filter(|v| !v.is_empty())
    }

    /// A variable that must hold an absolute path (relative XDG and TMPDIR values are ignored,
    /// as the XDG spec says).
    fn abs_var(&self, key: &str) -> Option<PathBuf> {
        self.var(key).map(PathBuf::from).filter(|p| p.is_absolute())
    }
}

/// How this run keeps its files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// `R/Layouts`, `R/Settings` and `R/TimelineReviewer-temp/<pid>` on a writable drive.
    Portable,
    /// The drive can't be written (D-31): the drive's layouts and settings are copied into the
    /// run's scratch folder in `$TMPDIR`, which is deleted at exit. Nothing is written under `R`
    /// or `$HOME`, and changes don't persist (Q-L1).
    ReadOnly,
    /// A dev build run outside an AppImage: XDG folders (C1).
    Installed,
}

/// Where everything goes for this run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub mode: Mode,
    /// The portable root `R`, when there is one.
    pub root: Option<PathBuf>,
    /// The app data folder: holds `Layouts/` and `Settings/` (D-22).
    pub data: PathBuf,
    /// The folder that holds per-run folders; the export temp journal lives here, so a later
    /// launch can still find what a killed run left.
    pub temp_root: PathBuf,
    /// This run's folder: the store, spill, ingest copies, and the redirected `xdg/` folders.
    pub run_dir: PathBuf,
    pub pid: u32,
    pub uid: u32,
    /// Warnings for Messages (D-31, D-33), in order.
    pub notices: Vec<String>,
    /// Owner and mode checks apply to the run's folders. False only on a drive whose file system
    /// keeps no per-user modes (`materialize` sets it).
    pub strict: bool,
    /// Set when the run's folders could not be made safely. The run stops (fail closed).
    pub error: Option<String>,
}

impl Plan {
    pub fn xdg_dir(&self, which: &str) -> PathBuf {
        self.run_dir.join("xdg").join(which)
    }
}

/// The portable root `R` (§4.8): `TLR_PORTABLE_DIR` when absolute; else the folder holding the
/// real file `$APPIMAGE` names, when the binary runs from under `$APPDIR`; else none.
pub fn portable_root(i: &Inputs) -> Option<PathBuf> {
    if let Some(dir) = i.abs_var("TLR_PORTABLE_DIR") {
        return Some(dir);
    }
    let image = i.abs_var("APPIMAGE")?;
    let appdir = i.abs_var("APPDIR")?;
    // The runtime builds APPDIR from the raw $TMPDIR string, while `current_exe` is canonical:
    // compare real paths on both sides.
    let appdir = std::fs::canonicalize(&appdir).unwrap_or(appdir);
    let exe = i.exe.as_deref()?;
    let exe = std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    if !exe.starts_with(&appdir) {
        return None;
    }
    let real = std::fs::canonicalize(&image).unwrap_or(image);
    real.parent().map(Path::to_path_buf)
}

/// The real-write probe (§4.8): creates `R/Layouts` and `R/Settings` (TLE's startup step), then
/// creates, writes, syncs, and deletes `R/Settings/.tlr-probe-<pid>`. `access(W_OK)` can pass
/// where a write fails, so only a real write counts.
pub fn probe_writable(root: &Path, pid: u32) -> io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(root.join("Layouts"))?;
    let settings = root.join("Settings");
    std::fs::create_dir_all(&settings)?;
    let probe = settings.join(format!(".tlr-probe-{pid}"));
    // A leftover from an earlier run with this pid goes first; then the file is created
    // exclusively and never through a symlink.
    let _ = std::fs::remove_file(&probe);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut f = options.open(&probe)?;
    let wrote = f.write_all(b"tlr").and_then(|()| f.sync_all());
    drop(f);
    let removed = std::fs::remove_file(&probe);
    wrote.and(removed)
}

/// Chooses the mode and every path. `probe` is the write check on `R` (the real one is
/// [`probe_writable`]); any failure leads to read-only mode, which covers EROFS, EACCES, EPERM
/// and ENOSPC from the spec and anything else a drive can throw.
pub fn decide(i: &Inputs, probe: impl FnOnce(&Path) -> io::Result<()>) -> Plan {
    match portable_root(i) {
        Some(root) => match probe(&root) {
            Ok(()) => portable(i, root),
            Err(_) => read_only(i, root),
        },
        None => installed(i),
    }
}

fn portable(i: &Inputs, root: PathBuf) -> Plan {
    let temp_root = root.join(TEMP_FOLDER);
    Plan {
        mode: Mode::Portable,
        data: root.clone(),
        run_dir: temp_root.join(i.pid.to_string()),
        temp_root,
        root: Some(root),
        pid: i.pid,
        uid: i.uid,
        notices: Vec::new(),
        strict: true,
        error: None,
    }
}

/// The one place that holds the Q-L1 policy for a read-only drive: memory plus `$TMPDIR`.
/// (The alternative, XDG folders under `$HOME`, would change only this function.)
fn read_only(i: &Inputs, root: PathBuf) -> Plan {
    // §12.5: the launcher points TMPDIR at a small RAM tmpfs and keeps the host's in
    // TLR_HOST_TMPDIR, so the store stays off the tmpfs.
    let tmp = i
        .abs_var("TLR_HOST_TMPDIR")
        .or_else(|| i.abs_var("TMPDIR"))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    // A shared $TMPDIR holds one private per-user parent; the run folder and the export journal
    // live inside it, so nothing of ours sits loose in $TMPDIR. `materialize` creates the parent
    // exclusively, checks it, and adds the D-31 notice with the final paths.
    let parent = tmp.join(format!("{APP_FOLDER}-{}", i.uid));
    let run_dir = parent.join(i.pid.to_string());
    Plan {
        mode: Mode::ReadOnly,
        data: run_dir.join("data"),
        temp_root: parent,
        run_dir,
        root: Some(root),
        pid: i.pid,
        uid: i.uid,
        notices: Vec::new(),
        strict: true,
        error: None,
    }
}

fn installed(i: &Inputs) -> Plan {
    let home = i.abs_var("HOME").unwrap_or_else(|| PathBuf::from("/tmp"));
    let data_home = i
        .abs_var("XDG_DATA_HOME")
        .unwrap_or_else(|| home.join(".local/share"));
    let cache_home = i
        .abs_var("XDG_CACHE_HOME")
        .unwrap_or_else(|| home.join(".cache"));
    let temp_root = cache_home.join(APP_FOLDER);
    Plan {
        mode: Mode::Installed,
        root: None,
        data: data_home.join(APP_FOLDER),
        run_dir: temp_root.join(i.pid.to_string()),
        temp_root,
        pid: i.pid,
        uid: i.uid,
        notices: Vec::new(),
        strict: true,
        error: None,
    }
}

/// D-31: the read-only warning for Messages.
pub fn read_only_notice(root: &Path, temp: &Path) -> String {
    format!(
        "Running from a read-only folder: {}. Settings and layout changes won't be saved. \
         Temporary files go to {} and are deleted at exit.",
        root.display(),
        temp.display()
    )
}

/// D-33: the FAT32 warning for Messages.
pub fn fat32_notice(root: &Path) -> String {
    format!(
        "{} is on a FAT32 drive. The data store can't grow past 4 GiB there, so a load that \
         needs more will fail. Format the drive exFAT to lift the limit.",
        root.display()
    )
}

/// Whether a `statfs` `f_type` is vfat.
pub fn is_fat_magic(f_type: i64) -> bool {
    f_type == MSDOS_SUPER_MAGIC
}

/// Creates the run's folders and settles the final paths in `plan` (a taken name gets a random
/// suffix): the per-run parent, the run folder, its `xdg/` subfolders, and for read-only mode
/// the scratch copy of the drive's `Layouts/` and `Settings/` plus the D-31 notice (a missing
/// source is fine; a file that can't be read is skipped).
///
/// Read-only and installed modes work in places that keep unix modes, so their folders are
/// created exclusively and must be real folders owned by us at mode 0700. Portable mode decides
/// from what the drive does (§12.15): see [`portable_dirs`].
pub fn materialize(plan: &mut Plan) -> io::Result<()> {
    let euid = plan.uid;
    match plan.mode {
        Mode::Portable => portable_dirs(plan)?,
        Mode::ReadOnly => {
            if let Some(shared) = plan.temp_root.parent() {
                std::fs::create_dir_all(shared)?;
            }
            plan.temp_root = private_dir(&plan.temp_root, euid, true, true)?;
            plan.run_dir = private_dir(
                &plan.temp_root.join(plan.pid.to_string()),
                euid,
                false,
                true,
            )?;
        }
        Mode::Installed => {
            std::fs::create_dir_all(&plan.temp_root)?;
            plan.run_dir = private_dir(
                &plan.temp_root.join(plan.pid.to_string()),
                euid,
                false,
                true,
            )?;
        }
    }
    if plan.mode == Mode::ReadOnly {
        plan.data = plan.run_dir.join("data");
    }
    for sub in XDG_SUBDIRS {
        std::fs::create_dir_all(plan.xdg_dir(sub))?;
    }
    if plan.mode == Mode::ReadOnly
        && let Some(root) = plan.root.clone()
    {
        for name in ["Layouts", "Settings"] {
            copy_tree(&root.join(name), &plan.data.join(name));
        }
        plan.notices.push(read_only_notice(&root, &plan.run_dir));
    }
    Ok(())
}

/// [`materialize`], failing closed: on an error the message goes into `plan.error`, which stops
/// the run (the shell shows it and exits). Nothing may carry on in an unchecked folder.
pub fn materialize_or_fail(plan: &mut Plan) {
    if let Err(e) = materialize(plan) {
        plan.error = Some(format!("Could not set up the temporary folder: {e}"));
    }
}

/// How many names `private_dir` tries (the plain name, then random suffixes) before it stops.
const PRIVATE_DIR_TRIES: usize = 4;

/// `base` for the first try, then `base-<random hex>`.
fn candidate(base: &Path, attempt: usize) -> PathBuf {
    if attempt == 0 {
        return base.to_path_buf();
    }
    let mut name = base.as_os_str().to_os_string();
    name.push(format!("-{:x}", random_u64()));
    PathBuf::from(name)
}

/// Creates `dir` with mode 0700. Fails with `AlreadyExists` when the name is taken.
fn mk_private(dir: &Path) -> io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The umask can narrow the mode; a drive may refuse chmod. Both are fine.
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Whether a folder we just created (`st` is its `fstat`) reports our uid at mode 0700: the
/// file system keeps per-user modes. FAT, exFAT and NTFS show mount-wide values instead.
fn stat_keeps_modes(st: &libc::stat, euid: u32) -> bool {
    st.st_uid == euid && fdops::mode_bits(st) == 0o700
}

/// Portable mode's folders (§12.15). The statfs name can't tell ntfs-3g from bindfs, sshfs or
/// gocryptfs (all FUSE), so strictness comes from what the drive does: the run folder is
/// created exclusively inside the parent, then `fstat`'d. If it reports our uid at 0700 the
/// drive keeps per-user modes, and the parent must pass the strict owner and mode check too;
/// one that doesn't (another user's 0777 folder) is abandoned for a suffixed parent. If the
/// fresh folder reports other values the drive has none, and the relaxed path applies; an
/// existing parent must then still report the owner the fresh folder shows (ours, wherever the
/// file system reports owners at all). Folders made for an abandoned try are removed.
///
/// The decision comes from a held handle (LOW-2): `mkdirat` the run folder, `openat` it with
/// `O_NOFOLLOW | O_DIRECTORY`, `fstat` that fd. Another user who renames their own folder over
/// ours between those steps changes the path, not the inode the fd holds.
fn portable_dirs(plan: &mut Plan) -> io::Result<()> {
    portable_dirs_hooked(plan, &stat_keeps_modes, &|_| {})
}

/// [`portable_dirs`] with the "does this drive keep modes" probe injected (tests stand in for
/// FAT, exFAT and NTFS, whose fresh folders report mount-wide values).
#[cfg(test)]
fn portable_dirs_with(
    plan: &mut Plan,
    keeps_modes_probe: &dyn Fn(&libc::stat, u32) -> bool,
) -> io::Result<()> {
    portable_dirs_hooked(plan, keeps_modes_probe, &|_| {})
}

/// [`portable_dirs_with`] plus a test hook that gets the run folder's path right after it is
/// made and opened, before the decision (a swap there must not flip strictness).
fn portable_dirs_hooked(
    plan: &mut Plan,
    keeps_modes_probe: &dyn Fn(&libc::stat, u32) -> bool,
    after_mkdir: &dyn Fn(&Path),
) -> io::Result<()> {
    let euid = plan.uid;
    let base_parent = plan.temp_root.clone();
    let (Some(root_dir), Some(_)) = (base_parent.parent(), base_parent.file_name()) else {
        return Err(private_dir_error(&base_parent));
    };
    let root_fd = fdops::open_dir(root_dir)?;
    for attempt in 0..PRIVATE_DIR_TRIES {
        let parent = candidate(&base_parent, attempt);
        let Some(parent_name) = parent.file_name().map(|n| n.to_os_string()) else {
            continue;
        };
        let created_parent = match fdops::mkdir_at(&root_fd, &parent_name, 0o700) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(e),
        };
        // A symlink or a file at the name fails here (O_NOFOLLOW | O_DIRECTORY).
        let parent_fd = match fdops::open_dir_at(&root_fd, &parent_name) {
            Ok(fd) => fd,
            Err(e) => {
                if created_parent {
                    let _ = fdops::rmdir_at(&root_fd, &parent_name);
                    return Err(e);
                }
                continue;
            }
        };
        if created_parent {
            // The umask can narrow the mode; a drive may refuse chmod. Both are fine.
            let _ = fdops::fchmod(&parent_fd, 0o700);
        }
        let abandon = |run_name: Option<&OsString>| {
            if let Some(n) = run_name {
                let _ = fdops::rmdir_at(&parent_fd, n);
            }
            if created_parent {
                let _ = fdops::rmdir_at(&root_fd, &parent_name);
            }
        };
        let (run_fd, run_name) = match create_run_dir(&parent_fd, &parent, plan.pid) {
            Ok(made) => made,
            Err(e) => {
                abandon(None);
                return Err(e);
            }
        };
        after_mkdir(&parent.join(&run_name));
        let (parent_st, run_st) = match (fdops::fstat(&parent_fd), fdops::fstat(&run_fd)) {
            (Ok(p), Ok(r)) => (p, r),
            (Err(e), _) | (_, Err(e)) => {
                abandon(Some(&run_name));
                return Err(e);
            }
        };
        let keeps_modes = keeps_modes_probe(&run_st, euid);
        let parent_ok = if keeps_modes {
            stat_keeps_modes(&parent_st, euid)
        } else {
            // No per-user modes to check. A parent we didn't just make must still show the
            // owner a folder of ours shows here; where the drive reports owners, a foreign
            // one fails this.
            created_parent || parent_st.st_uid == run_st.st_uid
        };
        if !parent_ok {
            drop(run_fd);
            abandon(Some(&run_name));
            continue;
        }
        // The xdg folders are made through the held run folder, not by path.
        if let Err(e) = make_xdg_dirs(&run_fd) {
            drop(run_fd);
            abandon(Some(&run_name));
            return Err(e);
        }
        plan.run_dir = parent.join(&run_name);
        plan.temp_root = parent;
        plan.strict = keeps_modes;
        return Ok(());
    }
    Err(private_dir_error(&base_parent))
}

/// `xdg/cache`, `xdg/data`, `xdg/state` inside the open run folder.
fn make_xdg_dirs(run_fd: &std::os::fd::OwnedFd) -> io::Result<()> {
    let xdg = std::ffi::OsStr::new("xdg");
    match fdops::mkdir_at(run_fd, xdg, 0o700) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let xdg_fd = fdops::open_dir_at(run_fd, xdg)?;
    for sub in XDG_SUBDIRS {
        match fdops::mkdir_at(&xdg_fd, std::ffi::OsStr::new(sub), 0o700) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// The run folder `<pid>` inside the held `parent`, created exclusively (random suffix when the
/// name is taken) and opened without following a symlink. Returns the open folder and its name.
fn create_run_dir(
    parent: &std::os::fd::OwnedFd,
    parent_path: &Path,
    pid: u32,
) -> io::Result<(std::os::fd::OwnedFd, OsString)> {
    let base = PathBuf::from(pid.to_string());
    for attempt in 0..PRIVATE_DIR_TRIES {
        let name = candidate(&base, attempt).into_os_string();
        match fdops::mkdir_at(parent, &name, 0o700) {
            Ok(()) => {
                let fd = match fdops::open_dir_at(parent, &name) {
                    Ok(fd) => fd,
                    Err(e) => {
                        let _ = fdops::rmdir_at(parent, &name);
                        return Err(e);
                    }
                };
                let _ = fdops::fchmod(&fd, 0o700);
                return Ok((fd, name));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(private_dir_error(&parent_path.join(base)))
}

fn private_dir_error(base: &Path) -> io::Error {
    io::Error::other(format!(
        "could not create a private folder at {}: the name is taken by something that isn't \
         ours, or its owner or mode is wrong",
        base.display()
    ))
}

/// Creates `base` exclusively with mode 0700 and returns it. When the name is taken: with
/// `adopt` a folder that passes [`is_private_dir`] is reused (the shared per-user parent);
/// otherwise, or when the check fails, the next name is `base-<random hex>`. After a few tries it
/// stops with an error that names the folder, so a planted folder or symlink can't capture the
/// run.
fn private_dir(base: &Path, euid: u32, adopt: bool, strict: bool) -> io::Result<PathBuf> {
    for attempt in 0..PRIVATE_DIR_TRIES {
        let candidate = candidate(base, attempt);
        match mk_private(&candidate) {
            Ok(()) => {
                if is_private_dir(&candidate, euid, strict) {
                    return Ok(candidate);
                }
                // We made it and it failed the check: don't leave it behind (empty, ours).
                let _ = std::fs::remove_dir(&candidate);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if adopt && is_private_dir(&candidate, euid, strict) {
                    return Ok(candidate);
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(private_dir_error(base))
}

/// A real folder (not a symlink); when `strict`, also owned by `euid` at mode 0700.
fn is_private_dir(path: &Path, euid: u32, strict: bool) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    #[cfg(unix)]
    if strict {
        use std::os::unix::fs::MetadataExt;
        return meta.uid() == euid && meta.mode() & 0o777 == 0o700;
    }
    let _ = (euid, strict);
    true
}

/// A per-process random value for folder-name suffixes (`RandomState` seeds from the OS).
fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

/// Best-effort recursive copy; symlinks are skipped.
fn copy_tree(from: &Path, to: &Path) {
    let Ok(rd) = std::fs::read_dir(from) else {
        return;
    };
    let _ = std::fs::create_dir_all(to);
    for e in rd.flatten() {
        let Ok(t) = e.file_type() else { continue };
        let dest = to.join(e.file_name());
        if t.is_dir() {
            copy_tree(&e.path(), &dest);
        } else if t.is_file() {
            let _ = std::fs::copy(e.path(), dest);
        }
    }
}

/// The environment the run sets before any thread or GTK starts (§4.8): the three XDG folders
/// move into the run folder, and GSettings keeps its state in memory. `XDG_CONFIG_HOME` stays,
/// because GTK reads bookmarks and `user-dirs.dirs` from it.
pub fn redirect_vars(plan: &Plan) -> Vec<(&'static str, OsString)> {
    vec![
        ("XDG_CACHE_HOME", plan.xdg_dir("cache").into_os_string()),
        ("XDG_DATA_HOME", plan.xdg_dir("data").into_os_string()),
        ("XDG_STATE_HOME", plan.xdg_dir("state").into_os_string()),
        ("GSETTINGS_BACKEND", OsString::from("memory")),
    ]
}

/// The environment for the startup-error path (§12.15): there is no run folder to redirect into,
/// but the alert still starts GTK, which would write its caches under `$HOME`. Pointing the three
/// XDG folders below `/dev/null` makes every such write fail (ENOTDIR) instead, and GSettings
/// stays in memory.
pub fn failure_vars() -> Vec<(&'static str, OsString)> {
    let sink = OsString::from("/dev/null/tlr");
    vec![
        ("XDG_CACHE_HOME", sink.clone()),
        ("XDG_DATA_HOME", sink.clone()),
        ("XDG_STATE_HOME", sink),
        ("GSETTINGS_BACKEND", OsString::from("memory")),
    ]
}

/// Reads the thread count from `/proc/self/status` text.
pub fn parse_thread_count(status: &str) -> Option<usize> {
    status
        .lines()
        .find_map(|l| l.strip_prefix("Threads:"))
        .and_then(|v| v.trim().parse().ok())
}

/// `set_var` is sound only before a second thread exists (K14). An unreadable count passes,
/// since `/proc` missing is a host problem, not a started thread.
pub fn env_change_is_safe(threads: Option<usize>) -> bool {
    threads.is_none_or(|n| n <= 1)
}

/// The message for a redirect that was skipped because a thread already runs (K14).
pub fn redirect_skipped_notice(threads: usize) -> String {
    format!(
        "Startup redirection was skipped because {threads} threads were already running. \
         Host library caches may be written under the home folder."
    )
}

/// The pid in a run-folder name: `<pid>`, or `<pid>-<hex>` when the plain name was taken.
fn run_dir_pid(name: &str) -> Option<u32> {
    let (pid, suffix) = match name.split_once('-') {
        Some((p, s)) => (p, Some(s)),
        None => (name, None),
    };
    if !all_digits(pid)
        || suffix.is_some_and(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return None;
    }
    pid.parse().ok()
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The temp sweep (AC-5.3): deletes run folders in `temp_root` whose pid is no longer alive
/// (a killed run left them). Never touches this run's folder, a symlink, a plain file, or a name
/// that isn't a run folder's. Returns the folders it removed.
/// A dead run folder that can't be removed whole (too deep, a mount inside, no fds left) stays,
/// and `warn` gets one Warning for it. It never counts as removed.
pub fn sweep_dead_runs(
    plan: &Plan,
    alive: &dyn Fn(u32) -> bool,
    warn: &dyn Fn(String),
) -> Vec<PathBuf> {
    sweep_in(&plan.temp_root, plan, alive, warn)
}

/// The Warning for a dead run folder `remove_tree_at` could not empty, `None` when it did.
/// One message per folder, naming it and the cause(s).
pub fn left_in_place_notice(path: &Path, left: &fdops::Removal) -> Option<String> {
    let mut why = Vec::new();
    if left.too_deep {
        why.push(format!(
            "it is nested more than {} levels deep",
            fdops::MAX_TREE_DEPTH
        ));
    }
    if left.other_fs {
        why.push("another file system is mounted inside it".to_owned());
    }
    if left.no_fds {
        why.push("the process ran out of file handles".to_owned());
    }
    if why.is_empty() {
        return None;
    }
    Some(format!(
        "Left the leftover temporary folder {} in place: {}.",
        path.display(),
        why.join("; ")
    ))
}

/// Prefix of our stale per-run parents beside the live one: `TimelineReviewer-<uid>-<hex>` in
/// a shared `$TMPDIR` (read-only mode), `TimelineReviewer-temp-<hex>` beside the AppImage.
fn stale_parent_prefix(plan: &Plan) -> Option<String> {
    match plan.mode {
        Mode::ReadOnly => Some(format!("{APP_FOLDER}-{}-", plan.uid)),
        Mode::Portable => Some(format!("{TEMP_FOLDER}-")),
        Mode::Installed => None,
    }
}

/// LOW-6: when the parent's plain name was taken, a run got `<name>-<hex>`, and nothing swept
/// it later. This sweeps those siblings of the live parent: real folders only (never a
/// symlink), owned by us at mode 0700 where the file system keeps modes, with no live pid
/// inside. Dead run folders in it go first; `before_remove` then gets the parent (the shell
/// sweeps the export journals there); the parent goes only if it is empty by then.
/// Returns the parents it removed.
pub fn sweep_stale_parents(
    plan: &Plan,
    alive: &dyn Fn(u32) -> bool,
    before_remove: &dyn Fn(&Path),
    warn: &dyn Fn(String),
) -> Vec<PathBuf> {
    sweep_stale_parents_hooked(plan, alive, before_remove, warn, &|_| {})
}

/// [`sweep_stale_parents`] with a test hook that runs right after a stale parent is opened and
/// before it is checked or swept (a swap there must not redirect the sweep).
///
/// Every step is relative to a held directory fd (§12.15 LOW-E): the base folder, then each
/// stale parent opened with `O_NOFOLLOW`, checked with `fstat` on the fd, swept through
/// `openat`/`unlinkat`, and removed with `unlinkat(AT_REMOVEDIR)` from the base fd. A parent
/// swapped for a symlink after the listing fails the open; one swapped after the open leaves the
/// fd on the original folder. The one path-based step is `before_remove`, the shell's export
/// journal sweep: it only deletes files named in a dead run's own journal.
fn sweep_stale_parents_hooked(
    plan: &Plan,
    alive: &dyn Fn(u32) -> bool,
    before_remove: &dyn Fn(&Path),
    warn: &dyn Fn(String),
    after_open: &dyn Fn(&Path),
) -> Vec<PathBuf> {
    let mut gone = Vec::new();
    let (Some(prefix), Some(base)) = (stale_parent_prefix(plan), plan.temp_root.parent()) else {
        return gone;
    };
    let Ok(base_fd) = fdops::open_dir(base) else {
        return gone;
    };
    let Ok(names) = fdops::list(&base_fd) else {
        return gone;
    };
    for name in names {
        let Some(suffix) = name.to_str().and_then(|n| n.strip_prefix(prefix.as_str())) else {
            continue;
        };
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let path = base.join(&name);
        if path == plan.temp_root {
            continue;
        }
        // A symlink (or anything but a folder) fails here: O_NOFOLLOW | O_DIRECTORY.
        let Ok(parent_fd) = fdops::open_dir_at(&base_fd, &name) else {
            continue;
        };
        after_open(&path);
        if !fd_is_private(&parent_fd, plan.uid, plan.strict) {
            continue;
        }
        sweep_fd(&parent_fd, &path, plan, alive, warn);
        let live_run = fdops::list(&parent_fd).is_ok_and(|names| {
            names.iter().any(|c| {
                c.to_str()
                    .and_then(run_dir_pid)
                    .is_some_and(|pid| pid == plan.pid || alive(pid))
            })
        });
        if live_run {
            continue;
        }
        before_remove(&path);
        if fdops::rmdir_at(&base_fd, &name).is_ok() {
            gone.push(path);
        }
    }
    gone
}

/// A folder held open as `fd` that is ours at mode 0700 when `strict` (checked on the fd, so a
/// swap of the path can't change what was checked).
fn fd_is_private(fd: &std::os::fd::OwnedFd, euid: u32, strict: bool) -> bool {
    let Ok(st) = fdops::fstat(fd) else {
        return false;
    };
    !strict || (st.st_uid == euid && fdops::mode_bits(&st) == 0o700)
}

fn sweep_in(
    dir: &Path,
    plan: &Plan,
    alive: &dyn Fn(u32) -> bool,
    warn: &dyn Fn(String),
) -> Vec<PathBuf> {
    sweep_in_hooked(dir, plan, alive, warn, &|| {})
}

/// Sweeps the dead runs' folders in `dir`, relative to a held fd. `after_open` is a test hook
/// that runs right after the folder is opened.
fn sweep_in_hooked(
    dir: &Path,
    plan: &Plan,
    alive: &dyn Fn(u32) -> bool,
    warn: &dyn Fn(String),
    after_open: &dyn Fn(),
) -> Vec<PathBuf> {
    let Ok(fd) = fdops::open_dir(dir) else {
        return Vec::new();
    };
    after_open();
    if !fd_is_private(&fd, plan.uid, plan.strict) {
        return Vec::new();
    }
    sweep_fd(&fd, dir, plan, alive, warn)
}

/// Removes every dead run's folder in the open folder `fd` (`dir` is its path, for the result).
/// Never touches this run's folder, a symlink, a plain file, a folder owned by someone else
/// (strict), or a name that isn't a run folder's.
fn sweep_fd(
    fd: &std::os::fd::OwnedFd,
    dir: &Path,
    plan: &Plan,
    alive: &dyn Fn(u32) -> bool,
    warn: &dyn Fn(String),
) -> Vec<PathBuf> {
    let mut gone = Vec::new();
    let Ok(names) = fdops::list(fd) else {
        return gone;
    };
    for name in names {
        let Some(pid) = name.to_str().and_then(run_dir_pid) else {
            continue;
        };
        if pid == plan.pid || alive(pid) {
            continue;
        }
        let Ok(st) = fdops::stat_at(fd, &name) else {
            continue;
        };
        if !fdops::is_dir(&st) || (plan.strict && st.st_uid != plan.uid) {
            continue;
        }
        match fdops::remove_tree_at(fd, &name) {
            Ok(left) if left.is_complete() => gone.push(dir.join(&name)),
            Ok(left) => {
                if let Some(text) = left_in_place_notice(&dir.join(&name), &left) {
                    warn(text);
                }
            }
            Err(_) => {}
        }
    }
    gone
}

/// The clean-exit removal (AC-5.3): this run's folder goes, then the now-empty `temp_root`
/// (the per-run parent: beside the drive's files, or our private folder in `$TMPDIR`).
pub fn remove_run_dir(plan: &Plan) {
    let Some(name) = plan.run_dir.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    if run_dir_pid(name) != Some(plan.pid) {
        return;
    }
    // Relative to the held parent: a parent swapped for a symlink fails the open.
    if let Ok(parent) = fdops::open_dir(&plan.temp_root) {
        // This run's own folder at exit: nowhere to show a Warning, so stderr gets it.
        if let Ok(left) = fdops::remove_tree_at(&parent, std::ffi::OsStr::new(name))
            && let Some(text) = left_in_place_notice(&plan.run_dir, &left)
        {
            eprintln!("[exit] {text}");
        }
    }
    // Only succeeds when empty: another run's folder or journal keeps it.
    let _ = std::fs::remove_dir(&plan.temp_root);
}

/// Where a relative command-line path resolves from (§4.3). AppRun changes into `$APPDIR/usr`
/// before it starts the app, so inside an AppImage the launch folder is `$OWD`. Extract-and-run
/// mode doesn't set `OWD`, but the runtime stays alive as the parent, so `parent_cwd` (the
/// caller reads `/proc/<ppid>/cwd`) names it. Outside an AppImage the current folder is right.
pub fn launch_dir(i: &Inputs, parent_cwd: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    i.var("APPDIR")?;
    i.abs_var("OWD").or_else(parent_cwd)
}

/// The start folder for the File ▸ Open and Export panels (tle-ry9.49). TLE sets no
/// `InitialDirectory` on them (only the session panels start on the Desktop, N-06), so Windows
/// starts them in the current folder. Inside an AppImage the process's current folder is
/// `$APPDIR/usr`, a read-only mount that goes away at exit, so the user's original folder
/// (`$OWD`) stands in for it, then `$HOME`. Nothing under `$APPDIR` is ever returned. `None`
/// outside an AppImage: the current folder is right there, and the panel keeps its own default.
pub fn dialog_start_dir(
    i: &Inputs,
    launch: Option<PathBuf>,
    is_dir: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let appdir = PathBuf::from(i.var("APPDIR")?);
    // As in §12.14: under APPDIR as given, or under its resolved real path (and a candidate that
    // is a symlink into the image counts through its own real path too).
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let roots = [appdir.clone(), real(&appdir)];
    // `$OWD`, then `launch` (extract-and-run mode has no `$OWD`; `launch_dir` reads the parent's
    // cwd there), then `$HOME`.
    [
        i.abs_var("OWD"),
        launch.filter(|p| p.is_absolute()),
        i.abs_var("HOME"),
    ]
    .into_iter()
    .flatten()
    .find(|p| {
        let r = real(p);
        !roots.iter().any(|a| p.starts_with(a) || r.starts_with(a)) && is_dir(p)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(env: &[(&str, &str)]) -> Inputs {
        Inputs {
            env: env
                .iter()
                .map(|(k, v)| ((*k).to_string(), OsString::from(v)))
                .collect(),
            exe: Some(PathBuf::from(
                "/tmp/.mount_TimelineXYZ/usr/bin/timeline-reviewer",
            )),
            pid: 4242,
            uid: 1000,
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tle-portable-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn ok(_: &Path) -> io::Result<()> {
        Ok(())
    }

    // ---- AC-5.7: the resolver ----

    #[test]
    fn tlr_portable_dir_wins_over_appimage() {
        let i = inputs(&[
            ("TLR_PORTABLE_DIR", "/media/drive/tools"),
            ("APPIMAGE", "/elsewhere/App.AppImage"),
            ("APPDIR", "/tmp/.mount_TimelineXYZ"),
        ]);
        assert_eq!(portable_root(&i), Some(PathBuf::from("/media/drive/tools")));
    }

    #[test]
    fn a_relative_or_empty_tlr_portable_dir_is_ignored() {
        for v in ["drive/tools", ""] {
            assert_eq!(portable_root(&inputs(&[("TLR_PORTABLE_DIR", v)])), None);
        }
    }

    #[test]
    fn appimage_names_the_real_file_and_its_folder_is_the_root() {
        let d = tmp("appimage");
        let real = d.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let image = real.join("TimelineReviewer.AppImage");
        std::fs::write(&image, b"x").unwrap();
        // A symlink elsewhere points at the file: the root is the real file's folder.
        let link = d.join("link.AppImage");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&image, &link).unwrap();
        let i = inputs(&[
            ("APPIMAGE", link.to_str().unwrap()),
            ("APPDIR", "/tmp/.mount_TimelineXYZ"),
        ]);
        assert_eq!(
            portable_root(&i).map(|p| p.canonicalize().unwrap()),
            Some(real.canonicalize().unwrap())
        );
    }

    #[test]
    fn without_appimage_or_outside_appdir_it_is_installed_mode() {
        assert_eq!(portable_root(&inputs(&[])), None);
        // APPIMAGE set but the binary isn't under APPDIR (a dev build in a shell that has it).
        let i = inputs(&[
            ("APPIMAGE", "/media/drive/App.AppImage"),
            ("APPDIR", "/tmp/.mount_Other"),
        ]);
        assert_eq!(portable_root(&i), None);
        // APPIMAGE without APPDIR is not an AppImage run either.
        assert_eq!(
            portable_root(&inputs(&[("APPIMAGE", "/media/drive/App.AppImage")])),
            None
        );
    }

    #[test]
    fn a_writable_root_is_portable_and_keeps_data_beside_the_image() {
        let i = inputs(&[("TLR_PORTABLE_DIR", "/media/drive/tools")]);
        let p = decide(&i, ok);
        assert_eq!(p.mode, Mode::Portable);
        assert_eq!(p.data, PathBuf::from("/media/drive/tools"));
        assert_eq!(
            p.temp_root,
            PathBuf::from("/media/drive/tools/TimelineReviewer-temp")
        );
        assert_eq!(
            p.run_dir,
            PathBuf::from("/media/drive/tools/TimelineReviewer-temp/4242")
        );
        assert!(p.notices.is_empty());
    }

    #[test]
    fn every_probe_failure_leads_to_read_only_mode() {
        // EROFS, EACCES, EPERM, ENOSPC from the spec, plus an error outside the list.
        for code in [
            libc::EROFS,
            libc::EACCES,
            libc::EPERM,
            libc::ENOSPC,
            libc::EIO,
        ] {
            let i = inputs(&[
                ("TLR_PORTABLE_DIR", "/media/drive/tools"),
                ("TMPDIR", "/var/tmp"),
            ]);
            let p = decide(&i, |_| Err(io::Error::from_raw_os_error(code)));
            assert_eq!(p.mode, Mode::ReadOnly, "errno {code}");
            assert_eq!(p.root, Some(PathBuf::from("/media/drive/tools")));
            assert_eq!(
                p.run_dir,
                PathBuf::from("/var/tmp/TimelineReviewer-1000/4242")
            );
            assert_eq!(p.data, p.run_dir.join("data"));
            // The per-user parent holds the run folder and the export journal.
            assert_eq!(p.temp_root, PathBuf::from("/var/tmp/TimelineReviewer-1000"));
        }
    }

    #[test]
    fn read_only_temp_defaults_to_tmp_and_ignores_a_relative_tmpdir() {
        for env in [
            vec![("TLR_PORTABLE_DIR", "/m/d")],
            vec![("TLR_PORTABLE_DIR", "/m/d"), ("TMPDIR", "rel")],
        ] {
            let p = decide(&inputs(&env), |_| {
                Err(io::Error::from_raw_os_error(libc::EROFS))
            });
            assert_eq!(p.run_dir, PathBuf::from("/tmp/TimelineReviewer-1000/4242"));
        }
    }

    #[test]
    fn read_only_temp_root_prefers_host_tmpdir_then_tmpdir_then_tmp() {
        let ro = |env: &[(&str, &str)]| {
            let mut e = vec![("TLR_PORTABLE_DIR", "/m/d")];
            e.extend_from_slice(env);
            decide(&inputs(&e), |_| {
                Err(io::Error::from_raw_os_error(libc::EROFS))
            })
            .temp_root
        };
        let both = [
            ("TLR_HOST_TMPDIR", "/host/tmp"),
            ("TMPDIR", "/run/user/1000/t"),
        ];
        let parent = |dir: &str| PathBuf::from(dir).join("TimelineReviewer-1000");
        assert_eq!(ro(&both), parent("/host/tmp"));
        assert_eq!(
            ro(&[("TMPDIR", "/run/user/1000/t")]),
            parent("/run/user/1000/t")
        );
        assert_eq!(ro(&[]), parent("/tmp"));
        // A relative or empty TLR_HOST_TMPDIR falls through to TMPDIR.
        for bad in ["rel/tmp", ""] {
            assert_eq!(
                ro(&[("TLR_HOST_TMPDIR", bad), ("TMPDIR", "/var/tmp")]),
                parent("/var/tmp")
            );
        }
    }

    #[test]
    fn the_read_only_warning_names_the_drive_and_the_temp_folder() {
        let t = tmp("ro-notice");
        // The folders are created by this process, so the plan's uid is the real one.
        let uid = Inputs::from_process().uid;
        let i = Inputs {
            uid,
            ..inputs(&[
                ("TLR_PORTABLE_DIR", "/m/d"),
                ("TMPDIR", t.to_str().unwrap()),
            ])
        };
        let mut p = decide(&i, |_| Err(io::Error::from_raw_os_error(libc::EROFS)));
        assert!(p.notices.is_empty(), "the notice waits for the final paths");
        materialize(&mut p).unwrap();
        assert_eq!(
            p.notices,
            [format!(
                "Running from a read-only folder: /m/d. Settings and layout changes won't be \
                 saved. Temporary files go to {} and are deleted at exit.",
                t.join(format!("TimelineReviewer-{uid}/4242")).display()
            )]
        );
    }

    #[test]
    fn installed_mode_uses_xdg_folders_with_home_fallbacks() {
        let i = inputs(&[
            ("HOME", "/home/ex"),
            ("XDG_DATA_HOME", "/xd"),
            ("XDG_CACHE_HOME", "/xc"),
        ]);
        let p = decide(&i, |_| panic!("no probe outside portable mode"));
        assert_eq!(p.mode, Mode::Installed);
        assert_eq!(p.data, PathBuf::from("/xd/TimelineReviewer"));
        assert_eq!(p.temp_root, PathBuf::from("/xc/TimelineReviewer"));
        assert_eq!(p.run_dir, PathBuf::from("/xc/TimelineReviewer/4242"));
        let p = decide(&inputs(&[("HOME", "/home/ex")]), ok);
        assert_eq!(
            p.data,
            PathBuf::from("/home/ex/.local/share/TimelineReviewer")
        );
        assert_eq!(
            p.temp_root,
            PathBuf::from("/home/ex/.cache/TimelineReviewer")
        );
        // A relative XDG value is ignored.
        let p = decide(
            &inputs(&[("HOME", "/home/ex"), ("XDG_DATA_HOME", "rel")]),
            ok,
        );
        assert_eq!(
            p.data,
            PathBuf::from("/home/ex/.local/share/TimelineReviewer")
        );
    }

    #[test]
    fn the_real_probe_passes_on_a_writable_folder_and_leaves_only_tles_folders() {
        let r = tmp("probe-ok");
        probe_writable(&r, 7).unwrap();
        assert!(r.join("Layouts").is_dir() && r.join("Settings").is_dir());
        assert_eq!(std::fs::read_dir(r.join("Settings")).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn the_real_probe_fails_on_a_folder_it_cannot_write() {
        use std::os::unix::fs::PermissionsExt;
        let r = tmp("probe-ro");
        std::fs::create_dir_all(r.join("Layouts")).unwrap();
        std::fs::create_dir_all(r.join("Settings")).unwrap();
        std::fs::set_permissions(r.join("Settings"), std::fs::Permissions::from_mode(0o555))
            .unwrap();
        let denied = probe_writable(&r, 7).is_err();
        std::fs::set_permissions(r.join("Settings"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        // root ignores the mode bits; every other user must be refused.
        if unsafe { libc::geteuid() } != 0 {
            assert!(denied);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_root_makes_the_probe_fail() {
        // A parent that is a file: create_dir_all fails (ENOTDIR).
        let r = tmp("probe-missing");
        let f = r.join("file");
        std::fs::write(&f, b"x").unwrap();
        assert!(probe_writable(&f.join("sub"), 7).is_err());
    }

    // ---- folders, copy, redirect ----

    #[test]
    fn read_only_mode_copies_the_drives_layouts_and_settings_into_scratch() {
        let d = tmp("ro-copy");
        let r = d.join("drive");
        std::fs::create_dir_all(r.join("Layouts")).unwrap();
        std::fs::create_dir_all(r.join("Settings")).unwrap();
        std::fs::write(r.join("Layouts/X.layout.local"), b"L").unwrap();
        std::fs::write(r.join("Settings/TLE_settings.xml"), b"S").unwrap();
        let i = Inputs {
            uid: Inputs::from_process().uid,
            ..inputs(&[
                ("TLR_PORTABLE_DIR", r.to_str().unwrap()),
                ("TMPDIR", d.join("tmp").to_str().unwrap()),
            ])
        };
        std::fs::create_dir_all(d.join("tmp")).unwrap();
        let mut p = decide(&i, |_| Err(io::Error::from_raw_os_error(libc::EROFS)));
        materialize(&mut p).unwrap();
        assert_eq!(
            std::fs::read(p.data.join("Layouts/X.layout.local")).unwrap(),
            b"L"
        );
        assert_eq!(
            std::fs::read(p.data.join("Settings/TLE_settings.xml")).unwrap(),
            b"S"
        );
        // The drive is untouched: no temp folder, no probe file.
        assert!(!r.join(TEMP_FOLDER).exists());
        assert_eq!(std::fs::read_dir(&r).unwrap().count(), 2);
        for sub in XDG_SUBDIRS {
            assert!(p.xdg_dir(sub).is_dir());
        }
        remove_run_dir(&p);
        assert!(!p.run_dir.exists());
        assert!(!p.temp_root.exists(), "the empty per-user parent goes too");
        assert!(d.join("tmp").exists(), "$TMPDIR itself stays");
    }

    #[cfg(unix)]
    #[test]
    fn the_run_folder_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let r = tmp("mode");
        let mut p = plan_in(&r, 4242);
        materialize(&mut p).unwrap();
        for dir in [&p.run_dir, &p.temp_root] {
            let mode = std::fs::metadata(dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", dir.display());
        }
    }

    #[test]
    fn redirect_moves_cache_data_state_and_sets_gsettings_memory() {
        let p = decide(&inputs(&[("TLR_PORTABLE_DIR", "/m/d")]), ok);
        let vars: HashMap<_, _> = redirect_vars(&p).into_iter().collect();
        let run = "/m/d/TimelineReviewer-temp/4242/xdg";
        assert_eq!(
            vars["XDG_CACHE_HOME"],
            OsString::from(format!("{run}/cache"))
        );
        assert_eq!(vars["XDG_DATA_HOME"], OsString::from(format!("{run}/data")));
        assert_eq!(
            vars["XDG_STATE_HOME"],
            OsString::from(format!("{run}/state"))
        );
        assert_eq!(vars["GSETTINGS_BACKEND"], OsString::from("memory"));
        // The config folder stays: GTK reads bookmarks and user-dirs.dirs there.
        assert!(!vars.contains_key("XDG_CONFIG_HOME"));
    }

    #[test]
    fn the_error_path_points_every_xdg_write_at_an_unwritable_sink() {
        let vars: HashMap<_, _> = failure_vars().into_iter().collect();
        for k in ["XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME"] {
            let p = PathBuf::from(&vars[k]);
            assert!(p.starts_with("/dev/null"), "{k}");
            assert!(
                std::fs::create_dir_all(&p).is_err(),
                "{k} must not be creatable"
            );
        }
        assert_eq!(vars["GSETTINGS_BACKEND"], OsString::from("memory"));
    }

    // ---- K14: the thread-count guard ----

    #[test]
    fn the_thread_count_parses_from_proc_status() {
        let s = "Name:\tapp\nThreads:\t1\nVmRSS:\t10 kB\n";
        assert_eq!(parse_thread_count(s), Some(1));
        assert_eq!(parse_thread_count("Threads:\t 17 \n"), Some(17));
        assert_eq!(parse_thread_count("Name:\tapp\n"), None);
    }

    #[test]
    fn set_var_is_allowed_only_while_one_thread_exists() {
        assert!(env_change_is_safe(Some(1)));
        assert!(env_change_is_safe(None));
        assert!(!env_change_is_safe(Some(2)));
        assert!(redirect_skipped_notice(3).contains("3 threads"));
    }

    // ---- AC-5.3: the temp sweep and the clean-exit removal ----

    fn plan_in(root: &Path, pid: u32) -> Plan {
        // The folders are created by this process: the plan's uid is the real one, so the
        // strict owner check passes on a real folder.
        let i = Inputs {
            pid,
            uid: Inputs::from_process().uid,
            ..inputs(&[("TLR_PORTABLE_DIR", root.to_str().unwrap())])
        };
        decide(&i, ok)
    }

    #[test]
    fn a_clean_exit_removes_the_run_folder_and_the_empty_temp_root() {
        let r = tmp("exit");
        let mut p = plan_in(&r, std::process::id());
        materialize(&mut p).unwrap();
        std::fs::write(p.run_dir.join("store-1.duckdb"), b"x").unwrap();
        remove_run_dir(&p);
        assert!(!p.run_dir.exists());
        assert!(!p.temp_root.exists());
        // Layouts and Settings are the drive's, and stay.
        let _ = probe_writable(&r, 1);
        assert!(r.join("Layouts").is_dir());
    }

    #[test]
    fn a_clean_exit_keeps_the_temp_root_while_another_run_uses_it() {
        let r = tmp("exit-shared");
        let mut p = plan_in(&r, std::process::id());
        materialize(&mut p).unwrap();
        std::fs::create_dir_all(p.temp_root.join("999999")).unwrap();
        remove_run_dir(&p);
        assert!(!p.run_dir.exists());
        assert!(p.temp_root.join("999999").is_dir());
    }

    #[test]
    fn the_next_launch_removes_the_folders_of_dead_runs_only() {
        let r = tmp("sweep");
        let mut p = plan_in(&r, 4242);
        materialize(&mut p).unwrap();
        let dead = p.temp_root.join("1111");
        let alive = p.temp_root.join("2222");
        let odd = p.temp_root.join("notes");
        let file = p.temp_root.join("3333");
        for d in [&dead, &alive, &odd] {
            std::fs::create_dir_all(d.join("sub")).unwrap();
        }
        std::fs::write(&file, b"x").unwrap();
        let gone = sweep_dead_runs(&p, &|pid| pid == 2222, &|_| {});
        assert_eq!(gone, std::slice::from_ref(&dead));
        assert!(!dead.exists());
        assert!(alive.is_dir() && odd.is_dir() && file.is_file());
        assert!(p.run_dir.is_dir(), "this run's own folder stays");
    }

    #[cfg(unix)]
    #[test]
    fn the_sweep_never_follows_a_symlink() {
        let r = tmp("sweep-link");
        let mut p = plan_in(&r, 4242);
        materialize(&mut p).unwrap();
        let target = tmp("sweep-link-target");
        std::fs::write(target.join("keep"), b"x").unwrap();
        std::os::unix::fs::symlink(&target, p.temp_root.join("1111")).unwrap();
        assert!(sweep_dead_runs(&p, &|_| false, &|_| {}).is_empty());
        assert!(target.join("keep").exists());
    }

    #[test]
    fn read_only_sweep_takes_only_our_uids_dead_folders_in_tmpdir() {
        let t = tmp("sweep-ro");
        // The folders are created by this test process, so the plan's uid is the real one.
        let uid = Inputs::from_process().uid;
        let i = Inputs {
            uid,
            ..inputs(&[
                ("TLR_PORTABLE_DIR", "/m/d"),
                ("TMPDIR", t.to_str().unwrap()),
            ])
        };
        let mut p = decide(&i, |_| Err(io::Error::from_raw_os_error(libc::EROFS)));
        materialize(&mut p).unwrap();
        assert_eq!(p.temp_root, t.join(format!("TimelineReviewer-{uid}")));
        let dead = p.temp_root.join("1111");
        let dead_suffixed = p.temp_root.join("3333-1f");
        let alive = p.temp_root.join("2222");
        let stranger = p.temp_root.join("notes");
        for d in [&dead, &dead_suffixed, &alive, &stranger] {
            std::fs::create_dir_all(d).unwrap();
        }
        // Another user's folder in bare $TMPDIR is never looked at: the sweep reads only the
        // per-user parent.
        let elsewhere = t.join("1111");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let mut gone = sweep_dead_runs(&p, &|pid| pid == 2222, &|_| {});
        gone.sort();
        assert_eq!(gone, [dead.clone(), dead_suffixed.clone()]);
        for d in [&alive, &stranger, &elsewhere] {
            assert!(d.is_dir(), "{}", d.display());
        }
    }

    // ---- exclusive private folders (HIGH-2) ----

    #[cfg(unix)]
    #[test]
    fn a_preexisting_run_folder_with_the_wrong_mode_is_not_adopted() {
        use std::os::unix::fs::PermissionsExt;
        let t = tmp("planted-mode");
        let uid = Inputs::from_process().uid;
        let parent = t.join(format!("TimelineReviewer-{uid}"));
        std::fs::create_dir_all(parent.join("4242")).unwrap();
        std::fs::set_permissions(parent.join("4242"), std::fs::Permissions::from_mode(0o777))
            .unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        let i = Inputs {
            uid,
            ..inputs(&[
                ("TLR_PORTABLE_DIR", "/m/d"),
                ("TMPDIR", t.to_str().unwrap()),
            ])
        };
        let mut p = decide(&i, |_| Err(io::Error::from_raw_os_error(libc::EROFS)));
        materialize(&mut p).unwrap();
        assert_ne!(
            p.run_dir,
            parent.join("4242"),
            "the planted folder was adopted"
        );
        assert!(p.run_dir.starts_with(&parent));
        assert!(run_dir_pid(p.run_dir.file_name().unwrap().to_str().unwrap()) == Some(4242));
        let mode = std::fs::metadata(&p.run_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        // The planted folder gets nothing.
        assert_eq!(std::fs::read_dir(parent.join("4242")).unwrap().count(), 0);
        // Clean exit removes only our suffixed folder.
        remove_run_dir(&p);
        assert!(!p.run_dir.exists() && parent.join("4242").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_at_the_run_folder_name_is_not_followed() {
        let t = tmp("planted-link");
        let uid = Inputs::from_process().uid;
        let parent = t.join(format!("TimelineReviewer-{uid}"));
        std::fs::create_dir_all(&parent).unwrap();
        let target = tmp("planted-link-target");
        std::os::unix::fs::symlink(&target, parent.join("4242")).unwrap();
        let i = Inputs {
            uid,
            ..inputs(&[
                ("TLR_PORTABLE_DIR", "/m/d"),
                ("TMPDIR", t.to_str().unwrap()),
            ])
        };
        let mut p = decide(&i, |_| Err(io::Error::from_raw_os_error(libc::EROFS)));
        materialize(&mut p).unwrap();
        assert_ne!(p.run_dir, parent.join("4242"));
        assert_eq!(
            std::fs::read_dir(&target).unwrap().count(),
            0,
            "followed the link"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_at_the_per_user_parent_stops_the_run_with_an_error() {
        let t = tmp("planted-parent");
        let uid = Inputs::from_process().uid;
        let target = tmp("planted-parent-target");
        std::os::unix::fs::symlink(&target, t.join(format!("TimelineReviewer-{uid}"))).unwrap();
        let i = Inputs {
            uid,
            ..inputs(&[
                ("TLR_PORTABLE_DIR", "/m/d"),
                ("TMPDIR", t.to_str().unwrap()),
            ])
        };
        let mut p = decide(&i, |_| Err(io::Error::from_raw_os_error(libc::EROFS)));
        materialize(&mut p).unwrap();
        // The link is skipped; the run lands in a fresh suffixed parent, never in the target.
        assert!(!p.temp_root.ends_with(format!("TimelineReviewer-{uid}")));
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_owned_by_someone_else_is_not_private() {
        use std::os::unix::fs::PermissionsExt;
        let t = tmp("owner");
        let uid = Inputs::from_process().uid;
        std::fs::set_permissions(&t, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(is_private_dir(&t, uid, true));
        // The same folder seen by a different effective uid: the owner doesn't match.
        assert!(!is_private_dir(&t, uid + 1, true));
        // A wider mode fails too.
        std::fs::set_permissions(&t, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(!is_private_dir(&t, uid, true));
        // Outside strict mode (a drive's mount-wide owner and mode) both are accepted.
        assert!(is_private_dir(&t, uid + 1, false));
    }

    #[cfg(unix)]
    #[test]
    fn a_foreign_owned_parent_leads_to_a_clear_error_after_a_few_tries() {
        // Every candidate name is taken by a 0777 folder, so no name passes the check.
        let t = tmp("exhausted");
        let base = t.join("TimelineReviewer-1");
        let owner = Inputs::from_process().uid;
        let err = private_dir(&base, owner + 1, true, true);
        // Created fresh by us, but "someone else's" uid never matches: every try fails the check.
        let e = err.unwrap_err();
        assert!(e.to_string().contains("could not create a private folder"));
        assert!(e.to_string().contains("TimelineReviewer-1"));
    }

    #[cfg(unix)]
    #[test]
    fn the_probe_refuses_to_write_through_a_symlink() {
        let r = tmp("probe-link");
        std::fs::create_dir_all(r.join("Layouts")).unwrap();
        std::fs::create_dir_all(r.join("Settings")).unwrap();
        let victim = r.join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        // A symlink at the probe name is replaced, not followed.
        std::os::unix::fs::symlink(&victim, r.join("Settings/.tlr-probe-7")).unwrap();
        probe_writable(&r, 7).unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
    }

    // ---- §12.15: strictness comes from the fresh folder's lstat ----

    #[cfg(unix)]
    fn planted_temp_root(name: &str, mode: u32) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let r = tmp(name);
        let planted = r.join(TEMP_FOLDER);
        std::fs::create_dir_all(&planted).unwrap();
        std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(mode)).unwrap();
        (r, planted)
    }

    #[cfg(unix)]
    #[test]
    fn a_shared_0777_temp_root_on_a_mode_keeping_drive_is_not_adopted() {
        let (r, planted) = planted_temp_root("med5-ext4", 0o777);
        let mut p = plan_in(&r, 4242);
        materialize(&mut p).unwrap();
        assert_ne!(p.temp_root, planted, "adopted a 0777 folder");
        assert!(p.temp_root.starts_with(&r) && p.run_dir.starts_with(&p.temp_root));
        assert_eq!(std::fs::read_dir(&planted).unwrap().count(), 0);
        assert!(p.strict);
    }

    #[cfg(unix)]
    #[test]
    fn a_temp_root_owned_by_another_user_is_not_adopted_when_the_drive_keeps_modes() {
        // Every folder here is owned by the real uid, which the plan treats as "someone else":
        // a fresh folder then reports another owner, so the drive looks mode-less and the run
        // relaxes. This is the FAT/exFAT/NTFS look, not a bindfs one (bindfs passes the creator
        // through); the bindfs case is in the container repros.
        let (r, planted) = planted_temp_root("med5-owner", 0o700);
        let mut p = plan_in(&r, 4242);
        p.uid += 1;
        materialize(&mut p).unwrap();
        assert!(
            !p.strict,
            "a fresh folder with another owner means no per-user modes"
        );
        assert_eq!(p.temp_root, planted);
    }

    #[cfg(unix)]
    #[test]
    fn a_drive_without_modes_keeps_the_relaxed_path() {
        // vfat, exFAT, NTFS report mount-wide values for a fresh folder: the probe says no modes,
        // so the same 0777 parent is adopted.
        let (r, planted) = planted_temp_root("med5-vfat", 0o777);
        let mut p = plan_in(&r, 4242);
        portable_dirs_with(&mut p, &|_, _| false).unwrap();
        assert_eq!(p.temp_root, planted);
        assert!(p.run_dir.is_dir() && !p.strict);
        // A symlink at the name is still refused there.
        let r2 = tmp("med5-vfat-link");
        let target = tmp("med5-vfat-link-target");
        std::os::unix::fs::symlink(&target, r2.join(TEMP_FOLDER)).unwrap();
        let mut p2 = plan_in(&r2, 4242);
        portable_dirs_with(&mut p2, &|_, _| false).unwrap();
        assert_ne!(p2.temp_root, r2.join(TEMP_FOLDER));
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_bindfs_like_drive_that_shows_the_creator_is_strict_and_drops_the_foreign_parent() {
        // The fresh folder reports our uid at 0700 (a FUSE layer passing the creator through),
        // so the 0777 parent fails the strict check and the run moves to a suffixed parent. The
        // folder made in the abandoned parent is removed.
        let (r, planted) = planted_temp_root("med5-bindfs", 0o777);
        let mut p = plan_in(&r, 4242);
        materialize(&mut p).unwrap();
        assert_ne!(p.temp_root, planted);
        assert!(p.strict);
        assert_eq!(
            std::fs::read_dir(&planted).unwrap().count(),
            0,
            "the abandoned attempt's run folder must be removed"
        );
    }

    // ---- LOW-C: failed attempts are removed ----

    #[cfg(unix)]
    #[test]
    fn a_private_dir_that_fails_its_check_is_removed() {
        let t = tmp("low-c");
        let base = t.join("TimelineReviewer-1");
        // A uid that never matches: every created candidate fails the check and must not stay.
        let uid = Inputs::from_process().uid;
        assert!(private_dir(&base, uid + 1, true, true).is_err());
        assert_eq!(
            std::fs::read_dir(&t).unwrap().count(),
            0,
            "failed attempts were left behind"
        );
    }

    // ---- LOW-6: stale suffixed parents ----

    #[cfg(unix)]
    fn make_parent(dir: &Path, name: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn stale_suffixed_parents_beside_the_drive_are_swept_safely() {
        let r = tmp("low6-portable");
        let mut p = plan_in(&r, 4242);
        materialize(&mut p).unwrap();
        let stale = make_parent(&r, "TimelineReviewer-temp-ab12", 0o700);
        std::fs::create_dir_all(stale.join("1111/x")).unwrap();
        std::fs::write(stale.join("export-temp-files-1111.txt"), b"j").unwrap();
        let busy = make_parent(&r, "TimelineReviewer-temp-cd34", 0o700);
        std::fs::create_dir_all(busy.join("2222")).unwrap();
        let wide = make_parent(&r, "TimelineReviewer-temp-ee", 0o777);
        let notes = make_parent(&r, "TimelineReviewer-temp-notes", 0o700);
        let target = tmp("low6-link-target");
        std::os::unix::fs::symlink(&target, r.join("TimelineReviewer-temp-ff")).unwrap();
        let file = r.join("TimelineReviewer-temp-ab99");
        std::fs::write(&file, b"x").unwrap();
        let seen = std::cell::RefCell::new(Vec::new());
        let gone = sweep_stale_parents(
            &p,
            &|pid| pid == 2222,
            &|d| {
                seen.borrow_mut().push(d.to_path_buf());
                // The shell's journal sweep removes the dead run's journal.
                let _ = std::fs::remove_file(d.join("export-temp-files-1111.txt"));
            },
            &|_| {},
        );
        assert_eq!(gone, std::slice::from_ref(&stale));
        assert_eq!(*seen.borrow(), std::slice::from_ref(&stale));
        assert!(!stale.exists());
        for kept in [&busy, &wide, &notes, &target, &file, &p.temp_root] {
            assert!(kept.exists(), "{}", kept.display());
        }
        assert!(r.join("TimelineReviewer-temp-ff").is_symlink());
        assert!(busy.join("2222").is_dir(), "a live pid's folder stays");
    }

    // ---- LOW-E: sweeps hold a directory fd ----

    #[cfg(unix)]
    fn victim(name: &str) -> PathBuf {
        let v = tmp(name);
        std::fs::create_dir_all(v.join("1111")).unwrap();
        std::fs::write(v.join("1111/keep"), b"x").unwrap();
        v
    }

    #[cfg(unix)]
    #[test]
    fn a_parent_swapped_for_a_symlink_mid_sweep_is_not_followed() {
        let r = tmp("low-e-run");
        let mut p = plan_in(&r, 4242);
        materialize(&mut p).unwrap();
        std::fs::create_dir_all(p.temp_root.join("1111/x")).unwrap();
        let v = victim("low-e-run-victim");
        let parent = p.temp_root.clone();
        let moved = r.join("moved");
        // The hook runs after the folder is open and before anything is swept: the attacker
        // renames the real parent away and puts a symlink to the victim in its place.
        let swap = || {
            std::fs::rename(&parent, &moved).unwrap();
            std::os::unix::fs::symlink(&v, &parent).unwrap();
        };
        let gone = sweep_in_hooked(&p.temp_root, &p, &|_| false, &|_| {}, &swap);
        assert!(
            v.join("1111/keep").exists(),
            "the sweep followed the symlink"
        );
        assert_eq!(
            gone.len(),
            1,
            "the original folder is still swept through the fd"
        );
        assert!(!moved.join("1111").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_parent_swapped_for_a_symlink_mid_sweep_is_not_followed_or_removed() {
        let r = tmp("low-e-stale");
        let mut p = plan_in(&r, 4242);
        materialize(&mut p).unwrap();
        let stale = make_parent(&r, "TimelineReviewer-temp-ab12", 0o700);
        std::fs::create_dir_all(stale.join("1111/x")).unwrap();
        let v = victim("low-e-stale-victim");
        let moved = r.join("stale-moved");
        let swap = |path: &Path| {
            std::fs::rename(path, &moved).unwrap();
            std::os::unix::fs::symlink(&v, path).unwrap();
        };
        let gone = sweep_stale_parents_hooked(&p, &|_| false, &|_| {}, &|_| {}, &swap);
        assert!(v.join("1111/keep").exists(), "followed the symlink");
        assert!(
            gone.is_empty(),
            "removing the swapped name must fail, not hit the victim"
        );
        assert!(stale.is_symlink(), "the attacker's symlink is left alone");
        assert!(
            !moved.join("1111").exists(),
            "the checked folder was swept via its fd"
        );
    }

    #[cfg(unix)]
    #[test]
    fn removing_a_tree_unlinks_symlinks_inside_it_and_never_follows_them() {
        let d = tmp("low-e-tree");
        let v = victim("low-e-tree-victim");
        let tree = d.join("tree");
        std::fs::create_dir_all(tree.join("a/b")).unwrap();
        std::fs::write(tree.join("a/b/f"), b"x").unwrap();
        std::os::unix::fs::symlink(&v, tree.join("a/link")).unwrap();
        let fd = fdops::open_dir(&d).unwrap();
        fdops::remove_tree_at(&fd, std::ffi::OsStr::new("tree")).unwrap();
        assert!(!tree.exists());
        assert!(v.join("1111/keep").exists());
        // A symlink can't be opened as a folder through the fd.
        std::os::unix::fs::symlink(&v, d.join("ln")).unwrap();
        assert!(fdops::open_dir_at(&fd, std::ffi::OsStr::new("ln")).is_err());
        assert!(fdops::open_dir(&d.join("ln")).is_err());
    }

    /// `<root>/a/a/a/...`, `depth` folders deep below `root`, built through one fd at a time (as
    /// a planter would; no path is ever that long).
    #[cfg(unix)]
    fn deep_chain(root: &Path, depth: usize) {
        let name = std::ffi::OsStr::new("a");
        let mut fd = fdops::open_dir(root).unwrap();
        for _ in 0..depth {
            fdops::mkdir_at(&fd, name, 0o700).unwrap();
            fd = fdops::open_dir_at(&fd, name).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_tree_past_the_depth_cap_is_left_and_reported_not_followed() {
        let d = tmp("med1-cap");
        std::fs::create_dir(d.join("run")).unwrap();
        std::fs::write(d.join("run/top.txt"), b"x").unwrap();
        deep_chain(&d.join("run"), 12);
        let fd = fdops::open_dir(&d).unwrap();
        let name = std::ffi::OsStr::new("run");
        // Cap 8: the walk reaches level 8 and leaves what lies below. Files above it go.
        let left = fdops::remove_tree_limited(&fd, name, 8).unwrap();
        assert!(left.too_deep && !left.is_complete());
        assert!(
            d.join("run").is_dir(),
            "a subtree that was skipped keeps its parents"
        );
        assert!(!d.join("run/top.txt").exists());
        let text = left_in_place_notice(&d.join("run"), &left).unwrap();
        assert!(text.contains(d.join("run").to_str().unwrap()) && text.contains("4096"));
        // A larger cap finishes the job, which also cleans up after the test.
        let left = fdops::remove_tree_limited(&fd, name, 64).unwrap();
        assert!(left.is_complete());
        assert!(!d.join("run").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_tree_inside_the_cap_is_removed_whole_and_reports_complete() {
        let d = tmp("med1-whole");
        std::fs::create_dir_all(d.join("run/x/y")).unwrap();
        std::fs::write(d.join("run/x/y/f"), b"x").unwrap();
        std::fs::write(d.join("run/g"), b"x").unwrap();
        let fd = fdops::open_dir(&d).unwrap();
        let left = fdops::remove_tree_at(&fd, std::ffi::OsStr::new("run")).unwrap();
        assert!(left.is_complete() && left_in_place_notice(&d, &left).is_none());
        assert!(!d.join("run").exists());
    }

    // Linux only: 4,100 nested folders take well under a second on ext4 and about two minutes on
    // APFS. The small-cap test above covers the logic on every host.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_dead_run_past_the_cap_is_not_counted_as_removed_and_warns_once() {
        let r = tmp("med1-sweep");
        let mut p = plan_in(&r, 4242);
        materialize(&mut p).unwrap();
        let dead = p.temp_root.join("2222");
        std::fs::create_dir(&dead).unwrap();
        deep_chain(&dead, fdops::MAX_TREE_DEPTH + 5);
        let seen = std::cell::RefCell::new(Vec::new());
        let gone = sweep_dead_runs(&p, &|_| false, &|t| seen.borrow_mut().push(t));
        assert!(gone.is_empty(), "a left folder is not 'gone'");
        assert!(dead.is_dir());
        let seen = seen.into_inner();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert!(seen[0].contains(dead.to_str().unwrap()));
        // A second launch finds it again and warns again, without crashing.
        assert!(sweep_dead_runs(&p, &|_| false, &|_| {}).is_empty());
        // Cleanup with rm: it walks with fts, so it needs no fd per level.
        let _ = std::process::Command::new("rm").arg("-rf").arg(&r).status();
    }

    #[cfg(unix)]
    #[test]
    fn swapping_the_run_folder_at_the_check_point_cannot_flip_strictness() {
        // LOW-2: a co-user renames their own 0777 folder over our fresh run folder between the
        // mkdir and the check. The decision comes from the held fd, so it still sees our 0700
        // folder: strict. (A path-based lstat would have seen the 0777 one and relaxed.)
        use std::os::unix::fs::PermissionsExt;
        let r = tmp("low2-swap");
        let mut p = plan_in(&r, 4242);
        let swap = |run: &Path| {
            let aside = run.with_extension("moved");
            std::fs::rename(run, &aside).unwrap();
            std::fs::create_dir(run).unwrap();
            std::fs::set_permissions(run, std::fs::Permissions::from_mode(0o777)).unwrap();
        };
        portable_dirs_hooked(&mut p, &stat_keeps_modes, &swap).unwrap();
        assert!(p.strict, "a swap at the check point flipped strictness");
    }

    #[cfg(unix)]
    #[test]
    fn a_relaxed_drive_adopts_a_parent_showing_the_fresh_folders_owner() {
        // The probe says "no per-user modes"; the parent reports the same uid as the fresh run
        // folder, so it is adopted, and the xdg folders exist. Faking a foreign owner needs
        // root, so the owner-mismatch branch runs in the container repros.
        let (r, planted) = planted_temp_root("low2-owner", 0o777);
        let mut p = plan_in(&r, 4242);
        portable_dirs_with(&mut p, &|_, _| false).unwrap();
        assert_eq!(p.temp_root, planted);
        assert!(!p.strict);
        assert!(p.xdg_dir("cache").is_dir() && p.xdg_dir("state").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn a_stale_parent_with_a_leftover_file_is_kept() {
        let r = tmp("low6-leftover");
        let mut p = plan_in(&r, 4242);
        materialize(&mut p).unwrap();
        let stale = make_parent(&r, "TimelineReviewer-temp-ab12", 0o700);
        std::fs::write(stale.join("export-temp-files-1111.txt"), b"j").unwrap();
        // Nobody removed the journal: the parent stays rather than lose it.
        assert!(sweep_stale_parents(&p, &|_| false, &|_| {}, &|_| {}).is_empty());
        assert!(stale.join("export-temp-files-1111.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn stale_read_only_parents_of_our_uid_only_are_swept_from_tmpdir() {
        let t = tmp("low6-ro");
        let uid = Inputs::from_process().uid;
        let i = Inputs {
            uid,
            ..inputs(&[
                ("TLR_PORTABLE_DIR", "/m/d"),
                ("TMPDIR", t.to_str().unwrap()),
            ])
        };
        let mut p = decide(&i, |_| Err(io::Error::from_raw_os_error(libc::EROFS)));
        materialize(&mut p).unwrap();
        let mine = make_parent(&t, &format!("TimelineReviewer-{uid}-1f2e"), 0o700);
        std::fs::create_dir_all(mine.join("1111")).unwrap();
        let theirs = make_parent(&t, &format!("TimelineReviewer-{}-1f2e", uid + 1), 0o700);
        let gone = sweep_stale_parents(&p, &|_| false, &|_| {}, &|_| {});
        assert_eq!(gone, std::slice::from_ref(&mine));
        assert!(theirs.is_dir() && p.temp_root.is_dir());
    }

    #[test]
    fn installed_mode_has_no_suffixed_parents_to_sweep() {
        let p = decide(&inputs(&[("HOME", "/home/ex")]), ok);
        assert!(sweep_stale_parents(&p, &|_| false, &|_| {}, &|_| {}).is_empty());
    }

    // ---- LOW-7: fail closed ----

    #[cfg(unix)]
    #[test]
    fn a_materialize_failure_is_recorded_so_the_run_stops() {
        // R is a plain file, so R/TimelineReviewer-temp can't be made.
        let d = tmp("low7");
        let not_a_folder = d.join("file");
        std::fs::write(&not_a_folder, b"x").unwrap();
        let mut p = plan_in(&not_a_folder, 4242);
        assert!(p.error.is_none());
        materialize_or_fail(&mut p);
        let e = p.error.expect("a failure stops the run");
        assert!(
            e.starts_with("Could not set up the temporary folder:"),
            "{e}"
        );
        // A good plan records nothing.
        let mut ok_plan = plan_in(&tmp("low7-ok"), 4242);
        materialize_or_fail(&mut ok_plan);
        assert!(ok_plan.error.is_none());
    }

    #[test]
    fn run_folder_names_parse_with_and_without_a_suffix() {
        assert_eq!(run_dir_pid("4242"), Some(4242));
        assert_eq!(run_dir_pid("4242-1f9a"), Some(4242));
        for bad in ["", "x", "42x", "4242-", "4242-zz", "-5", "4242-1-2"] {
            assert_eq!(run_dir_pid(bad), None, "{bad}");
        }
    }

    #[test]
    fn appdir_reached_through_a_symlink_alias_still_finds_the_root() {
        // The runtime builds APPDIR from the raw $TMPDIR string; current_exe is canonical.
        let d = tmp("appdir-alias");
        let real_mount = d.join("mnt");
        std::fs::create_dir_all(real_mount.join("usr/bin")).unwrap();
        let exe = real_mount.join("usr/bin/timeline-reviewer");
        std::fs::write(&exe, b"x").unwrap();
        let drive = d.join("drive");
        std::fs::create_dir_all(&drive).unwrap();
        let image = drive.join("App.AppImage");
        std::fs::write(&image, b"x").unwrap();
        let alias = d.join("alias");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real_mount, &alias).unwrap();
        let i = Inputs {
            exe: Some(exe.canonicalize().unwrap()),
            ..inputs(&[
                ("APPIMAGE", image.to_str().unwrap()),
                ("APPDIR", alias.to_str().unwrap()),
            ])
        };
        assert_eq!(
            portable_root(&i).map(|p| p.canonicalize().unwrap()),
            Some(drive.canonicalize().unwrap())
        );
        // The exe given through the alias also matches the canonical APPDIR.
        let i = Inputs {
            exe: Some(alias.join("usr/bin/timeline-reviewer")),
            ..inputs(&[
                ("APPIMAGE", image.to_str().unwrap()),
                ("APPDIR", real_mount.to_str().unwrap()),
            ])
        };
        assert!(portable_root(&i).is_some());
    }

    #[test]
    fn removal_refuses_a_folder_that_isnt_this_runs() {
        let r = tmp("guard");
        let mut p = plan_in(&r, 4242);
        materialize(&mut p).unwrap();
        p.run_dir = p.temp_root.join("not-a-run");
        std::fs::create_dir_all(&p.run_dir).unwrap();
        remove_run_dir(&p);
        assert!(p.run_dir.is_dir());
        // A pid that isn't ours: also kept.
        p.run_dir = p.temp_root.join("9999");
        std::fs::create_dir_all(&p.run_dir).unwrap();
        remove_run_dir(&p);
        assert!(p.run_dir.is_dir());
    }

    // ---- FAT32 and the launch folder ----

    #[test]
    fn only_the_vfat_magic_counts_as_fat32() {
        assert!(is_fat_magic(0x4d44));
        assert!(!is_fat_magic(0xEF53), "ext4");
        assert!(!is_fat_magic(0x2011BAB0), "exFAT");
        let n = fat32_notice(Path::new("/media/d"));
        assert!(n.contains("/media/d") && n.contains("4 GiB") && n.contains("exFAT"));
    }

    #[test]
    fn a_relative_path_resolves_against_owd_in_mount_mode() {
        let i = inputs(&[("APPDIR", "/tmp/.mount_X"), ("OWD", "/home/ex/case")]);
        assert_eq!(
            launch_dir(&i, || panic!("OWD is set")),
            Some(PathBuf::from("/home/ex/case"))
        );
    }

    #[test]
    fn extract_and_run_mode_falls_back_to_the_parents_cwd() {
        let i = inputs(&[("APPDIR", "/tmp/appimage_extracted_ab/squashfs-root")]);
        assert_eq!(
            launch_dir(&i, || Some(PathBuf::from("/home/ex/case2"))),
            Some(PathBuf::from("/home/ex/case2"))
        );
    }

    #[test]
    fn outside_an_appimage_the_current_folder_is_right() {
        let i = inputs(&[("OWD", "/stale")]);
        assert_eq!(launch_dir(&i, || panic!("not an AppImage")), None);
    }

    #[test]
    fn open_and_export_panels_start_in_the_original_folder() {
        let i = inputs(&[
            ("APPDIR", "/tmp/.mount_X"),
            ("OWD", "/home/ex/case"),
            ("HOME", "/home/ex"),
        ]);
        assert_eq!(
            dialog_start_dir(&i, None, |_| true),
            Some(PathBuf::from("/home/ex/case"))
        );
    }

    #[test]
    fn open_and_export_panels_fall_back_to_home_without_a_usable_owd() {
        let home = ("HOME", "/home/ex");
        let dir = |p: &Path| p != Path::new("/gone");
        // No OWD (extract-and-run mode), a relative one, an empty one, one that is gone.
        for owd in [None, Some("rel/case"), Some(""), Some("/gone")] {
            let mut env = vec![("APPDIR", "/tmp/.mount_X"), home];
            env.extend(owd.map(|o| ("OWD", o)));
            assert_eq!(
                dialog_start_dir(&inputs(&env), None, dir),
                Some(PathBuf::from("/home/ex")),
                "OWD {owd:?}"
            );
        }
    }

    #[test]
    fn open_and_export_panels_never_start_under_the_appdir() {
        // OWD inside the mount (a launch from inside the image), and a HOME that is too.
        let i = inputs(&[
            ("APPDIR", "/tmp/.mount_X"),
            ("OWD", "/tmp/.mount_X/usr"),
            ("HOME", "/home/ex"),
        ]);
        assert_eq!(
            dialog_start_dir(&i, None, |_| true),
            Some(PathBuf::from("/home/ex"))
        );
        let i = inputs(&[
            ("APPDIR", "/tmp/.mount_X"),
            ("OWD", "/tmp/.mount_X/usr/bin"),
            ("HOME", "/tmp/.mount_X/home"),
        ]);
        assert_eq!(dialog_start_dir(&i, None, |_| true), None);
        // A sibling that only shares the name prefix is not under it.
        let i = inputs(&[("APPDIR", "/tmp/.mount_X"), ("OWD", "/tmp/.mount_XY/w")]);
        assert_eq!(
            dialog_start_dir(&i, None, |_| true),
            Some(PathBuf::from("/tmp/.mount_XY/w"))
        );
    }

    #[test]
    fn extract_and_run_mode_starts_the_panels_in_the_launch_folder() {
        // No $OWD; `launch_dir` found the parent's cwd.
        let i = inputs(&[
            ("APPDIR", "/tmp/appimage_extracted_ab/squashfs-root"),
            ("HOME", "/home/ex"),
        ]);
        let launch = Some(PathBuf::from("/home/ex/case2"));
        assert_eq!(
            dialog_start_dir(&i, launch.clone(), |_| true),
            launch.clone()
        );
        // $OWD still wins when both exist.
        let i = inputs(&[
            ("APPDIR", "/tmp/.mount_X"),
            ("OWD", "/home/ex/case"),
            ("HOME", "/home/ex"),
        ]);
        assert_eq!(
            dialog_start_dir(&i, launch.clone(), |_| true),
            Some(PathBuf::from("/home/ex/case"))
        );
        // The launch folder gets the same checks: under APPDIR, gone, or relative falls to $HOME.
        let i = inputs(&[("APPDIR", "/tmp/.mount_X"), ("HOME", "/home/ex")]);
        for bad in ["/tmp/.mount_X/usr", "/gone", "rel"] {
            assert_eq!(
                dialog_start_dir(&i, Some(PathBuf::from(bad)), |p| p != Path::new("/gone")),
                Some(PathBuf::from("/home/ex")),
                "{bad}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn open_and_export_panels_see_through_an_appdir_symlink() {
        let base = tmp("dlg-symlink");
        let real = base.join("real");
        std::fs::create_dir_all(real.join("usr")).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let (appdir, home) = (link.to_str().unwrap(), "/home/ex");
        // APPDIR is the symlink; OWD names the folder by its real path.
        let owd_real = real.join("usr");
        let i = inputs(&[
            ("APPDIR", appdir),
            ("OWD", owd_real.to_str().unwrap()),
            ("HOME", home),
        ]);
        assert_eq!(
            dialog_start_dir(&i, None, |_| true),
            Some(PathBuf::from(home))
        );
        // APPDIR is the real path; OWD goes through the symlink.
        let owd_link = link.join("usr");
        let i = inputs(&[
            ("APPDIR", real.to_str().unwrap()),
            ("OWD", owd_link.to_str().unwrap()),
            ("HOME", home),
        ]);
        assert_eq!(
            dialog_start_dir(&i, None, |_| true),
            Some(PathBuf::from(home))
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn outside_an_appimage_the_panels_keep_their_own_start_folder() {
        let i = inputs(&[("OWD", "/stale"), ("HOME", "/home/ex")]);
        assert_eq!(dialog_start_dir(&i, None, |_| true), None);
    }
}
