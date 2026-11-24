//! Is a path on a local, fixed volume? (SPEC §3.2 rule 3.)
//!
//! A mapped file on a volume that disappears crashes the app with SIGBUS, so network and
//! removable volumes are copied to the cache first. On macOS a volume is not local when
//! `statfs` lacks `MNT_LOCAL`, or sets `MNT_REMOVABLE`, which the system sets for mounted
//! disk images and external media (a mounted `.dmg` has `MNT_LOCAL` too, so that flag alone
//! doesn't separate it from the boot volume).
//!
//! On Linux (linux-appimage spec §12.7 R-F) `is_local` is an allowlist. By `statfs` magic:
//! network and FUSE are not local; tmpfs, ramfs and overlay are local; btrfs is local when
//! every member device is; any other anonymous-device file system is not local. For a block
//! device, a deny walk over its sysfs ancestors (usb, mmc, memstick, loop, nbd, rbd, zram, fw,
//! iSCSI session, Fibre Channel rport, `removable` of `1` or `removable`) comes first, then
//! the leaf must sit under a PCI root, Hyper-V bus, Xen disk or virtio device. dm, md and
//! bcache are local when all their `slaves/` are; an NVMe multipath head when all its
//! `multipath/` paths are. Anything unresolved is not local. The decision lives in cfg-free
//! functions with injected inputs (a statfs magic number, a sysfs root, `mountinfo` text) so
//! macOS tests cover it; the `linux` wrapper only gathers those inputs.

use std::fs::File;
use std::path::Path;

/// `MNT_REMOVABLE` from `<sys/mount.h>` (not exported by the libc crate).
#[cfg(target_os = "macos")]
const MNT_REMOVABLE: u32 = 0x0000_0200;

#[cfg(target_os = "macos")]
pub fn is_local(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a valid NUL-terminated path and `st` is a properly sized out-parameter.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
        // Can't tell: copy, the safe choice.
        return false;
    }
    let flags = st.f_flags;
    flags & (libc::MNT_LOCAL as u32) != 0 && flags & MNT_REMOVABLE == 0
}

/// `is_local` for an open file: the same decision from `fstatfs` (and, on Linux, `fstat` and
/// `statx(AT_EMPTY_PATH)`) on the descriptor, so nothing is looked up by path and a rename or
/// a symlink swap after the open cannot change which file is judged (tle-ry9.32 F2).
#[cfg(target_os = "macos")]
pub fn is_local_fd(file: &File) -> bool {
    use std::os::unix::io::AsRawFd;
    // SAFETY: `file` is open for the call and `st` is a properly sized out-parameter.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatfs(file.as_raw_fd(), &mut st) } != 0 {
        return false;
    }
    let flags = st.f_flags;
    flags & (libc::MNT_LOCAL as u32) != 0 && flags & MNT_REMOVABLE == 0
}

/// Other platforms: no policy yet, treat everything as local.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn is_local(_path: &Path) -> bool {
    true
}

/// Other platforms: no policy yet, treat everything as local.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn is_local_fd(_file: &File) -> bool {
    true
}

// ---------------------------------------------------------------------------------------
// Linux decision logic. No cfg: the inputs are injected, so the tests run anywhere.
// ---------------------------------------------------------------------------------------

/// `statfs` `f_type` values (from `<linux/magic.h>`) for network and FUSE file systems.
pub const REMOTE_FS_MAGICS: &[u64] = &[
    0x6969,      // NFS
    0x517B,      // SMB
    0xFF53_4D42, // CIFS
    0xFE53_4D42, // SMB2
    0x6573_5546, // FUSE
    0x0102_1997, // 9P
    0x00C3_6400, // Ceph
    0x5346_414F, // AFS
    0x6B41_4653, // kAFS
];

/// `statfs` `f_type` of btrfs. Its `st_dev` is a subvolume's anonymous device (major 0) that
/// never matches the device `mountinfo` lists, so the backing device comes from the mount
/// (matched by mount ID or mount point) instead of sysfs.
pub const BTRFS_MAGIC: u64 = 0x9123_683E;

/// Local file systems with no block device (major 0 `st_dev`): tmpfs, overlayfs, ramfs. They
/// count as local. `open` never maps the original file (it maps a clone or reads with
/// `pread`), so a file here can't raise SIGBUS; FICLONE fails with `EOPNOTSUPP` and the
/// `pread` path runs. Any other major-0 file system stays "can't tell", so not local.
pub const ANON_LOCAL_MAGICS: &[u64] = &[
    0x0102_1994, // tmpfs
    0x794C_7630, // overlayfs
    0x8584_58F6, // ramfs
];

/// True when the `statfs` magic names a network or FUSE file system.
pub fn fs_magic_is_remote(magic: u64) -> bool {
    REMOTE_FS_MAGICS.contains(&magic)
}

/// Maximum depth when following `slaves/` (device-mapper over device-mapper over ...).
const MAX_SLAVE_DEPTH: u32 = 8;

fn name_has_prefix_digit(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|r| r.chars().next())
        .is_some_and(|c| c.is_ascii_digit())
}

/// Judges one resolved sysfs device directory (a canonical path under `root`). False means
/// "not local or can't tell".
fn device_dir_is_local(root: &Path, dir: &Path, depth: u32) -> bool {
    if depth > MAX_SLAVE_DEPTH {
        return false;
    }
    // 1. Deny walk: the device and its parents up to (not including) the sysfs root.
    let mut allowed = false;
    let mut cur = Some(dir);
    while let Some(d) = cur {
        if d == root || !d.starts_with(root) {
            break;
        }
        let name = d.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if is_denied_name(name) {
            return false;
        }
        if let Ok(v) = std::fs::read_to_string(d.join("removable"))
            && matches!(v.trim(), "1" | "removable")
        {
            return false;
        }
        allowed |= is_allowed_name(name);
        cur = d.parent();
    }
    // A partition has no `slaves/` or `multipath/` of its own: run the stacked-device checks
    // on its disk (the parent folder). The deny walk above already covered that folder.
    let disk = if dir.join("partition").exists() {
        dir.parent().unwrap_or(dir)
    } else {
        dir
    };
    // 4. Stacked devices (dm, md, bcache): local only when every entry under `slaves/` is.
    if let Some(r) = all_local(root, &disk.join("slaves"), depth) {
        return r;
    }
    // 4. An NVMe multipath head has no PCI parent of its own: local only when every path
    //    under `multipath/` is. Kernels before 6.14 have no `multipath/` folder, so the head
    //    is judged by the controllers its `nvme-subsysN/` folder links to instead.
    if disk.components().any(|c| c.as_os_str() == "nvme-subsystem") {
        return match all_local(root, &disk.join("multipath"), depth) {
            Some(r) => r,
            None => disk
                .parent()
                .is_some_and(|subsys| controllers_local(root, subsys, depth)),
        };
    }
    // 3. Allow test: a PCI root, Hyper-V bus, Xen disk or virtio device above the leaf.
    allowed
}

/// `Some(verdict)` when `folder` holds at least one symlink to a device: local only when
/// every one resolves and is local. `None` when the folder is missing or empty.
fn all_local(root: &Path, folder: &Path, depth: u32) -> Option<bool> {
    let rd = std::fs::read_dir(folder).ok()?;
    let mut any = false;
    for e in rd.flatten() {
        any = true;
        match std::fs::canonicalize(e.path()) {
            Ok(p) if device_dir_is_local(root, &p, depth + 1) => {}
            _ => return Some(false),
        }
    }
    any.then_some(true)
}

/// The `nvmeN` controller links in an `nvme-subsysN/` folder: local only when there is at
/// least one and every one resolves, passes the deny walk and sits under an allowed bus. A
/// fabrics controller (`virtual/nvme-fabrics/...`) fails the allow test.
fn controllers_local(root: &Path, subsys: &Path, depth: u32) -> bool {
    let Ok(rd) = std::fs::read_dir(subsys) else {
        return false;
    };
    let mut any = false;
    for e in rd.flatten() {
        let name = e.file_name();
        let is_ctrl = name.to_str().is_some_and(|n| {
            n.strip_prefix("nvme")
                .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        });
        if !is_ctrl {
            continue;
        }
        any = true;
        match std::fs::canonicalize(e.path()) {
            Ok(p) if device_dir_is_local(root, &p, depth + 1) => {}
            _ => return false,
        }
    }
    any
}

/// Ancestor names that mean removable, hot-plug or network-backed storage (R-F step 2).
fn is_denied_name(name: &str) -> bool {
    ["loop", "usb", "nbd", "rbd", "zram", "fw", "session"]
        .iter()
        .any(|p| name_has_prefix_digit(name, p))
        || name.starts_with("mmc")
        || name.starts_with("memstick")
        || name.starts_with("rport-")
}

/// Ancestor names that put a device on fixed internal or paravirtual hardware (R-F step 3):
/// a PCI root (`pci0000:00`), Hyper-V (`VMBUS:00`), Xen (`vbd-51712`), virtio (`virtio0`).
fn is_allowed_name(name: &str) -> bool {
    let pci_root = name.strip_prefix("pci").is_some_and(|r| {
        let b = r.as_bytes();
        b.len() == 7 && b[4] == b':' && b[..4].iter().chain(&b[5..]).all(u8::is_ascii_hexdigit)
    });
    pci_root
        || name.starts_with("VMBUS:")
        || name.starts_with("vbd-")
        || name_has_prefix_digit(name, "virtio")
}

/// Is the block device `major:minor` fixed and internal, judged from the sysfs tree at `root`
/// (`/sys` in production)? A missing entry is "can't tell" and returns false.
pub fn block_device_is_local(root: &Path, major: u32, minor: u32) -> bool {
    let Ok(canon_root) = std::fs::canonicalize(root) else {
        return false;
    };
    let entry = root.join("dev/block").join(format!("{major}:{minor}"));
    let Ok(dir) = std::fs::canonicalize(&entry) else {
        return false;
    };
    device_dir_is_local(&canon_root, &dir, 0)
}

/// A btrfs mount whose source device is `major:minor`: local only when every member device of
/// that file system is. Members come from `<root>/fs/btrfs/<fsid>/devices/`; the group that
/// holds the source device is the file system. When sysfs doesn't list the file system, the
/// source device alone decides.
pub fn btrfs_is_local(root: &Path, major: u32, minor: u32) -> bool {
    let Ok(canon_root) = std::fs::canonicalize(root) else {
        return false;
    };
    let Ok(src) = std::fs::canonicalize(root.join("dev/block").join(format!("{major}:{minor}")))
    else {
        return false;
    };
    if let Ok(groups) = std::fs::read_dir(root.join("fs/btrfs")) {
        for g in groups.flatten() {
            let Ok(members) = std::fs::read_dir(g.path().join("devices")) else {
                continue;
            };
            let dirs: Vec<_> = members
                .flatten()
                .map(|m| std::fs::canonicalize(m.path()))
                .collect();
            if dirs.iter().any(|d| d.as_ref().is_ok_and(|d| *d == src)) {
                return dirs.iter().all(|d| {
                    d.as_ref()
                        .is_ok_and(|d| device_dir_is_local(&canon_root, d, 0))
                });
            }
        }
    }
    device_dir_is_local(&canon_root, &src, 0)
}

/// One `/proc/self/mountinfo` line, reduced to what the decision needs.
#[derive(Debug, PartialEq, Eq)]
pub struct MountEntry {
    /// Field 1: the mount ID (what `statx` reports in `stx_mnt_id`).
    pub id: u64,
    /// Field 5: where it is mounted, with `\040`-style escapes decoded.
    pub mount_point: String,
    /// The mount source after the ` - ` separator (a device node for block-backed mounts).
    pub source: String,
}

/// Decodes the `\ooo` octal escapes mountinfo uses for spaces and the like.
fn unescape_mountinfo(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 4 <= b.len()
            && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c))
        {
            let v = u32::from(b[i + 1] - b'0') * 64
                + u32::from(b[i + 2] - b'0') * 8
                + u32::from(b[i + 3] - b'0');
            out.push(v as u8);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_mountinfo_line(line: &str) -> Option<MountEntry> {
    let (head, tail) = line.split_once(" - ")?;
    let mut h = head.split_whitespace();
    let id = h.next()?.parse().ok()?;
    h.next()?; // parent mount ID
    h.next()?; // st_dev of the superblock: not the st_dev of a btrfs subvolume's files
    h.next()?; // root within the file system
    let mount_point = unescape_mountinfo(h.next()?);
    let mut t = tail.split_whitespace();
    t.next()?; // file system type
    let source = unescape_mountinfo(t.next()?);
    Some(MountEntry {
        id,
        mount_point,
        source,
    })
}

/// Every well-formed mountinfo line; a malformed one is skipped, not fatal.
pub fn parse_mountinfo(text: &str) -> Vec<MountEntry> {
    text.lines().filter_map(parse_mountinfo_line).collect()
}

/// The mount a file belongs to: by mount ID when `statx` gave one and mountinfo has it,
/// otherwise the entry with the longest mount point that is a prefix of `path` (the last of
/// equals, since a later mount shadows an earlier one).
pub fn find_mount<'a>(
    entries: &'a [MountEntry],
    mnt_id: Option<u64>,
    path: &Path,
) -> Option<&'a MountEntry> {
    if let Some(id) = mnt_id
        && let Some(e) = entries.iter().find(|e| e.id == id)
    {
        return Some(e);
    }
    entries
        .iter()
        .filter(|e| path.starts_with(&e.mount_point))
        .max_by_key(|e| Path::new(&e.mount_point).components().count())
}

/// The full Linux decision. `dev` is the file's `st_dev` as (major, minor); `mnt_id` is its
/// `statx` mount ID when the kernel gave one; `path` is its canonical path; `rdev_of` maps a
/// device node path (a `mountinfo` source) to its (major, minor).
pub fn linux_is_local(
    magic: u64,
    dev: (u32, u32),
    mnt_id: Option<u64>,
    path: &Path,
    sysfs_root: &Path,
    mountinfo: &str,
    rdev_of: &dyn Fn(&str) -> Option<(u32, u32)>,
) -> bool {
    if fs_magic_is_remote(magic) {
        return false;
    }
    if dev.0 != 0 {
        return block_device_is_local(sysfs_root, dev.0, dev.1);
    }
    // Anonymous device: no block device behind it, or only btrfs has a way back to one.
    if ANON_LOCAL_MAGICS.contains(&magic) {
        return true;
    }
    if magic != BTRFS_MAGIC {
        return false;
    }
    let entries = parse_mountinfo(mountinfo);
    let Some(entry) = find_mount(&entries, mnt_id, path) else {
        return false;
    };
    match rdev_of(&entry.source) {
        Some((maj, min)) => btrfs_is_local(sysfs_root, maj, min),
        None => false,
    }
}

/// The mount ID of `path` from `statx(STATX_MNT_ID)`; `None` when the kernel (before 5.8)
/// or the call can't give one.
#[cfg(target_os = "linux")]
fn statx_mount_id(c: &std::ffi::CStr) -> Option<u64> {
    // SAFETY: `c` is a valid NUL-terminated path and `sx` is a properly sized out-parameter.
    let mut sx: libc::statx = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statx(libc::AT_FDCWD, c.as_ptr(), 0, libc::STATX_MNT_ID, &mut sx) };
    (rc == 0 && sx.stx_mask & libc::STATX_MNT_ID != 0).then_some(sx.stx_mnt_id)
}

/// The mount ID of an open file from `statx(fd, "", AT_EMPTY_PATH, STATX_MNT_ID)`.
#[cfg(target_os = "linux")]
fn statx_mount_id_fd(fd: std::os::unix::io::RawFd) -> Option<u64> {
    // SAFETY: `fd` is open for the call, the path is an empty NUL-terminated string, and `sx`
    // is a properly sized out-parameter.
    let mut sx: libc::statx = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::statx(
            fd,
            c"".as_ptr(),
            libc::AT_EMPTY_PATH,
            libc::STATX_MNT_ID,
            &mut sx,
        )
    };
    (rc == 0 && sx.stx_mask & libc::STATX_MNT_ID != 0).then_some(sx.stx_mnt_id)
}

/// Linux: `is_local` on the descriptor. `fstatfs` gives the magic, `fstat` the `st_dev` that
/// sysfs resolves, and `statx` with `AT_EMPTY_PATH` the mount ID. The path the mount fallback
/// needs (a btrfs file on a kernel without `STATX_MNT_ID`) is the kernel's own answer for this
/// descriptor, read from `/proc/self/fd`, not a lookup of the name the user typed.
#[cfg(target_os = "linux")]
pub fn is_local_fd(file: &File) -> bool {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::io::AsRawFd;
    let fd = file.as_raw_fd();
    // SAFETY: `fd` is open for the call and `st` is a properly sized out-parameter.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatfs(fd, &mut st) } != 0 {
        return false;
    }
    let Ok(md) = file.metadata() else {
        return false;
    };
    let dev = md.dev();
    let dev = (libc::major(dev), libc::minor(dev));
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let rdev_of = |src: &str| {
        std::fs::metadata(src).ok().map(|m| {
            let r = m.rdev();
            (libc::major(r), libc::minor(r))
        })
    };
    let canon = std::fs::read_link(format!("/proc/self/fd/{fd}")).unwrap_or_default();
    linux_is_local(
        st.f_type as u64,
        dev,
        statx_mount_id_fd(fd),
        &canon,
        Path::new("/sys"),
        &mountinfo,
        &rdev_of,
    )
}

/// Linux: thin wrapper that gathers `statfs`, `stat`, `statx` and `/proc/self/mountinfo`.
#[cfg(target_os = "linux")]
pub fn is_local(path: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a valid NUL-terminated path and `st` is a properly sized out-parameter.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
        return false;
    }
    let Ok(md) = std::fs::metadata(path) else {
        return false;
    };
    let dev = md.dev();
    let dev = (libc::major(dev), libc::minor(dev));
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let rdev_of = |src: &str| {
        std::fs::metadata(src).ok().map(|m| {
            let r = m.rdev();
            (libc::major(r), libc::minor(r))
        })
    };
    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    linux_is_local(
        st.f_type as u64,
        dev,
        statx_mount_id(&c),
        &canon,
        Path::new("/sys"),
        &mountinfo,
        &rdev_of,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    /// A fixture sysfs: `devices/<rel>` holds real directories, `dev/block/M:m` links to them.
    struct Sys {
        dir: tempfile::TempDir,
    }

    impl Sys {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            fs::create_dir_all(dir.path().join("dev/block")).unwrap();
            Sys { dir }
        }
        fn add(&self, mm: &str, rel: &str) {
            let real = self.dir.path().join("devices").join(rel);
            fs::create_dir_all(&real).unwrap();
            // The link lives in dev/block, two levels below the sysfs root.
            symlink(
                format!("../../devices/{rel}"),
                self.dir.path().join("dev/block").join(mm),
            )
            .unwrap();
        }
        fn write(&self, rel: &str, file: &str, v: &str) {
            fs::write(self.dir.path().join("devices").join(rel).join(file), v).unwrap();
        }
        fn local(&self, maj: u32, min: u32) -> bool {
            block_device_is_local(self.dir.path(), maj, min)
        }
    }

    #[test]
    fn network_and_fuse_magics_are_remote() {
        for m in [
            0x6969,
            0x517B,
            0xFF53_4D42,
            0xFE53_4D42,
            0x6573_5546,
            0x0102_1997,
            0x00C3_6400,
            0x5346_414F,
            0x6B41_4653, // kAFS
        ] {
            assert!(fs_magic_is_remote(m), "{m:#x}");
        }
        assert!(!fs_magic_is_remote(0xEF53)); // ext4
        assert!(!fs_magic_is_remote(0x5846_5342)); // xfs
        assert!(!fs_magic_is_remote(BTRFS_MAGIC));
    }

    #[test]
    fn sata_and_nvme_are_local() {
        let s = Sys::new();
        s.add(
            "8:0",
            "pci0000:00/0000:00:1f.2/ata1/host0/target0:0:0/0:0:0:0/block/sda",
        );
        s.write(
            "pci0000:00/0000:00:1f.2/ata1/host0/target0:0:0/0:0:0:0/block/sda",
            "removable",
            "0\n",
        );
        s.add("259:0", "pci0000:00/0000:00:1d.0/nvme/nvme0/nvme0n1");
        assert!(s.local(8, 0));
        assert!(s.local(259, 0));
    }

    #[test]
    fn usb_is_not_local() {
        let s = Sys::new();
        s.add(
            "8:16",
            "pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0/host6/target6:0:0/6:0:0:0/block/sdb",
        );
        assert!(!s.local(8, 16));
    }

    #[test]
    fn usb_partition_resolves_through_its_disk() {
        let s = Sys::new();
        let disk = "pci0000:00/0000:00:14.0/usb1/1-2/1-2:1.0/host6/target6:0:0/6:0:0:0/block/sdb";
        s.add("8:17", &format!("{disk}/sdb1"));
        assert!(!s.local(8, 17));
        // A removable flag on the disk covers its partition even without a usb ancestor.
        let s = Sys::new();
        s.add("8:33", "pci0000:00/ata2/block/sdc/sdc1");
        s.write("pci0000:00/ata2/block/sdc", "removable", "1\n");
        assert!(!s.local(8, 33));
        // And a fixed disk's partition stays local.
        let s = Sys::new();
        s.add("8:1", "pci0000:00/ata1/block/sda/sda1");
        s.write("pci0000:00/ata1/block/sda", "removable", "0\n");
        assert!(s.local(8, 1));
    }

    #[test]
    fn mmc_is_not_local() {
        let s = Sys::new();
        s.add(
            "179:0",
            "platform/soc/mmc_host/mmc0/mmc0:0001/block/mmcblk0",
        );
        assert!(!s.local(179, 0));
        s.add(
            "179:1",
            "platform/soc/mmc_host/mmc0/mmc0:0001/block/mmcblk0/mmcblk0p1",
        );
        assert!(!s.local(179, 1));
    }

    #[test]
    fn loop_is_not_local() {
        let s = Sys::new();
        s.add("7:0", "virtual/block/loop0");
        assert!(!s.local(7, 0));
    }

    #[test]
    fn removable_one_is_not_local() {
        let s = Sys::new();
        s.add("8:48", "pci0000:00/ata3/block/sdd");
        s.write("pci0000:00/ata3/block/sdd", "removable", "1\n");
        assert!(!s.local(8, 48));
    }

    #[test]
    fn missing_entry_is_not_local() {
        let s = Sys::new();
        assert!(!s.local(8, 99));
        assert!(!block_device_is_local(
            Path::new("/nonexistent-sysfs-root"),
            8,
            0
        ));
    }

    /// A stacked device (`dm-0`, `md0`) at `dev`, with a `slaves/<name>` symlink to each device
    /// in `unders` (name, path under `devices/`). The links are relative, as the kernel's are.
    fn stack(s: &Sys, mm: &str, dev: &str, unders: &[(&str, &str)]) {
        s.add(mm, dev);
        links(s, dev, "slaves", unders);
    }

    /// `devices/<dev>/<folder>/<name>` -> a relative link to `devices/<rel>`.
    fn links(s: &Sys, dev: &str, folder: &str, items: &[(&str, &str)]) {
        let dir = s.dir.path().join("devices").join(dev).join(folder);
        fs::create_dir_all(&dir).unwrap();
        // Up to `devices/`: one level per component of `dev`, plus one for `folder`.
        let up = "../".repeat(dev.matches('/').count() + 2);
        for (name, rel) in items {
            symlink(format!("{up}{rel}"), dir.join(name)).unwrap();
        }
    }

    #[test]
    fn dm_over_usb_is_not_local() {
        let s = Sys::new();
        let usb = "pci0000:00/usb1/1-2/host6/block/sdb/sdb1";
        s.add("8:17", usb);
        stack(&s, "253:0", "virtual/block/dm-0", &[("sdb1", usb)]);
        assert!(!s.local(253, 0));
    }

    #[test]
    fn dm_over_sata_is_local() {
        let s = Sys::new();
        let sata = "pci0000:00/ata1/host0/block/sda/sda2";
        s.add("8:2", sata);
        stack(&s, "253:0", "virtual/block/dm-0", &[("sda2", sata)]);
        assert!(s.local(253, 0));
    }

    #[test]
    fn md_raid_over_sata_is_local_and_over_a_usb_member_is_not() {
        let s = Sys::new();
        let a = "pci0000:00/ata1/host0/block/sda/sda1";
        let b = "pci0000:00/ata2/host1/block/sdb/sdb1";
        let u = "pci0000:00/usb1/1-2/host6/block/sdc/sdc1";
        s.add("8:1", a);
        s.add("8:17", b);
        s.add("8:33", u);
        stack(&s, "9:0", "virtual/block/md0", &[("sda1", a), ("sdb1", b)]);
        assert!(s.local(9, 0));
        stack(&s, "9:1", "virtual/block/md1", &[("sda1", a), ("sdc1", u)]);
        assert!(!s.local(9, 1));
        s.add("9:2", "virtual/block/md2");
        assert!(!s.local(9, 2)); // no members to judge
    }

    #[test]
    fn dm_stacked_on_dm_follows_the_chain() {
        let s = Sys::new();
        let usb = "pci0000:00/usb1/1-2/host6/block/sdb/sdb1";
        s.add("8:17", usb);
        stack(&s, "253:0", "virtual/block/dm-0", &[("sdb1", usb)]);
        stack(
            &s,
            "253:1",
            "virtual/block/dm-1",
            &[("dm-0", "virtual/block/dm-0")],
        );
        assert!(!s.local(253, 1));
    }

    // Fixture provenance. REAL (captured with `readlink -f /sys/dev/block/M:m`): the
    // `captured_ubuntu_24_04_aarch64` test (QEMU virtio, USB, NVMe multipath and plain NVMe,
    // kernel 7.0), the loop/nbd/ram paths in the aarch64 build container, and the container's
    // virtio-blk path in `paravirtual_and_hyperv_disks_are_local`. SYNTHETIC (built from
    // documented sysfs shapes, not yet captured): iSCSI, Fibre Channel, FireWire, memstick,
    // NVMe over fabrics, rbd, zram, VMBUS, Xen vbd, virtio MMIO, dm, md, btrfs member groups,
    // the "removable" word on a Thunderbolt bridge, and the extra PCI paths below.

    const PCIE_NVME: &str = "pci0000:00/0000:00:1d.0/0000:3d:00.0/nvme/nvme0/nvme0c0n1";
    const FABRICS_NVME: &str = "virtual/nvme-fabrics/ctl/nvme1/nvme1c1n1";
    const HEAD: &str = "virtual/nvme-subsystem/nvme-subsys0/nvme0n1";

    #[test]
    fn nvme_multipath_head_is_local_over_pci_paths_only() {
        let s = Sys::new();
        s.add("259:9", PCIE_NVME);
        s.add("259:8", FABRICS_NVME);
        // One PCI path, and a second PCI path.
        s.add("259:0", HEAD);
        links(&s, HEAD, "multipath", &[("nvme0c0n1", PCIE_NVME)]);
        assert!(s.local(259, 0));
        let h2 = "virtual/nvme-subsystem/nvme-subsys1/nvme1n1";
        s.add("259:1", h2);
        links(&s, h2, "multipath", &[("a", PCIE_NVME), ("b", PCIE_NVME)]);
        assert!(s.local(259, 1));
        // A fabrics path, alone or beside a PCI path, makes the head not local.
        let h3 = "virtual/nvme-subsystem/nvme-subsys2/nvme2n1";
        s.add("259:2", h3);
        links(&s, h3, "multipath", &[("c", FABRICS_NVME)]);
        assert!(!s.local(259, 2));
        let h4 = "virtual/nvme-subsystem/nvme-subsys3/nvme3n1";
        s.add("259:3", h4);
        links(
            &s,
            h4,
            "multipath",
            &[("a", PCIE_NVME), ("c", FABRICS_NVME)],
        );
        assert!(!s.local(259, 3));
        // No `multipath/` folder, or an empty one: can't tell.
        s.add("259:4", "virtual/nvme-subsystem/nvme-subsys4/nvme4n1");
        assert!(!s.local(259, 4));
        let h6 = "virtual/nvme-subsystem/nvme-subsys6/nvme6n1";
        s.add("259:6", h6);
        fs::create_dir_all(s.dir.path().join("devices").join(h6).join("multipath")).unwrap();
        assert!(!s.local(259, 6));
    }

    /// The Ubuntu 24.04 aarch64 QEMU guest (kernel 7.0, `nvme_core.multipath=Y`), copied from
    /// the VM kit's captures. Link targets are relative, as in sysfs.
    #[test]
    fn captured_ubuntu_24_04_aarch64() {
        let s = Sys::new();
        // virtio root disk and data disk; `removable` reads 0.
        let vda1 = "pci0000:00/0000:00:03.0/virtio1/block/vda/vda1";
        let vdb = "pci0000:00/0000:00:05.0/virtio3/block/vdb";
        s.add("253:1", vda1);
        s.write(
            "pci0000:00/0000:00:03.0/virtio1/block/vda",
            "removable",
            "0\n",
        );
        s.add("253:16", vdb);
        s.write(
            "pci0000:00/0000:00:05.0/virtio3/block/vdb",
            "removable",
            "0\n",
        );
        assert!(s.local(253, 1));
        assert!(s.local(253, 16));
        // USB stick (disk removable=1, hubs "unknown") and a USB disk behind a hub.
        let sda = "pci0000:00/0000:00:02.0/usb2/2-3/2-3:1.0/host0/target0:0:0/0:0:0:0/block/sda";
        let sdb =
            "pci0000:00/0000:00:02.0/usb1/1-4/1-4.1/1-4.1:1.0/host1/target1:0:0/1:0:0:0/block/sdb";
        s.add("8:0", sda);
        s.write(sda, "removable", "1\n");
        s.write("pci0000:00/0000:00:02.0/usb2/2-3", "removable", "unknown\n");
        s.add("8:16", sdb);
        s.write("pci0000:00/0000:00:02.0/usb1/1-4", "removable", "unknown\n");
        assert!(!s.local(8, 0));
        assert!(!s.local(8, 16));
        // Native multipath: the head resolves under virtual/nvme-subsystem, `slaves/` is
        // empty, and `multipath/` links to the two PCI paths.
        let head = "virtual/nvme-subsystem/nvme-subsys0/nvme0n1";
        let p0 = "pci0000:00/0000:00:06.0/nvme/nvme0/nvme0c0n1";
        let p1 = "pci0000:00/0000:00:07.0/nvme/nvme1/nvme0c1n1";
        s.add("259:2", head);
        s.write(head, "removable", "0\n");
        fs::create_dir_all(s.dir.path().join("devices").join(head).join("slaves")).unwrap();
        links(
            &s,
            head,
            "multipath",
            &[("nvme0c0n1", p0), ("nvme0c1n1", p1)],
        );
        s.add("259:0", p0);
        s.add("259:1", p1);
        assert!(s.local(259, 2));
        assert!(s.local(259, 0));
        // Plain NVMe (no subsystem) on the second capture.
        let s2 = Sys::new();
        s2.add("259:0", "pci0000:00/0000:00:06.0/nvme/nvme0/nvme0n1");
        assert!(s2.local(259, 0));
        // Container-host shapes: ram disks and loop devices live under virtual/block.
        s2.add("1:0", "virtual/block/ram0");
        s2.add("7:0", "virtual/block/loop0");
        s2.add("43:0", "virtual/block/nbd0");
        assert!(!s2.local(1, 0));
        assert!(!s2.local(7, 0));
        assert!(!s2.local(43, 0));
    }

    /// A multipath head `nvme0n1` with its `multipath/` links and a partition `nvme0n1p1`
    /// (a folder with a `partition` file), shaped like the kernel-7.0 capture.
    fn head_with_partition(s: &Sys, paths: &[(&str, &str)]) -> &'static str {
        let head = "virtual/nvme-subsystem/nvme-subsys0/nvme0n1";
        s.add("259:2", head);
        links(s, head, "multipath", paths);
        let part = "virtual/nvme-subsystem/nvme-subsys0/nvme0n1/nvme0n1p1";
        s.add("259:3", part);
        s.write(part, "partition", "1\n");
        part
    }

    #[test]
    fn a_partition_of_a_multipath_head_is_local_and_so_is_lvm_over_it() {
        let p0 = "pci0000:00/0000:00:06.0/nvme/nvme0/nvme0c0n1";
        let p1 = "pci0000:00/0000:00:07.0/nvme/nvme1/nvme0c1n1";
        let s = Sys::new();
        s.add("259:0", p0);
        s.add("259:1", p1);
        let part = head_with_partition(&s, &[("nvme0c0n1", p0), ("nvme0c1n1", p1)]);
        assert!(s.local(259, 3));
        // LVM: dm-0's only slave is the head partition.
        stack(&s, "252:0", "virtual/block/dm-0", &[("nvme0n1p1", part)]);
        assert!(s.local(252, 0));
    }

    #[test]
    fn a_partition_of_a_multipath_head_over_a_fabrics_path_is_not_local() {
        let s = Sys::new();
        s.add("259:0", PCIE_NVME);
        s.add("259:1", FABRICS_NVME);
        let part = head_with_partition(&s, &[("a", PCIE_NVME), ("b", FABRICS_NVME)]);
        assert!(!s.local(259, 3));
        stack(&s, "252:0", "virtual/block/dm-0", &[("nvme0n1p1", part)]);
        assert!(!s.local(252, 0));
    }

    /// Kernels before 6.14 have no `multipath/` folder: the `nvme-subsysN/` folder holds
    /// `nvmeN` links to the controller devices. SYNTHETIC: shaped from the verifier's fixture,
    /// not yet captured on a 5.15 or 6.8 kernel.
    fn pre_614_head(s: &Sys, ctrls: &[(&str, &str)]) {
        let head = "virtual/nvme-subsystem/nvme-subsys0/nvme0n1";
        s.add("259:2", head);
        let subsys = s
            .dir
            .path()
            .join("devices/virtual/nvme-subsystem/nvme-subsys0");
        for (name, rel) in ctrls {
            // From `nvme-subsys0` up to `devices/`: three levels.
            symlink(format!("../../../{rel}"), subsys.join(name)).unwrap();
        }
    }

    #[test]
    fn a_multipath_head_without_a_multipath_folder_is_judged_by_its_controllers() {
        let c0 = "pci0000:00/0000:00:06.0/nvme/nvme0";
        let c1 = "pci0000:00/0000:00:07.0/nvme/nvme1";
        let s = Sys::new();
        s.add("259:8", c0);
        s.add("259:9", c1);
        pre_614_head(&s, &[("nvme0", c0), ("nvme1", c1)]);
        assert!(s.local(259, 2));
        // A fabrics controller makes the head not local.
        let s = Sys::new();
        let fc = "virtual/nvme-fabrics/ctl/nvme1";
        s.add("259:8", c0);
        s.add("259:9", fc);
        pre_614_head(&s, &[("nvme0", c0), ("nvme1", fc)]);
        assert!(!s.local(259, 2));
        // No controller links at all: can't tell.
        let s = Sys::new();
        pre_614_head(&s, &[]);
        assert!(!s.local(259, 2));
        // A USB-attached controller fails the deny walk.
        let s = Sys::new();
        let uc = "pci0000:00/0000:00:02.0/usb1/1-4/nvme/nvme0";
        s.add("259:8", uc);
        pre_614_head(&s, &[("nvme0", uc)]);
        assert!(!s.local(259, 2));
    }

    #[test]
    fn mmc_and_iscsi_under_a_pci_root_are_still_not_local() {
        // The deny walk must win over the PCI allow.
        let s = Sys::new();
        s.add(
            "179:0",
            "pci0000:00/0000:00:1c.0/mmc_host/mmc0/mmc0:0001/block/mmcblk0",
        );
        s.add(
            "8:16",
            "pci0000:00/0000:00:03.0/host3/session1/target3:0:0/3:0:0:0/block/sdb",
        );
        assert!(!s.local(179, 0));
        assert!(!s.local(8, 16));
    }

    #[test]
    fn nvme_without_multipath_is_local_by_its_pci_parent() {
        let s = Sys::new();
        s.add("259:0", "pci0000:00/0000:00:1d.0/nvme/nvme0/nvme0n1");
        s.add(
            "259:1",
            "pci0000:00/0000:00:1d.0/nvme/nvme0/nvme0n1/nvme0n1p1",
        );
        assert!(s.local(259, 0));
        assert!(s.local(259, 1));
    }

    #[test]
    fn network_and_hot_plug_transports_are_not_local() {
        let s = Sys::new();
        let cases = [
            ("43:0", "virtual/block/nbd0"),
            ("252:0", "virtual/block/rbd0"),
            ("251:0", "virtual/block/zram0"),
            (
                "8:16",
                "platform/host3/session1/target3:0:0/3:0:0:0/block/sdb",
            ),
            (
                "8:32",
                "pci0000:00/0000:00:03.0/host2/rport-2:0-1/target2:0:0/2:0:0:0/block/sdc",
            ),
            (
                "8:48",
                "pci0000:00/0000:00:1d.7/fw1/fw1.0/host4/target4:0:0/4:0:0:0/block/sdd",
            ),
            (
                "179:0",
                "pci0000:00/0000:00:1a.0/memstick0/memstick0/mspro_block/block/mspblk0",
            ),
            ("259:7", FABRICS_NVME),
        ];
        for (mm, rel) in cases {
            s.add(mm, rel);
            let (a, b) = mm.split_once(':').unwrap();
            assert!(!s.local(a.parse().unwrap(), b.parse().unwrap()), "{rel}");
        }
    }

    #[test]
    fn nvme_behind_a_bridge_that_reads_removable_is_not_local() {
        // Thunderbolt and USB4 devices read `removable` as the word, not `1`.
        let s = Sys::new();
        let bridge = "pci0000:00/0000:00:1c.0/0000:03:00.0";
        s.add("259:0", &format!("{bridge}/nvme/nvme0/nvme0n1"));
        s.write(bridge, "removable", "removable\n");
        assert!(!s.local(259, 0));
        // `fixed` and `unknown` don't deny by themselves.
        let b2 = "pci0000:00/0000:00:1c.1/0000:04:00.0";
        s.add("259:1", &format!("{b2}/nvme/nvme1/nvme1n1"));
        s.write(b2, "removable", "fixed\n");
        assert!(s.local(259, 1));
    }

    #[test]
    fn paravirtual_and_hyperv_disks_are_local() {
        let s = Sys::new();
        let cases = [
            (
                "8:0",
                "LNXSYSTM:00/LNXSYBUS:00/PNP0A03:00/device:07/VMBUS:01/00000000-0000-8899-0000-000000000000/host0/target0:0:0/0:0:0:0/block/sda",
            ),
            ("202:0", "vbd-51712/block/xvda"),
            ("254:0", "platform/a003e00.virtio_mmio/virtio0/block/vda"),
            ("254:16", "pci0000:00/0000:00:03.0/virtio1/block/vdb"),
            ("254:17", "pci0000:00/0000:00:03.0/virtio1/block/vdb/vdb1"),
            // Captured with `readlink -f /sys/dev/block/M:m` in the aarch64 build container
            // (a virtio-blk disk behind a platform PCI host).
            (
                "254:1",
                "platform/40000000.pci/pci0000:00/0000:00:06.0/virtio2/block/vda/vda1",
            ),
        ];
        for (mm, rel) in cases {
            s.add(mm, rel);
            let (a, b) = mm.split_once(':').unwrap();
            assert!(s.local(a.parse().unwrap(), b.parse().unwrap()), "{rel}");
        }
    }

    #[test]
    fn a_leaf_under_no_allowed_bus_is_not_local() {
        let s = Sys::new();
        s.add("8:0", "platform/soc/ahci/block/sda");
        s.add("1:0", "virtual/block/ram0");
        assert!(!s.local(8, 0));
        assert!(!s.local(1, 0));
    }

    #[test]
    fn btrfs_is_local_only_when_every_member_device_is() {
        let s = Sys::new();
        let sda = "pci0000:00/ata1/block/sda/sda1";
        let sdb = "pci0000:00/ata2/block/sdb/sdb1";
        let usb = "pci0000:00/usb1/1-2/block/sdc/sdc1";
        s.add("8:1", sda);
        s.add("8:17", sdb);
        s.add("8:33", usb);
        // Two fixed members; two file systems share the table.
        let up = "../../../../devices/";
        for (fsid, members) in [
            ("aaaa", vec![("sda1", sda), ("sdb1", sdb)]),
            ("bbbb", vec![("sda1", sda), ("sdc1", usb)]),
            ("cccc", vec![("sdc1", usb)]),
        ] {
            let d = s.dir.path().join("fs/btrfs").join(fsid).join("devices");
            fs::create_dir_all(&d).unwrap();
            for (n, rel) in members {
                symlink(format!("{up}{rel}"), d.join(n)).unwrap();
            }
        }
        // The source device picks the file system.
        let root = s.dir.path();
        assert!(btrfs_is_local(root, 8, 17)); // sdb1 is only in aaaa: all local
        assert!(!btrfs_is_local(root, 8, 33)); // sdc1: usb
        // A device no btrfs group lists falls back to the device alone.
        s.add("8:49", "pci0000:00/ata3/block/sdd/sdd1");
        assert!(btrfs_is_local(root, 8, 49));
        assert!(!btrfs_is_local(root, 9, 99)); // unresolved
    }

    #[test]
    fn btrfs_with_a_usb_second_member_is_not_local() {
        let s = Sys::new();
        let sda = "pci0000:00/ata1/block/sda/sda1";
        let usb = "pci0000:00/usb1/1-2/block/sdc/sdc1";
        s.add("8:1", sda);
        s.add("8:33", usb);
        let d = s.dir.path().join("fs/btrfs/dddd/devices");
        fs::create_dir_all(&d).unwrap();
        for (n, rel) in [("sda1", sda), ("sdc1", usb)] {
            symlink(format!("../../../../devices/{rel}"), d.join(n)).unwrap();
        }
        assert!(!btrfs_is_local(s.dir.path(), 8, 1)); // sda1 is fixed, but sdc1 is a member
        assert!(!btrfs_is_local(s.dir.path(), 8, 33));
    }

    #[test]
    fn dm_without_slaves_is_not_local() {
        let s = Sys::new();
        s.add("253:0", "virtual/block/dm-0");
        assert!(!s.local(253, 0));
    }

    #[test]
    fn mountinfo_parses_ids_mount_points_and_sources() {
        let mi = "36 25 0:43 / /mnt rw,relatime shared:1 - btrfs /dev/sdb1 rw,subvolid=5\n\
                  37 25 8:1 / /my\\040drive rw - ext4 /dev/sda1 rw\n";
        let e = parse_mountinfo(mi);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].id, 36);
        assert_eq!(e[0].mount_point, "/mnt");
        assert_eq!(e[0].source, "/dev/sdb1");
        assert_eq!(e[1].mount_point, "/my drive");
    }

    #[test]
    fn a_malformed_mountinfo_line_is_skipped_not_fatal() {
        let mi = "garbage with no separator\n\
                  x y z - btrfs\n\
                  not-a-number 25 0:1 / /bad rw - btrfs /dev/bad rw\n\
                  38 25 0:44 / /ok rw - btrfs /dev/sda1 rw\n";
        let e = parse_mountinfo(mi);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].mount_point, "/ok");
    }

    const BTRFS_MI: &str = "\
100 25 0:65 / /m/btrfs rw,relatime shared:9 - btrfs /dev/sda1 rw,subvolid=5\n\
101 25 0:70 /sub /m/btrfs/sub rw,relatime - btrfs /dev/sdb1 rw,subvolid=256\n\
102 25 0:75 / /m/btrfs/sub/deeper rw - tmpfs tmpfs rw\n";

    fn rdev(p: &str) -> Option<(u32, u32)> {
        match p {
            "/dev/sda1" => Some((8, 1)),
            "/dev/sdb1" => Some((8, 17)),
            _ => None,
        }
    }

    fn btrfs(s: &Sys, dev: (u32, u32), id: Option<u64>, path: &str) -> bool {
        linux_is_local(
            BTRFS_MAGIC,
            dev,
            id,
            Path::new(path),
            s.dir.path(),
            BTRFS_MI,
            &rdev,
        )
    }

    fn btrfs_sys() -> Sys {
        let s = Sys::new();
        s.add("8:1", "pci0000:00/ata1/block/sda/sda1");
        s.add("8:17", "pci0000:00/usb1/1-2/block/sdb/sdb1");
        s
    }

    #[test]
    fn find_mount_prefers_the_id_then_the_longest_mount_point() {
        let e = parse_mountinfo(BTRFS_MI);
        let id = |mnt, p| find_mount(&e, mnt, Path::new(p)).map(|m| m.id);
        assert_eq!(id(Some(101), "/m/btrfs/x"), Some(101));
        // An ID mountinfo doesn't have falls back to the path.
        assert_eq!(id(Some(999), "/m/btrfs/x"), Some(100));
        assert_eq!(id(None, "/m/btrfs/sub/x"), Some(101));
        assert_eq!(id(None, "/m/btrfs/sub/deeper/x"), Some(102));
        // `/m/btrfs2` is not under `/m/btrfs`.
        assert!(find_mount(&e, None, Path::new("/m/btrfs2/x")).is_none());
    }

    #[test]
    fn btrfs_resolves_by_mount_id_though_st_dev_matches_no_mountinfo_line() {
        let s = btrfs_sys();
        // st_dev 0:66 is the subvolume's anonymous device; mountinfo says 0:65.
        assert!(btrfs(&s, (0, 66), Some(100), "/m/btrfs/src.csv"));
        // A nested subvolume (0:68) shares the parent's mount ID.
        assert!(btrfs(&s, (0, 68), Some(100), "/m/btrfs/nested/src.csv"));
        // A subvolume mounted on its own is judged by its own source (a USB disk here).
        assert!(!btrfs(&s, (0, 71), Some(101), "/m/btrfs/sub/src.csv"));
    }

    #[test]
    fn btrfs_falls_back_to_the_mount_point_without_a_mount_id() {
        let s = btrfs_sys();
        assert!(btrfs(&s, (0, 66), None, "/m/btrfs/src.csv"));
        assert!(btrfs(&s, (0, 68), None, "/m/btrfs/nested/src.csv"));
        assert!(!btrfs(&s, (0, 71), None, "/m/btrfs/sub/src.csv"));
        assert!(btrfs(&s, (0, 66), Some(999), "/m/btrfs/src.csv"));
    }

    #[test]
    fn btrfs_with_no_mount_or_an_unresolvable_source_is_not_local() {
        let s = btrfs_sys();
        assert!(!btrfs(&s, (0, 66), None, "/elsewhere/src.csv"));
        // Mount 102's source is "tmpfs", which has no device node.
        assert!(!btrfs(&s, (0, 66), Some(102), "/m/btrfs/sub/deeper/x"));
    }

    #[test]
    fn tmpfs_overlay_and_ramfs_are_local_without_a_block_device() {
        let s = Sys::new();
        for magic in [0x0102_1994, 0x794C_7630, 0x8584_58F6] {
            assert!(
                linux_is_local(
                    magic,
                    (0, 40),
                    None,
                    Path::new("/tmp/x"),
                    s.dir.path(),
                    "",
                    &rdev
                ),
                "{magic:#x}"
            );
        }
    }

    #[test]
    fn an_unknown_anonymous_device_file_system_is_not_local_even_with_a_matching_mount() {
        // The lookup would succeed and resolve to a fixed disk; only btrfs may take it.
        let s = btrfs_sys();
        let mi = "100 25 0:65 / /m/x rw - somefs /dev/sda1 rw\n";
        let r = |m| {
            linux_is_local(
                m,
                (0, 65),
                Some(100),
                Path::new("/m/x/f"),
                s.dir.path(),
                mi,
                &rdev,
            )
        };
        assert!(!r(0x1234_5678));
        assert!(r(BTRFS_MAGIC)); // the same inputs with btrfs's magic do resolve
    }

    #[test]
    fn decision_combines_magic_and_device() {
        let s = Sys::new();
        s.add("8:1", "pci0000:00/ata1/block/sda/sda1");
        s.add("8:17", "pci0000:00/usb1/1-2/block/sdb/sdb1");
        let root = s.dir.path();
        let p = Path::new("/x/f");
        let go = |magic, dev| linux_is_local(magic, dev, None, p, root, "", &rdev);
        // Remote magic wins even on a fixed disk.
        assert!(!go(0x6969, (8, 1)));
        assert!(go(0xEF53, (8, 1)));
        assert!(!go(0xEF53, (8, 17)));
        // Anonymous device on a file system with no known policy: can't tell.
        assert!(!go(0x1234_5678, (0, 5)));
    }
}
