// Prevents an extra console window on Windows in release; no effect on macOS.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Must stay the first call: it sets environment variables, which is sound only before any
    // thread starts (K14). A test in lib.rs checks this line's place.
    timeline_reviewer_app::early_startup();
    timeline_reviewer_app::run();
}
