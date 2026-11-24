//! Where the app keeps its files (SPEC D-22): `~/Library/Application Support/TimelineReviewer/`
//! holds `Layouts/` and `Settings/` (TLE's folder names); caches live under
//! `~/Library/Caches/TimelineReviewer/`. The names never come from the bundle identifier.
//! `TLE_APP_DATA_DIR` and `TLE_CACHE_DIR` override them for tests.
//!
//! On Linux the folders come from the startup plan (`platform::portable`, spec §4.8): portable
//! mode beside the AppImage, read-only mode in `$TMPDIR`, or XDG folders for a dev run.

use crate::platform::portable::Plan;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dirs {
    pub data: PathBuf,
    /// This run's cache folder: the store, spill, and ingest copies.
    pub cache: PathBuf,
    /// Holds the export temp journal. Equal to `cache` except on Linux, where `cache` is a
    /// per-run folder that is deleted at exit and the journal must outlive a killed run.
    pub journal: PathBuf,
}

impl Dirs {
    pub fn from_env() -> Dirs {
        let defaults = match crate::platform::plan() {
            Some(plan) => Dirs::from_plan(plan),
            None => Dirs::mac_default(),
        };
        let cache_override = std::env::var_os("TLE_CACHE_DIR").map(PathBuf::from);
        Dirs {
            data: std::env::var_os("TLE_APP_DATA_DIR")
                .map(PathBuf::from)
                .unwrap_or(defaults.data),
            journal: cache_override.clone().unwrap_or(defaults.journal),
            cache: cache_override.unwrap_or(defaults.cache),
        }
    }

    /// The Linux branch: every path comes from the startup plan.
    pub fn from_plan(plan: &Plan) -> Dirs {
        Dirs {
            data: plan.data.clone(),
            cache: plan.run_dir.clone(),
            journal: plan.temp_root.clone(),
        }
    }

    fn mac_default() -> Dirs {
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
        let cache = home.join("Library/Caches/TimelineReviewer");
        Dirs {
            data: home.join("Library/Application Support/TimelineReviewer"),
            journal: cache.clone(),
            cache,
        }
    }

    /// TLE's startup: creates `Layouts` and `Settings`; the caller shows "Error creating
    /// directories!" and exits when this fails (D-22). Then deletes every `*.layout` directly in
    /// `Layouts` (L-02): only `Default/` and the `.local` files stay.
    pub fn ensure(&self) -> std::io::Result<()> {
        let layouts = self.data.join("Layouts");
        std::fs::create_dir_all(&layouts)?;
        std::fs::create_dir_all(self.data.join("Settings"))?;
        sweep_layouts(&layouts);
        Ok(())
    }

    /// Where each process keeps its list of the export temporary files it holds, so a later launch
    /// can sweep what a killed run left beside its target.
    pub fn export_temp_journal_dir(&self) -> &Path {
        &self.journal
    }

    pub fn window_state_file(&self) -> PathBuf {
        self.data
            .join("Settings")
            .join("TimelineReviewer_window.json")
    }
}

fn sweep_layouts(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_file()
            && p.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("layout"))
        {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// The bundled default layouts: the app's resources when shipped, the source tree in a dev run.
pub fn bundled_layouts(resource_dir: Option<&Path>) -> Option<PathBuf> {
    let from_resources = resource_dir.map(|r| r.join("Layouts").join("Default"));
    let from_source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/filetypes/assets/layouts/Default");
    [from_resources, Some(from_source)]
        .into_iter()
        .flatten()
        .find(|p| p.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_creates_folders_and_sweeps_loose_layouts() {
        let t = std::env::temp_dir().join(format!("tle-dirs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let d = Dirs {
            data: t.join("d"),
            cache: t.join("c"),
            journal: t.join("c"),
        };
        std::fs::create_dir_all(d.data.join("Layouts/Default")).unwrap();
        std::fs::write(d.data.join("Layouts/X.layout"), b"x").unwrap();
        std::fs::write(d.data.join("Layouts/X.layout.local"), b"x").unwrap();
        d.ensure().unwrap();
        assert!(d.data.join("Settings").is_dir());
        assert!(!d.data.join("Layouts/X.layout").exists());
        assert!(d.data.join("Layouts/X.layout.local").exists());
        assert!(d.data.join("Layouts/Default").is_dir());
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn the_linux_branch_takes_every_path_from_the_plan() {
        use crate::platform::portable::{Inputs, decide};
        let i = Inputs {
            env: [("TLR_PORTABLE_DIR".to_string(), "/media/d".into())].into(),
            exe: None,
            pid: 77,
            uid: 1000,
        };
        let plan = decide(&i, |_| Ok(()));
        let d = Dirs::from_plan(&plan);
        assert_eq!(d.data, PathBuf::from("/media/d"));
        assert_eq!(d.cache, PathBuf::from("/media/d/TimelineReviewer-temp/77"));
        // The journal outlives the run folder, so a later launch can sweep a killed run's list.
        assert_eq!(
            d.export_temp_journal_dir(),
            Path::new("/media/d/TimelineReviewer-temp")
        );
    }

    #[test]
    fn read_only_mode_keeps_the_journal_in_the_private_per_user_parent() {
        use crate::platform::portable::{Inputs, decide};
        let i = Inputs {
            env: [
                ("TLR_PORTABLE_DIR".to_string(), "/media/d".into()),
                ("TMPDIR".to_string(), "/var/tmp".into()),
            ]
            .into(),
            exe: None,
            pid: 77,
            uid: 1000,
        };
        let plan = decide(&i, |_| Err(std::io::Error::from_raw_os_error(30)));
        let d = Dirs::from_plan(&plan);
        assert_eq!(d.cache, PathBuf::from("/var/tmp/TimelineReviewer-1000/77"));
        // Never bare $TMPDIR: another user's journals would sit beside ours.
        assert_eq!(
            d.export_temp_journal_dir(),
            Path::new("/var/tmp/TimelineReviewer-1000")
        );
    }

    #[test]
    fn the_mac_default_keeps_the_journal_in_the_cache_folder() {
        let d = Dirs::mac_default();
        assert_eq!(d.journal, d.cache);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn default_paths_use_tle_folder_names() {
        let d = Dirs::from_env();
        if std::env::var_os("TLE_APP_DATA_DIR").is_none() {
            assert!(
                d.data
                    .ends_with("Library/Application Support/TimelineReviewer")
            );
        }
        if std::env::var_os("TLE_CACHE_DIR").is_none() {
            assert!(d.cache.ends_with("Library/Caches/TimelineReviewer"));
        }
    }

    #[test]
    fn dev_run_finds_the_bundled_layouts() {
        assert!(bundled_layouts(None).is_some());
    }
}
