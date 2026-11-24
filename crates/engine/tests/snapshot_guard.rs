//! Snapshot integrity in the engine (amendment 12.7 R-B, R-C, R-D; AC-6.10): the tab shows
//! bytes from the file the examiner opened and from no other. Showing bytes from a different
//! file than the one that was opened is the failure these tests keep out.
//!
//! The in-place tests turn the snapshot off through `EngineConfig::snapshot`, so every tab
//! reads its original under the change guard. Each one that edits the original sleeps first, so
//! a filesystem with a coarse ctime still sees the edit as a change.

mod common;

use common::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::ipc::{FetchPageRequest, FetchTallRowsRequest, IpcError};
use timeline_reviewer_core::{FileId, MessageLevel, ViewState};
use timeline_reviewer_engine::{EngineConfig, EngineImpl};

const STOP: &str = "changed on disk after it was opened. Its rows can't be shown. Close the tab and open the file again.";

struct Rig {
    dir: tempfile::TempDir,
    engine: EngineImpl,
}

fn rig(snapshot: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = EngineConfig::new(dir.path().join("cache"), dir.path().join("data"));
    cfg.page_threads = Some(2);
    cfg.snapshot = snapshot;
    let engine = EngineImpl::new(cfg).unwrap();
    Rig { dir, engine }
}

/// `id,Zone Notes` rows whose text starts with `tag`; every third row holds a line break, so
/// the zone pass has something to find.
fn rows(tag: &str, n: usize) -> Vec<u8> {
    let mut v = b"id,name,Zone Notes\n".to_vec();
    for i in 1..=n {
        let zone = if i % 3 == 0 { "\"a\nb\"" } else { "x" };
        v.extend_from_slice(format!("{i},{tag}-{i},{zone}\n").as_bytes());
    }
    v
}

impl Rig {
    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let p = self.dir.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn open(&self, p: &Path) -> (FileId, Arc<VecSink>) {
        let sink = Arc::new(VecSink::default());
        let id = self
            .engine
            .open_file(p.to_str().unwrap(), sink.clone())
            .unwrap_or_else(|e| panic!("open: {e:?}; {:?}", sink.logs()))
            .file_id;
        (id, sink)
    }

    fn names(&self, id: FileId, generation: u64, count: u32) -> Result<Vec<String>, IpcError> {
        self.engine
            .fetch_page(FetchPageRequest {
                file_id: id,
                generation,
                start: 0,
                count,
                columns: vec!["name".into()],
            })
            .map(|_| {
                page(&self.engine, id, generation, 0, count, &["name"])
                    .cells
                    .remove(0)
            })
    }

    /// Error-level Messages lines.
    fn errors(&self) -> Vec<String> {
        self.engine
            .messages()
            .into_iter()
            .filter(|m| m.level == MessageLevel::Error)
            .map(|m| m.text)
            .collect()
    }
}

/// What `cp new old` does to the destination: open it, truncate, write.
fn cp_over(dst: &Path, bytes: &[u8]) {
    std::thread::sleep(Duration::from_millis(60));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(dst)
        .unwrap();
    f.write_all(bytes).unwrap();
}

fn failed_text(r: Result<impl std::fmt::Debug, IpcError>) -> String {
    match r {
        Err(IpcError::Failed { message }) => message,
        other => panic!("expected a stop, got {other:?}"),
    }
}

/// F1: a symlink retargeted during an in-place tab. The held descriptor is the tab's source, so
/// every page still shows the original, and the guard (the inode did not change) does not fire.
#[test]
fn a_symlink_retargeted_under_an_in_place_tab_still_shows_the_original() {
    let r = rig(false);
    let a = r.write("a.csv", &rows("A", 60));
    let b = r.write("b.csv", &rows("OTHERFILE-padding", 90));
    let link = r.dir.path().join("latest.csv");
    std::os::unix::fs::symlink(&a, &link).unwrap();
    let (id, sink) = r.open(&link);
    assert!(
        sink.logs().iter().any(|l| l.contains("is read in place")),
        "the tab reads in place: {:?}",
        sink.logs()
    );
    let ready = r.engine.set_view_state(id, ViewState::default()).unwrap();
    assert_eq!(ready.row_count, 60);
    let before = r.names(id, ready.generation, 60).unwrap();
    assert_eq!(before[0], "A-1");

    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&b, &link).unwrap();
    assert!(
        std::fs::read(&link)
            .unwrap()
            .starts_with(b"id,name,Zone Notes\n1,OTHERFILE"),
        "the name now reaches the other file"
    );

    let after = r.names(id, ready.generation, 60).unwrap();
    assert_eq!(after, before, "every row is still the original's");
    assert!(
        after.iter().all(|n| n.starts_with("A-")),
        "no row shows a byte of the other file"
    );
    // Search reads source bytes too: the other file's text is nowhere in this tab.
    let find = |text: &str| ViewState {
        find: Some(timeline_reviewer_core::FindQuery {
            text: text.into(),
            mode: timeline_reviewer_core::FindMode::Filter,
            condition: timeline_reviewer_core::FindCondition::Contains,
            parser: timeline_reviewer_core::FindParser::Exact,
        }),
        ..ViewState::default()
    };
    assert_eq!(
        r.engine
            .set_view_state(id, find("OTHERFILE"))
            .unwrap()
            .row_count,
        0
    );
    assert_eq!(
        r.engine.set_view_state(id, find("A-5")).unwrap().row_count,
        11
    );
    assert!(
        r.errors().is_empty(),
        "the guard did not fire: {:?}",
        r.errors()
    );
}

/// AC-6.10 part 2: a `cp` over an in-place original stops the tab. No page, search, copy,
/// export, or tall-row pass shows a byte from the new file, and Messages holds one Error.
#[test]
fn cp_over_an_in_place_original_stops_the_tab_and_no_page_shows_the_new_bytes() {
    let r = rig(false);
    let p = r.write("evidence.csv", &rows("orig", 90));
    let (id, _) = r.open(&p);
    let ready = r.engine.set_view_state(id, ViewState::default()).unwrap();
    let before = r.names(id, ready.generation, 90).unwrap();
    assert_eq!(before[0], "orig-1");

    // The same shape and a bit longer, with different text: the open-time offsets would
    // slice the new bytes into other records' pieces.
    cp_over(&p, &rows("NEWBYTES", 95));

    let stop = failed_text(r.names(id, ready.generation, 90));
    assert!(stop.contains("'evidence.csv'"), "{stop}");
    assert!(stop.contains(STOP), "{stop}");
    // Every pass that reads source bytes stops with the same text, and none returns data.
    let again = failed_text(r.engine.fetch_page(FetchPageRequest {
        file_id: id,
        generation: ready.generation,
        start: 10,
        count: 20,
        columns: vec!["name".into(), "Zone Notes".into()],
    }));
    assert_eq!(again, stop);
    assert_eq!(
        failed_text(
            r.engine
                .copy_text(id, ready.generation, 0..5, &["name".into()], true)
        ),
        stop
    );
    let find = ViewState {
        find: Some(timeline_reviewer_core::FindQuery {
            text: "NEWBYTES".into(),
            mode: timeline_reviewer_core::FindMode::Filter,
            condition: timeline_reviewer_core::FindCondition::Contains,
            parser: timeline_reviewer_core::FindParser::Exact,
        }),
        ..ViewState::default()
    };
    assert_eq!(failed_text(r.engine.set_view_state(id, find)), stop);
    assert_eq!(
        failed_text(r.engine.fetch_tall_rows(FetchTallRowsRequest {
            file_id: id,
            generation: ready.generation,
            columns: vec!["Zone Notes".into()],
        })),
        stop
    );
    let out = r.dir.path().join("out.csv");
    let ex = r.engine.export(
        id,
        ready.generation,
        timeline_reviewer_export::ExportKind::Csv,
        &out,
        &["name".to_string()],
        false,
        None,
        None,
    );
    assert!(
        matches!(&ex, Err(timeline_reviewer_export::ExportError::Source(m)) if m == &stop),
        "{ex:?}"
    );
    assert!(!out.exists(), "the stopped export left no file");
    assert_eq!(
        failed_text(r.engine.column_values(id, "name", None, 10)),
        stop
    );
    let across = r.engine.find_across_files(&["NEWBYTES".into()]);
    assert!(across.iter().all(|f| f.hits.is_none()), "{across:?}");

    // One Messages Error for the whole stop, with the file's name.
    let errors = r.errors();
    assert_eq!(errors, vec![stop], "{errors:?}");
}

/// A truncate of the in-place original stops the tab. Rows past the new end are never blank.
#[test]
fn truncating_an_in_place_original_stops_the_tab_instead_of_blanking_rows() {
    let r = rig(false);
    let p = r.write("t.csv", &rows("orig", 90));
    let (id, _) = r.open(&p);
    let ready = r.engine.set_view_state(id, ViewState::default()).unwrap();
    assert_eq!(r.names(id, ready.generation, 90).unwrap().len(), 90);
    std::thread::sleep(Duration::from_millis(60));
    std::fs::OpenOptions::new()
        .write(true)
        .open(&p)
        .unwrap()
        .set_len(40)
        .unwrap();
    let stop = failed_text(r.names(id, ready.generation, 90));
    assert!(stop.contains(STOP), "{stop}");
    assert_eq!(r.errors().len(), 1);
}

/// AC-6.10 part 1: with the snapshot on (the default), a `cp` over the original leaves the tab
/// with its open-time rows: the tab reads the clone or copy, and the guard has nothing to guard.
#[test]
fn cp_over_a_snapshotted_original_leaves_the_tabs_rows_intact() {
    let r = rig(true);
    let p = r.write("snap.csv", &rows("orig", 90));
    let (id, sink) = r.open(&p);
    // This test proves nothing unless the tab really reads a clone or copy. Where neither was
    // possible the tab reads in place and says so; that case is the in-place test above, and
    // here it is a failure, not a silent pass: point TMPDIR at a local volume with room.
    assert!(
        !sink.logs().iter().any(|l| l.contains("is read in place")),
        "the open was read in place, so this test cannot show a snapshot; use a local TMPDIR: {:?}",
        sink.logs()
    );
    let ready = r.engine.set_view_state(id, ViewState::default()).unwrap();
    let before = r.names(id, ready.generation, 90).unwrap();
    cp_over(&p, &rows("NEWBYTES", 95));
    let after = r.names(id, ready.generation, 90).unwrap();
    assert_eq!(after, before);
    assert!(after.iter().all(|n| n.starts_with("orig-")));
    assert!(r.errors().is_empty(), "{:?}", r.errors());
}

/// Sets an xattr (ctime moves, nothing else). `false` when the filesystem refuses (ENOTSUP).
fn set_xattr(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        // Drag-and-drop writes only com.apple.macl; the open panel writes lastuseddate.
        set_xattr_named(path, c"com.apple.macl");
    }
    #[cfg(target_os = "macos")]
    let name = c"com.apple.lastuseddate#PS";
    #[cfg(not(target_os = "macos"))]
    let name = c"user.tle.test";
    set_xattr_named(path, name)
}

fn set_xattr_named(path: &Path, name: &std::ffi::CStr) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    let val = b"1234";
    // SAFETY: both strings are NUL-terminated and `val` is valid for its length.
    #[cfg(target_os = "macos")]
    let rc = unsafe {
        libc::setxattr(
            c.as_ptr(),
            name.as_ptr(),
            val.as_ptr().cast(),
            val.len(),
            0,
            0,
        )
    };
    #[cfg(not(target_os = "macos"))]
    let rc =
        unsafe { libc::setxattr(c.as_ptr(), name.as_ptr(), val.as_ptr().cast(), val.len(), 0) };
    if rc == 0 {
        return true;
    }
    let e = std::io::Error::last_os_error();
    assert_eq!(e.raw_os_error(), Some(libc::ENOTSUP), "{e}");
    false
}

/// tle-ry9.42: a ctime-only change (xattr, chmod) after the open is metadata. The in-place tab
/// keeps showing its rows, no pass fires the guard, and Messages holds no Error.
#[test]
fn a_ctime_only_change_does_not_stop_an_in_place_tab() {
    let r = rig(false);
    let p = r.write("ev.csv", &rows("A", 60));
    let (id, _sink) = r.open(&p);
    let ready = r.engine.set_view_state(id, ViewState::default()).unwrap();
    let before = r.names(id, ready.generation, 60).unwrap();
    std::thread::sleep(Duration::from_millis(60));
    let xattr = set_xattr(&p);
    std::thread::sleep(Duration::from_millis(60));
    std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o640)).unwrap();
    let after = r.names(id, ready.generation, 60).unwrap();
    assert_eq!(after, before, "xattr applied: {xattr}");
    assert_eq!(
        r.engine
            .set_view_state(id, ViewState::default())
            .unwrap()
            .row_count,
        60
    );
    assert!(r.errors().is_empty(), "{:?}", r.errors());
}
