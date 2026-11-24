// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! Color rules (SPEC §3.5.6). Each rule set is an ordered list of independent checks; the last
//! check that matches wins (the C# uses `if` blocks), except ForensicTimeline, which uses
//! `else if` (first match wins). String tests are case-sensitive unless named otherwise.

pub const DELETED_DATA: &str = "DeletedData";
pub const WEB_HISTORY: &str = "WebHistory";
pub const FOLDER_OPENING: &str = "FolderOpening";
pub const FILE_OPENING: &str = "FileOpening";
pub const DEVICE_USB: &str = "Device|USBUsage";
pub const LOG_FILE: &str = "LogFile";
pub const EXECUTION: &str = "Execution";
pub const FILE_FOLDER_OPENING: &str = "FileFolderOpening";

fn contains_ic(s: &str, needle: &str) -> bool {
    s.to_lowercase().contains(&needle.to_lowercase())
}

fn ends_ic(s: &str, suffix: &str) -> bool {
    s.to_lowercase().ends_with(&suffix.to_lowercase())
}

/// `desc` is SuperTimeline's `longDesc` (Psort: `source_long`); `source_name` and `source_desc`
/// are `source` and `sourcetype` (Psort passes `source` for both).
pub fn is_deleted_data(desc: &str) -> bool {
    desc.contains("RECYCLE")
        || desc.contains("DELETED")
        || desc.contains("Deleted Registry")
        || desc.contains("$Recycle.Bin")
}

pub fn is_web_history(desc: &str, source_name: &str) -> bool {
    desc.contains("Expiration Time")
        || desc.contains("Cookie")
        || desc.contains("Visited")
        || (desc.contains("URL") && !source_name.contains("FILE"))
        || desc.contains("Flash Cookie")
        || (desc.contains("LSO") && !source_name.contains("REG"))
        || contains_ic(desc, "http://")
        || contains_ic(desc, "https://")
        || desc.contains("Location:")
        || desc.contains("time(s) [HTTP")
        || desc.contains("Last Visited Time")
        || source_name.starts_with("WEBHIST")
}

pub fn is_folder_opening(desc: &str, source_desc: &str) -> bool {
    desc.contains("lnk/shell_items")
        || source_desc.contains("File entry shell item")
        || desc.contains("BagMRU")
        || desc.contains("ShellNoRoam/Bags")
}

pub fn is_file_opening(desc: &str, source_desc: &str) -> bool {
    desc.contains("visited file://")
        || desc.contains("CreateDate")
        || desc.contains("URL:file://")
        || desc.contains("File Opened")
        || desc.contains("Folder opened")
        || desc.contains("Shortcut LNK")
        || desc.contains("RecentDocs key")
        || desc.contains("Link target:")
        || desc.contains("File attribute flags")
        || desc.contains("Birth droid volume identifier:")
        || desc.contains("UserAssist entry")
        || ends_ic(desc, ".lnk")
        || desc.contains("Recently opened file")
        || desc.contains("file of extension")
        || (desc.contains("Recently") && !source_desc.contains("Firefox"))
        || desc.ends_with("LNK")
        || (desc.contains("file://") && !source_desc.contains("Firefox"))
        || desc.contains("RecentDocs")
}

pub fn is_device_usb(desc: &str) -> bool {
    desc.contains("MountPoints2")
        || desc.contains("volume mounted")
        || desc.contains("USB")
        || desc.contains("/USB/Vid_")
        || desc.contains("Enum/USBSTOR/Disk")
        || desc.contains("RemovableMedia")
        || desc.contains("STORAGE/RemovableMedia")
        || desc.contains("drive mounted")
        || desc.contains("Drive last mounted")
        || desc.contains("SetupAPI Log")
}

pub fn is_log_file(desc: &str, source_name: &str) -> bool {
    desc.contains("EVT")
        || desc.contains("XP Firewall Log")
        || desc.contains("Event Level:")
        || source_name.starts_with("EVT")
}

pub fn is_execution(desc: &str) -> bool {
    desc.contains("Prefetch {")
        || desc.contains("AppCompatCache")
        || desc.contains("\\Software\\Sysinternals")
        || desc.contains("typed the following cmd")
        || desc.contains("CMD typed")
        || desc.contains("Last run")
        || desc.contains("RunMRU")
        || desc.contains("MUICache")
        || desc.contains("UserAssist key")
        || desc.contains("Time of Launch")
        || desc.contains("Prefetch")
        || desc.contains("SHIMCACHE")
        || desc.contains("Scheduled")
        || ends_ic(desc, ".pf")
        || desc.contains("was run")
        || desc.contains("UEME_")
        || desc.starts_with("[PROCESS]")
}

/// The seven checks in order; the last match wins.
fn timeline_color(desc: &str, source_name: &str, source_desc: &str) -> Option<&'static str> {
    let mut c = None;
    if is_deleted_data(desc) {
        c = Some(DELETED_DATA);
    }
    if is_web_history(desc, source_name) {
        c = Some(WEB_HISTORY);
    }
    if is_folder_opening(desc, source_desc) {
        c = Some(FOLDER_OPENING);
    }
    if is_file_opening(desc, source_desc) {
        c = Some(FILE_OPENING);
    }
    if is_device_usb(desc) {
        c = Some(DEVICE_USB);
    }
    if is_log_file(desc, source_name) {
        c = Some(LOG_FILE);
    }
    if is_execution(desc) {
        c = Some(EXECUTION);
    }
    c
}

/// SuperTimeline: `desc` with `source` and `sourcetype`.
pub fn super_timeline(desc: Option<&str>, source: &str, source_type: &str) -> Option<&'static str> {
    timeline_color(desc?, source, source_type)
}

/// PsortTimeline: the same seven checks over `source_long` and `source`.
pub fn psort_timeline(source_long: Option<&str>, source: &str) -> Option<&'static str> {
    timeline_color(source_long?, source, source)
}

/// MacTime: tests the file name; the last match wins.
pub fn mac_time(file_name: &str) -> Option<&'static str> {
    let mut c = None;
    if file_name.contains("$Recycle.Bin") {
        c = Some(DELETED_DATA);
    }
    if file_name.starts_with("[IEHISTORY]") {
        c = Some(WEB_HISTORY);
    }
    if contains_ic(file_name, ".lnk") {
        c = Some(FILE_OPENING);
    }
    if file_name.starts_with("[SHIMCACHE]")
        || ends_ic(file_name, ".pf")
        || file_name.starts_with("[USER ASSIST]")
        || file_name.starts_with("[PROCESS]")
    {
        c = Some(EXECUTION);
    }
    c
}

/// ForensicTimeline: `ArtifactName` with `else if`; the first match wins.
pub fn forensic_timeline(artifact: Option<&str>) -> Option<&'static str> {
    let a = artifact?;
    if a.contains("LNK")
        || a.contains("JumpLists")
        || a.contains("WindowsTimelineActivity")
        || a.contains("Shellbags")
    {
        Some(FILE_FOLDER_OPENING)
    } else if a.contains("FileDeletion") {
        Some(DELETED_DATA)
    } else if a.contains("AppCompatCache")
        || a.contains("Prefetch")
        || a.contains("Amcache")
        || a.contains("MFT")
        || a.contains("Registry")
    {
        Some(EXECUTION)
    } else if a.contains("Web History") {
        Some(WEB_HISTORY)
    } else if a.contains("Event Logs") {
        Some(LOG_FILE)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: &str = "";

    #[test]
    fn deleted_data_clauses() {
        for d in [
            "x RECYCLE",
            "x DELETED",
            "x Deleted Registry",
            "C:\\$Recycle.Bin\\a",
        ] {
            assert_eq!(
                super_timeline(Some(d), NONE, NONE),
                Some(DELETED_DATA),
                "{d}"
            );
        }
        assert_eq!(super_timeline(Some("recycle"), NONE, NONE), None);
    }

    #[test]
    fn web_history_clauses() {
        for d in [
            "Expiration Time",
            "a Cookie",
            "Visited x",
            "Flash Cookie",
            "Location: x",
            "time(s) [HTTP",
            "Last Visited Time",
            "HTTP://X",
            "see https://x",
        ] {
            assert_eq!(
                super_timeline(Some(d), NONE, NONE),
                Some(WEB_HISTORY),
                "{d}"
            );
        }
        assert_eq!(
            super_timeline(Some("URL x"), "REG", NONE),
            Some(WEB_HISTORY)
        );
        assert_eq!(super_timeline(Some("URL x"), "FILE", NONE), None);
        assert_eq!(
            super_timeline(Some("LSO x"), "FILE", NONE),
            Some(WEB_HISTORY)
        );
        assert_eq!(super_timeline(Some("LSO x"), "REG", NONE), None);
        assert_eq!(
            super_timeline(Some("x"), "WEBHIST", NONE),
            Some(WEB_HISTORY)
        );
        assert_eq!(super_timeline(Some("x"), "xWEBHIST", NONE), None);
    }

    #[test]
    fn folder_opening_clauses() {
        for d in ["lnk/shell_items", "BagMRU", "ShellNoRoam/Bags"] {
            assert_eq!(
                super_timeline(Some(d), NONE, NONE),
                Some(FOLDER_OPENING),
                "{d}"
            );
        }
        assert_eq!(
            super_timeline(Some("x"), NONE, "File entry shell item"),
            Some(FOLDER_OPENING)
        );
    }

    #[test]
    fn file_opening_clauses() {
        for d in [
            "visited file://",
            "CreateDate",
            "URL:file://",
            "File Opened",
            "Folder opened",
            "Shortcut LNK",
            "RecentDocs key",
            "Link target:",
            "File attribute flags",
            "Birth droid volume identifier:",
            "UserAssist entry",
            "a.LNK",
            "a.lnk",
            "Recently opened file",
            "file of extension",
            "xLNK",
            "RecentDocs",
        ] {
            assert_eq!(
                super_timeline(Some(d), NONE, NONE),
                Some(FILE_OPENING),
                "{d}"
            );
        }
        assert_eq!(
            super_timeline(Some("Recently"), NONE, "Chrome"),
            Some(FILE_OPENING)
        );
        assert_eq!(super_timeline(Some("Recently"), NONE, "Firefox"), None);
        assert_eq!(super_timeline(Some("file://x"), NONE, "Firefox"), None);
        assert_eq!(super_timeline(Some("LNKx"), NONE, NONE), None);
    }

    #[test]
    fn device_clauses() {
        for d in [
            "MountPoints2",
            "volume mounted",
            "USB",
            "/USB/Vid_",
            "Enum/USBSTOR/Disk",
            "RemovableMedia",
            "STORAGE/RemovableMedia",
            "drive mounted",
            "Drive last mounted",
            "SetupAPI Log",
        ] {
            assert_eq!(super_timeline(Some(d), NONE, NONE), Some(DEVICE_USB), "{d}");
        }
    }

    #[test]
    fn log_file_clauses() {
        for d in ["EVT", "XP Firewall Log", "Event Level:"] {
            assert_eq!(super_timeline(Some(d), NONE, NONE), Some(LOG_FILE), "{d}");
        }
        assert_eq!(super_timeline(Some("x"), "EVTX", NONE), Some(LOG_FILE));
        assert_eq!(super_timeline(Some("x"), "xEVT", NONE), None);
    }

    #[test]
    fn execution_clauses() {
        for d in [
            "Prefetch {",
            "AppCompatCache",
            "\\Software\\Sysinternals",
            "typed the following cmd",
            "CMD typed",
            "Last run",
            "RunMRU",
            "MUICache",
            "UserAssist key",
            "Time of Launch",
            "Prefetch",
            "SHIMCACHE",
            "Scheduled",
            "a.pf",
            "a.PF",
            "was run",
            "UEME_",
            "[PROCESS] x",
        ] {
            assert_eq!(super_timeline(Some(d), NONE, NONE), Some(EXECUTION), "{d}");
        }
        assert_eq!(super_timeline(Some("x [PROCESS]"), NONE, NONE), None);
    }

    #[test]
    fn last_matching_check_wins_and_null_desc_is_uncolored() {
        // DeletedData, then WebHistory: the later check wins.
        assert_eq!(
            super_timeline(Some("DELETED http://x"), NONE, NONE),
            Some(WEB_HISTORY)
        );
        // WebHistory, FileOpening, Execution all match: Execution is last.
        assert_eq!(
            super_timeline(Some("Cookie Shortcut LNK Prefetch"), NONE, NONE),
            Some(EXECUTION)
        );
        assert_eq!(super_timeline(Some("USB EVT"), NONE, NONE), Some(LOG_FILE));
        assert_eq!(super_timeline(None, "EVT", "x"), None);
    }

    #[test]
    fn psort_uses_source_for_both_roles() {
        assert_eq!(psort_timeline(Some("URL x"), "FILE"), None);
        assert_eq!(psort_timeline(Some("URL x"), "REG"), Some(WEB_HISTORY));
        assert_eq!(psort_timeline(Some("Recently x"), "Firefox"), None);
        assert_eq!(psort_timeline(Some("x"), "EVT"), Some(LOG_FILE));
        assert_eq!(psort_timeline(None, "EVT"), None);
    }

    #[test]
    fn mactime_clauses_and_order() {
        assert_eq!(mac_time("C:/$Recycle.Bin/x"), Some(DELETED_DATA));
        assert_eq!(mac_time("[IEHISTORY] x"), Some(WEB_HISTORY));
        assert_eq!(mac_time("a.LnK"), Some(FILE_OPENING));
        assert_eq!(mac_time("[SHIMCACHE] x"), Some(EXECUTION));
        assert_eq!(mac_time("[USER ASSIST] x"), Some(EXECUTION));
        assert_eq!(mac_time("[PROCESS] x"), Some(EXECUTION));
        assert_eq!(mac_time("a.PF"), Some(EXECUTION));
        assert_eq!(mac_time("[PROCESS] x"), Some(EXECUTION));
        assert_eq!(mac_time("plain"), None);
        // Two categories: Recycle.Bin (deleted) and .lnk (file opening): the later wins.
        assert_eq!(mac_time("C:/$Recycle.Bin/a.lnk"), Some(FILE_OPENING));
        assert_eq!(mac_time("[SHIMCACHE]a.lnk"), Some(EXECUTION));
    }

    #[test]
    fn forensic_first_match_wins() {
        assert_eq!(forensic_timeline(Some("LNK")), Some(FILE_FOLDER_OPENING));
        assert_eq!(
            forensic_timeline(Some("JumpLists")),
            Some(FILE_FOLDER_OPENING)
        );
        assert_eq!(
            forensic_timeline(Some("WindowsTimelineActivity")),
            Some(FILE_FOLDER_OPENING)
        );
        assert_eq!(
            forensic_timeline(Some("Shellbags")),
            Some(FILE_FOLDER_OPENING)
        );
        assert_eq!(forensic_timeline(Some("FileDeletion")), Some(DELETED_DATA));
        for a in ["AppCompatCache", "Prefetch", "Amcache", "MFT", "Registry"] {
            assert_eq!(forensic_timeline(Some(a)), Some(EXECUTION), "{a}");
        }
        assert_eq!(forensic_timeline(Some("Web History")), Some(WEB_HISTORY));
        assert_eq!(forensic_timeline(Some("Event Logs")), Some(LOG_FILE));
        assert_eq!(forensic_timeline(Some("other")), None);
        assert_eq!(forensic_timeline(None), None);
        // Two matches: the earlier branch wins (else if).
        assert_eq!(
            forensic_timeline(Some("LNK FileDeletion")),
            Some(FILE_FOLDER_OPENING)
        );
        assert_eq!(
            forensic_timeline(Some("FileDeletion Registry")),
            Some(DELETED_DATA)
        );
        assert_eq!(
            forensic_timeline(Some("Registry Web History")),
            Some(EXECUTION)
        );
    }
}
