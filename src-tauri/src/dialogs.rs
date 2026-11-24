//! Every modal alert, confirmation, and file panel the shell shows goes through this module, and
//! nothing else calls the dialog plugin (a unit test below greps the sources for it).
//!
//! Release builds show the real macOS dialogs. A debug build with the `e2e` feature shows
//! nothing: each call is recorded in `Shared` (`kind`, `title`, `text`) and answered from a
//! canned answer set (`e2e_set_dialogs`), so a test run never pops a modal on the user's screen
//! and never waits for a click. Specs read the record with `e2e_take_dialogs`.

use std::path::{Path, PathBuf};
use tauri::{AppHandle, Runtime};

#[cfg(feature = "e2e")]
pub use fake::*;
#[cfg(not(feature = "e2e"))]
pub use real::*;

/// The exit prompts (A-09): TLE's wording and title.
pub const EXIT_TITLE: &str = "Please confirm";
pub const EXIT_PROMPT: &str = "Are you sure you want to exit?";
pub const SAVE_SESSION_PROMPT: &str = "Save session before exiting?";

/// What an alert looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

/// The filters of the session panels (N-06), TLE's labels with this app's name: Session ▸ Open
/// shows the first, Session ▸ Save the second. The test
/// build shows no panel, so only the real build and the unit tests read it.
#[cfg_attr(feature = "e2e", allow(dead_code))]
pub const SESSION_FILTERS: [(&str, &[&str]); 2] = [
    ("TimelineReviewer project files (*.tle_sess)", &["tle_sess"]),
    ("TimelineReviewer session files (*.tle_sess)", &["tle_sess"]),
];

/// Session panels start on the Desktop (N-06). On Linux that is the XDG desktop folder, which
/// can be localized or missing (C15, AC-6.9); on macOS it is `$HOME/Desktop`.
#[cfg_attr(feature = "e2e", allow(dead_code))]
pub fn desktop_dir() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    if cfg!(target_os = "linux") {
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        // Read only: the file belongs to xdg-user-dirs.
        let user_dirs = std::fs::read(config_home.join("user-dirs.dirs")).ok();
        Some(resolve_linux_desktop(user_dirs.as_deref(), &home, |p| {
            p.is_dir()
        }))
    } else {
        Some(home.join("Desktop"))
    }
}

/// The `XDG_DESKTOP_DIR` entry of a `user-dirs.dirs` file, as an absolute path. The file holds
/// shell-style lines such as `XDG_DESKTOP_DIR="$HOME/Desktop"`; only a leading `$HOME` expands,
/// and inside double quotes `\"`, `\$` and `\\` decode to the plain character. The file is read
/// as bytes and only the `XDG_DESKTOP_DIR` lines are decoded, so a non-UTF-8 byte on any other
/// line changes nothing.
///
/// A line that is not a usable value (comment, other key, empty or relative path, unterminated
/// quote, non-UTF-8 text, or a value equal to `$HOME`, xdg-user-dirs' way of saying "no desktop
/// folder") is skipped, so it never clears an earlier valid line, as in GLib. The last valid
/// line wins. `None` means the caller falls back to `$HOME`.
pub fn parse_xdg_desktop_dir(contents: &[u8], home: &Path) -> Option<PathBuf> {
    let mut found = None;
    for line in contents.split(|&b| b == b'\n') {
        let Some(rest) = line
            .trim_ascii()
            .strip_prefix(b"XDG_DESKTOP_DIR".as_slice())
        else {
            continue;
        };
        let Some(value) = rest.trim_ascii_start().strip_prefix(b"=".as_slice()) else {
            continue;
        };
        let Ok(value) = std::str::from_utf8(value.trim_ascii()) else {
            continue;
        };
        if let Some(p) = unquote_xdg_value(value, home).filter(|p| p.is_absolute() && p != home) {
            found = Some(p);
        }
    }
    found
}

fn unquote_xdg_value(value: &str, home: &Path) -> Option<PathBuf> {
    let (inner, escapes) = if let Some(v) = value.strip_prefix('"') {
        (take_double_quoted(v)?, true)
    } else {
        let v = value.strip_prefix('\'')?;
        (v.split_once('\'')?.0, false)
    };
    if inner.is_empty() {
        return None;
    }
    // A leading `$HOME` is the only expansion; an escaped `\$HOME` is literal text.
    let (head, rest) = match inner.strip_prefix("$HOME") {
        Some("") => return Some(home.to_path_buf()),
        Some(rest) if rest.starts_with('/') => (Some(home), rest.trim_start_matches('/')),
        Some(_) => return None,
        None => (None, inner),
    };
    let rest = if escapes {
        decode_escapes(rest)
    } else {
        rest.to_string()
    };
    Some(match head {
        Some(h) => h.join(rest),
        None => PathBuf::from(rest),
    })
}

/// The text up to the first unescaped `"`, still escaped; `None` when the quote never closes.
fn take_double_quoted(v: &str) -> Option<&str> {
    let mut chars = v.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '"' => return Some(&v[..i]),
            _ => {}
        }
    }
    None
}

/// `\"`, `\$` and `\\` become the character after the backslash; any other backslash stays.
fn decode_escapes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek().copied()) {
            ('\\', Some(n @ ('"' | '$' | '\\'))) => {
                out.push(n);
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

/// Where a Linux session panel starts: the XDG desktop folder when `user_dirs` names one that
/// exists (`exists` is the directory check), else `$HOME` (AC-6.9).
pub fn resolve_linux_desktop(
    user_dirs: Option<&[u8]>,
    home: &Path,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    user_dirs
        .and_then(|c| parse_xdg_desktop_dir(c, home))
        .filter(|p| exists(p))
        .unwrap_or_else(|| home.to_path_buf())
}

#[cfg(feature = "e2e")]
pub mod record {
    use serde::{Deserialize, Serialize};

    /// One dialog or panel a test build would have shown.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Recorded {
        /// `alert`, `confirm`, `pick_files`, `pick_file`, or `save_file`.
        pub kind: String,
        pub title: String,
        pub text: String,
    }

    /// The answers a test build gives. Unset means OK/Yes for confirmations and cancel for panels.
    #[derive(Clone, Debug, Default, Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    pub struct Canned {
        pub confirm: Option<bool>,
        /// The answer to "Save session before exiting?" when it differs from `confirm`.
        pub exit_save: Option<bool>,
        pub pick_files: Vec<String>,
        pub pick_file: Option<String>,
        pub save_file: Option<String>,
    }
}

/// The macOS dialogs.
#[cfg(not(feature = "e2e"))]
mod real {
    use super::*;
    use tauri_plugin_dialog::{DialogExt, FilePath, MessageDialogButtons, MessageDialogKind};

    fn kind(level: Level) -> MessageDialogKind {
        match level {
            Level::Info => MessageDialogKind::Info,
            Level::Warning => MessageDialogKind::Warning,
            Level::Error => MessageDialogKind::Error,
        }
    }

    fn path_of(p: FilePath) -> Option<PathBuf> {
        p.into_path().ok()
    }

    /// A message with an OK button. Returns at once; the user's click is not waited for.
    pub fn alert<R: Runtime>(app: &AppHandle<R>, level: Level, title: &str, text: &str) {
        app.dialog()
            .message(text)
            .title(title)
            .kind(kind(level))
            .show(|_| {});
    }

    /// The startup failure alert. It blocks until dismissed; then the run ends (D-22).
    pub fn fatal<R: Runtime>(app: &AppHandle<R>, text: &str) -> ! {
        app.dialog()
            .message(text)
            .title("TimelineReviewer")
            .kind(kind(Level::Error))
            .blocking_show();
        // The run ends here, so the platform cleanup the exit event would run happens now.
        crate::platform::finish_run();
        std::process::exit(1)
    }

    /// A Yes/No question. Waits for the answer off the caller's thread.
    pub async fn confirm<R: Runtime>(app: &AppHandle<R>, title: &str, text: &str) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        app.dialog()
            .message(text)
            .title(title)
            .buttons(MessageDialogButtons::YesNo)
            .show(move |yes| {
                let _ = tx.send(yes);
            });
        tauri::async_runtime::spawn_blocking(move || rx.recv().unwrap_or(false))
            .await
            .unwrap_or(false)
    }

    /// A Yes/No question where No is the default button (TLE's exit prompts). The first custom
    /// button is the default one, so it carries "No" and a click on it answers false.
    pub async fn confirm_default_no<R: Runtime>(
        app: &AppHandle<R>,
        title: &str,
        text: &str,
    ) -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        app.dialog()
            .message(text)
            .title(title)
            .buttons(MessageDialogButtons::OkCancelCustom(
                "No".into(),
                "Yes".into(),
            ))
            .show(move |no| {
                let _ = tx.send(!no);
            });
        tauri::async_runtime::spawn_blocking(move || rx.recv().unwrap_or(false))
            .await
            .unwrap_or(false)
    }

    /// File ▸ Open (O-23): multi-select, no type filter. `done` gets the chosen paths (none when
    /// cancelled).
    pub fn pick_files<R: Runtime>(
        app: &AppHandle<R>,
        title: &str,
        done: impl FnOnce(Vec<PathBuf>) + Send + 'static,
    ) {
        let mut dlg = app.dialog().file().set_title(title);
        // TLE sets no start folder (the current folder); in an AppImage that is the user's
        // original folder, never the mount (tle-ry9.49).
        if let Some(d) = crate::platform::dialog_start_dir() {
            dlg = dlg.set_directory(d);
        }
        dlg.pick_files(move |picked| {
            done(
                picked
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(path_of)
                    .collect(),
            );
        });
    }

    /// Session ▸ Open (N-06): the Desktop, with both session filters.
    pub fn pick_session<R: Runtime>(
        app: &AppHandle<R>,
        title: &str,
        done: impl FnOnce(Option<PathBuf>) + Send + 'static,
    ) {
        let mut dlg = app.dialog().file().set_title(title);
        // TLE's Open panel has the "project files" filter only.
        let (name, exts) = SESSION_FILTERS[0];
        dlg = dlg.add_filter(name, exts);
        if let Some(d) = desktop_dir() {
            dlg = dlg.set_directory(d);
        }
        dlg.pick_file(move |picked| done(picked.and_then(path_of)));
    }

    /// Session ▸ Save with no session open (N-06): the Desktop, with both session filters.
    pub async fn save_session_file<R: Runtime>(
        app: &AppHandle<R>,
        title: &str,
        name: String,
    ) -> Option<PathBuf> {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut dlg = app.dialog().file().set_title(title);
        // ... and its Save panel the "session files" filter only.
        let (label, exts) = SESSION_FILTERS[1];
        dlg = dlg.add_filter(label, exts);
        if let Some(d) = desktop_dir() {
            dlg = dlg.set_directory(d);
        }
        dlg.set_file_name(name).save_file(move |p| {
            let _ = tx.send(p);
        });
        tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten())
            .await
            .ok()
            .flatten()
            .and_then(path_of)
    }

    /// A save panel; `None` when cancelled.
    pub async fn save_file<R: Runtime>(
        app: &AppHandle<R>,
        title: &str,
        dir: Option<PathBuf>,
        name: String,
        filter: (&str, &[&str]),
    ) -> Option<PathBuf> {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut dlg = app
            .dialog()
            .file()
            .set_title(title)
            .add_filter(filter.0, filter.1);
        if let Some(d) = dir {
            dlg = dlg.set_directory(d);
        }
        dlg.set_file_name(name).save_file(move |p| {
            let _ = tx.send(p);
        });
        tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten())
            .await
            .ok()
            .flatten()
            .and_then(path_of)
    }
}

/// The test build: records and answers, shows nothing.
#[cfg(feature = "e2e")]
mod fake {
    use super::*;
    use tauri::Manager;

    fn run<R: Runtime, T>(
        app: &AppHandle<R>,
        kind: &str,
        title: &str,
        text: &str,
        answer: impl FnOnce(&record::Canned) -> T,
    ) -> T {
        match app.try_state::<std::sync::Arc<crate::state::Shared>>() {
            Some(sh) => {
                sh.record_dialog(kind, title, text);
                answer(&sh.canned())
            }
            None => {
                eprintln!("[e2e dialog] {kind}: {title}: {text}");
                answer(&record::Canned::default())
            }
        }
    }

    pub fn alert<R: Runtime>(app: &AppHandle<R>, _level: Level, title: &str, text: &str) {
        run(app, "alert", title, text, |_| ());
    }

    pub fn fatal<R: Runtime>(app: &AppHandle<R>, text: &str) -> ! {
        run(app, "alert", "TimelineReviewer", text, |_| ());
        crate::platform::finish_run();
        std::process::exit(1)
    }

    pub async fn confirm<R: Runtime>(app: &AppHandle<R>, title: &str, text: &str) -> bool {
        run(app, "confirm", title, text, |c| c.confirm.unwrap_or(true))
    }

    /// The exit prompts: Yes/No with No the default in the real build. A test answers the save
    /// prompt from `exit_save` and the other from `confirm`; both default to Yes.
    pub async fn confirm_default_no<R: Runtime>(
        app: &AppHandle<R>,
        title: &str,
        text: &str,
    ) -> bool {
        run(app, "confirm", title, text, |c| {
            if text == super::SAVE_SESSION_PROMPT {
                c.exit_save.or(c.confirm).unwrap_or(true)
            } else {
                c.confirm.unwrap_or(true)
            }
        })
    }

    pub fn pick_files<R: Runtime>(
        app: &AppHandle<R>,
        title: &str,
        done: impl FnOnce(Vec<PathBuf>) + Send + 'static,
    ) {
        done(run(app, "pick_files", title, "", |c| {
            c.pick_files.iter().map(PathBuf::from).collect()
        }));
    }

    pub fn pick_session<R: Runtime>(
        app: &AppHandle<R>,
        title: &str,
        done: impl FnOnce(Option<PathBuf>) + Send + 'static,
    ) {
        done(run(app, "pick_file", title, "", |c| {
            c.pick_file.as_ref().map(PathBuf::from)
        }));
    }

    pub async fn save_session_file<R: Runtime>(
        app: &AppHandle<R>,
        title: &str,
        name: String,
    ) -> Option<PathBuf> {
        run(app, "save_file", title, &name, |c| {
            c.save_file.as_ref().map(PathBuf::from)
        })
    }

    pub async fn save_file<R: Runtime>(
        app: &AppHandle<R>,
        title: &str,
        _dir: Option<PathBuf>,
        name: String,
        _filter: (&str, &[&str]),
    ) -> Option<PathBuf> {
        run(app, "save_file", title, &name, |c| {
            c.save_file.as_ref().map(PathBuf::from)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> PathBuf {
        PathBuf::from("/home/ann")
    }

    /// AC-6.9: the user-dirs.dirs parser.
    #[test]
    fn xdg_desktop_dir_is_parsed_from_user_dirs() {
        let file = "# comment\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_DESKTOP_DIR=\"$HOME/Schreibtisch\"\n";
        assert_eq!(
            parse_xdg_desktop_dir(file.as_bytes(), &home()),
            Some(PathBuf::from("/home/ann/Schreibtisch"))
        );
        // Absolute value, spacing, single quotes, and the last line winning.
        assert_eq!(
            parse_xdg_desktop_dir(b"XDG_DESKTOP_DIR = '/mnt/d/Desk'\n", &home()),
            Some(PathBuf::from("/mnt/d/Desk"))
        );
        assert_eq!(
            parse_xdg_desktop_dir(
                b"XDG_DESKTOP_DIR=\"$HOME/A\"\nXDG_DESKTOP_DIR=\"$HOME/B\"\n",
                &home()
            ),
            Some(PathBuf::from("/home/ann/B"))
        );
        // A trailing comment after the closing quote and CRLF line ends.
        assert_eq!(
            parse_xdg_desktop_dir(b"XDG_DESKTOP_DIR=\"$HOME/Desk\" # d\r\n", &home()),
            Some(PathBuf::from("/home/ann/Desk"))
        );
    }

    #[test]
    fn xdg_desktop_dir_rejects_unusable_values() {
        for bad in [
            "",
            "# XDG_DESKTOP_DIR=\"$HOME/Desktop\"\n",
            "XDG_DESKTOP_DIRX=\"$HOME/Desktop\"\n",
            "XDG_DESKTOP_DIR=\n",
            "XDG_DESKTOP_DIR=\"\"\n",
            "XDG_DESKTOP_DIR=\"Desktop\"\n",
            "XDG_DESKTOP_DIR=\"$HOMEX/Desktop\"\n",
            "XDG_DESKTOP_DIR=\"$HOME\"\n",
            "XDG_DESKTOP_DIR=\"$HOME/\"\n",
            "XDG_DESKTOP_DIR=$HOME/Desktop\n",
            "XDG_DESKTOP_DIR=\"$HOME/Desktop\n",
        ] {
            assert_eq!(
                parse_xdg_desktop_dir(bad.as_bytes(), &home()),
                None,
                "{bad:?}"
            );
        }
    }

    /// F2: backslash escapes decode, and an invalid line never clears an earlier valid one.
    #[test]
    fn xdg_desktop_dir_decodes_escapes_and_skips_invalid_lines() {
        let p = |s: &str| parse_xdg_desktop_dir(s.as_bytes(), &home());
        assert_eq!(
            p("XDG_DESKTOP_DIR=\"/mnt/a\\\"b\\$c\\\\d\"\n"),
            Some(PathBuf::from("/mnt/a\"b$c\\d"))
        );
        assert_eq!(
            p("XDG_DESKTOP_DIR=\"$HOME/My \\$Desk\"\n"),
            Some(PathBuf::from("/home/ann/My $Desk"))
        );
        // An escaped `$HOME` is literal text, so the value is relative and unusable.
        assert_eq!(p("XDG_DESKTOP_DIR=\"\\$HOME/Desk\"\n"), None);
        // An escaped quote does not close the value.
        assert_eq!(p("XDG_DESKTOP_DIR=\"/mnt/a\\\"\n"), None);
        for bad in [
            "XDG_DESKTOP_DIR=\"\"\n",
            "XDG_DESKTOP_DIR=\"relative\"\n",
            "XDG_DESKTOP_DIR=\"$HOME\"\n",
            "XDG_DESKTOP_DIR=\"/unterminated\n",
            "XDG_DESKTOP_DIR=\"$HOMEX/a\"\n",
        ] {
            let file = format!("XDG_DESKTOP_DIR=\"$HOME/Good\"\n{bad}");
            assert_eq!(p(&file), Some(PathBuf::from("/home/ann/Good")), "{bad:?}");
        }
    }

    /// F3: bytes that are not UTF-8 matter only on the desktop line itself.
    #[test]
    fn xdg_desktop_dir_survives_non_utf8_elsewhere() {
        let mut file = b"XDG_MUSIC_DIR=\"$HOME/M\xff\xfe\"\n".to_vec();
        file.extend_from_slice(b"XDG_DESKTOP_DIR=\"$HOME/Desk\"\n");
        file.extend_from_slice(b"# \xc3\x28 trailing\n");
        assert_eq!(
            parse_xdg_desktop_dir(&file, &home()),
            Some(PathBuf::from("/home/ann/Desk"))
        );
        // A non-UTF-8 desktop value alone gives None, so the caller uses $HOME.
        let bad = b"XDG_DESKTOP_DIR=\"$HOME/D\xff\"\n";
        assert_eq!(parse_xdg_desktop_dir(bad, &home()), None);
        assert_eq!(resolve_linux_desktop(Some(bad), &home(), |_| true), home());
        // ... and does not clear an earlier valid line.
        let mut both = b"XDG_DESKTOP_DIR=\"$HOME/Good\"\n".to_vec();
        both.extend_from_slice(bad);
        assert_eq!(
            parse_xdg_desktop_dir(&both, &home()),
            Some(PathBuf::from("/home/ann/Good"))
        );
    }

    /// Both `fatal` bodies run the platform cleanup before exiting (read-only mode left the run
    /// folder behind). `fatal` exits the process, so the source is checked.
    #[test]
    fn fatal_runs_platform_cleanup_before_exit() {
        let src = include_str!("dialogs.rs");
        // The needles are built so this test does not match itself.
        let def = ["pub fn fatal", "<R: Runtime>"].concat();
        let exit = ["std::process::", "exit(1)"].concat();
        let cleanup = ["crate::platform::", "finish_run();"].concat();
        let body = src.split(def.as_str()).skip(1);
        let mut n = 0;
        for b in body {
            let end = b.find(exit.as_str()).expect("fatal exits");
            assert!(
                b[..end].contains(cleanup.as_str()),
                "fatal must call finish_run first"
            );
            n += 1;
        }
        assert_eq!(n, 2, "the real and e2e builds each define fatal");
    }

    #[test]
    fn linux_desktop_falls_back_to_home_when_unset_or_missing() {
        let file = Some(b"XDG_DESKTOP_DIR=\"$HOME/Desktop\"\n".as_slice());
        let there = |p: &Path| p == Path::new("/home/ann/Desktop");
        assert_eq!(
            resolve_linux_desktop(file, &home(), there),
            PathBuf::from("/home/ann/Desktop")
        );
        // The folder is gone, the file is unreadable, or the file names no desktop.
        assert_eq!(resolve_linux_desktop(file, &home(), |_| false), home());
        assert_eq!(resolve_linux_desktop(None, &home(), there), home());
        assert_eq!(
            resolve_linux_desktop(Some(b"x=1\n"), &home(), there),
            home()
        );
    }

    #[test]
    fn macos_desktop_stays_home_slash_desktop() {
        if cfg!(target_os = "macos") {
            let d = desktop_dir().expect("HOME is set");
            assert!(d.ends_with("Desktop"));
        }
    }

    /// A-09: TLE's exit prompts, word for word, and the rule for when the save prompt appears.
    #[test]
    fn exit_prompts_use_tles_wording_and_the_save_prompt_needs_an_open_changed_session() {
        assert_eq!(super::EXIT_TITLE, "Please confirm");
        assert_eq!(super::EXIT_PROMPT, "Are you sure you want to exit?");
        assert_eq!(super::SAVE_SESSION_PROMPT, "Save session before exiting?");
        use crate::commands::session_prompt_needed as need;
        assert!(need(true, true));
        assert!(!need(true, false), "no session file open");
        assert!(!need(false, true), "session unchanged");
        assert!(!need(false, false));
    }

    /// The dialog plugin's entry point is called only here. Anything else would pop a real
    /// modal in a test build and escape the record.
    #[test]
    fn only_this_module_calls_the_dialog_plugin() {
        // Every .rs file under src, platform/ and any later folder included.
        fn sources(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    sources(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let needle = [".dialog", "()"].concat();
        let mut all = Vec::new();
        sources(&src, &mut all);
        assert!(
            all.iter().any(|p| p.ends_with("platform/mod.rs")),
            "the scan must reach src/platform"
        );
        let mut found = Vec::new();
        for p in all {
            if !p.ends_with("dialogs.rs") && std::fs::read_to_string(&p).unwrap().contains(&needle)
            {
                found.push(p.display().to_string());
            }
        }
        assert!(
            found.is_empty(),
            "{found:?} call the dialog plugin directly"
        );
    }
}
