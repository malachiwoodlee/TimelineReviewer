//! Acceptance 8: a file on a non-local volume is copied to the cache before indexing
//! (SPEC §3.2 rule 3). Uses a mounted disk image: macOS only.
#![cfg(target_os = "macos")]

mod common;
use common::*;
use std::path::PathBuf;
use std::process::Command;
use timeline_reviewer_ingest::volume::is_local;
use timeline_reviewer_ingest::{OpenOptions, Origin, open};

struct Dmg {
    mount: PathBuf,
}

impl Dmg {
    fn attach(dir: &std::path::Path) -> Dmg {
        // One name per attach: tests in this file run in parallel and macOS would suffix a
        // repeated name (`NAME 1`), which `mount` below would not match.
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let vol = format!("TLRINGEST{}x{n}", std::process::id());
        let img = dir.join("t.dmg");
        let st = Command::new("hdiutil")
            .args(["create", "-size", "16m", "-fs", "APFS", "-volname", &vol])
            .arg(&img)
            .output()
            .expect("hdiutil create");
        assert!(
            st.status.success(),
            "{}",
            String::from_utf8_lossy(&st.stderr)
        );
        let st = Command::new("hdiutil")
            .args(["attach", "-nobrowse", "-noverify"])
            .arg(&img)
            .output()
            .expect("hdiutil attach");
        assert!(
            st.status.success(),
            "{}",
            String::from_utf8_lossy(&st.stderr)
        );
        Dmg {
            mount: PathBuf::from("/Volumes").join(vol),
        }
    }

    fn detach(&self) {
        let _ = Command::new("hdiutil")
            .args(["detach", "-force"])
            .arg(&self.mount)
            .output();
    }
}

impl Drop for Dmg {
    fn drop(&mut self) {
        self.detach();
    }
}

#[test]
fn file_on_a_mounted_disk_image_is_copied_to_the_cache() {
    let scratch = tempfile::tempdir().unwrap();
    let cache_dir = scratch.path().join("cache");
    let dmg = Dmg::attach(scratch.path());
    assert!(
        dmg.mount.is_dir(),
        "image did not mount at {}",
        dmg.mount.display()
    );

    let mut csv = String::from("Name,Id\n");
    for i in 0..1000 {
        csv.push_str(&format!("row{i},{i}\n"));
    }
    let src = dmg.mount.join("evidence.csv");
    std::fs::write(&src, &csv).unwrap();

    assert!(!is_local(&src), "disk image volume must not count as local");
    assert!(is_local(scratch.path()), "the temp dir is a local volume");

    let o = open(&src, &OpenOptions::new(&cache_dir)).unwrap();
    assert_eq!(o.origin, Origin::CopiedFromNonLocal);
    assert!(o.working.starts_with(&cache_dir), "{}", o.working.display());
    assert_ne!(o.working, o.source);
    assert_eq!(std::fs::read(&o.working).unwrap(), csv.as_bytes());
    assert_eq!(o.index.len(), 1000);
    assert!(o.messages.iter().any(|m| m.text.contains("non-local")));

    // Eject the volume with the file open: the mapping covers the cache copy, so reading
    // every record neither crashes (SIGBUS) nor fails.
    dmg.detach();
    assert!(!src.exists());
    assert_eq!(field(&o, 1000, 0), "row999");
    for line in 1..=1000 {
        assert!(o.record(line).is_some());
    }

    // The cache directory is private.
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&cache_dir).unwrap().permissions().mode() & 0o777,
        0o700
    );

    let copy = o.working.clone();
    drop(o);
    assert!(!copy.exists(), "the copy is removed when the source closes");
}

#[test]
fn local_files_are_cloned_into_the_cache_not_mapped_in_place() {
    let src_dir = cache();
    let cache_dir = cache();
    let p = write(src_dir.path(), "l.csv", b"a,b\n1,2\n");
    let o = open_in(&p, cache_dir.path()).unwrap();
    assert_eq!(o.origin, Origin::Local);
    assert_eq!(
        o.snapshot,
        timeline_reviewer_ingest::Snapshot::Clone,
        "the temp dir is APFS: the clone works"
    );
    assert!(o.backing.is_mapped());
    assert_ne!(o.working, o.source);
    assert!(o.working.starts_with(cache_dir.path()));
    assert_eq!(std::fs::read(&o.working).unwrap(), b"a,b\n1,2\n");
    let w = o.working.clone();
    drop(o);
    assert!(!w.exists(), "the clone is removed on close");
}

#[test]
fn a_failed_open_of_a_non_local_file_removes_its_cache_copy() {
    let scratch = tempfile::tempdir().unwrap();
    let cache_dir = scratch.path().join("cache");
    let dmg = Dmg::attach(scratch.path());
    let empty = |d: &std::path::Path| std::fs::read_dir(d).map_or(true, |mut r| r.next().is_none());
    // One line is no content, so the open fails after the copy was made.
    let src = dmg.mount.join("one-line.csv");
    std::fs::write(&src, "a,b\n").unwrap();
    assert!(!is_local(&src));
    let e = open(&src, &OpenOptions::new(&cache_dir)).err().unwrap();
    assert!(matches!(
        e,
        timeline_reviewer_ingest::IngestError::NoContent
    ));
    assert!(
        empty(&cache_dir),
        "{:?}",
        std::fs::read_dir(&cache_dir).unwrap().collect::<Vec<_>>()
    );
    // A corrupt workbook fails inside the Excel conversion, after the copy.
    let bad = dmg.mount.join("bad.xlsx");
    std::fs::write(&bad, "not a zip").unwrap();
    let e = open(&bad, &OpenOptions::new(&cache_dir)).err().unwrap();
    assert!(matches!(e, timeline_reviewer_ingest::IngestError::Excel(_)));
    assert!(
        empty(&cache_dir),
        "{:?}",
        std::fs::read_dir(&cache_dir).unwrap().collect::<Vec<_>>()
    );
}
