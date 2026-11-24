//! Platform-specific code lives here behind cfg(target_os) (SPEC §3.1 portability rule).

use std::path::Path;

/// Shows `file` as the window's proxy icon in the title bar (macOS: drag it, or Cmd-click the title
/// for the folder path). Other platforms have no such control and do nothing.
#[cfg(target_os = "macos")]
pub fn set_represented_file(window: &tauri::WebviewWindow, file: &Path) {
    use objc2_app_kit::NSWindow;
    use objc2_foundation::NSString;

    let path = file.to_string_lossy().into_owned();
    let handle = window.clone();
    // AppKit windows are touched on the main thread only, so the NSWindow pointer is read there too:
    // a window torn down before the closure runs returns an error instead of a dangling pointer.
    let _ = window.run_on_main_thread(move || {
        let Ok(ptr) = handle.ns_window() else {
            return;
        };
        // SAFETY: `ns_window` just returned the live NSWindow of this webview window, and this
        // closure is still on the main thread, which is the only thread that can release it.
        let win = unsafe { &*(ptr as *const NSWindow) };
        win.setRepresentedFilename(&NSString::from_str(&path));
    });
}

#[cfg(not(target_os = "macos"))]
pub fn set_represented_file(_window: &tauri::WebviewWindow, _file: &Path) {}

mod fdops;
pub mod portable;

#[cfg(target_os = "linux")]
mod linux;

/// Webviews open ephemeral on Linux (C21): WebKit keeps no cache or data folder. Every window
/// builder passes this to `.incognito(..)`.
pub const INCOGNITO: bool = cfg!(target_os = "linux");

/// The data folder that gives a sub-window its own web context on Linux (tle-ry9.47). Under
/// `base` (Tauri's app data folder, which follows the XDG redirect), one folder per window OPEN:
/// `windows/<label>-<open>`. A label is not enough: tauri-runtime-wry never removes a context
/// entry when its window closes (tauri#14626), so a window rebuilt under the same label (Settings
/// is destroyed on close) would find its folder's scheme already marked as registered.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn window_data_dir(base: &Path, label: &str, open: u64) -> std::path::PathBuf {
    base.join("windows").join(format!("{label}-{open}"))
}

/// The next window-open number, process-wide, for `window_data_dir`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn next_window_open() -> u64 {
    static OPENS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    OPENS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
}

/// Linux sub-windows are incognito (C21), and wry then builds a new ephemeral WebKit context for
/// every webview and registers the app's `tauri://` scheme on that context only. But
/// tauri-runtime-wry remembers registered schemes per data folder, and every window defaults to
/// the same one, so only the first webview (the main window) gets the scheme and a later window
/// shows WebKit's "The URL can't be shown". A distinct data folder per window open makes the runtime
/// register the scheme for that window too. The context stays ephemeral, so WebKit keeps no data
/// there (AC-5.2); Tauri only creates the empty folder, under the folder it already makes for the
/// main window. Every sub-window builder calls this with its own label. Nothing changes off Linux.
pub trait OwnWebContext: Sized {
    fn own_web_context(self, app: &tauri::AppHandle<Self::Rt>, label: &str) -> Self;
    type Rt: tauri::Runtime;
}

impl<R: tauri::Runtime, M: tauri::Manager<R>> OwnWebContext
    for tauri::WebviewWindowBuilder<'_, R, M>
{
    type Rt = R;

    fn own_web_context(self, app: &tauri::AppHandle<R>, label: &str) -> Self {
        #[cfg(target_os = "linux")]
        return {
            use tauri::Manager;
            match app.path().app_local_data_dir() {
                Ok(base) => self.data_directory(window_data_dir(&base, label, next_window_open())),
                // Tauri logs the same failure for the main window; the window opens as before.
                Err(_) => self,
            }
        };
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (app, label);
            self
        }
    }
}

/// The first call in `main`, before any thread starts (K14). On Linux: picks portable, read-only
/// or installed mode, makes the run folder, sweeps dead runs, and redirects the XDG cache, data
/// and state folders plus `GSETTINGS_BACKEND` into it. Elsewhere it does nothing.
pub fn early_startup() {
    #[cfg(target_os = "linux")]
    linux::early_startup();
}

/// The startup plan, once `early_startup` has run on Linux.
pub fn plan() -> Option<&'static portable::Plan> {
    #[cfg(target_os = "linux")]
    return linux::plan();
    #[cfg(not(target_os = "linux"))]
    None
}

/// Why the run's folders could not be made safely, if they could not (fail closed): `setup` shows
/// this and exits instead of carrying on in an unchecked folder.
pub fn startup_error() -> Option<String> {
    plan().and_then(|p| p.error.clone())
}

/// Fail closed before any window exists (§12.15): when the run's folders could not be made
/// safely, shows the error and exits. Call at the top of `run`, before `tauri::Builder` builds
/// anything; Tauri creates `~/.local/share/<identifier>` and starts WebKit before `setup`, so a
/// later check would already have written under `$HOME`.
pub fn fail_if_startup_error() {
    #[cfg(target_os = "linux")]
    if let Some(why) = startup_error() {
        linux::show_fatal(&why);
        // Nothing to clean: `materialize` removed its failed attempts, and no run folder exists.
        std::process::exit(1);
    }
}

/// What `early_startup` found in the variables it redirects (`XDG_CACHE_HOME`, `XDG_DATA_HOME`,
/// `XDG_STATE_HOME`, `GSETTINGS_BACKEND`), `None` for unset. A child the app starts outside the
/// run (the browser About opens) gets these back. Empty off Linux.
#[cfg_attr(feature = "e2e", allow(dead_code))] // only the non-e2e About link spawns a child
pub fn startup_originals() -> Vec<(&'static str, Option<String>)> {
    #[cfg(target_os = "linux")]
    return linux::startup_originals();
    #[cfg(not(target_os = "linux"))]
    Vec::new()
}

/// Warnings for the Messages log at startup (D-31 read-only, D-33 FAT32, a skipped redirect).
pub fn startup_notices() -> Vec<String> {
    plan().map(|p| p.notices.clone()).unwrap_or_default()
}

/// GTK's recently-used list off, so opening a file leaves no `recently-used.xbel` entry. Call on
/// the main thread once GTK is up (the `setup` hook).
pub fn disable_recent_files() {
    #[cfg(target_os = "linux")]
    linux::disable_recent_files();
}

/// Where a relative command-line path resolves from (`$OWD` in an AppImage, §4.3); `None` means
/// the current folder.
pub fn launch_dir() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    return linux::launch_dir();
    #[cfg(not(target_os = "linux"))]
    None
}

/// The start folder of the File ▸ Open and Export panels: in an AppImage the user's original
/// folder (`$OWD`, else the launch folder from `/proc/<ppid>/cwd` in extract-and-run mode, else
/// `$HOME`), never the mount AppRun changes into. `None` elsewhere: the panel keeps its own
/// default, as in TLE (tle-ry9.49).
pub fn dialog_start_dir() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    return portable::dialog_start_dir(&portable::Inputs::from_process(), launch_dir(), |p| {
        p.is_dir()
    });
    #[cfg(not(target_os = "linux"))]
    None
}

/// The final exit step: deletes this run's folder (AC-5.3). Call on `RunEvent::Exit`, after the
/// settings are written.
pub fn finish_run() {
    #[cfg(target_os = "linux")]
    linux::finish_run();
}
