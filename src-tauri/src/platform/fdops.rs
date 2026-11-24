//! Folder operations relative to a held directory fd (spec §12.15 LOW-E).
//!
//! A path checked a moment ago can be swapped for a symlink before it is used. Holding the
//! folder open and acting through `openat`, `fstatat(AT_SYMLINK_NOFOLLOW)` and `unlinkat` keeps
//! every step on the folder that was checked. Thin `libc` wrappers, no logic of their own beyond
//! the iterative removal.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::ffi::{CStr, CString, OsStr, OsString};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

/// Folder only, never through a final symlink.
const DIR_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

fn cstr(s: &OsStr) -> io::Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

fn cvt(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

/// Opens the folder at `path`. Fails when the last component is a symlink or not a folder.
pub fn open_dir(path: &Path) -> io::Result<OwnedFd> {
    let c = cstr(path.as_os_str())?;
    // SAFETY: `c` is a NUL-terminated path; the returned fd is owned by the `OwnedFd`.
    let fd = cvt(unsafe { libc::open(c.as_ptr(), DIR_FLAGS) })?;
    // SAFETY: `open` just returned this fd and nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Opens the folder `name` inside `dir`, with the same refusals as [`open_dir`].
pub fn open_dir_at(dir: &OwnedFd, name: &OsStr) -> io::Result<OwnedFd> {
    let c = cstr(name)?;
    // SAFETY: as in `open_dir`; `dir` is a valid open fd for the call.
    let fd = cvt(unsafe { libc::openat(dir.as_raw_fd(), c.as_ptr(), DIR_FLAGS) })?;
    // SAFETY: `openat` just returned this fd and nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// `fstat` on an open folder.
pub fn fstat(fd: &OwnedFd) -> io::Result<libc::stat> {
    // SAFETY: `st` is written by `fstat` before it is read; the fd is valid.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    cvt(unsafe { libc::fstat(fd.as_raw_fd(), &mut st) })?;
    Ok(st)
}

/// `lstat` of `name` inside `dir`: a symlink reports as a symlink.
pub fn stat_at(dir: &OwnedFd, name: &OsStr) -> io::Result<libc::stat> {
    let c = cstr(name)?;
    // SAFETY: as in `fstat`.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    cvt(unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            c.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    })?;
    Ok(st)
}

/// The type bits say "folder".
#[allow(clippy::unnecessary_cast)] // `st_mode`'s width differs by target
pub fn is_dir(st: &libc::stat) -> bool {
    (st.st_mode as u32 & libc::S_IFMT as u32) == libc::S_IFDIR as u32
}

/// The permission bits (`0o777` mask).
#[allow(clippy::unnecessary_cast)] // `st_mode`'s width differs by target
pub fn mode_bits(st: &libc::stat) -> u32 {
    st.st_mode as u32 & 0o777
}

/// The names in the open folder (not `.` or `..`).
pub fn list(dir: &OwnedFd) -> io::Result<Vec<OsString>> {
    // SAFETY: `dup` of a valid fd; `fdopendir` takes ownership of the duplicate on success.
    let dup = cvt(unsafe { libc::dup(dir.as_raw_fd()) })?;
    let dirp = unsafe { libc::fdopendir(dup) };
    if dirp.is_null() {
        let e = io::Error::last_os_error();
        // SAFETY: `fdopendir` failed, so the duplicate is still ours to close.
        unsafe { libc::close(dup) };
        return Err(e);
    }
    let mut names = Vec::new();
    // SAFETY: `dirp` is a live DIR*; `readdir` returns null at the end, and each entry's
    // `d_name` is NUL-terminated and valid until the next `readdir` (copied out here).
    unsafe {
        libc::rewinddir(dirp);
        loop {
            let ent = libc::readdir(dirp);
            if ent.is_null() {
                break;
            }
            let name = CStr::from_ptr((*ent).d_name.as_ptr()).to_bytes();
            if name != b"." && name != b".." {
                names.push(OsString::from_vec(name.to_vec()));
            }
        }
        libc::closedir(dirp);
    }
    Ok(names)
}

/// The deepest folder level `remove_tree_at` follows (the root counts as level 1). A deeper
/// subtree is left in place: a folder 200,000 levels down is a planted one, and one held fd per
/// level would run out long before the walk ended.
pub const MAX_TREE_DEPTH: usize = 4096;

/// What `remove_tree_at` left standing, if anything. A flag is set once per cause.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Removal {
    /// A subtree nested past [`MAX_TREE_DEPTH`] levels.
    pub too_deep: bool,
    /// The process ran out of file descriptors (`EMFILE` or `ENFILE`); the walk stopped.
    pub no_fds: bool,
    /// A folder on another file system (a mount point), left untouched.
    pub other_fs: bool,
}

impl Removal {
    /// Everything under the name is gone.
    pub fn is_complete(&self) -> bool {
        *self == Removal::default()
    }
}

/// One open folder in the walk: its fd, its name in the folder above, and the entries not yet
/// handled. `left` is set when something inside stays, so the folder itself must stay too.
struct Frame {
    fd: OwnedFd,
    name: OsString,
    pending: Vec<OsString>,
    left: bool,
}

fn out_of_fds(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::EMFILE | libc::ENFILE))
}

/// Removes `name` inside `dir`: a folder with everything below it (never following a symlink),
/// or a single file or symlink.
///
/// The walk is iterative: an explicit stack of open folders, so the depth of the tree can't
/// overflow the call stack. A folder's fd closes as soon as the folder is done, so at most
/// [`MAX_TREE_DEPTH`] are open at once. Entries on another file system (`st_dev` differs from
/// the root's) are skipped, and so is anything deeper than the cap; running out of fds stops the
/// walk. What stays is reported in the [`Removal`], not as an error.
pub fn remove_tree_at(dir: &OwnedFd, name: &OsStr) -> io::Result<Removal> {
    remove_tree_limited(dir, name, MAX_TREE_DEPTH)
}

/// [`remove_tree_at`] with the depth cap as a parameter (tests use a small one).
pub fn remove_tree_limited(dir: &OwnedFd, name: &OsStr, max_depth: usize) -> io::Result<Removal> {
    let mut out = Removal::default();
    let st = stat_at(dir, name)?;
    if !is_dir(&st) {
        let c = cstr(name)?;
        // SAFETY: `c` is NUL-terminated; `dir` is a valid open fd.
        cvt(unsafe { libc::unlinkat(dir.as_raw_fd(), c.as_ptr(), 0) })?;
        return Ok(out);
    }
    // A mount point as the root itself: its device differs from the folder holding it.
    if st.st_dev != fstat(dir)?.st_dev {
        out.other_fs = true;
        return Ok(out);
    }
    let root_dev = st.st_dev;
    let open = |parent: &OwnedFd, child: &OsStr| -> io::Result<Frame> {
        let fd = open_dir_at(parent, child)?;
        let pending = list(&fd)?;
        Ok(Frame {
            fd,
            name: child.to_os_string(),
            pending,
            left: false,
        })
    };
    let mut stack = match open(dir, name) {
        Ok(f) => vec![f],
        Err(e) if out_of_fds(&e) => {
            out.no_fds = true;
            return Ok(out);
        }
        Err(e) => return Err(e),
    };
    loop {
        let depth = stack.len();
        let Some(top) = stack.last_mut() else { break };
        let Some(entry) = top.pending.pop() else {
            // This folder is done: close it, then remove it from the folder above.
            let Some(done) = stack.pop() else { break };
            let Frame { fd, name, left, .. } = done;
            drop(fd);
            if left {
                if let Some(up) = stack.last_mut() {
                    up.left = true;
                }
                continue;
            }
            match stack.last() {
                Some(up) => rmdir_at(&up.fd, &name)?,
                None => rmdir_at(dir, &name)?,
            }
            continue;
        };
        let st = stat_at(&top.fd, &entry)?;
        if !is_dir(&st) {
            let c = cstr(&entry)?;
            // SAFETY: `c` is NUL-terminated; `top.fd` is a valid open fd.
            cvt(unsafe { libc::unlinkat(top.fd.as_raw_fd(), c.as_ptr(), 0) })?;
            continue;
        }
        if st.st_dev != root_dev {
            out.other_fs = true;
            top.left = true;
            continue;
        }
        if depth >= max_depth {
            out.too_deep = true;
            top.left = true;
            continue;
        }
        match open(&top.fd, &entry) {
            Ok(child) => stack.push(child),
            Err(e) if out_of_fds(&e) => {
                // Stop here; everything still open closes as the stack drops.
                out.no_fds = true;
                return Ok(out);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// `mkdir` of `name` inside `dir` with `mode` (before the umask). `AlreadyExists` when taken.
pub fn mkdir_at(dir: &OwnedFd, name: &OsStr, mode: u32) -> io::Result<()> {
    let c = cstr(name)?;
    // SAFETY: `c` is NUL-terminated; `dir` is a valid open fd.
    cvt(unsafe { libc::mkdirat(dir.as_raw_fd(), c.as_ptr(), mode as libc::mode_t) }).map(|_| ())
}

/// `fchmod` on an open folder.
pub fn fchmod(fd: &OwnedFd, mode: u32) -> io::Result<()> {
    // SAFETY: valid fd.
    cvt(unsafe { libc::fchmod(fd.as_raw_fd(), mode as libc::mode_t) }).map(|_| ())
}

/// Removes the empty folder `name` inside `dir`. A symlink there fails with `ENOTDIR`.
pub fn rmdir_at(dir: &OwnedFd, name: &OsStr) -> io::Result<()> {
    let c = cstr(name)?;
    // SAFETY: as in `remove_tree_at`.
    cvt(unsafe { libc::unlinkat(dir.as_raw_fd(), c.as_ptr(), libc::AT_REMOVEDIR) }).map(|_| ())
}
