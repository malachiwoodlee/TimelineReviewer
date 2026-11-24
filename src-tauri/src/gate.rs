//! P12 gate mode (M20, tle-kbu.65.1; compiled only with the `gate-mode` cargo feature).
//!
//! The measurement build for the real-wheel P12 run (SPEC 3.13 step 4). The external gate-helper
//! (`porting-notes/tools/gate-helper`) posts real scroll-wheel events; this module lets the
//! webview and the helper find each other through a folder:
//!
//! - `TLR_GATE_DIR`: the folder. The webview writes `geom.json` (the grid's rectangle in screen
//!   points) and one `app_<label>.json` per run; it polls `ctl`, which the helper writes with the
//!   label of the run in progress, or `idle`.
//! - `TLR_GATE_FIXTURE`: the file the webview opens before the first run.
//!
//! Without the feature none of this is compiled, and `gate_config` is not a registered command.

use tauri::AppHandle;

#[derive(serde::Serialize)]
pub struct GateConfig {
    pub dir: String,
    pub fixture: String,
}

/// The gate folder and fixture, or `None` when `TLR_GATE_DIR` is unset (the webview then does nothing).
#[tauri::command]
pub fn gate_config() -> Option<GateConfig> {
    let dir = std::env::var("TLR_GATE_DIR").ok()?;
    let fixture = std::env::var("TLR_GATE_FIXTURE").ok()?;
    Some(GateConfig { dir, fixture })
}

/// The window's content origin in screen points (top-left of the main display, y down), the space
/// the helper's CoreGraphics calls use.
#[tauri::command]
pub fn gate_window_origin(app: AppHandle) -> Result<(f64, f64), String> {
    use tauri::Manager;
    let w = app.get_webview_window("main").ok_or("no main window")?;
    let scale = w.scale_factor().map_err(|e| e.to_string())?;
    let p = w.inner_position().map_err(|e| e.to_string())?;
    Ok((f64::from(p.x) / scale, f64::from(p.y) / scale))
}

fn gate_dir() -> Result<std::path::PathBuf, String> {
    std::env::var_os("TLR_GATE_DIR")
        .map(Into::into)
        .ok_or_else(|| "TLR_GATE_DIR is not set".to_string())
}

/// Writes `name` (a plain file name) in the gate folder, through a rename so the helper never reads half a file.
#[tauri::command]
pub fn gate_write(name: String, text: String) -> Result<(), String> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.starts_with('.') {
        return Err(format!("bad gate file name {name:?}"));
    }
    let dir = gate_dir()?;
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join(&name)).map_err(|e| e.to_string())
}

/// The run label the helper wrote to `ctl`; `idle` when there is none.
#[tauri::command]
pub fn gate_read_ctl() -> String {
    gate_dir()
        .ok()
        .and_then(|d| std::fs::read_to_string(d.join("ctl")).ok())
        .map_or_else(|| "idle".into(), |s| s.trim().to_string())
}
