//! The Settings window (⌘,): the app-only settings. TLE's own settings stay in the Tools menu.
//! A second webview on the same UI bundle (`?window=settings`); ⌘W closes it and the app stays.
//! A test build (`e2e`) creates it hidden and records it in the dialog record (`kind` "window").
//!
//! Changes take effect in memory at once and reach `TimelineReviewer_settings.json` at exit,
//! with `TLE_settings.xml` (SPEC 3.9).

use crate::platform::OwnWebContext;
use crate::state::Shared;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{AppHandle, Manager, Runtime, State, WebviewUrl, WebviewWindowBuilder};
use timeline_reviewer_engine::{AppSettings, MIN_STORE_MEMORY_LIMIT_MIB};

pub const LABEL: &str = "settings";
const SIZE: (f64, f64) = (460.0, 220.0);

/// Shows the window, creating it on first use.
pub fn show<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    if let Some(w) = app.get_webview_window(LABEL) {
        w.show()?;
        w.unminimize()?;
        // Test builds keep the focus in the main window (a focused extra window makes the
        // native menu ignore grid commands).
        #[cfg(feature = "e2e")]
        return Ok(());
        #[cfg(not(feature = "e2e"))]
        return w.set_focus();
    }
    #[cfg(feature = "e2e")]
    if let Some(sh) = app.try_state::<Arc<Shared>>() {
        sh.record_dialog("window", "Settings", "");
    }
    let w = WebviewWindowBuilder::new(
        app,
        LABEL,
        WebviewUrl::App("index.html?window=settings".into()),
    )
    .title("Settings")
    .inner_size(SIZE.0, SIZE.1)
    .resizable(false)
    .theme(crate::menu::saved_theme(app))
    .center()
    // Dropped files open in the main window only.
    .disable_drag_drop_handler()
    .incognito(crate::platform::INCOGNITO)
    .own_web_context(app, LABEL)
    .visible(false)
    .build()?;
    crate::aux_windows::no_menu(&w)?;
    if cfg!(not(feature = "e2e")) {
        w.show()?;
    }
    Ok(())
}

/// What the window shows and sends back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettingsView {
    pub store_memory_limit_mib: u64,
    /// The floor a smaller value is raised to.
    pub minimum: u64,
}

fn view_of(s: AppSettings) -> AppSettingsView {
    AppSettingsView {
        store_memory_limit_mib: s.store_memory_limit_mib,
        minimum: MIN_STORE_MEMORY_LIMIT_MIB,
    }
}

#[tauri::command]
pub async fn get_app_settings(shared: State<'_, Arc<Shared>>) -> Result<AppSettingsView, String> {
    Ok(view_of(shared.engine.app_settings()))
}

/// Applies the floor and returns what was kept. Takes effect at the next launch (the store opens
/// once per run).
#[tauri::command]
pub async fn set_app_settings(
    shared: State<'_, Arc<Shared>>,
    settings: AppSettingsView,
) -> Result<AppSettingsView, String> {
    Ok(view_of(shared.engine.update_app_settings(AppSettings {
        store_memory_limit_mib: settings.store_memory_limit_mib,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_carries_the_floor_and_uses_camel_case() {
        let v = serde_json::to_value(view_of(AppSettings::parse("{}"))).unwrap();
        assert_eq!(
            v,
            serde_json::json!({ "storeMemoryLimitMib": 1024, "minimum": 512 })
        );
    }

    #[test]
    fn the_window_label_has_a_capability() {
        let caps = include_str!("../capabilities/default.json");
        assert!(caps.contains(&format!("\"{LABEL}\"")));
    }
}
