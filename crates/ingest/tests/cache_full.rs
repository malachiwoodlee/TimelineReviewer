//! tle-ry9.32 F3: a copy that fails on the cache side (the destination cannot take the bytes)
//! falls back to reading the original in place, with an Info line. The cache's write limit is
//! `RLIMIT_FSIZE`, which makes `write` return `EFBIG` once a file passes it. That limit is
//! process-wide, so this is the only test in this binary.

mod common;
use common::*;
use timeline_reviewer_core::MessageLevel;
use timeline_reviewer_ingest::{
    IngestError, OpenOptions, Snapshot, SourceHandle, open, open_handle,
};

#[test]
fn a_full_cache_falls_back_to_reading_in_place() {
    let (src, cache_dir) = (cache(), cache());
    let mut body = b"id,name\n".to_vec();
    for i in 1..=20_000 {
        body.extend_from_slice(format!("{i},row{i}\n").as_bytes());
    }
    assert!(body.len() > 200_000);
    let p = write(src.path(), "ev.csv", &body);

    // A write past 64 KiB now fails with EFBIG; the SIGXFSZ it raises is ignored.
    // SAFETY: setting a signal disposition and a resource limit in a test process.
    let limit = libc::rlimit {
        rlim_cur: 64 * 1024,
        rlim_max: libc::RLIM_INFINITY,
    };
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
    }

    let mut opts = OpenOptions::new(cache_dir.path());
    opts.clone_source = false; // the copy is the snapshot this open tries
    let o = open(&p, &opts).expect("a cache-side error does not fail the open");
    assert_eq!(o.snapshot, Snapshot::InPlace);
    assert_eq!(o.working, o.source);
    assert_eq!(o.index.len(), 20_000);
    assert_eq!(&*o.read_record(20_000).unwrap(), b"20000,row20000\n");
    let info: Vec<&str> = o
        .messages
        .iter()
        .filter(|m| m.level == MessageLevel::Info)
        .map(|m| m.text.as_str())
        .collect();
    assert!(
        info.iter().any(
            |t| t.starts_with("'ev.csv' could not be copied to the cache (")
                && t.ends_with("); reading it in place instead")
        ),
        "{info:?}"
    );
    assert!(
        info.contains(
            &"'ev.csv' is read in place. If the file changes while it's open, its tab stops showing rows."
        ),
        "{info:?}"
    );
    assert!(
        std::fs::read_dir(cache_dir.path())
            .unwrap()
            .next()
            .is_none(),
        "the partial copy was removed"
    );
    assert!(!o.source_changed().unwrap());

    // A source that shrinks still fails the open, even though the cache is the full side: the
    // copy reaches the end of the shrunk source (under the 64 KiB limit) before the cache fails.
    let small = write(src.path(), "small.csv", &body[..40_000]);
    let h = SourceHandle::open(&small).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&small)
        .unwrap()
        .set_len(10)
        .unwrap();
    let e = open_handle(h, &opts)
        .err()
        .expect("a shrunk source fails the open");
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
    assert!(
        std::fs::read_dir(cache_dir.path())
            .unwrap()
            .next()
            .is_none()
    );
}
