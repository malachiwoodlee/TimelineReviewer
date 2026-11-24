//! Quitting during an export must not leave the hidden `.<name>.<pid>.<seq>.tmp` file behind, and a
//! launch after a run that died mid-export sweeps what that run listed. This file runs in its own
//! process: the temporary-file list is process-wide, so a quit here would reach other tests' exports.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use timeline_reviewer_core::{ColumnType, Value};
use timeline_reviewer_export::{
    ExportColumn, ExportError, ExportOptions, RowSource, export_csv, remove_active_temps,
    set_temp_journal, sweep_orphan_temps,
};

/// Yields one row, then waits for `release` before ending: the writer is mid-export, its temporary
/// file on disk.
struct Stalled {
    cols: Vec<ExportColumn>,
    row: Vec<Value>,
    given: bool,
    release: mpsc::Receiver<()>,
}

impl RowSource for Stalled {
    fn columns(&self) -> &[ExportColumn] {
        &self.cols
    }
    fn row_count(&self) -> u64 {
        1
    }
    fn next_row(&mut self) -> Result<Option<&[Value]>, ExportError> {
        if self.given {
            let _ = self.release.recv();
            return Ok(None);
        }
        self.given = true;
        Ok(Some(&self.row))
    }
}

fn hidden_temps(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with(".tmp"))
        })
        .collect()
}

/// Starts an export that stalls after its first row; returns the sender that lets it finish.
fn start_stalled(target: PathBuf) -> (mpsc::Sender<()>, std::thread::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let mut src = Stalled {
            cols: vec![ExportColumn::new("A".to_string(), ColumnType::Text)],
            row: vec![Value::Text("x".into())],
            given: false,
            release: rx,
        };
        let _ = export_csv(&mut src, &target, ExportOptions::default());
    });
    (tx, handle)
}

fn wait_for_temp(dir: &Path) {
    let start = Instant::now();
    while hidden_temps(dir).is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the export never created its temporary file"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A journal as a run that died would have left it: each entry is its byte length, a newline, the
/// path, a newline.
fn write_journal_for(dir: &Path, pid: u32, paths: &[&Path]) -> PathBuf {
    let journal = dir.join(format!("export-temp-files-{pid}.txt"));
    let mut text = String::new();
    for p in paths {
        let s = p.to_string_lossy();
        text.push_str(&format!("{}\n{s}\n", s.len()));
    }
    std::fs::write(&journal, text).unwrap();
    journal
}

/// The pid of a process that has already exited.
fn dead_pid() -> u32 {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    pid
}

#[test]
fn quitting_mid_export_removes_the_temporary_file_and_a_later_launch_sweeps_orphans() {
    let me = std::process::id();
    let dir = std::env::temp_dir().join(format!("tle-exit-cleanup-{me}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let journal = dir.join(format!("export-temp-files-{me}.txt"));
    set_temp_journal(&dir);

    // A launch sweeping while this process's export runs leaves the export's temporary file.
    let (release, handle) = start_stalled(dir.join("a.csv"));
    wait_for_temp(&dir);
    assert!(journal.exists(), "the running export is listed");
    assert_eq!(sweep_orphan_temps(&dir), 0);
    assert_eq!(hidden_temps(&dir).len(), 1, "a live export keeps its file");
    assert!(journal.exists());

    // Exit while the export runs: its temporary file goes.
    remove_active_temps();
    assert!(hidden_temps(&dir).is_empty());
    assert!(!journal.exists());
    drop(release);
    handle.join().unwrap();

    // Another running instance's journal (pid 1 is always alive) and its file stay.
    let other = dir.join(".e.csv.1.0.tmp");
    std::fs::write(&other, "partial").unwrap();
    let live = write_journal_for(&dir, 1, &[&other]);
    assert_eq!(sweep_orphan_temps(&dir), 0);
    assert!(other.exists() && live.exists());
    std::fs::remove_file(&live).unwrap();
    std::fs::remove_file(&other).unwrap();

    // A run that died mid-export left its journal: the next launch removes the files it names,
    // and only those that match the export temporary name for that run's pid.
    let dead = dead_pid();
    let orphan = dir.join(format!(".b.csv.{dead}.0.tmp"));
    let spaced = dir.join(format!(".folder\nname.csv.{dead}.7.tmp"));
    let keep = dir.join("keep.txt");
    let bare_dotfile = dir.join(".hidden.tmp");
    let other_pid = dir.join(format!(".c.csv.{}.0.tmp", dead + 1));
    for p in [&orphan, &spaced, &keep, &bare_dotfile, &other_pid] {
        std::fs::write(p, "x").unwrap();
    }
    let relative = Path::new(".d.csv.0.tmp");
    let dead_journal = write_journal_for(
        &dir,
        dead,
        &[&orphan, &spaced, &keep, &bare_dotfile, &other_pid, relative],
    );
    assert_eq!(sweep_orphan_temps(&dir), 2);
    assert!(!orphan.exists() && !spaced.exists());
    for p in [&keep, &bare_dotfile, &other_pid] {
        assert!(p.exists(), "{} is not this run's export file", p.display());
    }
    assert!(!dead_journal.exists());

    let _ = std::fs::remove_dir_all(&dir);
}
