//! Every way a path reaches the app (SPEC O-04 to O-06, D-18, D-25): the open panel, window
//! drops, the command line, and macOS open events (Finder "Open With", Dock drops, `open -a`).
//! Each delivers paths to the webview as `NativeEvent::FilesOpened`. A `.tle_sess` path is a
//! session (TLE's session open) only from the command line and from macOS open events (Finder
//! "Open With", Dock, `open -a`: the D-18 command-line analog) and from Session ▸ Open. The
//! open panel and window drops treat it as a data file, as TLE's TLE's open path does. The webview
//! opens the sessions first, then the files, so a session does not close files it just opened.
//! Paths that arrive before the webview is ready wait in `Shared` and come back from `ui_ready`.

use crate::state::Shared;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Runtime};
use timeline_reviewer_core::ipc::{NATIVE_EVENT_NAME, NativeEvent};
use timeline_reviewer_ingest::paths;

/// What one delivery carries: data files, and sessions for session open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Opens {
    pub paths: Vec<String>,
    pub sessions: Vec<String>,
}

impl Opens {
    pub fn files(paths: Vec<String>) -> Opens {
        Opens {
            paths,
            sessions: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.sessions.is_empty()
    }
}

fn strings(v: Vec<PathBuf>) -> Vec<String> {
    v.into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// Window drop (X13): existing files only; folders are ignored. A `.tle_sess` is a data file.
pub fn from_drop(dropped: &[PathBuf]) -> Opens {
    Opens::files(strings(paths::from_window_drop(dropped)))
}

/// File ▸ Open: whatever the panel returned, all data files (a `.tle_sess` too, as TLE's open path).
pub fn from_panel(picked: Vec<PathBuf>) -> Opens {
    Opens::files(strings(picked))
}

/// Session ▸ Open: the chosen file is a session.
pub fn from_session_panel(picked: PathBuf) -> Opens {
    Opens {
        paths: Vec::new(),
        sessions: strings(vec![picked]),
    }
}

/// Command line (X14): only the first argument counts; a folder expands to its top-level files.
/// Flags such as macOS's `-psn_...` are not paths.
///
/// The shell reads `args_os` through [`from_args_os`]; this `String` form stays for the tests.
#[cfg(test)]
pub fn from_args(args: impl IntoIterator<Item = String>) -> Opens {
    let first = args.into_iter().find(|a| !a.starts_with('-'));
    opens_for(first.as_deref().map(Path::new)).0
}

fn opens_for(first: Option<&Path>) -> (Opens, Vec<PathBuf>) {
    match first.map(paths::resolve_path) {
        Some(paths::OpenTarget::Session(s)) if s.to_str().is_none() => (Opens::default(), vec![s]),
        Some(paths::OpenTarget::Session(s)) => (
            Opens {
                paths: Vec::new(),
                sessions: strings(vec![s]),
            },
            Vec::new(),
        ),
        Some(paths::OpenTarget::Files(f)) => {
            // A name that isn't valid UTF-8 can't cross the text IPC or TLE's JSON session (D-35).
            let (good, bad): (Vec<_>, Vec<_>) = f.into_iter().partition(|p| p.to_str().is_some());
            (Opens::files(strings(good)), bad)
        }
        _ => (Opens::default(), Vec::new()),
    }
}

/// What the command line gave: the opens, and a Messages warning for each name that was not
/// opened (D-35).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FromArgs {
    pub opens: Opens,
    pub warnings: Vec<String>,
}

/// D-35 warning text for a name that isn't valid UTF-8.
fn not_opened(name: &std::ffi::OsStr) -> String {
    format!(
        "Not opened: \"{}\" is not a valid UTF-8 file name, which the app can't pass on.",
        name.to_string_lossy()
    )
}

/// The command line as bytes (`args_os`, so a non-UTF-8 name can't panic): the first argument
/// that doesn't start with `-` counts. A relative path resolves against `base` (the launch
/// folder: `$OWD` inside an AppImage, whose AppRun changes directory, C3); `None` keeps the
/// current folder.
pub fn from_args_os(
    args: impl IntoIterator<Item = std::ffi::OsString>,
    base: Option<&Path>,
) -> FromArgs {
    let first = args
        .into_iter()
        .find(|a| a.as_encoded_bytes().first() != Some(&b'-'));
    let Some(first) = first else {
        return FromArgs::default();
    };
    if first.to_str().is_none() {
        return FromArgs {
            opens: Opens::default(),
            warnings: vec![not_opened(&first)],
        };
    }
    let mut path = PathBuf::from(&first);
    if let (true, Some(base)) = (path.is_relative(), base) {
        path = base.join(path);
    }
    let (opens, bad) = opens_for(Some(&path));
    FromArgs {
        opens,
        warnings: bad
            .iter()
            .filter_map(|p| p.file_name())
            .map(not_opened)
            .collect(),
    }
}

/// An Apple open event (D-18): every delivered path opens; folders expand. Sessions are kept
/// apart: the webview opens them before the files.
#[cfg(any(target_os = "macos", test))]
pub fn from_open_event(urls: &[tauri::Url]) -> Opens {
    let ps: Vec<PathBuf> = urls.iter().filter_map(|u| u.to_file_path().ok()).collect();
    let (files, sessions) = paths::from_open_event(ps);
    Opens {
        paths: strings(files),
        sessions: strings(sessions),
    }
}

/// Opens that arrive before `setup` has managed `Shared` . On a cold launch macOS
/// delivers the open-documents event before `applicationDidFinishLaunching`, and Tauri runs `setup`
/// from that launch event, so `RunEvent::Opened` reaches the run callback first. The holder exists
/// before `build`; `setup` drains it into `Shared`'s own queue, which `ui_ready` flushes.
#[derive(Default)]
pub struct EarlyOpens(Mutex<Opens>);

impl EarlyOpens {
    /// Routes one open event. `Some` when the shell is up and the caller delivers it now; `None`
    /// when it was kept for `setup`. Paths keep their order, and sessions stay apart from files (D-18).
    #[cfg(any(target_os = "macos", test))]
    pub fn route(&self, shell_up: bool, mut opens: Opens) -> Option<Opens> {
        if shell_up {
            return Some(opens);
        }
        let mut held = self.0.lock().unwrap_or_else(|e| e.into_inner());
        held.paths.append(&mut opens.paths);
        held.sessions.append(&mut opens.sessions);
        None
    }

    /// Everything kept so far; later calls return nothing.
    pub fn drain(&self) -> Opens {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// Hands paths to the webview, or holds them until it is ready and no export runs.
pub fn deliver<R: Runtime>(app: &AppHandle<R>, shared: &Arc<Shared>, mut opens: Opens) {
    if opens.is_empty() || shared.queue_opens(&mut opens) {
        return;
    }
    emit(app, opens);
}

/// After an export ends: delivers what arrived while it ran.
pub fn flush_held<R: Runtime>(app: &AppHandle<R>, shared: &Arc<Shared>) {
    let held = shared.take_held();
    if !held.is_empty() {
        emit(app, held);
    }
}

fn emit<R: Runtime>(app: &AppHandle<R>, opens: Opens) {
    let _ = app.emit(
        NATIVE_EVENT_NAME,
        NativeEvent::FilesOpened {
            paths: opens.paths,
            sessions: opens.sessions,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tle-opens-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn opens_before_setup_are_kept_in_order_and_drained_once() {
        let early = EarlyOpens::default();
        let a = Opens::files(vec!["/a.csv".into()]);
        let b = Opens {
            paths: vec!["/b.csv".into()],
            sessions: vec!["/s.tle_sess".into()],
        };
        assert_eq!(early.route(false, a), None);
        assert_eq!(early.route(false, b), None);
        let got = early.drain();
        assert_eq!(got.paths, ["/a.csv", "/b.csv"]);
        assert_eq!(got.sessions, ["/s.tle_sess"]);
        assert!(early.drain().is_empty());
    }

    #[test]
    fn opens_after_setup_take_the_normal_route_and_leave_the_holder_empty() {
        let early = EarlyOpens::default();
        let o = Opens::files(vec!["/late.csv".into()]);
        assert_eq!(early.route(true, o.clone()), Some(o));
        assert!(early.drain().is_empty());
    }

    #[test]
    fn drops_keep_files_and_ignore_folders() {
        let d = tmp("drop");
        let f = d.join("a.csv");
        std::fs::write(&f, b"x").unwrap();
        let sub = d.join("sub");
        std::fs::create_dir(&sub).unwrap();
        assert_eq!(
            from_drop(&[sub, f.clone()]),
            Opens::files(vec![f.to_string_lossy().to_string()])
        );
    }

    #[test]
    fn a_folder_expands_to_its_top_level_files_in_ntfs_order() {
        let d = tmp("folder");
        for n in ["b.csv", "A.csv", "c.txt", ".DS_Store"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        std::fs::create_dir(d.join("nested")).unwrap();
        std::fs::write(d.join("nested/z.csv"), b"x").unwrap();
        let names = |o: Opens| {
            assert!(o.sessions.is_empty());
            o.paths
                .iter()
                .map(|p| {
                    Path::new(p)
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect::<Vec<_>>()
        };
        let u = tauri::Url::from_file_path(&d).unwrap();
        // Upper-cased ordinal: '.' (2E) sorts before 'A'. D-25 skips `.DS_Store` on macOS only;
        // Linux loads it like any other file (G3).
        let want: &[&str] = if cfg!(target_os = "macos") {
            &["A.csv", "b.csv", "c.txt"]
        } else {
            &[".DS_Store", "A.csv", "b.csv", "c.txt"]
        };
        assert_eq!(names(from_open_event(&[u])), want);
        assert_eq!(names(from_args([d.to_string_lossy().into_owned()])), want);
    }

    #[test]
    fn an_open_event_keeps_sessions_apart_from_files() {
        let d = tmp("event");
        for n in ["s.tle_sess", "a.csv", "b.csv"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let urls: Vec<_> = ["s.tle_sess", "a.csv", "b.csv"]
            .iter()
            .map(|n| tauri::Url::from_file_path(d.join(n)).unwrap())
            .collect();
        let got = from_open_event(&urls);
        assert_eq!(got.paths.len(), 2);
        assert_eq!(got.sessions.len(), 1);
        assert!(got.sessions[0].ends_with("s.tle_sess"));
        assert!(got.paths.iter().all(|p| !p.ends_with("tle_sess")));
    }

    #[test]
    fn the_panel_and_window_drops_treat_a_session_file_as_a_data_file() {
        let d = tmp("asdata");
        let s = d.join("s.tle_sess");
        std::fs::write(&s, b"{}").unwrap();
        let want = Opens::files(vec![s.to_string_lossy().into_owned()]);
        assert_eq!(from_drop(std::slice::from_ref(&s)), want);
        assert_eq!(from_panel(vec![s.clone()]), want);
        // Session > Open and the command line are session open.
        assert_eq!(from_session_panel(s.clone()).sessions.len(), 1);
        let cli = from_args([s.to_string_lossy().into_owned()]);
        assert!(cli.paths.is_empty());
        assert_eq!(cli.sessions, want.paths);
    }

    #[test]
    fn the_command_line_reads_only_the_first_argument_and_skips_flags() {
        let d = tmp("cli");
        let (a, b) = (d.join("a.csv"), d.join("b.csv"));
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(&b, b"x").unwrap();
        let s = |p: &Path| p.to_string_lossy().into_owned();
        assert_eq!(
            from_args(["-psn_0_1".to_string(), s(&a), s(&b)]),
            Opens::files(vec![s(&a)])
        );
        assert!(from_args(Vec::<String>::new()).is_empty());
        assert!(from_args([s(&d.join("missing.csv"))]).is_empty());
    }

    // ---- AC-4.3: relative paths against the launch folder ----

    fn os(s: &str) -> std::ffi::OsString {
        std::ffi::OsString::from(s)
    }

    #[test]
    fn a_relative_argument_resolves_against_the_launch_folder() {
        let launch = tmp("owd");
        std::fs::write(launch.join("case.csv"), b"x").unwrap();
        let got = from_args_os([os("case.csv")], Some(&launch));
        assert_eq!(
            got.opens,
            Opens::files(vec![launch.join("case.csv").to_string_lossy().into_owned()])
        );
        assert!(got.warnings.is_empty());
        // Mount mode and extract-and-run mode differ only in how the base is found
        // (`portable::launch_dir`); the resolution is this one path.
        let sub = launch.join("sub");
        std::fs::create_dir(&sub).unwrap();
        std::fs::write(sub.join("b.csv"), b"x").unwrap();
        assert_eq!(
            from_args_os([os("sub/b.csv")], Some(&launch)).opens.paths,
            [sub.join("b.csv").to_string_lossy().into_owned()]
        );
    }

    #[test]
    fn an_absolute_argument_ignores_the_launch_folder() {
        let d = tmp("abs");
        let f = d.join("a.csv");
        std::fs::write(&f, b"x").unwrap();
        let other = tmp("abs-other");
        let got = from_args_os([f.clone().into_os_string()], Some(&other));
        assert_eq!(got.opens.paths, [f.to_string_lossy().into_owned()]);
    }

    #[test]
    fn without_a_launch_folder_a_relative_path_uses_the_current_folder() {
        // The Mac and a dev run: no base, so nothing is joined.
        assert!(
            from_args_os([os("definitely-missing-tlr.csv")], None)
                .opens
                .is_empty()
        );
    }

    #[test]
    fn os_args_skip_flags_and_take_only_the_first_path() {
        let d = tmp("os-first");
        let (a, b) = (d.join("a.csv"), d.join("b.csv"));
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(&b, b"x").unwrap();
        let got = from_args_os(
            [
                os("-psn_0_1"),
                a.clone().into_os_string(),
                b.into_os_string(),
            ],
            None,
        );
        assert_eq!(
            got.opens,
            Opens::files(vec![a.to_string_lossy().into_owned()])
        );
        assert_eq!(from_args_os(Vec::new(), None), FromArgs::default());
    }

    // ---- AC-4.4 / D-35: names that aren't valid UTF-8 ----

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_argument_is_reported_not_opened_and_does_not_panic() {
        use std::os::unix::ffi::OsStringExt;
        let bad = std::ffi::OsString::from_vec(b"/tmp/caf\xe9.csv".to_vec());
        let got = from_args_os([bad], None);
        assert!(got.opens.is_empty());
        assert_eq!(got.warnings.len(), 1);
        assert!(got.warnings[0].starts_with("Not opened:"));
        assert!(got.warnings[0].contains("not a valid UTF-8 file name"));
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_session_name_is_reported_not_opened() {
        use std::os::unix::ffi::OsStringExt;
        let d = tmp("os-session");
        let bad = std::ffi::OsString::from_vec(b"bad\xff.tle_sess".to_vec());
        if std::fs::write(d.join(&bad), b"{}").is_err() {
            return;
        }
        let got = from_args_os([d.join(&bad).into_os_string()], None);
        assert!(got.opens.is_empty());
        assert_eq!(got.warnings.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_name_inside_a_folder_is_reported_and_the_rest_open() {
        use std::os::unix::ffi::OsStringExt;
        let d = tmp("os-folder");
        std::fs::write(d.join("good.csv"), b"x").unwrap();
        let bad = std::ffi::OsString::from_vec(b"bad\xff.csv".to_vec());
        // Some file systems (APFS) refuse such names; the test needs one that accepts them.
        if std::fs::write(d.join(&bad), b"x").is_err() {
            return;
        }
        let got = from_args_os([d.clone().into_os_string()], None);
        assert_eq!(got.opens.paths.len(), 1);
        assert!(got.opens.paths[0].ends_with("good.csv"));
        assert_eq!(got.warnings.len(), 1);
    }
}
