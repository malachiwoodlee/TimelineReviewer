//! Shared test helpers: per-owner scratch dirs under the fixtures cache (SPEC 4.7).
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

static N: AtomicU32 = AtomicU32::new(0);

/// A scratch directory under `~/Library/Caches/TimelineReviewer-dev/fixtures/store-<pid>/`,
/// deleted on drop.
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn new(tag: &str) -> Self {
        let home = std::env::var("HOME").expect("HOME");
        let p = Path::new(&home)
            .join("Library/Caches/TimelineReviewer-dev/fixtures")
            .join(format!("store-{}", std::process::id()))
            .join(format!("{tag}-{}", N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TestDir(p)
    }

    /// A not-yet-created cache dir inside the scratch dir (the store creates it 0700).
    pub fn cache(&self) -> PathBuf {
        self.0.join("cache")
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        if let Some(parent) = self.0.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
}
