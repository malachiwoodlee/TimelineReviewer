//! timeline-reviewer-app: the Tauri shell (SPEC §3.1, M10). It owns the window, the native
//! menu bar, the §3.14 commands and channels, every open path (dialog, drops, command line,
//! macOS open events), the clipboard, the settings files, and window state.

// The embedded WebDriver exposes the whole webview to any local process, so it must never ship.
#[cfg(all(feature = "e2e", not(debug_assertions)))]
compile_error!(
    "the `e2e` feature (embedded WebDriver) is for debug builds only; never enable it in a release build"
);

mod aux_windows;
mod commands;
mod dialogs;
mod dirs;
mod export_cmd;
mod filter_cmds;
mod find_window;
#[cfg(feature = "gate-mode")]
mod gate;
mod help_windows;
mod icons;
mod menu;
mod opens;
mod platform;
mod settings_window;
mod state;
mod window_state;

/// Event the shell sends the webview when the app is asked to quit: the webview asks the exit
/// questions (`exit_prompt`), then saves the session and every tab's layout (L-02) and calls
/// `quit_app`.
pub const APP_CLOSING_EVENT: &str = "app-closing";

/// A quit was asked for (⌘Q, Dock Quit, closing the window). With the UI up, the webview asks
/// "Are you sure you want to exit?" first; answering No leaves the app running, so nothing is
/// marked as exiting yet. Without a UI the app exits at once.
fn request_exit(app: &tauri::AppHandle) {
    use std::sync::atomic::Ordering;
    let Some(sh) = app.try_state::<Arc<state::Shared>>() else {
        app.exit(0);
        return;
    };
    if sh.exiting.load(Ordering::SeqCst) {
        return;
    }
    if !sh.is_ready() {
        sh.exiting.store(true, Ordering::SeqCst);
        app.exit(0);
        return;
    }
    let _ = tauri::Emitter::emit(app, APP_CLOSING_EVENT, ());
    watch_quit(app, sh.inner().clone());
}

/// How long a quit request may go unanswered by the webview (no prompt on screen, `begin_exit`
/// not called) before the app exits anyway.
const QUIT_ANSWER_LIMIT: Duration = Duration::from_secs(10);
const QUIT_POLL: Duration = Duration::from_millis(500);

/// Whether the quit fallback fires: the webview has not answered `app-closing` for the whole
/// limit. Time with an exit prompt on screen does not count (the user is deciding).
fn quit_fallback_due(
    unanswered: Duration,
    exiting: bool,
    prompt_open: bool,
    limit: Duration,
) -> bool {
    !exiting && !prompt_open && unanswered >= limit
}

/// A hung or dead webview never answers `app-closing`, so Quit would do nothing. This watcher
/// exits the app after `QUIT_ANSWER_LIMIT` of silence. A "No" answer, a newer quit request, or
/// `begin_exit` retires it.
fn watch_quit(app: &tauri::AppHandle, sh: Arc<state::Shared>) {
    use std::sync::atomic::Ordering;
    let generation = sh.exit_generation.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    std::thread::spawn(move || {
        let mut unanswered = Duration::ZERO;
        loop {
            std::thread::sleep(QUIT_POLL);
            if sh.exit_generation.load(Ordering::SeqCst) != generation
                || sh.exiting.load(Ordering::SeqCst)
            {
                return;
            }
            let prompt_open = sh.exit_prompts_open.load(Ordering::SeqCst) > 0;
            if prompt_open {
                unanswered = Duration::ZERO;
            } else {
                unanswered += QUIT_POLL;
            }
            if quit_fallback_due(unanswered, false, prompt_open, QUIT_ANSWER_LIMIT) {
                // `exiting` first, so the ExitRequested this raises is not prevented.
                sh.exiting.store(true, Ordering::SeqCst);
                app.exit(0);
                return;
            }
        }
    });
}

/// The exit questions are answered: the app quits now. A webview that never calls `quit_app`
/// cannot hold it open: it exits after a grace period.
pub fn begin_exit(app: &tauri::AppHandle) {
    use std::sync::atomic::Ordering;
    let Some(sh) = app.try_state::<Arc<state::Shared>>() else {
        return;
    };
    if sh.exiting.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        app.exit(0);
    });
}

use std::sync::Arc;
use std::time::Duration;
use tauri::{Manager, RunEvent, WindowEvent};
use timeline_reviewer_core::MessageLevel;
use timeline_reviewer_engine::{EngineConfig, EngineImpl};

/// The first call in `main` (K14): on Linux it redirects the host-library folders through
/// `set_var`, which is sound only while no second thread exists.
pub fn early_startup() {
    platform::early_startup();
}

/// A-15: "TimelineReviewer v<version>".
fn window_title(version: &str) -> String {
    format!(
        "TimelineReviewer v{}",
        version.split('+').next().unwrap_or(version)
    )
}

/// Shows a modal error and ends the run (D-22: "Error creating directories!").
fn fatal(app: &tauri::AppHandle, text: &str) -> ! {
    dialogs::fatal(app, text)
}

/// The exit work (SPEC 3.9): the window frame and `TLE_settings.xml` are written once, here.
/// Safe to run twice.
fn on_exit(app: &tauri::AppHandle) {
    save_window_state(app, "main");
    // An export still writing dies with the process: its hidden temporary file goes first.
    timeline_reviewer_export::remove_active_temps();
    if let Some(sh) = app.try_state::<Arc<state::Shared>>() {
        let _ = sh.engine.write_settings_at_exit();
    }
}

/// Whether this run event is a real exit: `Exit`, or an `ExitRequested` that will not be
/// prevented (a coded exit, or one raised after `exiting` was set).
fn on_exit_due(event: &RunEvent, exiting: bool) -> bool {
    match event {
        RunEvent::Exit => true,
        RunEvent::ExitRequested { code, .. } => code.is_some() || exiting,
        _ => false,
    }
}

fn save_window_state(app: &tauri::AppHandle, label: &str) {
    if let Some(w) = app.get_webview_window(label) {
        let file = dirs::Dirs::from_env().window_state_file();
        if let Some(s) = window_state::capture(&w, window_state::load(&file)) {
            window_state::save(&file, &s);
        }
    }
}

pub fn run() {
    // Fail closed before Tauri builds anything (§12.15): it creates `~/.local/share/<id>` and
    // starts WebKit ahead of `setup`, so the startup error must be shown and the run ended here.
    platform::fail_if_startup_error();
    // : exists before `build`, so an Opened event ahead of `setup` is kept.
    let early = Arc::new(opens::EarlyOpens::default());
    let setup_early = early.clone();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(aux_windows::Windows::default())
        .menu(menu::build)
        .on_menu_event(menu::on_event)
        // A reload (dev, a WebContent restart, a test's navigation) drops the page's listeners:
        // opens queue again until the new page calls `ui_ready`.
        .on_page_load(|webview, payload| {
            if webview.label() == "main"
                && matches!(payload.event(), tauri::webview::PageLoadEvent::Started)
                && let Some(sh) = webview.app_handle().try_state::<Arc<state::Shared>>()
            {
                sh.page_loading();
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::ui_ready,
            commands::set_toggles,
            commands::set_debug,
            commands::get_format,
            commands::set_format,
            commands::set_menu_state,
            commands::open_file,
            commands::close_file,
            commands::cancel_ingest,
            commands::set_view_state,
            commands::fetch_page,
            commands::fetch_tall_rows,
            commands::locate_line,
            commands::set_group_expanded_at,
            commands::set_all_groups_expanded,
            commands::next_tagged,
            commands::next_match,
            commands::set_visible_columns,
            commands::find_across_files,
            commands::show_find_window,
            commands::open_find_result,
            commands::set_tags,
            commands::toggle_tags,
            commands::tagged_lines,
            commands::style_table,
            filter_cmds::criteria_parse,
            filter_cmds::criteria_print,
            filter_cmds::criteria_complete,
            filter_cmds::column_values,
            filter_cmds::set_filter_state,
            commands::get_layout,
            commands::set_format_rules,
            commands::global_format_rules,
            commands::save_global_format_rules,
            commands::save_layout,
            commands::layout_open,
            commands::copy_selection,
            commands::write_clipboard,
            commands::open_session,
            commands::save_session,
            commands::set_session_dirty,
            commands::session_dirty,
            settings_window::get_app_settings,
            settings_window::set_app_settings,
            commands::confirm_close_all,
            commands::exit_prompt,
            commands::begin_exit,
            commands::show_message,
            commands::crash_alert,
            commands::sort_paths,
            export_cmd::export_view,
            commands::quit_app,
            aux_windows::open_cell_viewer,
            aux_windows::cell_viewer_payload,
            aux_windows::show_details_window,
            aux_windows::update_details_window,
            aux_windows::clear_details_window,
            aux_windows::details_window_state,
            aux_windows::set_details_on_top,
            aux_windows::details_window_nav,
            aux_windows::details_window_back,
            help_windows::open_tools_page,
            help_windows::plugins_info,
            help_windows::notice_list,
            help_windows::notice_read,
            #[cfg(feature = "e2e")]
            commands::e2e_take_dialogs,
            #[cfg(feature = "e2e")]
            commands::e2e_set_dialogs,
            #[cfg(feature = "e2e")]
            commands::e2e_read_clipboard,
            #[cfg(feature = "e2e")]
            commands::e2e_menu_click,
            #[cfg(feature = "e2e")]
            commands::e2e_window_title,
            #[cfg(feature = "gate-mode")]
            gate::gate_config,
            #[cfg(feature = "gate-mode")]
            gate::gate_window_origin,
            #[cfg(feature = "gate-mode")]
            gate::gate_write,
            #[cfg(feature = "gate-mode")]
            gate::gate_read_ctl,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            let dirs = dirs::Dirs::from_env();
            // Fail closed: the platform layer could not make its private run folder, so nothing
            // may fall back to an unchecked one below.
            if let Some(why) = platform::startup_error() {
                fatal(&handle, &why);
            }
            // The Linux run folder was created and checked in `early_startup`: no
            // `create_dir_all` on it, which would quietly make an unchecked one. A
            // `TLE_CACHE_DIR` override is somewhere else, and still needs creating.
            let make_cache = platform::plan().is_none_or(|p| dirs.cache != p.run_dir);
            if dirs.ensure().is_err()
                || (make_cache && std::fs::create_dir_all(&dirs.cache).is_err())
            {
                fatal(&handle, "Error creating directories!");
            }
            // Temporary files an export left when an earlier run was killed (other running
            // instances keep theirs), then this run's list.
            let journal_dir = dirs.export_temp_journal_dir();
            timeline_reviewer_export::sweep_orphan_temps(journal_dir);
            timeline_reviewer_export::set_temp_journal(journal_dir);
            let resource_dir = app.path().resource_dir().ok();
            let mut cfg = EngineConfig::new(&dirs.cache, &dirs.data);
            if let Some(b) = dirs::bundled_layouts(resource_dir.as_deref()) {
                cfg.bundled_layouts_dir = b;
            }
            // Opening the store deletes what crashed runs left in the cache folder.
            let engine = match EngineImpl::new(cfg) {
                Ok(e) => e,
                Err(e) => fatal(&handle, &format!("Could not start the engine: {e}")),
            };
            let title = window_title(&app.package_info().version.to_string());
            let shared = state::Shared::new(engine, title.clone());
            // TLE's startup: global format rules, then the ready line (A-15).
            shared.engine.init(&*shared.sink());
            shared.engine.log_message(
                &*shared.sink(),
                MessageLevel::Info,
                format!("{title} ready!"),
            );
            // D-31 and D-33 warnings (read-only drive, FAT32), after the ready line.
            for notice in platform::startup_notices() {
                shared
                    .engine
                    .log_message(&*shared.sink(), MessageLevel::Warning, notice);
            }
            platform::disable_recent_files();
            app.manage(shared.clone());
            // Opens that arrived before this point queue ahead of the command line's, in order.
            shared.queue_opens(&mut setup_early.drain());
            // The zone note and any other early line reach the window through this tick (A-12).
            let ticker = shared.clone();
            std::thread::Builder::new()
                .name("tlr-messages".into())
                .spawn(move || {
                    let mut last = String::new();
                    loop {
                        std::thread::sleep(Duration::from_millis(250));
                        if !ticker.is_ready() {
                            continue;
                        }
                        let text = ticker.engine.flush_messages();
                        if text != last {
                            ticker.send_messages(text.clone());
                            last = text;
                        }
                    }
                })
                .ok();
            // A-04: the saved skin, Light by default, before the window shows.
            menu::apply_theme(&handle, &shared.engine.tle_settings().theme);
            menu::apply_settings(&handle, &shared.engine.tle_settings());
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_title(&title);
                if let Some(s) = window_state::load(&dirs.window_state_file()) {
                    window_state::restore(&w, &s);
                }
            }
            // Command line (X14): the first argument opens.
            // `args_os`: a name that isn't valid UTF-8 must not panic (D-35).
            let launch = platform::launch_dir();
            let first = opens::from_args_os(std::env::args_os().skip(1), launch.as_deref());
            for warning in first.warnings {
                shared
                    .engine
                    .log_message(&*shared.sink(), MessageLevel::Warning, warning);
            }
            opens::deliver(&handle, &shared, first.opens);
            #[cfg(debug_assertions)]
            {
                if let Some(menu) = app.menu() {
                    let names: Vec<String> = menu
                        .items()?
                        .iter()
                        .filter_map(|i| i.as_submenu().and_then(|s| s.text().ok()))
                        .collect();
                    eprintln!("[startup] menu bar: {}", names.join(" | "));
                }
                eprintln!("[startup] window main: title={title:?}");
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            let app = window.app_handle();
            match event {
                // X13: window drops open files only.
                WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) => {
                    if let Some(sh) = app.try_state::<Arc<state::Shared>>() {
                        opens::deliver(app, &sh, opens::from_drop(paths));
                    }
                }
                // The Find window hides; the terms and results stay for the next Tools ▸ Find (S-12).
                WindowEvent::CloseRequested { api, .. } if window.label() == find_window::LABEL => {
                    api.prevent_close();
                    find_window::hide(app);
                }
                // The Details window hides (D-04); a Cell contents window closes alone and the app stays.
                WindowEvent::CloseRequested { api, .. }
                    if window.label() == aux_windows::DETAILS_LABEL =>
                {
                    api.prevent_close();
                    let _ = window.hide();
                }
                WindowEvent::CloseRequested { .. }
                    if window.label().starts_with(aux_windows::CELL_PREFIX)
                        || window.label().starts_with(help_windows::QUICK_HELP_PREFIX)
                        || window.label() == settings_window::LABEL => {}
                // ⌘W closes a focused extra window even with no tab open: the menu item follows focus.
                WindowEvent::Focused(on) => {
                    menu::sync_close_item(app, *on && window.label() != "main");
                }
                WindowEvent::Destroyed if window.label().starts_with(aux_windows::CELL_PREFIX) => {
                    aux_windows::on_destroyed(app, window.label());
                }
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    save_window_state(app, window.label());
                    request_exit(app);
                }
                // The saved frame is the main window's.
                WindowEvent::Destroyed if window.label() == "main" => {
                    save_window_state(app, window.label());
                }
                _ => {}
            }
        });

    // Embedded WebDriver for e2e tests only (SPEC §4.5); compiled out of release builds.
    #[cfg(feature = "e2e")]
    let builder = builder.plugin(tauri_plugin_wdio_webdriver::init());

    let mut context = tauri::generate_context!();
    // Every webview opens ephemeral on Linux (C21): WebKit keeps no data or cache folder.
    if platform::INCOGNITO {
        for window in &mut context.config_mut().app.windows {
            window.incognito = true;
        }
    }

    builder
        .build(context)
        .expect("error while building TimelineReviewer")
        .run(move |app, event| {
            // The window frame and the settings file are written at exit, however it began
            // (⌘Q, Dock Quit, window close, `quit_app`).
            // An ExitRequested that is prevented (the user answered No) writes nothing.
            let exiting_now = app
                .try_state::<Arc<state::Shared>>()
                .is_some_and(|s| s.exiting.load(std::sync::atomic::Ordering::SeqCst));
            if on_exit_due(&event, exiting_now) {
                on_exit(app);
            }
            // Last of all, so nothing still running loses its store: this run's folder goes
            // (AC-5.3). A killed run leaves it for the next launch's sweep.
            if matches!(event, RunEvent::Exit) {
                platform::finish_run();
            }
            // Finder "Open With", Dock drops, and `open -a` (D-18): every delivered path opens.
            // ⌘Q and the Dock's Quit: the layouts save first (L-02).
            if let RunEvent::ExitRequested {
                api, code: None, ..
            } = &event
            {
                let exiting = app
                    .try_state::<Arc<state::Shared>>()
                    .is_some_and(|s| s.exiting.load(std::sync::atomic::Ordering::SeqCst));
                if !exiting {
                    api.prevent_exit();
                    request_exit(app);
                }
                return;
            }
            #[cfg(target_os = "macos")]
            if let RunEvent::Opened { urls } = event {
                let sh = app.try_state::<Arc<state::Shared>>();
                if let Some(o) = early.route(sh.is_some(), opens::from_open_event(&urls))
                    && let Some(sh) = sh
                {
                    opens::deliver(app, &sh, o);
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event, &early);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_drops_the_plus_suffix() {
        assert_eq!(window_title("0.1.0"), "TimelineReviewer v0.1.0");
        assert_eq!(window_title("2.1.0+abc"), "TimelineReviewer v2.1.0");
    }

    #[test]
    fn quit_fallback_waits_for_the_webview_and_for_prompts() {
        let limit = Duration::from_secs(10);
        let s = Duration::from_secs;
        assert!(!quit_fallback_due(s(9), false, false, limit));
        assert!(quit_fallback_due(s(10), false, false, limit));
        assert!(quit_fallback_due(s(60), false, false, limit));
        // A prompt on screen, or begin_exit already called, never triggers it.
        assert!(!quit_fallback_due(s(60), false, true, limit));
        assert!(!quit_fallback_due(s(60), true, false, limit));
    }

    #[test]
    fn the_startup_redirect_is_the_first_call_in_main() {
        // K14: nothing may start a thread before the environment redirect.
        let main_rs = include_str!("main.rs");
        let body = main_rs.split_once("fn main() {").expect("main exists").1;
        let first_stmt = body
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("//"))
            .expect("main has a statement");
        assert_eq!(first_stmt, "timeline_reviewer_app::early_startup();");
    }

    #[test]
    fn the_startup_error_check_comes_before_tauri_builds_anything() {
        // §12.15: Tauri creates ~/.local/share/<id> and starts WebKit before `setup`, so the
        // fail-closed exit is the first statement in `run`.
        let src = include_str!("lib.rs");
        let body = src.split_once("pub fn run() {").expect("run exists").1;
        let first_stmt = body
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("//"))
            .expect("run has a statement");
        assert_eq!(first_stmt, "platform::fail_if_startup_error();");
    }

    #[test]
    fn automatic_window_tabbing_stays_off() {
        // tauri-runtime-wry turns NSWindow automatic tabbing off for any window without a
        // tabbing identifier (SPEC 3.11 note): the config must never set one.
        let conf = include_str!("../tauri.conf.json");
        assert!(!conf.to_lowercase().contains("tabbingidentifier"));
    }
}
