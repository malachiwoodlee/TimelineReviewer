//! AC-6.2a: `clone_file` on real file systems (amendment 12.7 R-G). Linux only, and only when
//! `TLR_TEST_REFLINK_DIRS` names the mounts: a comma-separated list of `kind=dir`, kind being
//! `btrfs`, `xfs`, `ext4`, or `tmpfs`, for example
//! `btrfs=/mnt/b,xfs=/mnt/x,ext4=/mnt/e,tmpfs=/mnt/t`. The container run (tle-ry9.10) mounts
//! the four in a privileged container. Without the variable every test returns at once.
#![cfg(target_os = "linux")]

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use timeline_reviewer_ingest::source::clone_file;

fn dirs() -> Vec<(String, PathBuf)> {
    std::env::var("TLR_TEST_REFLINK_DIRS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|e| e.split_once('='))
        .map(|(k, d)| (k.trim().to_string(), PathBuf::from(d.trim())))
        .collect()
}

fn is_reflink(kind: &str) -> bool {
    matches!(kind, "btrfs" | "xfs")
}

fn fixture(dir: &std::path::Path, name: &str) -> (PathBuf, File) {
    let p = dir.join(name);
    let body: Vec<u8> = (0..(1 << 20)).map(|i| (i % 251) as u8).collect();
    std::fs::write(&p, &body).unwrap();
    let f = File::open(&p).unwrap();
    (p, f)
}

#[test]
fn reflink_file_systems_clone_and_a_later_write_to_the_source_leaves_the_clone_alone() {
    for (kind, dir) in dirs().into_iter().filter(|(k, _)| is_reflink(k)) {
        let (src, held) = fixture(&dir, "tlr-ref-src.bin");
        let dst = dir.join("tlr-ref-dst.bin");
        let _ = std::fs::remove_file(&dst);
        clone_file(&held, &dst).unwrap_or_else(|e| panic!("{kind}: {e}"));
        let before = std::fs::read(&src).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), before, "{kind}: bytes match");
        let mut w = std::fs::OpenOptions::new().write(true).open(&src).unwrap();
        w.write_all(&[0xFF; 4096]).unwrap();
        w.sync_all().unwrap();
        assert_ne!(std::fs::read(&src).unwrap(), before);
        assert_eq!(
            std::fs::read(&dst).unwrap(),
            before,
            "{kind}: the clone did not change"
        );
        std::fs::remove_file(&src).unwrap();
        std::fs::remove_file(&dst).unwrap();
    }
}

/// F6 and F7: `open` checks the source's stamp right after a clone, so a clone must leave the
/// source's size, mtime and ctime alone, and the clone is owner-only whatever the source's mode.
#[test]
fn a_clone_leaves_the_source_stamp_alone_and_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    use timeline_reviewer_ingest::Stamp;
    for (kind, dir) in dirs().into_iter().filter(|(k, _)| is_reflink(k)) {
        let (src, held) = fixture(&dir, "tlr-ref-src.bin");
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o644)).unwrap();
        let dst = dir.join("tlr-ref-dst.bin");
        let _ = std::fs::remove_file(&dst);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let stamp = Stamp::of(&held).unwrap();
        clone_file(&held, &dst).unwrap_or_else(|e| panic!("{kind}: {e}"));
        assert!(
            !stamp.changed(&held).unwrap(),
            "{kind}: the clone moved the source's stamp"
        );
        let mode = std::fs::metadata(&dst).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o600, "{kind}");
        std::fs::remove_file(&src).unwrap();
        std::fs::remove_file(&dst).unwrap();
    }
}

#[test]
fn file_systems_without_reflink_fail_with_eopnotsupp_and_leave_no_destination() {
    for (kind, dir) in dirs().into_iter().filter(|(k, _)| !is_reflink(k)) {
        let (src, held) = fixture(&dir, "tlr-ref-src.bin");
        let dst = dir.join("tlr-ref-dst.bin");
        let _ = std::fs::remove_file(&dst);
        let e = clone_file(&held, &dst).expect_err(&kind);
        let code = e.raw_os_error();
        assert!(
            code == Some(libc::EOPNOTSUPP) || code == Some(libc::ENOTTY),
            "{kind}: {e}"
        );
        // Record which of the two the kernel gave; the spec names EOPNOTSUPP.
        eprintln!("{kind}: FICLONE failed with {e} ({code:?})");
        assert!(!dst.exists(), "{kind}: no destination left behind");
        std::fs::remove_file(&src).unwrap();
    }
}

#[test]
fn a_clone_across_two_mounts_fails_with_exdev() {
    let d = dirs();
    let reflink: Vec<_> = d.iter().filter(|(k, _)| is_reflink(k)).collect();
    if reflink.len() < 2 {
        return;
    }
    let (_, a) = reflink[0];
    let (_, b) = reflink[1];
    let (src, held) = fixture(a, "tlr-ref-src.bin");
    let dst = b.join("tlr-ref-dst.bin");
    let _ = std::fs::remove_file(&dst);
    let e = clone_file(&held, &dst).unwrap_err();
    assert_eq!(e.raw_os_error(), Some(libc::EXDEV), "{e}");
    assert!(!dst.exists());
    std::fs::remove_file(&src).unwrap();
}
