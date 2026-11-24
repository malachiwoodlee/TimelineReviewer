//! Native menu bar built with Tauri's menu API (SPEC §3.11): TLE's menus with TLE's item names
//! in TLE's order, plus the App, Edit, and Window menus macOS requires (D-19). The order is
//! App, File, Edit, Tools, Tabs, View, Window, Help. M1 wires the structure and the shortcuts;
//! M10 and M19 attach behavior. Every item id is `<menu>.<command>`; clicks reach the frontend
//! as `NativeEvent::Menu { id }` (`{"event":"menu","id":...}`) on the `native-event` channel
//! (`core::ipc::NATIVE_EVENT_NAME`).

use crate::dialogs;
use crate::state::Shared;
use serde::Deserialize;
use std::sync::Arc;
use tauri::menu::{
    CheckMenuItem, IconMenuItem, Menu, MenuEvent, MenuItem, MenuItemKind, PredefinedMenuItem,
    Submenu,
};
use tauri::{AppHandle, Emitter, Manager, Runtime, Theme};
use timeline_reviewer_core::ipc::{NATIVE_EVENT_NAME, NativeEvent};
use timeline_reviewer_core::settings_keys;
use timeline_reviewer_layouts::{TleSettings, appearance_for_theme, theme_for_appearance};

/// Every accelerator on a custom menu item, by item id (SPEC §3.11, D-13 and
/// D-19). One table so a test can check that no two items share a key. Exceptions to "TLE's
/// Ctrl is ⌘": ⌘, (App-menu standard), ⌥⌘W (⌘Q quits), ⇧⌘M (⌘M minimizes), ⌥⌘2 (TLE's Alt+2;
/// ⌥2 types a character in text fields). The Select ▸ first/last row and column items show no
/// accelerator here: ⌘↑ ⌘↓ ⌘← ⌘→ are grid-local keys the webview handles (§3.11), and F3 and
/// ⇧F3 are Search-mode keys the webview handles too.
pub const SHORTCUTS_MACOS: &[(&str, &str)] = &[
    ("app.settings", "CmdOrCtrl+,"),
    ("file.open", "CmdOrCtrl+O"),
    ("file.reopen", "CmdOrCtrl+Shift+T"),
    ("file.session_open", "CmdOrCtrl+Alt+2"),
    ("edit.copy", "CmdOrCtrl+C"),
    ("tools.find", "CmdOrCtrl+F"),
    ("tools.collapse_groups", "CmdOrCtrl+K"),
    ("tools.expand_groups", "CmdOrCtrl+Shift+M"),
    ("tools.select_column_values", "CmdOrCtrl+Shift+A"),
    ("tools.tag", "CmdOrCtrl+T"),
    ("tools.next_tagged", "CmdOrCtrl+N"),
    ("tools.show_details", "CmdOrCtrl+D"),
    ("tools.go_to_line", "CmdOrCtrl+G"),
    ("tools.clear_filters", "CmdOrCtrl+E"),
    ("tools.clear_groups", "CmdOrCtrl+Shift+E"),
    ("tools.apply_value_filter", "CmdOrCtrl+Shift+F"),
    ("tools.reset_columns", "CmdOrCtrl+R"),
    ("tabs.close_tab", "CmdOrCtrl+W"),
    ("tabs.close_all", "CmdOrCtrl+Alt+W"),
];

/// The Linux accelerators (C5, D-13 reverted on Linux): TLE's own Ctrl keys, from the TLE column
/// of the §3.11 table. Close all tabs is Ctrl+Q, Expand all groups Ctrl+M, Session ▸ Open Alt+2.
/// Copy is Tools ▸ Copy selected cells to clipboard (Ctrl+C), since Linux has no Edit menu. There
/// is no Settings key (G4). The Select ▸ first/last row and column items carry no accelerator: a
/// GTK menu accelerator fires before the focused widget sees the key, so Ctrl+arrow would take
/// word-by-word caret moves away from text fields; the grid handles those keys when it has focus.
/// F3 and Shift+F3 are Search-mode keys the webview handles. Plain data, so a Mac test run
/// checks it too.
pub const SHORTCUTS_LINUX: &[(&str, &str)] = &[
    ("file.open", "Ctrl+O"),
    ("file.reopen", "Ctrl+Shift+T"),
    ("file.session_open", "Alt+2"),
    ("tools.find", "Ctrl+F"),
    ("tools.copy_cells", "Ctrl+C"),
    ("tools.collapse_groups", "Ctrl+K"),
    ("tools.expand_groups", "Ctrl+M"),
    ("tools.select_column_values", "Ctrl+Shift+A"),
    ("tools.tag", "Ctrl+T"),
    ("tools.next_tagged", "Ctrl+N"),
    ("tools.show_details", "Ctrl+D"),
    ("tools.go_to_line", "Ctrl+G"),
    ("tools.clear_filters", "Ctrl+E"),
    ("tools.clear_groups", "Ctrl+Shift+E"),
    ("tools.apply_value_filter", "Ctrl+Shift+F"),
    ("tools.reset_columns", "Ctrl+R"),
    ("tabs.close_tab", "Ctrl+W"),
    ("tabs.close_all", "Ctrl+Q"),
];

/// The table this build uses.
pub const SHORTCUTS: &[(&str, &str)] = if cfg!(target_os = "linux") {
    SHORTCUTS_LINUX
} else {
    SHORTCUTS_MACOS
};

fn accel_for(id: &str) -> Option<&'static str> {
    SHORTCUTS.iter().find(|(i, _)| *i == id).map(|(_, a)| *a)
}

/// A command item; it carries its glyph when TLE shows an icon there (`icons::glyph_for`).
fn item<R: Runtime, M: tauri::Manager<R>>(
    m: &M,
    id: &str,
    text: &str,
) -> tauri::Result<IconMenuItem<R>> {
    let icon = crate::icons::glyph_for(id).and_then(crate::icons::image);
    IconMenuItem::with_id(m, id, text, true, icon, accel_for(id))
}

/// A checkmark item: TLE's toggle switches become these (D-19).
fn check<R: Runtime, M: tauri::Manager<R>>(
    m: &M,
    id: &str,
    text: &str,
    checked: bool,
) -> tauri::Result<CheckMenuItem<R>> {
    CheckMenuItem::with_id(m, id, text, true, checked, accel_for(id))
}

/// The menu bar of this platform: Linux gets TLE's own bar (`build_linux`), macOS the bar with
/// the App, Edit, and Window menus (`build_macos`). Both compile everywhere, so a Mac test run
/// checks the Linux tree too.
pub fn build<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    if cfg!(target_os = "linux") {
        build_linux(app)
    } else {
        build_macos(app)
    }
}

fn build_macos<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let sep = || PredefinedMenuItem::separator(app);

    let app_menu = Submenu::with_items(
        app,
        "TimelineReviewer",
        true,
        &[
            // The same box as Help ▸ About, so the acknowledgements are one click from either menu.
            &item(app, "app.about", "About TimelineReviewer")?,
            &sep()?,
            &item(app, "app.settings", "Settings…")?,
            &sep()?,
            &PredefinedMenuItem::services(app, None)?,
            &sep()?,
            &PredefinedMenuItem::hide(app, None)?,
            &PredefinedMenuItem::hide_others(app, None)?,
            &PredefinedMenuItem::show_all(app, None)?,
            &sep()?,
            &PredefinedMenuItem::quit(app, None)?,
        ],
    )?;

    let session = Submenu::with_items(
        app,
        "Session",
        true,
        &[
            &item(app, "file.session_open", "Open")?,
            &item(app, "file.session_save", "Save")?,
        ],
    )?;
    let export = Submenu::with_items(
        app,
        "Export",
        true,
        &[
            &item(app, "file.export_excel", "Excel")?,
            &item(app, "file.export_csv", "CSV")?,
        ],
    )?;
    let file = Submenu::with_items(
        app,
        "File",
        true,
        &[
            &item(app, "file.open", "Open")?,
            &item(app, "file.reopen", "Reopen last closed")?,
            &sep()?,
            &session,
            &export,
        ],
    )?;

    // Copy is a custom item so the frontend can choose between field text and grid ranges
    // (§3.11); Tools ▸ Copy selected cells to clipboard runs the same command.
    let edit = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(app, None)?,
            &PredefinedMenuItem::redo(app, None)?,
            &sep()?,
            &PredefinedMenuItem::cut(app, None)?,
            &item(app, "edit.copy", "Copy")?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ],
    )?;

    let select = Submenu::with_items(
        app,
        "Select",
        true,
        &[
            &item(
                app,
                "tools.select_column_values",
                "Select all values in current column",
            )?,
            &item(app, "tools.select_first_row", "Select first row")?,
            &item(app, "tools.select_last_row", "Select last row")?,
            &item(
                app,
                "tools.select_first_column",
                "Select first column in current row",
            )?,
            &item(
                app,
                "tools.select_last_column",
                "Select last column in current row",
            )?,
        ],
    )?;
    let skins = Submenu::with_items(
        app,
        "Skins",
        true,
        &[
            &item(app, "tools.skin_system", "System")?,
            &item(app, "tools.skin_light", "Light")?,
            &item(app, "tools.skin_dark", "Dark")?,
        ],
    )?;
    // Order and wording follow the original's menu tree (D-19); the inline
    // controls (date format, font, font size, skin) open dialogs or submenus here. TLE adds
    // Global format rules at run time, after Reset column widths, in a separator-led group.
    let tools = Submenu::with_items(
        app,
        "Tools",
        true,
        &[
            &item(app, "tools.find", "Find")?,
            &sep()?,
            &item(app, "tools.copy_cells", "Copy selected cells to clipboard")?,
            &check(
                app,
                "tools.copy_on_right_click",
                "Copy selected cells on right click",
                settings_keys::DEFAULT_COPY_RIGHT_CLICK,
            )?,
            &check(
                app,
                "tools.copy_column_headers",
                "Copy column headers on ⌘C",
                settings_keys::DEFAULT_COPY_COLUMN_HEADERS,
            )?,
            &sep()?,
            &item(app, "tools.collapse_groups", "Collapse all groups")?,
            &item(app, "tools.expand_groups", "Expand all groups")?,
            &sep()?,
            &select,
            &sep()?,
            &item(app, "tools.tag", "Tag/untag selected rows")?,
            &item(app, "tools.next_tagged", "Select next tagged row")?,
            &sep()?,
            &check(
                app,
                "tools.multiline_tabs",
                "Multiline open tabs",
                settings_keys::DEFAULT_MULTILINE_TABS,
            )?,
            // Real TLE shows this only for SuperTimeline tabs; a Tauri menu item cannot hide, so
            // it is disabled otherwise (D-19). RE-FINDINGS D-19 puts it in one group with
            // Multiline open tabs and Go to line #, so no separator precedes it.
            &item(app, "tools.show_details", "Show Details")?,
            &item(app, "tools.go_to_line", "Go to line #")?,
            &item(app, "tools.clear_filters", "Clear filters")?,
            &item(app, "tools.clear_groups", "Clear groups")?,
            &item(app, "tools.apply_value_filter", "Apply value as filter")?,
            &sep()?,
            // TLE's inline controls (a text box, a combo, a spinner) open one small panel.
            &item(app, "tools.datetime_format", "Datetime format…")?,
            &item(app, "tools.font", "Font…")?,
            &item(app, "tools.font_size", "Font size…")?,
            &skins,
            &sep()?,
            &item(app, "tools.reset_columns", "Reset column widths")?,
            &sep()?,
            &item(app, "tools.global_format_rules", "Global format rules…")?,
        ],
    )?;

    let open_files = Submenu::with_id(app, "tabs.open_files", open_files_label(0), false)?;

    let tabs = Submenu::with_items(
        app,
        "Tabs",
        true,
        &[
            &item(app, "tabs.close_tab", "Close current tab")?,
            &item(app, "tabs.close_all", "Close all tabs")?,
            &sep()?,
            &open_files,
        ],
    )?;

    let view = Submenu::with_items(
        app,
        "View",
        true,
        &[
            &check(
                app,
                "view.details_pane",
                "Details pane",
                settings_keys::DEFAULT_DETAILS_PANE,
            )?,
            &item(app, "view.messages", "Messages")?,
            &item(app, "view.plugins", "Plugins")?,
            &check(
                app,
                "view.debug_messages",
                "Show Debug messages",
                false, // not saved, as in TLE (A-11)
            )?,
        ],
    )?;

    // Minimize carries ⌘M and Zoom is the maximize item; macOS adds the window list to the
    // submenu that has the window id.
    let window = Submenu::with_id_and_items(
        app,
        tauri::menu::WINDOW_SUBMENU_ID,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(app, None)?,
            &PredefinedMenuItem::maximize(app, Some("Zoom"))?,
            &PredefinedMenuItem::bring_all_to_front(app, None)?,
        ],
    )?;

    let help = Submenu::with_id_and_items(
        app,
        tauri::menu::HELP_SUBMENU_ID,
        "Help",
        true,
        &[
            &item(app, "help.quick_help", "Quick help")?,
            &item(app, "help.legend", "Legend")?,
            &item(app, "help.about", "About")?,
        ],
    )?;

    Menu::with_items(
        app,
        &[
            &app_menu, &file, &edit, &tools, &tabs, &view, &window, &help,
        ],
    )
}

/// The Linux menu bar (C4, D-19 on Linux): TLE's File, Tools, Tabs, View, Help in TLE's order.
/// No App, Edit, or Window menu. File ends with a separator and Exit; About lives in Help only.
/// Tools ▸ Settings… is the last Tools item and has no key (G4). Copy is the Tools item (it
/// carries Ctrl+C), and its label is TLE's.
fn build_linux<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let sep = || PredefinedMenuItem::separator(app);

    let session = Submenu::with_items(
        app,
        "Session",
        true,
        &[
            &item(app, "file.session_open", "Open")?,
            &item(app, "file.session_save", "Save")?,
        ],
    )?;
    let export = Submenu::with_items(
        app,
        "Export",
        true,
        &[
            &item(app, "file.export_excel", "Excel")?,
            &item(app, "file.export_csv", "CSV")?,
        ],
    )?;
    let file = Submenu::with_items(
        app,
        "File",
        true,
        &[
            &item(app, "file.open", "Open")?,
            &item(app, "file.reopen", "Reopen last closed")?,
            &sep()?,
            &session,
            &export,
            &sep()?,
            &item(app, "file.exit", "Exit")?,
        ],
    )?;

    let select = Submenu::with_items(
        app,
        "Select",
        true,
        &[
            &item(
                app,
                "tools.select_column_values",
                "Select all values in current column",
            )?,
            &item(app, "tools.select_first_row", "Select first row")?,
            &item(app, "tools.select_last_row", "Select last row")?,
            &item(
                app,
                "tools.select_first_column",
                "Select first column in current row",
            )?,
            &item(
                app,
                "tools.select_last_column",
                "Select last column in current row",
            )?,
        ],
    )?;
    let skins = Submenu::with_items(
        app,
        "Skins",
        true,
        &[
            &item(app, "tools.skin_system", "System")?,
            &item(app, "tools.skin_light", "Light")?,
            &item(app, "tools.skin_dark", "Dark")?,
        ],
    )?;
    let tools = Submenu::with_items(
        app,
        "Tools",
        true,
        &[
            &item(app, "tools.find", "Find")?,
            &sep()?,
            &item(app, "tools.copy_cells", "Copy selected cells to clipboard")?,
            &check(
                app,
                "tools.copy_on_right_click",
                "Copy selected cells on right click",
                settings_keys::DEFAULT_COPY_RIGHT_CLICK,
            )?,
            &check(
                app,
                "tools.copy_column_headers",
                "Copy column headers on CTRL-C",
                settings_keys::DEFAULT_COPY_COLUMN_HEADERS,
            )?,
            &sep()?,
            &item(app, "tools.collapse_groups", "Collapse all groups")?,
            &item(app, "tools.expand_groups", "Expand all groups")?,
            &sep()?,
            &select,
            &sep()?,
            &item(app, "tools.tag", "Tag/untag selected rows")?,
            &item(app, "tools.next_tagged", "Select next tagged row")?,
            &sep()?,
            &check(
                app,
                "tools.multiline_tabs",
                "Multiline open tabs",
                settings_keys::DEFAULT_MULTILINE_TABS,
            )?,
            &item(app, "tools.show_details", "Show Details")?,
            &item(app, "tools.go_to_line", "Go to line #")?,
            &item(app, "tools.clear_filters", "Clear filters")?,
            &item(app, "tools.clear_groups", "Clear groups")?,
            &item(app, "tools.apply_value_filter", "Apply value as filter")?,
            &sep()?,
            &item(app, "tools.datetime_format", "Datetime format…")?,
            &item(app, "tools.font", "Font…")?,
            &item(app, "tools.font_size", "Font size…")?,
            &skins,
            &sep()?,
            &item(app, "tools.reset_columns", "Reset column widths")?,
            &sep()?,
            // TLE adds Global format rules at run time, last, in a separator-led group (D-19).
            &item(app, "tools.global_format_rules", "Global format rules…")?,
            &sep()?,
            // Linux has no App menu to hold Settings, so it is the last Tools item, with no key (G4).
            &item(app, "app.settings", "Settings…")?,
        ],
    )?;

    let open_files = Submenu::with_id(app, "tabs.open_files", open_files_label(0), false)?;
    let tabs = Submenu::with_items(
        app,
        "Tabs",
        true,
        &[
            &item(app, "tabs.close_tab", "Close current tab")?,
            &item(app, "tabs.close_all", "Close all tabs")?,
            &sep()?,
            &open_files,
        ],
    )?;

    let view = Submenu::with_items(
        app,
        "View",
        true,
        &[
            &check(
                app,
                "view.details_pane",
                "Details pane",
                settings_keys::DEFAULT_DETAILS_PANE,
            )?,
            &item(app, "view.messages", "Messages")?,
            &item(app, "view.plugins", "Plugins")?,
            &check(
                app,
                "view.debug_messages",
                "Show Debug messages",
                false, // not saved, as in TLE (A-11)
            )?,
        ],
    )?;

    let help = Submenu::with_items(
        app,
        "Help",
        true,
        &[
            &item(app, "help.quick_help", "Quick help")?,
            &item(app, "help.legend", "Legend")?,
            &item(app, "help.about", "About")?,
        ],
    )?;

    Menu::with_items(app, &[&file, &tools, &tabs, &view, &help])
}

/// Tools ▸ Copy selected cells to clipboard runs the Edit ▸ Copy command (§3.11), so the
/// frontend handles one id.
fn canonical_id(id: &str) -> &str {
    match id {
        "tools.copy_cells" => "edit.copy",
        other => other,
    }
}

/// The payload a menu click sends to the frontend.
fn menu_event(id: &str) -> NativeEvent {
    NativeEvent::Menu {
        id: canonical_id(id).to_owned(),
    }
}

/// Items that need an open tab (A-10): with no tabs they are disabled.
pub const NEEDS_TAB: &[&str] = &[
    "file.export_excel",
    "file.export_csv",
    "file.session_save",
    "tools.reset_columns",
    "tools.go_to_line",
    "tools.find",
    "tools.copy_cells",
    "tools.select_column_values",
    "tools.select_first_row",
    "tools.select_last_row",
    "tools.select_first_column",
    "tools.select_last_column",
    "tools.tag",
    "tools.next_tagged",
    "tools.clear_filters",
    "tools.clear_groups",
    "tools.collapse_groups",
    "tools.expand_groups",
    "tools.apply_value_filter",
    "tabs.close_tab",
    "tabs.close_all",
    "tabs.open_files",
    "view.details_pane",
];

/// Items whose feature a later milestone builds. They stay disabled (present, as in TLE) until
/// then: remove an id here when its milestone lands. Nothing is left. Settings, Plugins, Quick
/// help, and About work with or without a tab. Global format rules and Legend work with or without a tab (the
/// Global format rules window opens with no file, and Copy rules from the selected tab then
/// reports that there is no tab). Show Details and the Details pane work: Show Details follows SuperTimeline tabs. Edit ▸ Copy
/// is not here and not in `NEEDS_TAB`: text fields copy with no tab open.
pub const LATER: &[&str] = &[];

/// One open file in the Tabs ▸ Open files submenu.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct OpenFile {
    pub id: String,
    pub path: String,
}

/// What the menu needs to know about the UI, sent by `set_menu_state` on every change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuState {
    pub open_tabs: usize,
    /// The open files' full paths, sorted (B-10), for the Open files submenu.
    #[serde(default)]
    pub open_files: Vec<OpenFile>,
    /// The active tab is a SuperTimeline file (D-04, D-19).
    pub super_timeline: bool,
    /// B-08: a tab was closed and not yet reopened.
    pub can_reopen: bool,
    pub copy_column_headers: bool,
    pub copy_right_click: bool,
    pub multiline_tabs: bool,
    pub debug_messages: bool,
    pub details_pane: bool,
}

/// Which items are enabled for `s`: item id to enabled. Items not named stay as they are.
pub fn enablement(s: &MenuState) -> Vec<(&'static str, bool)> {
    let has_tab = s.open_tabs > 0;
    let mut v: Vec<(&'static str, bool)> = NEEDS_TAB
        .iter()
        .map(|id| (*id, has_tab && !LATER.contains(id)))
        .collect();
    v.extend(
        LATER
            .iter()
            .filter(|id| !NEEDS_TAB.contains(id))
            .map(|id| (*id, false)),
    );
    if !LATER.contains(&"tools.show_details") {
        v.push(("tools.show_details", has_tab && s.super_timeline));
    }
    v.push(("file.reopen", s.can_reopen));
    v
}

/// Menu id prefix of one entry of the Open files submenu; the rest is the UI's tab id.
pub const OPEN_FILE_PREFIX: &str = "tabs.open_file:";

/// The Open files label with the live count (SPEC M10 item 8).
pub fn open_files_label(n: usize) -> String {
    format!("Open files ({n})")
}

fn find_item<R: Runtime>(items: Vec<MenuItemKind<R>>, id: &str) -> Option<MenuItemKind<R>> {
    for it in items {
        if it.id().0 == id {
            return Some(it);
        }
        if let MenuItemKind::Submenu(sub) = &it
            && let Some(f) = sub.items().ok().and_then(|i| find_item(i, id))
        {
            return Some(f);
        }
    }
    None
}

fn item_of<R: Runtime>(app: &AppHandle<R>, id: &str) -> Option<MenuItemKind<R>> {
    find_item(app.menu()?.items().ok()?, id)
}

fn set_enabled<R: Runtime>(app: &AppHandle<R>, id: &str, on: bool) {
    match item_of(app, id) {
        Some(MenuItemKind::MenuItem(i)) => {
            let _ = i.set_enabled(on);
        }
        Some(MenuItemKind::Icon(i)) => {
            let _ = i.set_enabled(on);
        }
        Some(MenuItemKind::Check(i)) => {
            let _ = i.set_enabled(on);
        }
        Some(MenuItemKind::Submenu(i)) => {
            let _ = i.set_enabled(on);
        }
        _ => {}
    }
}

fn set_checked<R: Runtime>(app: &AppHandle<R>, id: &str, on: bool) {
    if let Some(MenuItemKind::Check(i)) = item_of(app, id) {
        let _ = i.set_checked(on);
    }
}

/// Full paths in the culture compare (B-10): the collation the grid's text sort uses.
pub fn sorted_paths(mut paths: Vec<String>) -> Vec<String> {
    paths.sort_by(|a, b| timeline_reviewer_query::collate::compare(a, b));
    paths
}

/// Applies the UI's menu state. A state equal to the last one applied does nothing: a selection
/// change in the grid does not change the menu, and rebuilding items is not free.
pub fn apply_state<R: Runtime>(app: &AppHandle<R>, s: &MenuState) {
    if let Some(sh) = app.try_state::<Arc<Shared>>()
        && !sh.menu_changed(s)
    {
        return;
    }
    for (id, on) in enablement(s) {
        set_enabled(app, id, on);
    }
    // ⌘W closes a focused Quick Help, Settings, Find, Cell, or Details window with no tab open.
    set_enabled(
        app,
        "tabs.close_tab",
        close_tab_enabled(s.open_tabs, focused_window(app).is_some()),
    );
    if let Some(MenuItemKind::Submenu(sub)) = item_of(app, "tabs.open_files") {
        let _ = sub.set_text(open_files_label(s.open_tabs));
        for old in sub.items().unwrap_or_default() {
            let _ = sub.remove(&old);
        }
        let mut files = s.open_files.clone();
        files.sort_by(|a, b| timeline_reviewer_query::collate::compare(&a.path, &b.path));
        for f in &files {
            if let Ok(it) = MenuItem::with_id(
                app,
                format!("{OPEN_FILE_PREFIX}{}", f.id),
                &f.path,
                true,
                None::<&str>,
            ) {
                let _ = sub.append(&it);
            }
        }
    }
    set_checked(app, "tools.copy_column_headers", s.copy_column_headers);
    set_checked(app, "tools.copy_on_right_click", s.copy_right_click);
    set_checked(app, "tools.multiline_tabs", s.multiline_tabs);
    set_checked(app, "view.debug_messages", s.debug_messages);
    set_checked(app, "view.details_pane", s.details_pane);
}

/// Startup state: no tabs, and the saved toggles.
pub fn apply_settings<R: Runtime>(app: &AppHandle<R>, t: &TleSettings) {
    apply_state(
        app,
        &MenuState {
            copy_column_headers: t.copy_column_headers,
            copy_right_click: t.copy_right_click,
            multiline_tabs: t.multiline_tabs,
            details_pane: t.details_pane.unwrap_or(false),
            ..MenuState::default()
        },
    );
}

/// The skin item's name in `TLE_settings.xml` (D-12): Light, Dark, and System map to the
/// DevExpress names TLE writes.
fn skin_name(id: &str) -> Option<&'static str> {
    match id {
        "tools.skin_system" => Some(theme_for_appearance("system")),
        "tools.skin_light" => Some(theme_for_appearance("light")),
        "tools.skin_dark" => Some(theme_for_appearance("dark")),
        _ => None,
    }
}

/// The window theme a saved skin name stands for (A-04): `None` follows the system.
pub fn theme_of_setting(theme: &str) -> Option<Theme> {
    match appearance_for_theme(theme) {
        "dark" => Some(Theme::Dark),
        "system" => None,
        _ => Some(Theme::Light),
    }
}

/// Applies a saved skin to every window.
pub fn apply_theme<R: Runtime>(app: &AppHandle<R>, theme: &str) {
    let t = theme_of_setting(theme);
    for (_, w) in app.webview_windows() {
        let _ = w.set_theme(t);
    }
}

pub fn on_event<R: Runtime>(app: &AppHandle<R>, event: MenuEvent) {
    click(app, event.id().0.as_str());
}

/// File ▸ Open and Session ▸ Open run the native panels here (O-23: title "Select files to
/// open", multi-select, no type filter). Skins set the theme and keep the choice for the exit
/// write. Everything else goes to the webview as a menu event.
pub fn click<R: Runtime>(app: &AppHandle<R>, id: &str) {
    let shared = app.try_state::<Arc<Shared>>().map(|s| s.inner().clone());
    // An export's save panel and writing are modal in TLE: the open panels do not show meanwhile
    // (paths that arrive another way wait in `deliver` until the export ends).
    if matches!(id, "file.open" | "file.session_open")
        && shared.as_ref().is_some_and(|s| s.export_busy())
    {
        return;
    }
    match id {
        "file.open" => {
            let (app2, sh) = (app.clone(), shared);
            dialogs::pick_files(app, "Select files to open", move |picked| {
                if let Some(sh) = sh {
                    crate::opens::deliver(&app2, &sh, crate::opens::from_panel(picked));
                }
            });
            return;
        }
        "file.session_open" => {
            let (app2, sh) = (app.clone(), shared);
            dialogs::pick_session(app, "Select a session", move |picked| {
                if let (Some(p), Some(sh)) = (picked, sh) {
                    crate::opens::deliver(&app2, &sh, crate::opens::from_session_panel(p));
                }
            });
            return;
        }
        // File ▸ Exit (Linux): the same path as closing the main window, so the exit prompts
        // run (lib.rs turns that close into `request_exit`). It works from any focused window.
        "file.exit" => {
            if let Some(w) = app.get_webview_window(MAIN_LABEL) {
                let _ = w.close();
            }
            return;
        }
        // Settings (⌘, on macOS; Tools ▸ Settings… on Linux): the app-only settings window.
        "app.settings" => {
            let _ = crate::settings_window::show(app);
            return;
        }
        // Help ▸ Quick help: a new window per click, as TLE opens a new form.
        "help.quick_help" => {
            let _ = crate::help_windows::show_quick_help(app);
            return;
        }
        // Tools ▸ Find (S-07): the Find across files window is native-side; no webview event.
        "tools.find" => {
            let _ = crate::find_window::show(app);
            return;
        }
        _ => {}
    }
    if let Some(name) = skin_name(id) {
        if let Some(sh) = &shared {
            let mut t = sh.engine.tle_settings();
            t.theme = name.to_owned();
            sh.engine.update_tle_settings(t);
        }
        apply_theme(app, name);
    }
    // The menu is shared by every window, but a command belongs to the window that has focus: the
    // main window's shortcuts must not fire while another form is in front (as in TLE).
    let focus = focused_window(app);
    match route(id, focus.as_deref()) {
        Route::Window(label) => {
            let _ = app.emit_to(label.as_str(), NATIVE_EVENT_NAME, menu_event(id));
        }
        Route::Main => {
            // The command is a dialog in the main window, so that window comes forward first.
            if let Some(w) = app.get_webview_window(MAIN_LABEL) {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
            let _ = app.emit_to(MAIN_LABEL, NATIVE_EVENT_NAME, menu_event(id));
        }
        Route::Close(label) => {
            if let Some(w) = app.get_webview_window(&label) {
                let _ = w.close();
            }
        }
        Route::Ignore => {}
    }
}

const MAIN_LABEL: &str = "main";

/// Where a menu click goes. Every event is sent to one window by label, never broadcast: a
/// window other than the target must not act on a command (two clipboard writes from one ⌘C).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// That window only.
    Window(String),
    /// The main window, brought forward first: an app-level command that shows a dialog there.
    Main,
    /// Close (or, for the Find and Details windows, hide) that window: ⌘W.
    Close(String),
    /// Nobody: a grid or tab command while another window has focus.
    Ignore,
}

/// Commands that belong to the app, not to a tab: they run whichever window has focus. The ones
/// that show a dialog in the main window bring it forward (`Route::Main`). File ▸ Open, Session ▸
/// Open, Settings, Find, and Quick help run natively in `click` before routing, so they are not
/// listed.
pub const APP_LEVEL: &[&str] = &[
    "app.about",
    "help.about",
    "help.legend",
    "view.plugins",
    "view.messages",
    "view.debug_messages",
    "tools.global_format_rules",
];

/// Check items that are app or view settings, not grid commands. muda flips the checkmark before
/// it sends the click, so the click must always reach the main webview (which owns the setting
/// and re-sends the menu state); ignoring it would leave the mark opposite to the real value.
/// `view.debug_messages` is also in `APP_LEVEL` (it brings the Messages dialog forward).
pub const CHECK_ITEMS: &[&str] = &[
    "tools.copy_on_right_click",
    "tools.copy_column_headers",
    "tools.multiline_tabs",
    "view.details_pane",
    "view.debug_messages",
];

/// The label of the focused window when it is not the main one (Find, Cell contents, Details).
fn focused_window<R: Runtime>(app: &AppHandle<R>) -> Option<String> {
    app.webview_windows()
        .into_iter()
        .find(|(l, w)| {
            l.as_str() != "main"
                && w.is_visible().unwrap_or(false)
                && w.is_focused().unwrap_or(false)
        })
        .map(|(l, _)| l)
}

/// Routes a menu id by the focused window (`None`: the main window). Skins reach the main window
/// whoever has focus (the theme itself is applied to every window natively). With another window
/// in front: Copy goes to it alone, ⌘W closes it, app-level commands run (`APP_LEVEL`), and grid and
/// tab commands are ignored.
pub fn route(id: &str, focused: Option<&str>) -> Route {
    route_on(cfg!(target_os = "linux"), id, focused)
}

/// `route` for a named platform, so a test can check both. On Linux, Tools ▸ Copy selected cells
/// is the Copy command (it carries Ctrl+C and there is no Edit menu), so it routes as Copy does.
/// On macOS ⌘C belongs to Edit ▸ Copy and the Tools item routes as any tab command.
fn route_on(linux: bool, id: &str, focused: Option<&str>) -> Route {
    let id = if linux { canonical_id(id) } else { id };
    if skin_name(id).is_some() {
        return Route::Window(MAIN_LABEL.to_owned());
    }
    let Some(label) = focused else {
        return Route::Window(MAIN_LABEL.to_owned());
    };
    match id {
        "edit.copy" => Route::Window(label.to_owned()),
        "tabs.close_tab" => Route::Close(label.to_owned()),
        _ if APP_LEVEL.contains(&id) => Route::Main,
        // Settings toggles reach the main webview without moving focus (see `CHECK_ITEMS`).
        _ if CHECK_ITEMS.contains(&id) => Route::Window(MAIN_LABEL.to_owned()),
        _ => Route::Ignore,
    }
}

/// The theme a window gets when it is created: the saved skin (`None` follows the system).
pub fn saved_theme<R: Runtime>(app: &AppHandle<R>) -> Option<Theme> {
    app.try_state::<Arc<Shared>>()
        .and_then(|s| theme_of_setting(&s.engine.tle_settings().theme))
}

/// Close current tab is enabled with no tab open while another window has focus, so ⌘W can close
/// that window. With the main window focused it follows the open tabs (A-10).
pub fn close_tab_enabled(open_tabs: usize, aux_focused: bool) -> bool {
    open_tabs > 0 || aux_focused
}

/// Re-applies the Close current tab item after focus moved to or from another window.
pub fn sync_close_item<R: Runtime>(app: &AppHandle<R>, aux_focused: bool) {
    let tabs = app
        .try_state::<Arc<Shared>>()
        .and_then(|s| s.last_menu_state())
        .map_or(0, |s| s.open_tabs);
    set_enabled(app, "tabs.close_tab", close_tab_enabled(tabs, aux_focused));
}

#[cfg(test)]
mod tests {
    use super::*;

    // The tests below that predate the Linux table check the macOS menu and its keys whatever
    // platform runs them; these two shadow the build's active table. The Linux tests name
    // `SHORTCUTS_LINUX` and `build_linux` directly.
    const SHORTCUTS: &[(&str, &str)] = SHORTCUTS_MACOS;

    fn accel_for(id: &str) -> Option<&'static str> {
        SHORTCUTS.iter().find(|(i, _)| *i == id).map(|(_, a)| *a)
    }

    /// Accelerators macOS's predefined items already own in this menu bar.
    const PREDEFINED: &[&str] = &[
        "CmdOrCtrl+Z",       // Undo
        "CmdOrCtrl+Shift+Z", // Redo
        "CmdOrCtrl+X",       // Cut
        "CmdOrCtrl+V",       // Paste
        "CmdOrCtrl+A",       // Select All
        "CmdOrCtrl+Q",       // Quit
        "CmdOrCtrl+H",       // Hide
        "CmdOrCtrl+Alt+H",   // Hide Others
        "CmdOrCtrl+M",       // Minimize
    ];

    fn normalize(accel: &str) -> Vec<String> {
        let mut parts: Vec<String> = accel
            .split('+')
            .map(|p| match p.to_ascii_lowercase().as_str() {
                "cmd" | "command" | "cmdorctrl" | "commandorcontrol" | "super" | "meta" => {
                    "cmd".to_owned()
                }
                "control" | "ctrl" => "ctrl".to_owned(),
                "option" | "alt" => "alt".to_owned(),
                other => other.to_owned(),
            })
            .collect();
        parts.sort();
        parts
    }

    #[test]
    fn shortcut_table_has_no_duplicate_accelerators_or_ids() {
        let mut seen = std::collections::HashMap::new();
        for accel in PREDEFINED {
            seen.insert(normalize(accel), "a predefined macOS item");
        }
        for (id, accel) in SHORTCUTS {
            if let Some(other) = seen.insert(normalize(accel), *id) {
                panic!("{id} and {other} share {accel}");
            }
        }
        let mut ids: Vec<_> = SHORTCUTS.iter().map(|(i, _)| *i).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), SHORTCUTS.len());
    }

    #[test]
    fn shortcuts_match_spec_3_11() {
        let expected = [
            ("file.open", "CmdOrCtrl+O"),
            ("file.reopen", "CmdOrCtrl+Shift+T"),
            ("file.session_open", "CmdOrCtrl+Alt+2"),
            ("tabs.close_tab", "CmdOrCtrl+W"),
            ("tabs.close_all", "CmdOrCtrl+Alt+W"),
            ("tools.find", "CmdOrCtrl+F"),
            ("edit.copy", "CmdOrCtrl+C"),
            ("tools.collapse_groups", "CmdOrCtrl+K"),
            ("tools.expand_groups", "CmdOrCtrl+Shift+M"),
            ("tools.clear_groups", "CmdOrCtrl+Shift+E"),
            ("tools.tag", "CmdOrCtrl+T"),
            ("tools.next_tagged", "CmdOrCtrl+N"),
            ("tools.go_to_line", "CmdOrCtrl+G"),
            ("tools.clear_filters", "CmdOrCtrl+E"),
            ("tools.apply_value_filter", "CmdOrCtrl+Shift+F"),
            ("tools.reset_columns", "CmdOrCtrl+R"),
            ("tools.show_details", "CmdOrCtrl+D"),
            ("tools.select_column_values", "CmdOrCtrl+Shift+A"),
            ("app.settings", "CmdOrCtrl+,"),
        ];

        assert_eq!(SHORTCUTS.len(), expected.len(), "a shortcut not in §3.11");
        for (id, accel) in expected {
            assert_eq!(accel_for(id), Some(accel), "{id}");
        }
        // ⌘W belongs to Close current tab alone; there is no Close Window item.
        assert!(SHORTCUTS.iter().all(|(i, _)| !i.contains("window")));
    }

    #[test]
    fn copy_selected_cells_reports_the_edit_copy_command() {
        let id = |e: NativeEvent| match e {
            NativeEvent::Menu { id } => id,
            other => panic!("{other:?}"),
        };
        assert_eq!(id(menu_event("tools.copy_cells")), "edit.copy");
        assert_eq!(id(menu_event("tools.find")), "tools.find");
    }

    #[test]
    fn menu_clicks_follow_the_focused_window() {
        // The main window (or none) gets everything, by label: no menu event is a broadcast.
        let main = || Route::Window("main".into());
        assert_eq!(route("tabs.close_tab", None), main());
        assert_eq!(route("tools.tag", None), main());
        assert_eq!(route("edit.copy", None), main());
        // The Find window: Copy is its own, ⌘W closes it, tab commands do nothing, skins apply.
        assert_eq!(
            route("edit.copy", Some("find")),
            Route::Window("find".into())
        );
        assert_eq!(
            route("tabs.close_tab", Some("find")),
            Route::Close("find".into())
        );
        for id in [
            "tools.clear_filters",
            "tools.tag",
            "tools.reset_columns",
            "tabs.close_all",
            "file.export_csv",
        ] {
            assert_eq!(route(id, Some("find")), Route::Ignore, "{id}");
        }
        assert_eq!(route("tools.skin_dark", Some("find")), main());
        // Cell contents, Details, Quick Help, and Settings windows follow the same rule (Copy
        // reaches that window alone).
        for label in ["cell-viewer-3", "super-details", "quick-help-2", "settings"] {
            assert_eq!(route("edit.copy", Some(label)), Route::Window(label.into()));
            assert_eq!(
                route("tabs.close_tab", Some(label)),
                Route::Close(label.into())
            );
            assert_eq!(route("tools.tag", Some(label)), Route::Ignore);
        }
    }

    #[test]
    fn a_focused_extra_window_does_not_swallow_app_level_commands() {
        // About (both menus), Plugins, Legend, Messages, the debug toggle, and Global format rules
        // run from any window, in the main window brought forward.
        for label in [
            "quick-help-1",
            "settings",
            "find",
            "super-details",
            "cell-viewer-4",
        ] {
            for id in APP_LEVEL {
                assert_eq!(route(id, Some(label)), Route::Main, "{id} from {label}");
            }
        }
        for id in ["app.about", "help.about", "view.plugins", "help.legend"] {
            assert!(APP_LEVEL.contains(&id), "{id}");
        }
        // With the main window in front they reach it without moving anything.
        assert_eq!(route("app.about", None), Route::Window("main".into()));
    }

    #[test]
    fn every_check_item_reaches_the_main_window_from_any_focus() {
        // muda flips a check item's mark before sending the click, so an ignored click would
        // leave the mark opposite to the setting. Every `check(` id in the menu builder must be
        // routed to the main window whatever has focus.
        let src = include_str!("menu.rs");
        // Only the code above this module: the test's own text must not match.
        let src = src.split("mod tests {").next().unwrap_or(src);
        let built: Vec<&str> = src
            .split("&check(")
            .skip(1)
            .filter_map(|chunk| {
                let rest = chunk.split('"').nth(1)?;
                Some(rest)
            })
            .collect();
        assert!(built.len() >= 5, "found only {built:?}");
        for id in &built {
            assert!(
                CHECK_ITEMS.contains(id),
                "{id} is a check item not in CHECK_ITEMS"
            );
        }
        for id in CHECK_ITEMS {
            assert!(
                built.contains(id),
                "{id} is in CHECK_ITEMS but not built as a check"
            );
            for label in [
                "find",
                "settings",
                "super-details",
                "cell-viewer-2",
                "quick-help-1",
            ] {
                let r = route(id, Some(label));
                assert!(
                    r == Route::Main || r == Route::Window("main".into()),
                    "{id} from {label}: {r:?}"
                );
            }
        }
    }

    #[test]
    fn every_app_level_command_is_a_menu_item_and_no_grid_command_is_app_level() {
        for id in APP_LEVEL {
            assert!(
                !NEEDS_TAB.contains(id),
                "{id} needs a tab, so it is not app-level"
            );
        }
        // Natively handled commands run before routing and are never listed.
        for id in [
            "file.open",
            "file.session_open",
            "app.settings",
            "tools.find",
            "help.quick_help",
        ] {
            assert!(!APP_LEVEL.contains(&id), "{id}");
        }
    }

    #[test]
    fn close_current_tab_stays_enabled_while_an_extra_window_has_focus() {
        // No tab: disabled with the main window in front (A-10), enabled for ⌘W with another in front.
        assert!(!close_tab_enabled(0, false));
        assert!(close_tab_enabled(0, true));
        assert!(close_tab_enabled(2, false));
        assert!(close_tab_enabled(2, true));
        // The item is in the A-10 list and ⌘W is its accelerator, so a disabled item never sends it.
        assert!(NEEDS_TAB.contains(&"tabs.close_tab"));
        assert_eq!(accel_for("tabs.close_tab"), Some("CmdOrCtrl+W"));
    }

    #[test]
    fn every_window_builder_creates_its_window_with_the_saved_skin() {
        // A window made after a skin change must open in that skin (A-04): each builder passes
        // `menu::saved_theme`.
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut builders = 0;
        let mut themed = 0;
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let src = std::fs::read_to_string(&p).unwrap();
            // Skip this module's test text.
            let body = src.split("#[cfg(test)]").next().unwrap_or(&src);
            builders += body.matches("WebviewWindowBuilder::new(").count();
            themed += body
                .matches(".theme(crate::menu::saved_theme(app))")
                .count();
            themed += body.matches(".theme(theme)").count();
        }
        assert!(builders >= 5, "{builders} builders found");
        assert_eq!(builders, themed, "a window builder sets no theme");
    }

    #[test]
    fn menu_click_payload_is_the_native_menu_event() {
        let json = serde_json::to_value(menu_event("file.open")).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"event": "menu", "id": "file.open"})
        );
    }

    #[test]
    fn no_tabs_disables_every_a10_item_and_a_tab_enables_them() {
        let none = enablement(&MenuState::default());
        let get =
            |v: &[(&str, bool)], id: &str| v.iter().find(|(i, _)| *i == id).map(|(_, on)| *on);
        for id in NEEDS_TAB {
            assert_eq!(get(&none, id), Some(false), "{id}");
        }
        let one = enablement(&MenuState {
            open_tabs: 1,
            ..MenuState::default()
        });
        for id in NEEDS_TAB {
            // Items a later milestone owns stay disabled even with a tab (LATER).
            assert_eq!(get(&one, id), Some(!LATER.contains(id)), "{id}");
        }
    }

    #[test]
    fn settings_legend_help_plugins_and_global_rules_are_never_named_by_enablement() {
        // Settings opens its window with or without a tab, so `enablement` never names it.
        // Legend and Global format rules are not named either: they stay enabled.
        for s in [
            MenuState::default(),
            MenuState {
                open_tabs: 2,
                super_timeline: true,
                ..MenuState::default()
            },
        ] {
            let v = enablement(&s);
            for id in [
                "app.settings",
                "help.legend",
                "help.quick_help",
                "help.about",
                "app.about",
                "view.plugins",
                "tools.global_format_rules",
            ] {
                assert!(v.iter().all(|(i, _)| *i != id), "{id} stays enabled");
            }
        }
    }

    #[test]
    fn edit_copy_is_never_tab_gated_so_text_fields_copy_with_no_tab() {
        assert!(!NEEDS_TAB.contains(&"edit.copy"));
        assert!(!LATER.contains(&"edit.copy"));
        assert!(
            enablement(&MenuState::default())
                .iter()
                .all(|(i, _)| *i != "edit.copy")
        );
    }

    #[test]
    fn open_files_sort_by_the_culture_compare_not_ordinal() {
        // Ordinal puts "B" (0x42) before "a" (0x61); the culture compare puts a, A, b, B.
        let got = sorted_paths(vec![
            "/B".into(),
            "/b".into(),
            "/a".into(),
            "/A".into(),
            "/é".into(),
            "/f".into(),
        ]);
        assert_eq!(got, ["/a", "/A", "/b", "/B", "/é", "/f"]);
        let mut ordinal = vec!["/B".to_string(), "/a".to_string()];
        ordinal.sort();
        assert_eq!(ordinal, ["/B", "/a"]);
    }

    #[test]
    fn saved_skins_map_to_window_themes_and_light_is_the_default() {
        assert_eq!(theme_of_setting("Office 2019 Colorful"), Some(Theme::Light));
        assert_eq!(theme_of_setting("Office 2019 Black"), Some(Theme::Dark));
        assert_eq!(theme_of_setting("System"), None);
        assert_eq!(
            theme_of_setting(&TleSettings::default().theme),
            Some(Theme::Light)
        );
        assert_eq!(skin_name("tools.skin_dark"), Some("Office 2019 Black"));
        assert_eq!(skin_name("tools.skin_system"), Some("System"));
        assert_eq!(skin_name("tools.find"), None);
    }

    #[test]
    fn reopen_follows_the_closed_tab_flag_and_the_label_shows_the_count() {
        let re = |s: MenuState| {
            enablement(&s)
                .into_iter()
                .find(|(i, _)| *i == "file.reopen")
                .unwrap()
                .1
        };
        assert!(!re(MenuState::default()));
        assert!(re(MenuState {
            can_reopen: true,
            ..MenuState::default()
        }));
        assert_eq!(open_files_label(0), "Open files (0)");
        assert_eq!(open_files_label(12), "Open files (12)");
    }

    #[test]
    fn needs_tab_items_all_exist_in_the_menu_tree_and_f3_is_unclaimed() {
        let src = include_str!("menu.rs");
        for id in NEEDS_TAB {
            assert!(src.contains(&format!("\"{id}\"")), "{id}");
        }
        assert!(SHORTCUTS.iter().all(|(_, a)| !a.contains("F3")));
    }

    /// The menu tree as `Menu > Submenu > item` texts, with "—" for separators, built from the
    /// source of `build` (a live `Menu` needs a running app). Order and names follow the menus
    /// captured from the Windows original.
    fn tree(menu: &str) -> Vec<String> {
        let src = include_str!("menu.rs");
        let mac = src.find("fn build_macos").unwrap()..src.find("fn build_linux").unwrap();
        tree_in(&src[mac], menu)
    }

    /// The same for the Linux builder.
    fn linux_tree(menu: &str) -> Vec<String> {
        let src = include_str!("menu.rs");
        let from = src.find("fn build_linux").unwrap();
        let to = from + src[from..].find("\n}\n").unwrap();
        tree_in(&src[from..to], menu)
    }

    fn tree_in(src: &str, menu: &str) -> Vec<String> {
        let start = src
            .find(&format!("let {menu} = Submenu::with_items("))
            .or_else(|| src.find(&format!("let {menu} = Submenu::with_id_and_items(")))
            .expect(menu);
        let body = &src[start..src[start..].find("    )?;\n").unwrap() + start];
        let mut out = Vec::new();
        for line in body.lines() {
            let l = line.trim();
            if l == "&[" {
                continue;
            } else if l.starts_with("&sep()") {
                out.push("—".to_string());
            } else if let Some(r) = l.strip_prefix("&item(app, \"") {
                let t = r.split("\", \"").nth(1).unwrap().split('"').next().unwrap();
                out.push(t.to_string());
            } else if l.starts_with("\"")
                && !matches!(
                    l,
                    "\"Tools\","
                        | "\"Tabs\","
                        | "\"View\","
                        | "\"File\","
                        | "\"Select\","
                        | "\"Session\","
                        | "\"Export\","
                        | "\"Help\","
                )
            {
                // a check item's label on its own line
                if !l.contains("tools.") && !l.contains("view.") {
                    out.push(l.trim_matches(|c| c == '"' || c == ',').to_string());
                }
            } else if let Some(r) = l.strip_prefix("&")
                && !r.starts_with("check")
                && !r.starts_with("PredefinedMenuItem")
                && !r.starts_with("item")
            {
                out.push(format!("[{}]", r.trim_end_matches(',')));
            }
        }
        out
    }

    #[test]
    fn tools_menu_matches_the_captured_tle_menu() {
        let t = tree("tools").join(" | ");
        let want = "Find | — | Copy selected cells to clipboard | Copy selected cells on right click | \
Copy column headers on ⌘C | — | Collapse all groups | Expand all groups | — | [select] | — | Tag/untag selected rows | \
Select next tagged row | — | Multiline open tabs | Show Details | Go to line # | Clear filters | Clear groups | \
Apply value as filter | — | Datetime format… | Font… | Font size… | [skins] | — | Reset column widths | — | Global format rules…";
        assert_eq!(t, want);
    }

    #[test]
    fn menu_items_carry_glyphs_where_tle_shows_icons() {
        assert!(crate::icons::glyph_for("tools.find").is_some());
        assert!(crate::icons::glyph_for("file.open").is_some());
    }

    #[test]
    fn select_submenu_has_the_five_items_and_only_the_first_has_an_accelerator() {
        let t = tree("select");
        assert_eq!(
            t,
            [
                "Select all values in current column",
                "Select first row",
                "Select last row",
                "Select first column in current row",
                "Select last column in current row"
            ]
        );
        assert_eq!(
            accel_for("tools.select_column_values"),
            Some("CmdOrCtrl+Shift+A")
        );
        for id in ["first_row", "last_row", "first_column", "last_column"] {
            assert_eq!(accel_for(&format!("tools.select_{id}")), None);
        }
    }

    #[test]
    fn tabs_view_file_and_help_menus_match_the_captured_menus() {
        assert_eq!(
            tree("tabs").join(" | "),
            "Close current tab | Close all tabs | — | [open_files]"
        );
        assert_eq!(
            tree("view").join(" | "),
            "Details pane | Messages | Plugins | Show Debug messages"
        );
        assert_eq!(
            tree("file").join(" | "),
            "Open | Reopen last closed | — | [session] | [export]"
        );
        assert_eq!(tree("session").join(" | "), "Open | Save");
        assert_eq!(tree("export").join(" | "), "Excel | CSV");
        assert_eq!(accel_for("file.session_open"), Some("CmdOrCtrl+Alt+2"));
        assert_eq!(accel_for("file.session_save"), None);
        assert_eq!(tree("help").join(" | "), "Quick help | Legend | About");
        assert_eq!(accel_for("tabs.close_all"), Some("CmdOrCtrl+Alt+W"));
    }

    /// AC-6.4: the duplicate check on the Linux table. No predefined items own keys there.
    #[test]
    fn linux_shortcut_table_has_no_duplicate_accelerators_or_ids() {
        let mut seen = std::collections::HashMap::new();
        for (id, accel) in SHORTCUTS_LINUX {
            if let Some(other) = seen.insert(normalize(accel), *id) {
                panic!("{id} and {other} share {accel}");
            }
        }
        let mut ids: Vec<_> = SHORTCUTS_LINUX.iter().map(|(i, _)| *i).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), SHORTCUTS_LINUX.len());
        // Linux has no Edit menu, so nothing is bound to the Edit ▸ Copy id.
        assert!(SHORTCUTS_LINUX.iter().all(|(i, _)| !i.starts_with("edit.")));
    }

    /// AC-6.4: the Linux keys are TLE's column of the §3.11 table, apart from the D-13 exceptions
    /// (grid-local Ctrl+arrow items, no Settings key).
    #[test]
    fn linux_shortcuts_are_tles_keys() {
        let expected = [
            ("file.open", "Ctrl+O"),
            ("file.reopen", "Ctrl+Shift+T"),
            ("file.session_open", "Alt+2"),
            ("tabs.close_tab", "Ctrl+W"),
            ("tabs.close_all", "Ctrl+Q"),
            ("tools.find", "Ctrl+F"),
            ("tools.copy_cells", "Ctrl+C"),
            ("tools.collapse_groups", "Ctrl+K"),
            ("tools.expand_groups", "Ctrl+M"),
            ("tools.clear_groups", "Ctrl+Shift+E"),
            ("tools.tag", "Ctrl+T"),
            ("tools.next_tagged", "Ctrl+N"),
            ("tools.go_to_line", "Ctrl+G"),
            ("tools.clear_filters", "Ctrl+E"),
            ("tools.apply_value_filter", "Ctrl+Shift+F"),
            ("tools.reset_columns", "Ctrl+R"),
            ("tools.show_details", "Ctrl+D"),
            ("tools.select_column_values", "Ctrl+Shift+A"),
        ];
        assert_eq!(SHORTCUTS_LINUX.len(), expected.len(), "a key not in §3.11");
        for (id, accel) in expected {
            let got = SHORTCUTS_LINUX
                .iter()
                .find(|(i, _)| *i == id)
                .map(|(_, a)| *a);
            assert_eq!(got, Some(accel), "{id}");
        }
        for id in [
            "app.settings",
            "tools.select_first_row",
            "tools.select_last_row",
            "tools.select_first_column",
            "tools.select_last_column",
            "file.exit",
            "file.session_save",
        ] {
            assert!(SHORTCUTS_LINUX.iter().all(|(i, _)| *i != id), "{id}");
        }
        assert!(SHORTCUTS_LINUX.iter().all(|(_, a)| !a.contains("F3")));
        // The accelerators are literal Ctrl and Alt, never the macOS ⌘ or its aliases.
        assert!(SHORTCUTS_LINUX.iter().all(|(_, a)| !a.contains("Cmd")));
        // Every id in the table is an item of the Linux menu.
        let src = include_str!("menu.rs");
        let from = src.find("fn build_linux").unwrap();
        let linux = &src[from..from + src[from..].find("\n}\n").unwrap()];
        for (id, _) in SHORTCUTS_LINUX {
            assert!(linux.contains(&format!("\"{id}\"")), "{id} not in the menu");
        }
    }

    #[test]
    fn linux_menu_bar_is_tles_with_exit_and_settings_last() {
        let src = include_str!("menu.rs");
        let from = src.find("fn build_linux").unwrap();
        let linux = &src[from..from + src[from..].find("\n}\n").unwrap()];
        assert!(
            linux.contains("Menu::with_items(app, &[&file, &tools, &tabs, &view, &help])"),
            "the bar is File, Tools, Tabs, View, Help"
        );
        for banned in [
            "PredefinedMenuItem::services",
            "PredefinedMenuItem::quit",
            "PredefinedMenuItem::undo",
            "PredefinedMenuItem::minimize",
            "\"app.about\"",
            "\"edit.copy\"",
            "HELP_SUBMENU_ID",
            "WINDOW_SUBMENU_ID",
        ] {
            assert!(!linux.contains(banned), "{banned} in the Linux menu");
        }
        assert_eq!(
            linux_tree("file").join(" | "),
            "Open | Reopen last closed | — | [session] | [export] | — | Exit"
        );
        assert_eq!(linux_tree("session").join(" | "), "Open | Save");
        assert_eq!(linux_tree("export").join(" | "), "Excel | CSV");
        assert_eq!(
            linux_tree("tabs").join(" | "),
            "Close current tab | Close all tabs | — | [open_files]"
        );
        assert_eq!(
            linux_tree("view").join(" | "),
            "Details pane | Messages | Plugins | Show Debug messages"
        );
        assert_eq!(
            linux_tree("help").join(" | "),
            "Quick help | Legend | About"
        );
        // About is Help's alone.
        assert_eq!(linux.matches("\"About\"").count(), 1);
    }

    #[test]
    fn linux_tools_menu_is_tles_with_settings_last_and_unbound() {
        let t = linux_tree("tools");
        assert_eq!(
            t.join(" | "),
            "Find | — | Copy selected cells to clipboard | Copy selected cells on right click | \
Copy column headers on CTRL-C | — | Collapse all groups | Expand all groups | — | [select] | — | Tag/untag selected rows | \
Select next tagged row | — | Multiline open tabs | Show Details | Go to line # | Clear filters | Clear groups | \
Apply value as filter | — | Datetime format… | Font… | Font size… | [skins] | — | Reset column widths | — | \
Global format rules… | — | Settings…"
        );
        assert_eq!(t.last().map(String::as_str), Some("Settings…"));
        assert!(SHORTCUTS_LINUX.iter().all(|(i, _)| *i != "app.settings"));
        assert_eq!(
            linux_tree("select").join(" | "),
            "Select all values in current column | Select first row | Select last row | \
Select first column in current row | Select last column in current row"
        );
        // Copy is the Tools item's job on Linux: it carries Ctrl+C and runs the Copy command.
        assert_eq!(
            SHORTCUTS_LINUX
                .iter()
                .find(|(i, _)| *i == "tools.copy_cells"),
            Some(&("tools.copy_cells", "Ctrl+C"))
        );
        assert_eq!(canonical_id("tools.copy_cells"), "edit.copy");
    }

    /// Linux: Tools ▸ Copy selected cells reaches a focused extra window like Copy does, so
    /// Ctrl+C in the Find box copies its text (AC-6.5). macOS: it stays a tab command that an
    /// extra window ignores, as before; Edit ▸ Copy carries ⌘C there.
    #[test]
    fn copy_selected_cells_routes_per_platform() {
        assert_eq!(
            route_on(true, "tools.copy_cells", Some("find")),
            Route::Window("find".into())
        );
        assert_eq!(
            route_on(false, "tools.copy_cells", Some("find")),
            Route::Ignore
        );
        for linux in [true, false] {
            assert_eq!(
                route_on(linux, "tools.copy_cells", None),
                Route::Window("main".into())
            );
            assert_eq!(
                route_on(linux, "edit.copy", Some("find")),
                Route::Window("find".into())
            );
        }
    }

    /// File ▸ Exit is handled natively before routing, so it works from any window and is never
    /// gated on a tab.
    #[test]
    fn exit_runs_natively_and_is_never_tab_gated() {
        assert!(!APP_LEVEL.contains(&"file.exit"));
        assert!(!NEEDS_TAB.contains(&"file.exit"));
        assert!(!LATER.contains(&"file.exit"));
        let src = include_str!("menu.rs");
        assert!(src.contains("\"file.exit\" => {"));
    }

    #[test]
    fn edit_menu_text_commands_are_the_native_predefined_items_and_only_copy_is_custom() {
        // Cut, Paste, Select All, Undo, and Redo are macOS responder-chain items, so they act on the
        // focused text field (Go to line, the font panel). Copy is ours (field text or grid cells).
        let src = include_str!("menu.rs");
        let from = src.find("let edit = Submenu::with_items(").unwrap();
        let edit = &src[from..from + src[from..].find("    )?;\n").unwrap()];
        assert_eq!(edit.matches("PredefinedMenuItem::").count(), 5, "{edit}");
        assert_eq!(
            edit.matches("&item(app, ").count(),
            1,
            "only Copy is custom"
        );
        for p in ["undo", "redo", "cut", "paste", "select_all"] {
            assert!(
                src.contains(&format!("PredefinedMenuItem::{p}(app, None)")),
                "{p}"
            );
        }
        assert_eq!(accel_for("edit.copy"), Some("CmdOrCtrl+C"));
        for custom in ["edit.cut", "edit.paste", "edit.select_all"] {
            assert_eq!(accel_for(custom), None, "{custom}");
        }
    }

    #[test]
    fn tagging_items_and_the_details_pane_follow_open_tabs() {
        let get = |s: &MenuState, id: &str| {
            enablement(s)
                .iter()
                .find(|(i, _)| *i == id)
                .map(|(_, e)| *e)
        };
        let none = MenuState::default();
        let one = MenuState {
            open_tabs: 1,
            ..MenuState::default()
        };
        // M14: Tag and Select next tagged work, so they follow the tab count like A-10 says.
        // Tools ▸ Previous tagged is not in TLE (T-04), so there is no such item.
        for id in ["tools.tag", "tools.next_tagged"] {
            assert!(!LATER.contains(&id), "{id}");
            assert_eq!(get(&none, id), Some(false), "{id}");
            assert_eq!(get(&one, id), Some(true), "{id}");
        }
        // M11: Clear filters and Apply value as filter follow the tab count (Clear filters is
        // enabled with any tab open, filter or not).
        for id in ["tools.clear_filters", "tools.apply_value_filter"] {
            assert!(!LATER.contains(&id), "{id}");
            assert_eq!(get(&none, id), Some(false), "{id}");
            assert_eq!(get(&one, id), Some(true), "{id}");
        }
        // M17: Export follows the tab count (E-01: disabled with no tabs).
        for id in ["file.export_excel", "file.export_csv"] {
            assert!(!LATER.contains(&id), "{id}");
            assert_eq!(get(&none, id), Some(false), "{id}");
            assert_eq!(get(&one, id), Some(true), "{id}");
        }
        // M12: Find follows the tab count.
        assert!(!LATER.contains(&"tools.find"));
        assert_eq!(get(&none, "tools.find"), Some(false));
        assert_eq!(get(&one, "tools.find"), Some(true));
        // M16: the Details pane follows the tab count (D-01).
        assert!(!LATER.contains(&"view.details_pane"));
        assert_eq!(get(&none, "view.details_pane"), Some(false));
        assert_eq!(get(&one, "view.details_pane"), Some(true));
    }

    /// D-04, D-19: Show Details is enabled only while a SuperTimeline tab is active, and disabled
    /// (not hidden) for every other kind of tab and with no tab.
    #[test]
    fn show_details_follows_super_timeline_tabs() {
        let get = |s: &MenuState| {
            enablement(s)
                .iter()
                .find(|(i, _)| *i == "tools.show_details")
                .map(|(_, e)| *e)
        };
        assert!(!LATER.contains(&"tools.show_details"));
        assert_eq!(get(&MenuState::default()), Some(false));
        assert_eq!(
            get(&MenuState {
                open_tabs: 1,
                ..MenuState::default()
            }),
            Some(false)
        );
        assert_eq!(
            get(&MenuState {
                open_tabs: 2,
                super_timeline: true,
                ..MenuState::default()
            }),
            Some(true)
        );
        assert_eq!(
            get(&MenuState {
                super_timeline: true,
                ..MenuState::default()
            }),
            Some(false),
            "no tab, no Show Details"
        );
    }

    #[test]
    fn later_milestone_items_stay_disabled_even_with_tabs() {
        let on = enablement(&MenuState {
            open_tabs: 3,
            ..MenuState::default()
        });
        let get = |id: &str| on.iter().find(|(i, _)| *i == id).map(|(_, e)| *e);
        for id in LATER {
            assert_eq!(get(id), Some(false), "{id}");
        }
        assert_eq!(get("tools.go_to_line"), Some(true));
        // The group items follow the open tabs (Clear groups, Collapse all groups, Expand all groups).
        for id in [
            "tools.clear_groups",
            "tools.collapse_groups",
            "tools.expand_groups",
        ] {
            assert_eq!(get(id), Some(true), "{id}");
        }
        assert_eq!(get("tools.reset_columns"), Some(true));
    }
}
