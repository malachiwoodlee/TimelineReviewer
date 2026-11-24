//! Follow-ups to M2 : the evidence is never mapped in place (clonefile snapshot or
//! pread), error paths leave the cache empty, and an unbalanced quote costs offsets, not bytes.

mod common;
use common::*;
use std::fs::OpenOptions as FsOpen;
use std::path::Path;
use timeline_reviewer_core::MessageLevel;
use timeline_reviewer_ingest::scan::{MAX_RECORD_BYTES, Scratch};
use timeline_reviewer_ingest::{IngestError, OpenOptions, Origin, ReadError, Snapshot, open};

fn dir_is_empty(d: &Path) -> bool {
    std::fs::read_dir(d).map_or(true, |mut r| r.next().is_none())
}

fn rows(n: usize) -> Vec<u8> {
    let mut v = b"id,name\n".to_vec();
    for i in 1..=n {
        v.extend_from_slice(format!("{i},row{i}\n").as_bytes());
    }
    v
}

#[test]
fn truncating_the_original_after_open_leaves_the_snapshot_readable() {
    let (src, cache_dir) = (cache(), cache());
    let p = write(src.path(), "ev.csv", &rows(5000));
    let o = open_in(&p, cache_dir.path()).unwrap();
    // The snapshot is a clone or a copy (R-B), mapped from the cache. A clone on macOS: the
    // temp folder is APFS.
    assert!(matches!(o.snapshot, Snapshot::Clone | Snapshot::Copy));
    #[cfg(target_os = "macos")]
    assert_eq!(o.snapshot, Snapshot::Clone);
    assert!(o.backing.is_mapped());
    assert!(!o.reads_source_in_place());
    // O_TRUNC the original: a map of it would now fault (SIGBUS) on the last pages.
    drop(FsOpen::new().write(true).truncate(true).open(&p).unwrap());
    assert_eq!(std::fs::metadata(&p).unwrap().len(), 0);
    assert_eq!(o.index.len(), 5000);
    assert_eq!(field(&o, 5000, 0), "5000");
    assert_eq!(field(&o, 5000, 1), "row5000");
    assert_eq!(&*o.record(5000).unwrap(), b"5000,row5000\n");
    for line in (1..=5000).step_by(97) {
        assert!(o.record(line).is_some());
    }
}

/// Options with the clone and the copy both off: the tab reads the original in place.
fn in_place_opts(cache: &Path) -> OpenOptions<'static> {
    let mut opts = OpenOptions::new(cache);
    opts.clone_source = false;
    opts.snapshot_copy_max = 0;
    opts
}

#[test]
fn without_a_clone_or_a_copy_the_file_is_read_with_pread_never_mapped() {
    let (src, cache_dir) = (cache(), cache());
    let n = 2000;
    let p = write(src.path(), "ev.csv", &rows(n));
    let o = open(&p, &in_place_opts(cache_dir.path())).unwrap();
    assert_eq!(o.snapshot, Snapshot::InPlace);
    assert!(!o.backing.is_mapped() && o.reads_source_in_place());
    assert_eq!(o.origin, Origin::Local);
    assert_eq!(o.working, o.source);
    assert_eq!(o.byte_len(), std::fs::metadata(&p).unwrap().len());
    assert_eq!(o.stamp.size, o.byte_len());
    assert_eq!(o.index.len(), n);
    assert_eq!(field(&o, n as u32, 1), format!("row{n}"));
    assert!(dir_is_empty(cache_dir.path()), "nothing was copied");
    assert!(!o.source_changed().unwrap());
    assert!(
        o.messages
            .iter()
            .any(|m| m.level == MessageLevel::Info
                && m.text
                    == "'ev.csv' is read in place. If the file changes while it's open, its tab stops showing rows."),
        "{:?}",
        o.messages
    );
    // Truncated underneath: nothing faults, the read is an error (never a silent None), and
    // the stamp says the file changed. A cached block would serve its open-time bytes until the
    // guard runs, so the cache is cleared first: this part is about an uncached read failing.
    o.backing.clear_cache();
    drop(FsOpen::new().write(true).truncate(true).open(&p).unwrap());
    assert!(matches!(
        o.read_record(n as u32),
        Err(ReadError::Short { got: 0, .. })
    ));
    assert!(matches!(
        o.read_record(n as u32 / 2),
        Err(ReadError::Short { got: 0, .. })
    ));
    assert!(o.source_changed().unwrap());
    // A line that is not in the index is still PastEnd, not a failed read.
    assert!(matches!(
        o.read_record(n as u32 + 1),
        Err(ReadError::PastEnd)
    ));
}

#[test]
fn a_failed_clone_falls_back_to_a_copy_that_survives_truncation() {
    let (src, cache_dir) = (cache(), cache());
    let p = write(src.path(), "ev.csv", &rows(3000));
    let mut opts = OpenOptions::new(cache_dir.path());
    opts.clone_source = false; // the same path a clone failure takes
    let o = open(&p, &opts).unwrap();
    assert_eq!(o.snapshot, Snapshot::Copy);
    assert_eq!(o.origin, Origin::Local);
    assert!(o.backing.is_mapped());
    assert_ne!(o.working, o.source);
    assert_eq!(std::fs::read(&o.working).unwrap(), rows(3000));
    assert!(
        o.messages.iter().all(|m| !m.text.contains("read in place")),
        "a copy is a snapshot: no in-place line"
    );
    drop(FsOpen::new().write(true).truncate(true).open(&p).unwrap());
    assert_eq!(field(&o, 3000, 1), "row3000");
    assert!(!o.source_changed().unwrap());
}

#[test]
fn a_cache_that_is_not_mapped_is_read_with_pread_and_gets_no_copy_fallback() {
    let (src, cache_dir) = (cache(), cache());
    let p = write(src.path(), "ev.csv", &rows(500));
    // R-A: the engine says the cache is not local. A clone is still ours, read with pread.
    let mut opts = OpenOptions::new(cache_dir.path());
    opts.map_cache_files = false;
    let o = open(&p, &opts).unwrap();
    if o.snapshot == Snapshot::Clone {
        assert!(!o.backing.is_mapped());
        assert!(!o.reads_source_in_place());
        drop(FsOpen::new().write(true).truncate(true).open(&p).unwrap());
        assert_eq!(field(&o, 500, 1), "row500");
        assert!(!o.source_changed().unwrap());
    }
    // With the clone off as well, a non-local cache gets no copy: the original is read in place.
    opts.clone_source = false;
    let p2 = write(src.path(), "ev2.csv", &rows(500));
    let o = open(&p2, &opts).unwrap();
    assert_eq!(o.snapshot, Snapshot::InPlace);
    assert!(!o.backing.is_mapped());
}

#[test]
fn a_copy_over_the_open_file_keeps_the_snapshot_and_stops_an_in_place_tab() {
    // AC-6.10: `cp other.csv ev.csv` writes into the same inode.
    let (src, cache_dir) = (cache(), cache());
    let p = write(src.path(), "ev.csv", &rows(1000));
    let other = write(src.path(), "other.csv", b"x,y\nzzzz,wwww\nzzzz,wwww\n");

    // With the snapshot copy on, the tab keeps its open-time rows.
    let o = open_in(&p, cache_dir.path()).unwrap();
    std::fs::write(&p, std::fs::read(&other).unwrap()).unwrap();
    assert_eq!(o.index.len(), 1000);
    assert_eq!(field(&o, 1000, 1), "row1000");
    assert_eq!(&*o.record(1).unwrap(), b"1,row1\n");
    drop(o);

    // With the clone and the copy off, the overwrite is caught by the guard.
    let p = write(src.path(), "ev3.csv", &rows(1000));
    let o = open(&p, &in_place_opts(cache_dir.path())).unwrap();
    assert!(!o.source_changed().unwrap());
    std::fs::write(&p, std::fs::read(&other).unwrap()).unwrap();
    assert!(o.source_changed().unwrap(), "size and mtime moved");
    // A same-size rewrite that puts the old mtime back is not detected: ctime is metadata
    // (ruling 2026-11-22, tle-ry9.42; accepted residual, spec 12.7).
    let p = write(src.path(), "ev4.csv", &rows(1000));
    let o = open(&p, &in_place_opts(cache_dir.path())).unwrap();
    let old = std::fs::metadata(&p).unwrap().modified().unwrap();
    let same_size = vec![b'q'; std::fs::metadata(&p).unwrap().len() as usize];
    std::fs::write(&p, &same_size).unwrap();
    FsOpen::new()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(old)
        .unwrap();
    assert_eq!(o.stamp.size, std::fs::metadata(&p).unwrap().len());
    assert!(!o.source_changed().unwrap(), "ctime alone is not a change");
}

/// tle-ry9.42: the macOS open panel writes xattrs to a picked file, which bumps ctime only.
/// Every snapshot mode keeps the source Ok and keeps the open-time rows.
fn ctime_only_change_leaves_the_source_ok(bump: &dyn Fn(&Path) -> bool) {
    let (src, cache_dir) = (cache(), cache());
    let modes: [(&str, OpenOptions<'static>); 3] = [
        ("clone/default", OpenOptions::new(cache_dir.path())),
        ("copy", {
            let mut o = OpenOptions::new(cache_dir.path());
            o.clone_source = false;
            o
        }),
        ("in place", in_place_opts(cache_dir.path())),
    ];
    for (i, (kind, opts)) in modes.iter().enumerate() {
        let p = write(src.path(), &format!("ev{i}.csv"), &rows(500));
        let o = open(&p, opts).unwrap();
        let before = std::fs::metadata(&p).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        if !bump(&p) {
            return;
        }
        let after = std::fs::metadata(&p).unwrap();
        use std::os::unix::fs::MetadataExt;
        assert_ne!(
            (before.ctime(), before.ctime_nsec()),
            (after.ctime(), after.ctime_nsec()),
            "{kind}: ctime moved"
        );
        assert_eq!(before.mtime_nsec(), after.mtime_nsec());
        assert!(
            !o.source_changed().unwrap(),
            "{kind}: ctime-only is not a change"
        );
        assert_eq!(o.index.len(), 500, "{kind}");
        assert_eq!(field(&o, 500, 1), "row500", "{kind}");
        assert_eq!(&*o.record(1).unwrap(), b"1,row1\n", "{kind}");
    }
    // A fresh open after the bump also succeeds (the load-time check uses the same helper).
    let p = write(src.path(), "fresh.csv", &rows(10));
    let o = open(&p, &in_place_opts(cache_dir.path())).unwrap();
    assert_eq!(o.index.len(), 10);
}

#[test]
fn an_xattr_write_after_open_leaves_the_source_ok() {
    ctime_only_change_leaves_the_source_ok(&|p| set_xattr(p).unwrap());
}

/// Drag-and-drop in Finder writes only `com.apple.macl` (user report 2026-11-22).
#[cfg(target_os = "macos")]
#[test]
fn a_macl_xattr_write_after_open_leaves_the_source_ok() {
    ctime_only_change_leaves_the_source_ok(&|p| set_xattr_named(p, c"com.apple.macl").unwrap());
}

#[test]
fn a_chmod_after_open_leaves_the_source_ok() {
    ctime_only_change_leaves_the_source_ok(&|p| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o640)).unwrap();
        true
    });
}

#[test]
fn a_size_or_mtime_change_is_still_detected_in_place() {
    let (src, cache_dir) = (cache(), cache());
    // Size: an append.
    let p = write(src.path(), "size.csv", &rows(100));
    let o = open(&p, &in_place_opts(cache_dir.path())).unwrap();
    let mut f = FsOpen::new().append(true).open(&p).unwrap();
    std::io::Write::write_all(&mut f, b"101,more\n").unwrap();
    assert!(o.source_changed().unwrap(), "size");
    // mtime alone: same bytes, mtime set a day later.
    let p = write(src.path(), "mtime.csv", &rows(100));
    let o = open(&p, &in_place_opts(cache_dir.path())).unwrap();
    let later =
        std::fs::metadata(&p).unwrap().modified().unwrap() + std::time::Duration::from_secs(86_400);
    FsOpen::new()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert!(o.source_changed().unwrap(), "mtime");
}

#[test]
fn a_replace_by_rename_keeps_the_open_time_rows() {
    // The held descriptor follows the old inode, so the tab keeps reading the original and the
    // guard never sees the new file's bytes. A path-level reopen would read the new file.
    let (src, cache_dir) = (cache(), cache());
    let p = write(src.path(), "ev.csv", &rows(200));
    let other = write(src.path(), "new.csv", b"id,name\n1,REPLACED\n");
    let o = open(&p, &in_place_opts(cache_dir.path())).unwrap();
    std::fs::rename(&other, &p).unwrap();
    assert!(
        !o.source_changed().unwrap(),
        "the held inode did not change"
    );
    assert!(
        std::fs::read(&p)
            .unwrap()
            .starts_with(b"id,name\n1,REPLACED")
    );
    assert_eq!(o.index.len(), 200);
    assert_eq!(field(&o, 200, 1), "row200");
    assert_eq!(&*o.record(1).unwrap(), b"1,row1\n");
}

#[test]
fn a_clone_is_tried_before_a_copy_and_the_clone_path_runs_on_the_temp_folder() {
    let (src, cache_dir) = (cache(), cache());
    let p = write(src.path(), "ev.csv", &rows(10));
    let o = open_in(&p, cache_dir.path()).unwrap();
    #[cfg(target_os = "macos")]
    assert_eq!(o.snapshot, Snapshot::Clone, "APFS clones");
    assert!(matches!(o.snapshot, Snapshot::Clone | Snapshot::Copy));
}

fn utf16(s: &str, bom: bool) -> Vec<u8> {
    let mut v = if bom { vec![0xFF, 0xFE] } else { vec![] };
    for u in s.encode_utf16() {
        v.extend_from_slice(&u.to_le_bytes());
    }
    v
}

#[test]
fn error_paths_leave_the_cache_empty() {
    let (src, cache_dir) = (cache(), cache());
    let cd = cache_dir.path();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("utf16-header-only.csv", utf16("a,b\n", true)),
        ("utf16-bom-only.csv", vec![0xFF, 0xFE]),
        ("utf8-bom-only.csv", vec![0xEF, 0xBB, 0xBF]),
        ("utf32-bom-only.csv", vec![0xFF, 0xFE, 0, 0]),
        ("one-line.csv", b"a,b\n".to_vec()),
        ("corrupt.xlsx", b"this is not a zip".to_vec()),
        ("corrupt.xls", b"this is not a workbook".to_vec()),
    ];
    for (name, body) in cases {
        let p = write(src.path(), name, &body);
        let e = open_in(&p, cd)
            .err()
            .unwrap_or_else(|| panic!("{name} opened"));
        assert!(
            matches!(e, IngestError::NoContent | IngestError::Excel(_)),
            "{name}: {e:?}"
        );
        assert!(
            dir_is_empty(cd),
            "{name} left {:?}",
            std::fs::read_dir(cd).unwrap().collect::<Vec<_>>()
        );
        // And again without the clone (the copy branch), and with the copy off too (in place).
        let mut o = OpenOptions::new(cd);
        o.clone_source = false;
        assert!(open(&p, &o).is_err());
        assert!(dir_is_empty(cd), "{name} (no clone)");
        o.snapshot_copy_max = 0;
        assert!(open(&p, &o).is_err());
        assert!(dir_is_empty(cd), "{name} (in place)");
    }
    // A successful open's files go with the Opened value.
    let p = write(src.path(), "u16.csv", &utf16("a,b\n1,2\n", true));
    let o = open_in(&p, cd).unwrap();
    assert!(!dir_is_empty(cd));
    drop(o);
    assert!(dir_is_empty(cd));
}

#[test]
fn an_unbalanced_quote_keeps_the_rows_before_it_and_truncates_the_giant_field() {
    let (src, cache_dir) = (cache(), cache());
    let mut body = rows(1000);
    body.extend_from_slice(b"1001,\"");
    let filler = vec![b'z'; 1 << 20];
    for _ in 0..10 {
        body.extend_from_slice(&filler);
    }
    let p = write(src.path(), "unbalanced.csv", &body);
    let o = open_in(&p, cache_dir.path()).unwrap();
    // 1,000 good records plus the one that swallows the rest of the file.
    assert_eq!(o.index.len(), 1001);
    assert_eq!(field(&o, 1000, 1), "row1000");
    assert_eq!(field(&o, 1, 0), "1");
    // The giant record is read up to the cap and its field shows cut there.
    assert!(o.record_is_truncated(1001));
    assert!(!o.record_is_truncated(1000));
    let rec = o.record(1001).unwrap();
    assert_eq!(rec.len(), MAX_RECORD_BYTES);
    let mut sc = Scratch::new(b',');
    sc.parse(&rec);
    assert_eq!(sc.nfields(), 2);
    assert_eq!(sc.field(0), b"1001");
    // The cut lands inside the quoted field: everything after `1001,"` up to the cap.
    assert_eq!(sc.field(1).len(), MAX_RECORD_BYTES - "1001,\"".len());
    assert!(sc.field(1).iter().all(|&b| b == b'z'));
    // CsvHelper calls the handler for the open quote.
    let bad: Vec<_> = o
        .messages
        .iter()
        .filter(|m| m.level == MessageLevel::Warning)
        .collect();
    assert_eq!(bad.len(), 1);
    assert!(bad[0].text.starts_with("Bad data found in \"\\\"zzz"));
}

#[test]
fn fields_larger_than_the_scan_buffers_still_count_and_parse_exactly() {
    let (src, cache_dir) = (cache(), cache());
    let big = "q".repeat(200_000);
    let hdr = format!("a,{},c\n", "h".repeat(100_000));
    let body = format!("{hdr}1,{big},3\n4,5,6\n7,\"{big}\"\"\n{big}\",9\n");
    let p = write(src.path(), "big.csv", body.as_bytes());
    let o = open_in(&p, cache_dir.path()).unwrap();
    assert_eq!(o.header.len(), 3);
    assert_eq!(o.header[0], "a");
    assert_eq!(o.header[1], "h".repeat(100_000));
    assert_eq!(o.header[2], "c");
    assert_eq!(o.index.len(), 3);
    assert_eq!(o.ragged_rows, 0, "every record has three fields");
    assert_eq!(field(&o, 1, 1), big);
    assert_eq!(field(&o, 1, 2), "3");
    assert_eq!(field(&o, 2, 2), "6");
    assert_eq!(field(&o, 3, 1), format!("{big}\"\n{big}"));
    assert_eq!(field(&o, 3, 2), "9");
}

#[test]
fn a_giant_header_field_is_cut_not_buffered() {
    let (src, cache_dir) = (cache(), cache());
    let mut body = b"a,\"".to_vec();
    body.extend(std::iter::repeat_n(b'h', 9 << 20));
    let p = write(src.path(), "gh.csv", &body);
    // One line only: NoContent. Add a second so the tab opens.
    assert!(matches!(
        open_in(&p, cache_dir.path()),
        Err(IngestError::NoContent)
    ));
    body.extend_from_slice(b"\"\nx\n");
    let p = write(src.path(), "gh2.csv", &body);
    let o = open_in(&p, cache_dir.path()).unwrap();
    assert_eq!(o.header.len(), 2);
    assert_eq!(o.header[0], "a");
    assert_eq!(
        o.header[1].len(),
        MAX_RECORD_BYTES - 1,
        "cut at the cap, minus the name before it"
    );
    assert_eq!(o.index.len(), 1);
}

#[test]
fn bad_data_warnings_are_not_capped() {
    let (src, cache_dir) = (cache(), cache());
    let mut body = b"a,b\n".to_vec();
    for i in 0..1005 {
        body.extend_from_slice(format!("{i},x\"y\n").as_bytes());
    }
    let p = write(src.path(), "many.csv", &body);
    let o = open_in(&p, cache_dir.path()).unwrap();
    let w: Vec<&str> = o
        .messages
        .iter()
        .filter(|m| m.level == MessageLevel::Warning)
        .map(|m| m.text.as_str())
        .collect();
    assert_eq!(w.len(), 1005);
    assert_eq!(
        w[1004],
        "Bad data found in \"x\\\"y\"! Skipping. Raw data: \"1004,x\\\"y\n\""
    );
}
