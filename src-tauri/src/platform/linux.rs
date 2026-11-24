//! The Linux shell over `portable`: reads the real process, runs the real probe, `statfs` and
//! `kill(pid, 0)`, and applies the environment. Logic and tests live in `portable.rs`.

use super::portable::{self, Inputs, Mode, Plan};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static PLAN: OnceLock<Plan> = OnceLock::new();

/// Set when the failure path pointed the XDG folders at the unwritable sink, which is what makes
/// the GTK alert safe to show (it then writes nothing under `$HOME`).
static ALERT_SINK_SET: OnceLock<()> = OnceLock::new();

pub fn plan() -> Option<&'static Plan> {
    PLAN.get()
}

/// The variables `early_startup` redirects (to the run folder, or to a sink on failure).
const REDIRECTED: [&str; 4] = [
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "GSETTINGS_BACKEND",
];

/// What each redirected variable held before `early_startup` changed it (`None`: unset).
static ORIGINALS: OnceLock<Vec<(&'static str, Option<String>)>> = OnceLock::new();

pub fn startup_originals() -> Vec<(&'static str, Option<String>)> {
    ORIGINALS.get().cloned().unwrap_or_default()
}

fn read_originals(get: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, Option<String>)> {
    REDIRECTED.iter().map(|k| (*k, get(k))).collect()
}

/// Runs before any thread exists (K14).
pub fn early_startup() {
    // Before either `set_var` loop below, so a child (the browser About opens) can get the
    // host's values back.
    let _ = ORIGINALS.set(read_originals(|k| std::env::var(k).ok()));
    let inputs = Inputs::from_process();
    let threads = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| portable::parse_thread_count(&s));
    let mut plan = portable::decide(&inputs, |root| portable::probe_writable(root, inputs.pid));
    // Portable mode decides strictness from what the drive does (lstat of the fresh run folder,
    // §12.15), not from its statfs name. The magic here only serves the FAT32 notice.
    let root_magic = plan.root.as_deref().and_then(fs_magic);
    portable::materialize_or_fail(&mut plan);
    if plan.error.is_some() {
        // Fail closed: `run` shows this error and exits before Tauri builds a window
        // (`fail_if_startup_error`). Nothing carries on in a folder that wasn't created and
        // checked here. The alert starts GTK, so the XDG folders point at an unwritable sink:
        // the error path writes nothing under $HOME. `show_fatal` prints the error line (once).
        // With a second thread running `set_var` is unsound, so the sink can't be set and the
        // alert would write GTK's caches under $HOME: `show_fatal` then prints to stderr only.
        if portable::env_change_is_safe(threads) {
            for (key, value) in portable::failure_vars() {
                // SAFETY: as below: `env_change_is_safe` confirmed a single thread, and this
                // is the first call in `main`.
                unsafe { std::env::set_var(key, value) };
            }
            let _ = ALERT_SINK_SET.set(());
        }
        let _ = PLAN.set(plan);
        return;
    }
    // Sweep only in folders `materialize` created or checked. The shell sweeps the export
    // journals in each stale parent before it goes. A leftover that can't be removed whole
    // (too deep, a mount inside) stays and gets one Warning in Messages.
    let warnings = std::cell::RefCell::new(Vec::new());
    let warn = |text: String| warnings.borrow_mut().push(text);
    portable::sweep_dead_runs(&plan, &pid_alive, &warn);
    portable::sweep_stale_parents(
        &plan,
        &pid_alive,
        &|parent| {
            timeline_reviewer_export::sweep_orphan_temps(parent);
        },
        &warn,
    );
    plan.notices.extend(warnings.into_inner());
    if plan.mode == Mode::Portable
        && root_magic.is_some_and(portable::is_fat_magic)
        && let Some(root) = plan.root.clone()
    {
        plan.notices.push(portable::fat32_notice(&root));
    }
    if portable::env_change_is_safe(threads) {
        for (key, value) in portable::redirect_vars(&plan) {
            // SAFETY: `env_change_is_safe` just confirmed no second thread exists, and this
            // runs first in `main`; the web processes inherit the values.
            unsafe { std::env::set_var(key, value) };
        }
    } else if let Some(n) = threads {
        plan.notices.push(portable::redirect_skipped_notice(n));
    }
    let _ = PLAN.set(plan);
}

/// The startup failure alert, shown with plain GTK because no Tauri app exists yet (Tauri makes
/// `~/.local/share/<identifier>` and starts WebKit before `setup`). Blocks until dismissed.
/// Without a display it prints to stderr instead, and so it does when `early_startup` couldn't
/// set the unwritable-sink variables (a second thread already ran): GTK would write caches under
/// `$HOME`. The `[startup]` line prints here, once.
pub fn show_fatal(text: &str) {
    use gtk::prelude::{DialogExt, GtkWindowExt};
    eprintln!("[startup] {text}");
    if ALERT_SINK_SET.get().is_none() {
        return;
    }
    if gtk::init().is_err() {
        return;
    }
    let dialog = gtk::MessageDialog::new(
        None::<&gtk::Window>,
        gtk::DialogFlags::MODAL,
        gtk::MessageType::Error,
        gtk::ButtonsType::Ok,
        text,
    );
    dialog.set_title("TimelineReviewer");
    dialog.run();
}

pub fn disable_recent_files() {
    use gtk::prelude::GtkSettingsExt;
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_recent_files_enabled(false);
    }
}

pub fn launch_dir() -> Option<PathBuf> {
    portable::launch_dir(&Inputs::from_process(), || {
        // SAFETY: `getppid` has no preconditions and cannot fail.
        let ppid = unsafe { libc::getppid() };
        std::fs::read_link(format!("/proc/{ppid}/cwd")).ok()
    })
}

pub fn finish_run() {
    // A failed startup created no run folder; `fail_if_startup_error` exits before this runs, and
    // this guard keeps it that way if a later caller reaches it.
    if let Some(plan) = plan()
        && plan.error.is_none()
    {
        portable::remove_run_dir(plan);
    }
}

fn pid_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// The `statfs` `f_type` of the file system holding `path`; `None` when it can't be read.
fn fs_magic(path: &Path) -> Option<i64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `statfs` writes into the zeroed struct for the NUL-terminated path.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::statfs(c.as_ptr(), &mut st) };
    #[allow(clippy::unnecessary_cast)] // `f_type`'s width differs by target
    let f_type = st.f_type as i64;
    (r == 0).then_some(f_type)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_originals_name_every_redirected_variable_with_its_old_value() {
        let env = |k: &str| (k == "XDG_CACHE_HOME").then(|| "/home/u/.cache".to_owned());
        let o = super::read_originals(env);
        let keys: Vec<&str> = o.iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, super::REDIRECTED);
        assert_eq!(o[0].1.as_deref(), Some("/home/u/.cache"));
        assert!(o[1..].iter().all(|(_, v)| v.is_none()));
        // Both the run-folder redirect and the failure sink touch only these variables.
        let plan = super::portable::decide(&super::Inputs::from_process(), |_| Ok(()));
        let mut touched: Vec<&str> = super::portable::redirect_vars(&plan)
            .into_iter()
            .chain(super::portable::failure_vars())
            .map(|(k, _)| k)
            .collect();
        touched.sort_unstable();
        touched.dedup();
        let mut want = super::REDIRECTED.to_vec();
        want.sort_unstable();
        assert_eq!(touched, want);
    }

    #[test]
    fn this_process_reports_a_thread_count() {
        let s = std::fs::read_to_string("/proc/self/status").unwrap();
        assert!(super::portable::parse_thread_count(&s).is_some_and(|n| n >= 1));
    }

    #[test]
    fn our_own_pid_is_alive() {
        assert!(super::pid_alive(std::process::id()));
    }
}
