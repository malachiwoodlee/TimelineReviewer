//! Help and View windows that need Rust: the Quick help window, the Plugins list, and the license
//! notices the About box shows. The notice commands take only a name from their own listing, never
//! a path from the page.

use serde::Serialize;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

use crate::platform::OwnWebContext;

/// Label prefix of the Quick Help windows; each gets a number (TLE opens a new form per click).
pub const QUICK_HELP_PREFIX: &str = "quick-help-";
/// TLE's form: fixed size, no minimize or maximize box.
const QUICK_HELP_SIZE: (f64, f64) = (664.0, 614.0);
/// The form's title (the menu item reads "Quick help").
pub const QUICK_HELP_TITLE: &str = "Quick Help";

static QUICK_HELP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Opens a new Quick Help window. It closes with ⌘W and leaves the app running.
pub fn show_quick_help<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let n = QUICK_HELP_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let theme = crate::menu::saved_theme(app);
    #[cfg(feature = "e2e")]
    if let Some(sh) = app.try_state::<std::sync::Arc<crate::state::Shared>>() {
        // The text names the theme the window is created with.
        sh.record_dialog("window", QUICK_HELP_TITLE, &format!("theme={theme:?}"));
    }
    let label = format!("{QUICK_HELP_PREFIX}{n}");
    let w = WebviewWindowBuilder::new(
        app,
        &label,
        WebviewUrl::App("index.html?window=quickhelp".into()),
    )
    .title(QUICK_HELP_TITLE)
    .inner_size(QUICK_HELP_SIZE.0, QUICK_HELP_SIZE.1)
    .resizable(false)
    .minimizable(false)
    .maximizable(false)
    .theme(theme)
    .center()
    // Dropped files open in the main window only.
    .disable_drag_drop_handler()
    .incognito(crate::platform::INCOGNITO)
    .own_web_context(app, &label)
    .visible(false)
    .build()?;
    crate::aux_windows::no_menu(&w)?;
    if cfg!(not(feature = "e2e")) {
        w.show()?;
    }
    Ok(())
}

/// The one page About links to. The command takes no address from the page.
pub const TOOLS_PAGE: &str = "https://ericzimmerman.github.io/";

/// Opens the tools page in the default browser (the user's click; the app itself makes no request).
/// The browser is started without the AppImage's GTK environment.
#[tauri::command]
pub async fn open_tools_page(
    #[allow(unused_variables)] shared: tauri::State<'_, std::sync::Arc<crate::state::Shared>>,
) -> Result<(), String> {
    #[cfg(feature = "e2e")]
    {
        shared.record_dialog("link", "Open link", TOOLS_PAGE);
        Ok(())
    }
    #[cfg(not(feature = "e2e"))]
    {
        // No opener plugin in the app: macOS has `open`, Linux has `xdg-open` (on the PATH).
        let opener = if cfg!(target_os = "linux") {
            "xdg-open"
        } else {
            "/usr/bin/open"
        };
        let mut cmd = std::process::Command::new(opener);
        cmd.arg(TOOLS_PAGE);
        if cfg!(target_os = "linux") {
            appimage_child_env(
                |k| std::env::var(k).ok(),
                |p| {
                    std::fs::canonicalize(p)
                        .ok()
                        .map(|r| r.to_string_lossy().into_owned())
                },
                |p| std::path::Path::new(p).is_dir(),
                &crate::platform::startup_originals(),
            )
            .apply(&mut cmd);
        }
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        // Reap it when it exits, so a click leaves no zombie. The thread owns the child; nothing
        // waits on the thread.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

/// Keeping the AppImage environment out of a spawned browser. An e2e build never spawns one.
#[cfg_attr(feature = "e2e", allow(dead_code))]
mod appimage_env {
    /// Variables the AppImage's GTK hook (Tauri's linuxdeploy-plugin-gtk.sh) and AppRun set, with
    /// paths inside the mounted image or flags that only suit the bundled runtime. A browser that
    /// `xdg-open` starts would load the mount's GTK, GIO and Python, then break when the app exits
    /// and the mount goes away. `APPIMAGE`, `APPDIR`, `ARGV0` and `OWD` name the image itself.
    const REMOVED: [&str; 16] = [
        "GTK_PATH",
        "GTK_EXE_PREFIX",
        "GTK_DATA_PREFIX",
        "GTK_IM_MODULE_FILE",
        "GTK_THEME",
        "GIO_MODULE_DIR",
        "GSETTINGS_SCHEMA_DIR",
        "GI_TYPELIB_PATH",
        "GDK_PIXBUF_MODULE_FILE",
        "PYTHONHOME",
        "PYTHONDONTWRITEBYTECODE",
        "APPIMAGE",
        "APPDIR",
        "ARGV0",
        "OWD",
        // AppRun's `cd $APPDIR/usr` left PWD naming a folder that goes with the mount.
        "PWD",
    ];

    /// Search-path variables the hook or AppRun prefix with `$APPDIR` entries; only those entries go.
    const PRUNED: [&str; 8] = [
        "PATH",
        "LD_LIBRARY_PATH",
        "XDG_DATA_DIRS",
        "PYTHONPATH",
        "PERLLIB",
        "QT_PLUGIN_PATH",
        "GST_PLUGIN_SYSTEM_PATH",
        "GST_PLUGIN_SYSTEM_PATH_1_0",
    ];

    /// What to change in a child's environment so it does not see the AppImage's.
    #[derive(Debug, Default, PartialEq, Eq)]
    pub(super) struct ChildEnv {
        pub(super) remove: Vec<String>,
        pub(super) set: Vec<(String, String)>,
        /// The folder to start the child in (`None`: inherit).
        pub(super) cwd: Option<String>,
    }

    impl ChildEnv {
        pub(super) fn apply(&self, cmd: &mut std::process::Command) {
            for k in &self.remove {
                cmd.env_remove(k);
            }
            for (k, v) in &self.set {
                cmd.env(k, v);
            }
            if let Some(c) = &self.cwd {
                cmd.current_dir(c);
            }
        }
    }

    /// `path` with runs of `/` collapsed and trailing `/` dropped (`/tmp//AppDir/` is `/tmp/AppDir`).
    fn tidy(path: &str) -> String {
        let mut out = String::with_capacity(path.len());
        for c in path.chars() {
            if !(c == '/' && out.ends_with('/')) {
                out.push(c);
            }
        }
        while out.len() > 1 && out.ends_with('/') {
            out.pop();
        }
        out
    }

    /// `list` (a colon-separated path list) without empty entries and without any root or anything
    /// below one. `None` when nothing is left, or only `/usr/share` is for `XDG_DATA_DIRS` (the hook
    /// adds that entry itself, and an unset variable already means `/usr/local/share:/usr/share`).
    fn without_roots(var: &str, list: &str, roots: &[String]) -> Option<String> {
        let below = |e: &str| {
            let e = tidy(e);
            roots.iter().any(|r| {
                e == *r
                    || e.strip_prefix(r.as_str())
                        .is_some_and(|x| x.starts_with('/'))
            })
        };
        let kept: Vec<&str> = list
            .split(':')
            .filter(|e| !e.is_empty() && !below(e))
            .collect();
        let joined = kept.join(":");
        (!joined.is_empty() && !(var == "XDG_DATA_DIRS" && joined == "/usr/share"))
            .then_some(joined)
    }

    /// Where a child of the AppImage starts: `$HOME` when it is an absolute folder, else `/`.
    /// AppRun starts the app in `$APPDIR/usr`, which goes when the app exits and the mount does.
    fn child_cwd(get: &impl Fn(&str) -> Option<String>, is_dir: &impl Fn(&str) -> bool) -> String {
        get("HOME")
            .filter(|h| h.starts_with('/') && is_dir(h))
            .unwrap_or_else(|| "/".to_owned())
    }

    /// The environment change for a child started from inside an AppImage: none unless `APPIMAGE`
    /// is set. `get` reads a variable (the process environment in the app, a map in tests);
    /// `real` resolves a path (AppRun builds some entries from its own real path, so an aliased
    /// `APPDIR` has two spellings); `startup` holds the variables `early_startup` redirected, each
    /// with the value it had before (`None`: it was unset), so the child gets the host's again.
    /// `is_dir` tells whether a path is a folder. The platform check belongs to the caller, so a
    /// Mac test covers this.
    pub(super) fn appimage_child_env(
        get: impl Fn(&str) -> Option<String>,
        real: impl Fn(&str) -> Option<String>,
        is_dir: impl Fn(&str) -> bool,
        startup: &[(&str, Option<String>)],
    ) -> ChildEnv {
        let mut out = ChildEnv::default();
        if get("APPIMAGE").is_none_or(|v| v.is_empty()) {
            return out;
        }
        out.remove.extend(REMOVED.iter().map(|s| (*s).to_owned()));
        out.cwd = Some(child_cwd(&get, &is_dir));
        // Without APPDIR the entries cannot be told apart; PATH or LD_LIBRARY_PATH may be the user's.
        let mut roots = Vec::new();
        if let Some(d) = get("APPDIR").filter(|d| !d.is_empty()) {
            roots.push(tidy(&d));
            if let Some(r) = real(&d) {
                roots.push(tidy(&r));
            }
            roots.dedup();
        }
        if !roots.is_empty() {
            for var in PRUNED {
                let Some(list) = get(var) else { continue };
                match without_roots(var, &list, &roots) {
                    Some(rest) if rest != list => out.set.push((var.to_owned(), rest)),
                    Some(_) => {}
                    None => out.remove.push(var.to_owned()),
                }
            }
        }
        for (k, v) in startup {
            out.set.retain(|(s, _)| s != k);
            out.remove.retain(|r| r != k);
            match v {
                Some(v) => out.set.push(((*k).to_owned(), v.clone())),
                None => out.remove.push((*k).to_owned()),
            }
        }
        out
    }
}
#[cfg(not(feature = "e2e"))]
use appimage_env::appimage_child_env;

/// One row of View ▸ Plugins: what TLE shows when a plugin is selected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginRow {
    /// The type's short name (the id after its last dot).
    pub name: String,
    pub author: String,
    pub guid: String,
    pub description: String,
}

pub fn plugin_rows() -> Vec<PluginRow> {
    timeline_reviewer_filetypes::FILE_TYPES
        .iter()
        .map(|t| PluginRow {
            name: t.id.0.rsplit('.').next().unwrap_or(t.id.0).to_owned(),
            author: t.author.to_owned(),
            guid: t.guid.to_owned(),
            description: t.description.to_owned(),
        })
        .collect()
}

#[tauri::command]
pub async fn plugins_info() -> Vec<PluginRow> {
    plugin_rows()
}

/// A license file the About box can show: its listed name and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Notice {
    name: String,
    path: PathBuf,
}

/// Every file under `dir`, as `prefix` plus the path below `dir`, sorted.
fn walk(dir: &Path, prefix: &str, out: &mut Vec<Notice>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = format!("{prefix}{}", e.file_name().to_string_lossy());
        let p = e.path();
        if p.is_dir() {
            walk(&p, &format!("{name}/"), out);
        } else if p.is_file() {
            out.push(Notice { name, path: p });
        }
    }
}

/// The notices in an app bundle's `Licenses` folder or, in a source-tree run, at the repository
/// root. Both lists name the same files. (The copy of the plugin license beside the layouts
/// repeats `third-party/LICENSE-TLEFilePlugins.txt`, so it is not listed twice.)
fn collect_notices(resource_dir: Option<&Path>, source_root: &Path) -> Vec<Notice> {
    let mut out = Vec::new();
    let bundled = resource_dir
        .map(|r| r.join("Licenses"))
        .filter(|d| d.is_dir());
    if let Some(lic) = bundled {
        for f in ["LICENSE", "THIRD-PARTY-NOTICES.md"] {
            let p = lic.join(f);
            if p.is_file() {
                out.push(Notice {
                    name: f.to_owned(),
                    path: p,
                });
            }
        }
        walk(&lic.join("third-party"), "third-party/", &mut out);
        return out;
    }
    for f in ["LICENSE", "THIRD-PARTY-NOTICES.md"] {
        let p = source_root.join(f);
        if p.is_file() {
            out.push(Notice {
                name: f.to_owned(),
                path: p,
            });
        }
    }
    walk(&source_root.join("licenses"), "third-party/", &mut out);
    out
}

fn notices<R: Runtime>(app: &AppHandle<R>) -> Vec<Notice> {
    let res = app.path().resource_dir().ok();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    collect_notices(res.as_deref(), &root)
}

/// The text of the notice called `name`, when `list` has it.
fn read_listed(list: &[Notice], name: &str) -> Result<String, String> {
    let n = list
        .iter()
        .find(|n| n.name == name)
        .ok_or_else(|| format!("No such notice: {name}"))?;
    std::fs::read_to_string(&n.path).map_err(|e| format!("Could not read {name}: {e}"))
}

/// The names of the notices About lists, in display order.
#[tauri::command]
pub async fn notice_list(app: AppHandle) -> Vec<String> {
    notices(&app).into_iter().map(|n| n.name).collect()
}

#[tauri::command]
pub async fn notice_read(app: AppHandle, name: String) -> Result<String, String> {
    read_listed(&notices(&app), &name)
}

#[cfg(test)]
mod tests {
    use super::appimage_env::{ChildEnv, appimage_child_env};
    use super::*;

    type Getter = Box<dyn Fn(&str) -> Option<String>>;

    fn env_of(pairs: &[(&str, &str)]) -> Getter {
        let m: std::collections::HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Box::new(move |k| m.get(k).cloned())
    }

    /// No path resolves: `APPDIR` has one spelling.
    fn no_real(_: &str) -> Option<String> {
        None
    }

    /// The environment an AppImage run hands the app: AppRun's variables (read from the AppRun
    /// shipped with Tauri's bundler and run in a scratch AppDir; it builds `LD_LIBRARY_PATH` and
    /// `XDG_DATA_DIRS` from its own real path), the GTK hook's, then what `early_startup` set.
    /// `/tmp//.mount_x/` is the aliased `APPDIR`; `/tmp/.mount_x` its real path.
    const APPRUN_ENV: [(&str, &str); 24] = [
        ("APPIMAGE", "/home/u/TLR.AppImage"),
        ("APPDIR", "/tmp//.mount_x/"),
        ("ARGV0", "TLR.AppImage"),
        ("OWD", "/home/u"),
        (
            "PATH",
            "/tmp//.mount_x/usr/bin:/tmp//.mount_x/usr/sbin:/usr/local/bin:/usr/bin",
        ),
        (
            "LD_LIBRARY_PATH",
            "/tmp/.mount_x/usr/lib:/tmp/.mount_x/usr/lib64:/opt/mine/lib",
        ),
        ("PYTHONHOME", "/tmp//.mount_x/usr/"),
        (
            "PYTHONPATH",
            "/tmp//.mount_x/usr/share/pyshared/:/home/u/py",
        ),
        ("PYTHONDONTWRITEBYTECODE", "1"),
        ("PERLLIB", "/tmp//.mount_x/usr/share/perl5/"),
        ("QT_PLUGIN_PATH", "/tmp//.mount_x/usr/lib/qt4/plugins/"),
        ("GST_PLUGIN_SYSTEM_PATH", "/tmp//.mount_x/usr/lib/gstreamer"),
        (
            "GST_PLUGIN_SYSTEM_PATH_1_0",
            "/tmp//.mount_x/usr/lib/gstreamer-1.0",
        ),
        (
            "XDG_DATA_DIRS",
            "/tmp/.mount_x/usr/share:/tmp//.mount_x/usr/share/:/usr/share:/home/u/.local/share",
        ),
        ("GTK_PATH", "/tmp//.mount_x/usr/lib/gtk-3.0"),
        ("GTK_EXE_PREFIX", "/tmp//.mount_x/usr"),
        ("GTK_DATA_PREFIX", "/tmp//.mount_x"),
        (
            "GTK_IM_MODULE_FILE",
            "/tmp//.mount_x/usr/lib/gtk-3.0/3.0.0/immodules.cache",
        ),
        ("GTK_THEME", "Adwaita:light"),
        ("GIO_MODULE_DIR", "/tmp//.mount_x/usr/lib/gio/modules"),
        (
            "GSETTINGS_SCHEMA_DIR",
            "/tmp//.mount_x/usr/share/glib-2.0/schemas",
        ),
        ("GI_TYPELIB_PATH", "/tmp//.mount_x/usr/lib/girepository-1.0"),
        ("XDG_CACHE_HOME", "/run/user/1000/TLR/cache"),
        ("GSETTINGS_BACKEND", "memory"),
    ];

    fn any_dir(_: &str) -> bool {
        true
    }

    fn real_of_mount(p: &str) -> Option<String> {
        (p == "/tmp//.mount_x/").then(|| "/tmp/.mount_x".to_owned())
    }

    fn set_of<'a>(e: &'a ChildEnv, k: &str) -> Option<&'a str> {
        e.set.iter().find(|(s, _)| s == k).map(|(_, v)| v.as_str())
    }

    #[test]
    fn outside_an_appimage_the_child_env_is_untouched() {
        let e = appimage_child_env(
            env_of(&[
                ("GTK_PATH", "/usr/lib/gtk-3.0"),
                ("XDG_DATA_DIRS", "/usr/share"),
            ]),
            no_real,
            any_dir,
            &[("XDG_CACHE_HOME", None)],
        );
        assert_eq!(e, ChildEnv::default());
        let e = appimage_child_env(
            env_of(&[("APPIMAGE", ""), ("GTK_THEME", "x")]),
            no_real,
            any_dir,
            &[],
        );
        assert_eq!(e, ChildEnv::default());
    }

    #[test]
    fn an_appimage_child_loses_the_hook_and_apprun_variables() {
        let e = appimage_child_env(env_of(&APPRUN_ENV), real_of_mount, any_dir, &[]);
        for v in [
            "GTK_PATH",
            "GTK_EXE_PREFIX",
            "GTK_DATA_PREFIX",
            "GTK_IM_MODULE_FILE",
            "GTK_THEME",
            "GIO_MODULE_DIR",
            "GSETTINGS_SCHEMA_DIR",
            "GI_TYPELIB_PATH",
            "GDK_PIXBUF_MODULE_FILE",
            "PYTHONHOME",
            "PYTHONDONTWRITEBYTECODE",
            "APPIMAGE",
            "APPDIR",
            "ARGV0",
            "OWD",
        ] {
            assert!(e.remove.iter().any(|r| r == v), "{v} is not removed");
        }
    }

    #[test]
    fn only_the_appdir_entries_leave_the_search_paths_under_either_spelling() {
        let e = appimage_child_env(env_of(&APPRUN_ENV), real_of_mount, any_dir, &[]);
        assert_eq!(set_of(&e, "PATH"), Some("/usr/local/bin:/usr/bin"), "{e:?}");
        // AppRun wrote these from the real path; APPDIR is the aliased spelling.
        assert_eq!(set_of(&e, "LD_LIBRARY_PATH"), Some("/opt/mine/lib"));
        assert_eq!(
            set_of(&e, "XDG_DATA_DIRS"),
            Some("/usr/share:/home/u/.local/share")
        );
        assert_eq!(set_of(&e, "PYTHONPATH"), Some("/home/u/py"));
        // Nothing but the mount: the variable goes.
        for v in [
            "PERLLIB",
            "QT_PLUGIN_PATH",
            "GST_PLUGIN_SYSTEM_PATH",
            "GST_PLUGIN_SYSTEM_PATH_1_0",
        ] {
            assert!(e.remove.iter().any(|r| r == v), "{v} stays");
        }
    }

    #[test]
    fn a_directory_that_only_shares_the_appdir_prefix_stays() {
        let e = appimage_child_env(
            env_of(&[
                ("APPIMAGE", "/h/TLR.AppImage"),
                ("APPDIR", "/tmp/.mount_x"),
                (
                    "LD_LIBRARY_PATH",
                    "/tmp/.mount_x/usr/lib:/tmp/.mount_xy/lib",
                ),
            ]),
            no_real,
            any_dir,
            &[],
        );
        assert_eq!(set_of(&e, "LD_LIBRARY_PATH"), Some("/tmp/.mount_xy/lib"));
    }

    #[test]
    fn the_startup_redirect_is_undone_for_the_child() {
        let e = appimage_child_env(
            env_of(&APPRUN_ENV),
            real_of_mount,
            any_dir,
            &[
                ("XDG_CACHE_HOME", Some("/home/u/.cache".to_owned())),
                ("XDG_DATA_HOME", None),
                ("GSETTINGS_BACKEND", None),
            ],
        );
        assert_eq!(set_of(&e, "XDG_CACHE_HOME"), Some("/home/u/.cache"));
        assert!(e.remove.iter().any(|r| r == "XDG_DATA_HOME"));
        assert!(e.remove.iter().any(|r| r == "GSETTINGS_BACKEND"));
        assert_eq!(set_of(&e, "XDG_DATA_HOME"), None);
    }

    #[test]
    fn a_path_the_hook_alone_filled_is_removed() {
        // Hook over an unset XDG_DATA_DIRS: "<appdir>/usr/share:/usr/share:" (trailing empty).
        let e = appimage_child_env(
            env_of(&[
                ("APPIMAGE", "/h/TLR.AppImage"),
                ("APPDIR", "/tmp/.mount_x"),
                ("XDG_DATA_DIRS", "/tmp/.mount_x/usr/share:/usr/share:"),
                ("LD_LIBRARY_PATH", "/tmp/.mount_x/usr/lib"),
            ]),
            no_real,
            any_dir,
            &[],
        );
        assert!(e.remove.iter().any(|r| r == "XDG_DATA_DIRS"));
        assert!(e.remove.iter().any(|r| r == "LD_LIBRARY_PATH"));
        assert!(e.set.is_empty());
    }

    #[test]
    fn without_an_appdir_the_search_paths_stay() {
        let e = appimage_child_env(
            env_of(&[
                ("APPIMAGE", "/h/TLR.AppImage"),
                ("XDG_DATA_DIRS", "/x/usr/share:/usr/share"),
                ("LD_LIBRARY_PATH", "/opt/mine"),
            ]),
            no_real,
            any_dir,
            &[],
        );
        assert!(
            !e.remove
                .iter()
                .any(|r| r == "XDG_DATA_DIRS" || r == "LD_LIBRARY_PATH")
        );
        assert!(e.set.is_empty());
        assert!(e.remove.iter().any(|r| r == "GTK_PATH"));
    }

    #[test]
    fn the_env_change_reaches_the_command() {
        let mut cmd = std::process::Command::new("xdg-open");
        ChildEnv {
            remove: vec!["GTK_PATH".to_owned()],
            set: vec![("XDG_DATA_DIRS".to_owned(), "/usr/share".to_owned())],
            cwd: Some("/".to_owned()),
        }
        .apply(&mut cmd);
        let envs: Vec<_> = cmd.get_envs().collect();
        assert!(envs.contains(&(std::ffi::OsStr::new("GTK_PATH"), None)));
        assert!(envs.contains(&(
            std::ffi::OsStr::new("XDG_DATA_DIRS"),
            Some(std::ffi::OsStr::new("/usr/share"))
        )));
        assert_eq!(cmd.get_current_dir(), Some(std::path::Path::new("/")));
    }

    #[test]
    fn the_child_starts_in_home_or_root_and_loses_pwd() {
        let appimage = [
            ("APPIMAGE", "/h/TLR.AppImage"),
            ("PWD", "/tmp/.mount_x/usr"),
        ];
        let cwd = |extra: &[(&str, &str)], dir_ok: bool| {
            let all: Vec<(&str, &str)> = appimage.iter().chain(extra).copied().collect();
            let e = appimage_child_env(env_of(&all), no_real, move |_| dir_ok, &[]);
            assert!(e.remove.iter().any(|r| r == "PWD"), "PWD stays");
            e.cwd
        };
        assert_eq!(
            cwd(&[("HOME", "/home/u")], true).as_deref(),
            Some("/home/u")
        );
        // Unset, relative, or not a folder: the root.
        assert_eq!(cwd(&[], true).as_deref(), Some("/"));
        assert_eq!(cwd(&[("HOME", "home/u")], true).as_deref(), Some("/"));
        assert_eq!(cwd(&[("HOME", "/home/u")], false).as_deref(), Some("/"));
        // Outside an AppImage nothing changes.
        let e = appimage_child_env(env_of(&[("HOME", "/home/u")]), no_real, any_dir, &[]);
        assert_eq!(e.cwd, None);
        assert_eq!(e, ChildEnv::default());
    }

    fn tree(tag: &str) -> PathBuf {
        let t = std::env::temp_dir().join(format!("tle-notices-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        t
    }

    #[test]
    fn plugin_rows_cover_every_file_type() {
        let rows = plugin_rows();
        assert_eq!(rows.len(), timeline_reviewer_filetypes::FILE_TYPES.len());
        let a = rows
            .iter()
            .find(|r| r.name == "Activity")
            .expect("Activity row");
        assert_eq!(a.guid, "1f676ce9-54c8-46e4-bf5c-d36c972342d5");
        assert_eq!(a.author, "Eric Zimmerman");
        assert_eq!(a.description, "CSV generated from WxTCmd for Activity");
    }

    #[test]
    fn bundled_notices_list_every_license_and_reject_other_names() {
        let t = tree("bundle");
        let lic = t.join("Licenses");
        std::fs::create_dir_all(lic.join("third-party/duckdb")).unwrap();
        std::fs::create_dir_all(t.join("Layouts")).unwrap();
        std::fs::write(lic.join("LICENSE"), "mit").unwrap();
        std::fs::write(lic.join("THIRD-PARTY-NOTICES.md"), "notices").unwrap();
        std::fs::write(lic.join("third-party/LICENSE-Serilog.txt"), "serilog").unwrap();
        std::fs::write(lic.join("third-party/duckdb/zstd-LICENSE"), "zstd").unwrap();
        std::fs::write(t.join("Layouts/LICENSE-TLEFilePlugins.txt"), "tfp").unwrap();
        std::fs::write(t.join("secret.txt"), "no").unwrap();
        // The copy beside the layouts repeats third-party/LICENSE-TLEFilePlugins.txt and is not listed.
        std::fs::write(lic.join("third-party/LICENSE-TLEFilePlugins.txt"), "tfp").unwrap();
        let list = collect_notices(Some(&t), Path::new("/nonexistent"));
        let names: Vec<&str> = list.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "LICENSE",
                "THIRD-PARTY-NOTICES.md",
                "third-party/LICENSE-Serilog.txt",
                "third-party/LICENSE-TLEFilePlugins.txt",
                "third-party/duckdb/zstd-LICENSE",
            ]
        );
        assert_eq!(read_listed(&list, "LICENSE").unwrap(), "mit");
        assert!(read_listed(&list, "../secret.txt").is_err());
        assert!(read_listed(&list, "third-party/../../secret.txt").is_err());
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn source_tree_notices_come_from_the_repository_root() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let list = collect_notices(None, &root);
        let names: Vec<&str> = list.iter().map(|n| n.name.as_str()).collect();
        for want in [
            "LICENSE",
            "THIRD-PARTY-NOTICES.md",
            "third-party/LICENSE-TimelineExplorer.txt",
            "third-party/LICENSE-TLEFilePlugins.txt",
        ] {
            assert!(names.contains(&want), "{want} missing from {names:?}");
        }
        assert!(
            read_listed(&list, "LICENSE")
                .unwrap()
                .contains("MIT License")
        );
    }

    #[test]
    fn the_app_sends_no_error_reports_or_other_network_traffic() {
        // The release CSP lets the page reach only the app's own IPC, and no error-reporting
        // client is in the dependency lock.
        let m = Path::new(env!("CARGO_MANIFEST_DIR"));
        let conf = std::fs::read_to_string(m.join("tauri.conf.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&conf).unwrap();
        assert_eq!(
            v["app"]["security"]["csp"]["connect-src"],
            "'self' ipc: http://ipc.localhost"
        );
        // DuckDB would fetch a known extension over HTTP on first use; the store switches both
        // settings off, and crates/store/tests/no_extensions.rs reads them back from a connection.
        let store = std::fs::read_to_string(m.join("../crates/store/src/store.rs")).unwrap();
        for s in [
            "SET autoinstall_known_extensions = false",
            "SET autoload_known_extensions = false",
        ] {
            assert!(store.contains(s), "store.rs does not run `{s}`");
        }
        let lock = std::fs::read_to_string(m.join("../Cargo.lock")).unwrap();
        for name in ["exceptionless", "sentry", "datadog", "rollbar", "bugsnag"] {
            assert!(
                !lock.contains(&format!("name = \"{name}")),
                "{name} is in Cargo.lock"
            );
        }
    }

    #[test]
    fn every_shipped_license_file_is_listed() {
        // Lay out a bundle the way tauri.conf.json's `bundle.resources` says, then check the
        // listing names every file that lands under Licenses/.
        let m = Path::new(env!("CARGO_MANIFEST_DIR"));
        let conf: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(m.join("tauri.conf.json")).unwrap())
                .unwrap();
        let resources = conf["bundle"]["resources"].as_object().expect("resources");
        let bundle = tree("conf");
        let mut shipped = Vec::new();
        for (src, dest) in resources {
            let Some(dest) = dest.as_str().filter(|d| d.starts_with("Licenses/")) else {
                continue;
            };
            let src = m.join(src);
            if src.is_dir() {
                let mut files = Vec::new();
                walk(&src, "", &mut files);
                for f in files {
                    let to = bundle.join(dest).join(&f.name);
                    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                    std::fs::copy(&f.path, &to).unwrap();
                    shipped.push(format!("{dest}{}", f.name));
                }
            } else {
                let to = bundle.join(dest);
                std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                std::fs::copy(&src, &to).unwrap();
                shipped.push(dest.to_owned());
            }
        }
        assert!(shipped.len() > 10, "{shipped:?}");
        let listed: Vec<String> = collect_notices(Some(&bundle), Path::new("/nonexistent"))
            .into_iter()
            .map(|n| format!("Licenses/{}", n.name))
            .collect();
        for s in &shipped {
            assert!(listed.contains(s), "{s} ships but is not listed");
        }
        assert_eq!(listed.len(), shipped.len(), "listed more than ships");
        let _ = std::fs::remove_dir_all(&bundle);
    }
}
