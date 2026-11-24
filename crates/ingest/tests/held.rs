//! tle-ry9.32: the evidence is read through the descriptor `open` holds, never by path.
//! The engine-facing readers (`SourceHandle`, `Opened::first_line`, `working_reader`), the typed `Changed` error, owner-only clones, and the fd-based locality.

mod common;
use common::*;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use timeline_reviewer_ingest::volume::{is_local, is_local_fd};
use timeline_reviewer_ingest::{
    IngestError, LoadFailure, OpenOptions, Origin, ReadError, Snapshot, SourceHandle, open,
    open_handle,
};

fn rows(tag: &str, n: usize) -> Vec<u8> {
    let mut v = b"id,name\n".to_vec();
    for i in 1..=n {
        v.extend_from_slice(format!("{i},{tag}{i}\n").as_bytes());
    }
    v
}

/// Clone and copy both off: the tab reads the original in place.
fn in_place(cache: &Path) -> OpenOptions<'static> {
    let mut o = OpenOptions::new(cache);
    o.clone_source = false;
    o.snapshot_copy_max = 0;
    o
}

/// `latest.csv` -> `a.csv`, with `b.csv` a different file of a different length.
fn linked(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let (a, b, l) = (dir.join("a.csv"), dir.join("b.csv"), dir.join("latest.csv"));
    fs::write(&a, rows("A", 100)).unwrap();
    fs::write(&b, rows("OTHERFILE-padding-", 150)).unwrap();
    std::os::unix::fs::symlink(&a, &l).unwrap();
    (a, b, l)
}

fn retarget(link: &Path, to: &Path) {
    fs::remove_file(link).unwrap();
    std::os::unix::fs::symlink(to, link).unwrap();
}

#[test]
fn the_held_readers_follow_the_descriptor_when_a_symlink_is_retargeted() {
    let (src, cache_dir) = (cache(), cache());
    let (a, b, link) = linked(src.path());
    let want = fs::read(&a).unwrap();
    let o = open(&link, &in_place(cache_dir.path())).unwrap();
    assert_eq!(o.snapshot, Snapshot::InPlace);
    assert_eq!(o.working, o.source);

    retarget(&link, &b);
    // The guard cannot see this (the held inode did not change); the held readers must not
    // care. This is the verifier's repro: a by-path reopen reads b.
    assert!(!o.source_changed().unwrap());
    assert!(
        fs::read(&o.working)
            .unwrap()
            .starts_with(b"id,name\n1,OTHERFILE")
    );

    assert_eq!(o.working_metadata().unwrap().len(), want.len() as u64);
    assert_eq!(o.first_line().unwrap(), "id,name");
    let mut r = o.working_reader().unwrap();
    let mut got = Vec::new();
    r.read_to_end(&mut got).unwrap();
    assert_eq!(got, want, "the held descriptor still reads a.csv");
    // The reader seeks and rereads without touching anyone's offset.
    assert_eq!(r.seek(SeekFrom::End(-6)).unwrap(), want.len() as u64 - 6);
    let mut tail = String::new();
    r.read_to_string(&mut tail).unwrap();
    assert_eq!(tail, ",A100\n");
    // The record read agrees: line 5 comes from a.csv.
    assert_eq!(&*o.read_record(5).unwrap(), b"5,A5\n");
}

#[test]
fn the_held_reader_stops_at_the_open_time_length() {
    // tle-ry9.32 G2: bytes appended after the open are not the tab's. The reader, its end,
    // and first_line all stop where `Backing::Pread` stops.
    let (src, cache_dir) = (cache(), cache());
    let p = write(src.path(), "ev.csv", &rows("r", 20));
    let want = fs::read(&p).unwrap();
    let o = open(&p, &in_place(cache_dir.path())).unwrap();
    assert_eq!(o.snapshot, Snapshot::InPlace);
    let mut f = fs::OpenOptions::new().append(true).open(&p).unwrap();
    std::io::Write::write_all(&mut f, b"99,APPENDED\n").unwrap();
    assert!(o.source_changed().unwrap(), "the guard sees the append");
    assert!(fs::metadata(&p).unwrap().len() > want.len() as u64);

    let mut r = o.working_reader().unwrap();
    let mut got = Vec::new();
    r.read_to_end(&mut got).unwrap();
    assert_eq!(got, want, "the reader ends at the open-time length");
    assert_eq!(r.seek(SeekFrom::End(0)).unwrap(), want.len() as u64);
    assert_eq!(r.seek(SeekFrom::End(-5)).unwrap(), want.len() as u64 - 5);
    let mut tail = Vec::new();
    r.read_to_end(&mut tail).unwrap();
    assert_eq!(tail, &want[want.len() - 5..]);
    // A seek past the end reads nothing.
    r.seek(SeekFrom::Start(want.len() as u64 + 3)).unwrap();
    assert_eq!(r.read(&mut [0u8; 8]).unwrap(), 0);
    assert_eq!(o.byte_len(), want.len() as u64);
    assert_eq!(o.first_line().unwrap(), "id,name");
}

#[test]
fn a_cache_file_is_read_through_the_held_reader_when_the_original_is_gone() {
    let (src, cache_dir) = (cache(), cache());
    let p = write(src.path(), "ev.csv", &rows("r", 10));
    let o = open(&p, &OpenOptions::new(cache_dir.path())).unwrap();
    assert!(matches!(o.snapshot, Snapshot::Clone | Snapshot::Copy));
    // The original can go; the snapshot is what the reader reads.
    fs::remove_file(&p).unwrap();
    let mut got = Vec::new();
    o.working_reader().unwrap().read_to_end(&mut got).unwrap();
    assert_eq!(got, rows("r", 10));
    assert_eq!(o.first_line().unwrap(), "id,name");
}

#[test]
fn first_line_reads_the_converted_file_not_the_original_bytes() {
    let (src, cache_dir) = (cache(), cache());
    // UTF-16LE with a BOM is transcoded; the first line is the decoded header.
    let mut b = vec![0xFF, 0xFE];
    for u in "Name,Id\r\nx,1\r\n".encode_utf16() {
        b.extend_from_slice(&u.to_le_bytes());
    }
    let p = write(src.path(), "u16.csv", &b);
    let o = open(&p, &OpenOptions::new(cache_dir.path())).unwrap();
    assert_eq!(o.origin, Origin::Transcoded);
    assert_eq!(o.first_line().unwrap(), "Name,Id");
    // A UTF-8 BOM is dropped and CRLF ends the line.
    let p = write(src.path(), "bom.csv", b"\xEF\xBB\xBFA,B\r\n1,2\r\n");
    let o = open(&p, &OpenOptions::new(cache_dir.path())).unwrap();
    assert_eq!(o.first_line().unwrap(), "A,B");
}

#[test]
fn a_swap_between_the_sniff_and_open_still_indexes_the_sniffed_file() {
    let (src, cache_dir) = (cache(), cache());
    let (a, b, link) = linked(src.path());
    let h = SourceHandle::open(&link).unwrap();
    assert_eq!(h.first_line_bytes(8192).unwrap(), b"id,name");
    assert_eq!(h.read_head(4).unwrap(), b"id,n");
    assert_eq!(h.metadata().unwrap().len(), fs::metadata(&a).unwrap().len());
    assert_eq!(h.stamp().size, fs::metadata(&a).unwrap().len());
    assert_eq!(h.path(), link);
    retarget(&link, &b);
    let o = open_handle(h, &in_place(cache_dir.path())).unwrap();
    assert_eq!(o.index.len(), 100, "a.csv's 100 rows, not b.csv's 150");
    assert_eq!(&*o.read_record(100).unwrap(), b"100,A100\n");
    assert_eq!(o.source, link);
}

#[test]
fn only_a_regular_file_is_opened() {
    let (src, cache_dir) = (cache(), cache());
    let not_regular = |e: IngestError| match e {
        IngestError::Io { source, .. } => assert_eq!(source.to_string(), "not a regular file"),
        other => panic!("{other:?}"),
    };
    // A directory.
    not_regular(
        open(src.path(), &OpenOptions::new(cache_dir.path()))
            .err()
            .unwrap(),
    );
    // A FIFO: rejected by `stat` without a blocking open, and nobody ever writes to it.
    let fifo = src.path().join("p.csv");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    not_regular(
        open(&fifo, &OpenOptions::new(cache_dir.path()))
            .err()
            .unwrap(),
    );
    not_regular(SourceHandle::open(&fifo).unwrap_err());
    // A character device.
    not_regular(SourceHandle::open(Path::new("/dev/null")).unwrap_err());
    // A symlink to a regular file is fine; a missing file is an ordinary error.
    let (_, _, link) = linked(src.path());
    assert!(SourceHandle::open(&link).is_ok());
    assert!(matches!(
        SourceHandle::open(&src.path().join("nope.csv")),
        Err(IngestError::Io { .. })
    ));
    assert!(fs::read_dir(cache_dir.path()).unwrap().next().is_none());
}

#[test]
fn a_change_between_the_handle_and_the_snapshot_is_a_typed_changed_error() {
    let (src, cache_dir) = (cache(), cache());
    let empty = |d: &Path| fs::read_dir(d).unwrap().next().is_none();
    // Appended after the descriptor was taken: the stamp no longer matches. With a clone that
    // works (macOS APFS) it is caught right after the clone (F6); otherwise after the copy.
    let p = write(src.path(), "ev.csv", &rows("r", 200));
    let h = SourceHandle::open(&p).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&p)
        .unwrap()
        .set_len(fs::metadata(&p).unwrap().len() + 7)
        .unwrap();
    let e = open_handle(h, &OpenOptions::new(cache_dir.path()))
        .err()
        .expect("the open fails");
    match &e {
        IngestError::Changed { path, doing } => {
            assert_eq!(path, &p.display().to_string());
            let expect = if cfg!(target_os = "macos") {
                "cloned"
            } else {
                "copied"
            };
            assert_eq!(*doing, expect);
        }
        other => panic!("{other:?}"),
    }
    assert!(empty(cache_dir.path()), "the snapshot was removed");
    assert_eq!(e.level(), timeline_reviewer_core::MessageLevel::Error);
    assert!(
        e.tle_message(&p.display().to_string())
            .contains("the file changed on disk while it was being"),
        "{}",
        e.tle_message("x")
    );

    // Shrunk after the descriptor was taken, then copied: the source ended early.
    let p = write(src.path(), "ev2.csv", &rows("r", 200));
    let h = SourceHandle::open(&p).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&p)
        .unwrap()
        .set_len(10)
        .unwrap();
    let mut o = OpenOptions::new(cache_dir.path());
    o.clone_source = false;
    let e = open_handle(h, &o).err().expect("the open fails");
    assert!(
        matches!(
            e,
            IngestError::Changed {
                doing: "copied",
                ..
            }
        ),
        "{e:?}"
    );
    assert!(empty(cache_dir.path()));

    // Read in place, changed during the open: caught at the end of it.
    let p = write(src.path(), "ev3.csv", &rows("r", 200));
    let h = SourceHandle::open(&p).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&p)
        .unwrap()
        .set_len(fs::metadata(&p).unwrap().len() + 7)
        .unwrap();
    let e = open_handle(h, &in_place(cache_dir.path()))
        .err()
        .expect("the open fails");
    assert!(
        matches!(
            e,
            IngestError::Changed {
                doing: "opened",
                ..
            }
        ),
        "{e:?}"
    );
    assert!(empty(cache_dir.path()));
}

#[test]
fn snapshots_in_the_cache_are_owner_only() {
    let (src, cache_dir) = (cache(), cache());
    let p = write(src.path(), "ev.csv", &rows("r", 10));
    fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
    for clone in [true, false] {
        let mut oo = OpenOptions::new(cache_dir.path());
        oo.clone_source = clone;
        let o = open(&p, &oo).unwrap();
        assert!(matches!(o.snapshot, Snapshot::Clone | Snapshot::Copy));
        let mode = fs::metadata(&o.working).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o600, "clone_source={clone}: {:?}", o.snapshot);
    }
    // The original's mode is not touched.
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o7777,
        0o644
    );
}

#[test]
fn a_dropped_raw_record_is_named_in_the_error_text() {
    let (src, cache_dir) = (cache(), cache());
    let last = 50;
    let p = write(src.path(), "ev.csv", &rows("r", last));
    let mut o = open(&p, &in_place(cache_dir.path())).unwrap();
    // A cached block would serve its open-time bytes until the change guard runs, so the
    // cache is cleared first: this test is about an uncached read failing.
    o.backing.clear_cache();
    // Truncated underneath: the last record is in the index but the read is short.
    fs::OpenOptions::new()
        .write(true)
        .open(&p)
        .unwrap()
        .set_len(4)
        .unwrap();
    assert!(o.source_changed().unwrap(), "the guard sees the truncation");
    assert!(matches!(
        o.read_record(last as u32),
        Err(ReadError::Short { .. })
    ));
    o.apply_load_failure(&LoadFailure {
        line: last as u32,
        message: "boom".into(),
    });
    let text = o
        .messages
        .iter()
        .find(|m| m.text.starts_with("Error processing"))
        .map(|m| m.text.clone())
        .unwrap();
    assert!(
        text.contains("The raw record could not be read: short read"),
        "{text}"
    );

    // A line past the index has no record and no such note; a readable record shows itself.
    let p = write(src.path(), "ev2.csv", &rows("r", 5));
    let mut o = open(&p, &in_place(cache_dir.path())).unwrap();
    o.apply_load_failure(&LoadFailure {
        line: 99,
        message: "boom".into(),
    });
    assert!(
        o.messages
            .iter()
            .all(|m| !m.text.contains("could not be read"))
    );
    let mut o = open(&p, &in_place(cache_dir.path())).unwrap();
    o.apply_load_failure(&LoadFailure {
        line: 3,
        message: "boom".into(),
    });
    assert!(o.messages.iter().any(|m| m.text.contains("3,r3")));
}

#[test]
fn locality_is_judged_on_the_descriptor_not_the_name() {
    let dir = cache();
    let p = write(dir.path(), "ev.csv", b"a,b\n1,2\n");
    let f = fs::File::open(&p).unwrap();
    let before = is_local(&p);
    assert_eq!(is_local_fd(&f), before, "fd and path agree on a plain file");
    assert!(before, "the temp folder is local");
    // The name is gone: the path lookup has nothing to judge, the descriptor still does.
    fs::remove_file(&p).unwrap();
    assert!(!is_local(&p));
    assert!(is_local_fd(&f));
    // A name that now points somewhere else changes nothing for the descriptor.
    std::os::unix::fs::symlink("/", &p).unwrap();
    assert!(is_local_fd(&f));
}

/// tle-ry9.42: the macOS open panel writes xattrs between `SourceHandle::open` (the stamp) and
/// `open_handle`'s `check_unchanged` after the clone or copy. A ctime-only change there must
/// not fail the open with `Changed`, in any snapshot mode.
fn ctime_bump_between_the_stamp_and_the_open(bump: &dyn Fn(&Path) -> bool) {
    let (src, cache_dir) = (cache(), cache());
    let modes: [(&str, OpenOptions<'static>); 3] = [
        ("clone", OpenOptions::new(cache_dir.path())),
        ("copy", {
            let mut o = OpenOptions::new(cache_dir.path());
            o.clone_source = false;
            o
        }),
        ("in place", in_place(cache_dir.path())),
    ];
    for (i, (kind, opts)) in modes.iter().enumerate() {
        let p = write(src.path(), &format!("ev{i}.csv"), &rows("r", 300));
        let h = SourceHandle::open(&p).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        if !bump(&p) {
            return;
        }
        let o = open_handle(h, opts).unwrap_or_else(|e| panic!("{kind}: {e}"));
        assert!(!o.source_changed().unwrap(), "{kind}");
        assert_eq!(o.index.len(), 300, "{kind}");
        assert_eq!(field(&o, 300, 1), "r300", "{kind}");
        assert_eq!(&*o.record(1).unwrap(), b"1,r1\n", "{kind}");
    }
}

#[test]
fn an_xattr_between_the_stamp_and_the_open_does_not_fail_the_open() {
    ctime_bump_between_the_stamp_and_the_open(&|p| set_xattr(p).unwrap());
}

#[cfg(target_os = "macos")]
#[test]
fn a_macl_xattr_between_the_stamp_and_the_open_does_not_fail_the_open() {
    ctime_bump_between_the_stamp_and_the_open(&|p| set_xattr_named(p, c"com.apple.macl").unwrap());
}

#[test]
fn a_chmod_between_the_stamp_and_the_open_does_not_fail_the_open() {
    ctime_bump_between_the_stamp_and_the_open(&|p| {
        fs::set_permissions(p, fs::Permissions::from_mode(0o640)).unwrap();
        true
    });
}
