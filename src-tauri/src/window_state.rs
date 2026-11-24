//! Window size and position (SPEC 3.9, M10 item 5). tauri-plugin-window-state always writes
//! under the bundle identifier's folder, which breaks D-22 (the data folder is named for the
//! product), so the shell keeps a small JSON file of its own in `Settings/`.

use serde::{Deserialize, Serialize};
use std::path::Path;
use tauri::{LogicalPosition, LogicalSize, WebviewWindow};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

const MIN_W: f64 = 800.0;
const MIN_H: f64 = 500.0;

pub fn load(path: &Path) -> Option<WindowState> {
    let s: WindowState = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let ok = [s.x, s.y, s.width, s.height].iter().all(|v| v.is_finite());
    ok.then_some(WindowState {
        width: s.width.max(MIN_W),
        height: s.height.max(MIN_H),
        ..s
    })
}

pub fn save(path: &Path, s: &WindowState) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_vec_pretty(s) {
        let _ = std::fs::write(path, json);
    }
}

/// Reads the window's current geometry in logical points. Position and size of a maximized
/// window are not kept (the restored frame would be lost), so the previous frame stays.
pub fn capture(w: &WebviewWindow, prev: Option<WindowState>) -> Option<WindowState> {
    let scale = w.scale_factor().ok()?;
    let maximized = w.is_maximized().unwrap_or(false);
    if maximized {
        return prev.map(|p| WindowState { maximized, ..p });
    }
    let pos = w.outer_position().ok()?.to_logical::<f64>(scale);
    let size = w.inner_size().ok()?.to_logical::<f64>(scale);
    Some(WindowState {
        x: pos.x,
        y: pos.y,
        width: size.width,
        height: size.height,
        maximized,
    })
}

/// Applies a saved frame when its top-left corner is on a connected monitor.
pub fn restore(w: &WebviewWindow, s: &WindowState) {
    let _ = w.set_size(LogicalSize::new(s.width, s.height));
    let on_screen = w.available_monitors().is_ok_and(|ms| {
        ms.iter().any(|m| {
            let sc = m.scale_factor();
            let p = m.position().to_logical::<f64>(sc);
            let z = m.size().to_logical::<f64>(sc);
            s.x >= p.x - 50.0
                && s.x < p.x + z.width - 50.0
                && s.y >= p.y - 5.0
                && s.y < p.y + z.height - 50.0
        })
    });
    if on_screen {
        let _ = w.set_position(LogicalPosition::new(s.x, s.y));
    }
    if s.maximized {
        let _ = w.maximize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_clamps_to_the_minimum_size() {
        let p = std::env::temp_dir().join(format!("tle-ws-{}.json", std::process::id()));
        save(
            &p,
            &WindowState {
                x: 10.0,
                y: 20.0,
                width: 100.0,
                height: 100.0,
                maximized: false,
            },
        );
        let s = load(&p).unwrap();
        assert_eq!((s.x, s.y, s.width, s.height), (10.0, 20.0, MIN_W, MIN_H));
        std::fs::write(&p, b"not json").unwrap();
        assert!(load(&p).is_none());
        let _ = std::fs::remove_file(&p);
    }
}
