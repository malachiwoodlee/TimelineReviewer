// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! Facts the C# does not state in a form a table can hold. Each entry is a hand-ported piece
//! (SPEC §3.5.3): a human reads the cited source once and registers it here.
//!
//! Every fact in this file is hand-copied from the C# at `third_party/TLEFilePlugins/`
//! (@7199c81), not extracted by the generator. The comment on each table gives the file and
//! line it was copied from. When the snapshot moves, the generator's cross-checks (hand-parsed
//! status against `CsvLoader.Load` calls, getter-only properties against the sources) fail
//! here first; re-read the cited lines and update the entry.

/// The 15 types whose `ProcessFile` parses by hand: (type ID, `HandParsedId` variant). Copied from
/// the classes whose `ProcessFile` builds its own `CsvReader` or reads positional fields:
/// Sigcheck `Microsoft.cs:51`, SigcheckTroy `:181`, Autoruns `:312`; AnalyzeMft `Misc.cs:1776`,
/// ShimcacheParser `:2382`, ShimcacheVolatility `:2516`, DensityScout `:2635`,
/// ConvertPSHistoryToCSV `:2858`; ForensicTimeline `Timelines.cs:49`, PsortTimeline `:322`,
/// SuperTimeline `:629`, MacTime `:858`, KapeMiniTimeline `:983`; PeScan `TZWorks.cs:63`,
/// Wisp `:268`.
pub const HAND_PARSED: &[(&str, &str)] = &[
    ("TLEFileMisc.DensityScout", "DensityScout"),
    ("TLEFileTzWorks.PeScan", "PeScan"),
    ("TLEFileTzWorks.Wisp", "Wisp"),
    ("TLEFileTimelines.PsortTimeline", "PsortTimeline"),
    ("TLEFileTimelines.SuperTimeline", "SuperTimeline"),
    ("TLEFileTimelines.MacTime", "MacTime"),
    ("TLEFileTimelines.ForensicTimeline", "ForensicTimeline"),
    ("TLEFileTimelines.KapeMiniTimeline", "KapeMiniTimeline"),
    ("TLEFileMisc.AnalyzeMft", "AnalyzeMft"),
    ("TLEFileMisc.ShimcacheParser", "ShimcacheParser"),
    ("TLEFileMisc.ShimcacheVolatility", "ShimcacheVolatility"),
    ("TLEFileMisc.ConvertPSHistoryToCSV", "ConvertPsHistoryToCsv"),
    ("TLEFileMicrosoft.Sigcheck", "Sigcheck"),
    ("TLEFileMicrosoft.SigcheckTroy", "SigcheckTroy"),
    ("TLEFileMicrosoft.Autoruns", "Autoruns"),
];

/// Types with a computed `Color` column (SPEC §3.5.6): (type ID, `ColorRuleId` variant). Copied
/// from `Timelines.cs`: ForensicTimeline `:49` (colors set in `ProcessFile`), PsortTimeline `:322`,
/// SuperTimeline `:629`, MacTime `UpdateColor` `:827`.
pub const COLOR_RULES: &[(&str, &str)] = &[
    ("TLEFileTimelines.SuperTimeline", "SuperTimeline"),
    ("TLEFileTimelines.PsortTimeline", "PsortTimeline"),
    ("TLEFileTimelines.MacTime", "MacTime"),
    ("TLEFileTimelines.ForensicTimeline", "ForensicTimeline"),
];

/// Getter-only properties (P-06): (`Class.Property`, `ComputedId` variant, time policy). Copied
/// from `EZTools.cs`: `Boot.ClusterSize` `:21`, `J.Extension` `:147`, `IisGeolocate.Timestamp`
/// `:8215`.
pub const COMPUTED: &[(&str, &str, Option<&str>)] = &[
    ("Boot.ClusterSize", "BootClusterSize", None),
    ("J.Extension", "JExtension", None),
    (
        "IisGeolocate.Timestamp",
        "IisGeolocateTimestamp",
        Some("W3cDateTime"),
    ),
];

/// Time policy of the DateTime columns of a hand-parsed type (SPEC §3.5.5 table). Copied from the
/// `DateTimeStyle`, `TryParse`, and `ToUniversalTime` calls in each type's `ProcessFile`:
/// ForensicTimeline `Timelines.cs:86-90`, KapeMiniTimeline `:1042`, PsortTimeline `:178-180`,
/// SuperTimeline `:462-465`, MacTime `:906-912`; Sigcheck `Microsoft.cs:94-98`, SigcheckTroy
/// `:226-230`; AnalyzeMft, ShimcacheParser `Misc.cs:2456-2470`, ShimcacheVolatility, ConvertPSHistoryToCSV
/// `:2913-2923`; PeScan `TZWorks.cs:105-109`, Wisp `:305-309`. The policy names are described in
/// `model.rs`.
pub fn hand_time_policy(id: &str) -> Option<&'static str> {
    Some(match id {
        "TLEFileTimelines.ForensicTimeline" => "AsWritten",
        // AssumeUniversal without AdjustToUniversal: .NET returns local time (D-5).
        "TLEFileTimelines.KapeMiniTimeline" => "AssumeUniversalLocal",
        "TLEFileMicrosoft.Sigcheck"
        | "TLEFileMicrosoft.SigcheckTroy"
        | "TLEFileMicrosoft.Autoruns" => "AsWritten",
        "TLEFileTimelines.PsortTimeline" => "ToUtc",
        "TLEFileTimelines.SuperTimeline" => "L2tDateTime",
        "TLEFileTimelines.MacTime" => "Mactime",
        "TLEFileMisc.AnalyzeMft"
        | "TLEFileMisc.ShimcacheParser"
        | "TLEFileMisc.ShimcacheVolatility"
        | "TLEFileMisc.ConvertPSHistoryToCSV"
        | "TLEFileTzWorks.PeScan"
        | "TLEFileTzWorks.Wisp" => "ToUtc",
        _ => return None,
    })
}

/// TLE claims these by hard-coded first-line prefixes before header matching (P-09,
/// SPEC 3.5.1): (type ID, ordinal prefix). Order matters: it is the order TLE tests.
pub const FIRST_LINE_PREFIXES: &[(&str, &str)] = &[
    ("TLEFileTzWorks.PeScan", "pescan - "),
    ("TLEFileTzWorks.Wisp", "wisp - "),
    ("TLEFileMisc.DensityScout", "("),
];

/// Layout columns the row class lacks: upstream data defects, listed so the gate stays strict
/// for everything else and the PR reports them. (type ID, layout column, row-class property
/// the layout probably meant.)
pub const LAYOUT_COLUMN_EXCEPTIONS: &[(&str, &str)] = &[
    ("TLEFileMisc.BrowsingHistoryView250AndOlder", "VisitTimeUtc"),
    ("TLEFileMisc.BrowsingHistoryView251AndNewer", "VisitTimeUtc"),
];

pub const EXPECTED_TYPES: usize = 194;
pub const EXPECTED_HEADER_LINES: usize = 222;
pub const EXPECTED_SHARED: usize = 178;
pub const EXPECTED_HAND_PARSED: usize = 15;
pub const EXPECTED_CURRENT_HEADERS: usize = 145;
pub const EXPECTED_LAYOUTS: usize = 190;
