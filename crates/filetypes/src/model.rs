// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! The data model behind the generated table (SPEC §3.5.2). `generated.rs` holds every fact a
//! table can hold; the code lives in the loaders.

pub use timeline_reviewer_core::ColumnType;

/// Stable file-type identifier, e.g. `"TLEFileEZTools.Boot"`. Also the layout key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileTypeId(pub &'static str);

impl FileTypeId {
    /// The same identifier as the `core` crate's owned type, for IPC and the engine.
    pub fn to_core(self) -> timeline_reviewer_core::FileTypeId {
        timeline_reviewer_core::FileTypeId(self.0.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderSignature {
    /// Compared case-insensitively to the raw first line.
    ExactLine(&'static str),
    /// TLE's hard-coded first-line prefix tests, run before header matching (P-09): ordinal
    /// (case-sensitive) `StartsWith`. DensityScout `(`, PeScan `pescan - `, Wisp `wisp - `.
    FirstLinePrefix(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    EzTools,
    Misc,
    Kape,
    Microsoft,
    Timelines,
    TzWorks,
    GenericCsv,
}

/// Time-parsing rule for a timestamp column (SPEC §3.5.5). `DateTimeStyles` in the C#
/// (`AssumeUniversal & AdjustToUniversal` is 0) means `None`; the Mac's zone stands in for the
/// Windows machine's (D-5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimePolicy {
    /// `DateTime.Parse` with style `None`: text without an offset keeps its wall-clock value;
    /// text with an offset or `Z` converts to local time.
    AsWritten,
    /// `AssumeUniversal` then `ToUniversalTime`: the written time (or the offset's UTC),
    /// through local time and back.
    ToUtc,
    /// Style `None` then `ToUniversalTime` (Hayabusa, Chainsaw): an offset gives UTC; no
    /// offset is treated as the Mac's local time and converted.
    ToUtcFromLocal,
    /// `AssumeUniversal` without `AdjustToUniversal` (KapeMiniTimeline): the UTC reading is
    /// converted into the Mac's zone.
    AssumeUniversalLocal,
    /// `MM/dd/yyyy` plus `HH:mm:ss` from two columns; bad values give null.
    L2tDateTime,
    /// Free-form text such as `Mon Apr 02 2012 00:46:02`; year 1 gives null.
    Mactime,
    /// `Date` plus `Time` joined as `yyyy-MM-dd HH:mm:ss`.
    W3cDateTime,
    /// Invariant formats first, then the culture matching the Mac's region (D-10); the time as
    /// written (`DateTimeOffset.DateTime`).
    LenientCulture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConverterId {
    /// RECmd plugin CSVs: `LenientDateTimeConverter`.
    LenientDateTime,
    /// IIS W3C numbers: `-` is null.
    W3cNumber,
    /// `CsvLoader.ParseTime(field)`.
    ParseTime,
    /// `CsvLoader.ParseTime(field).ToUniversalTime`.
    ParseTimeUtc,
    /// `CsvLoader.ParseTime(field?.Replace("Z", ""))`.
    ParseTimeStripZ,
}

/// A getter-only property, ported as a Rust function keyed by type and column (P-06).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComputedId {
    BootClusterSize,
    JExtension,
    IisGeolocateTimestamp,
}

/// A `fixup:` lambda of `CsvLoader.Load`, ported by hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FixupId {
    /// JLECmdAuto: a FileAttributes of `0` becomes empty.
    JleCmdAutoFileAttributesZero,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorRuleId {
    SuperTimeline,
    PsortTimeline,
    MacTime,
    ForensicTimeline,
}

/// The 15 types whose `ProcessFile` parses by hand; each has one Rust module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HandParsedId {
    DensityScout,
    PeScan,
    Wisp,
    PsortTimeline,
    SuperTimeline,
    MacTime,
    ForensicTimeline,
    KapeMiniTimeline,
    AnalyzeMft,
    ShimcacheParser,
    ShimcacheVolatility,
    ConvertPsHistoryToCsv,
    Sigcheck,
    SigcheckTroy,
    Autoruns,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharedLoaderOptions {
    /// Field delimiter byte (`,` except MsftMft, which is tab-separated).
    pub delimiter: u8,
    pub fixup: Option<FixupId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoaderKind {
    /// `CsvLoader.Load<T>`: 178 types.
    Shared(SharedLoaderOptions),
    /// 15 Rust modules.
    HandParsed(HandParsedId),
    /// One dynamic row per record, all strings.
    Generic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColumnDef {
    /// Property name, e.g. `Created0x10`. The layout column is `"col" + name`.
    pub name: &'static str,
    pub ty: ColumnType,
    /// The C# property type as written (`int`, `DateTime?`, `string`): range checks and messages.
    pub clr: &'static str,
    /// True for a `?` type and for `string`. A non-nullable value column holds its type's default
    /// for an empty or missing value; a nullable one holds NULL (D-1, rev 2.3).
    pub clr_nullable: bool,
    /// Lowercased header text(s) feeding the column, tried in order. Empty for computed and
    /// ignored columns. For hand-parsed types this is informational: the module owns the mapping.
    pub header_names: &'static [&'static str],
    pub converter: Option<ConverterId>,
    pub time_policy: Option<TimePolicy>,
    pub computed: Option<ComputedId>,
}

/// One piece of a row class's `ToString` interpolation (D-6): Find across files searches
/// the text it builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToStringPart {
    Lit(&'static str),
    /// Index into `FileTypeDef::columns`.
    Col(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileTypeDef {
    pub id: FileTypeId,
    pub guid: &'static str,
    pub author: &'static str,
    pub description: &'static str,
    pub family: Family,
    pub signatures: &'static [HeaderSignature],
    /// Row columns in declaration order. The engine adds Line and Tag in front.
    pub columns: &'static [ColumnDef],
    pub loader: LoaderKind,
    pub color_rule: Option<ColorRuleId>,
    /// File name inside the bundled layouts (`DEFAULT_LAYOUTS`), when one ships.
    pub default_layout: Option<&'static str>,
    /// `"TLEFileEZTools/EZTools.cs:15"`.
    pub source_ref: &'static str,
    /// `ToString` template of the row class; empty for Generic CSV.
    pub to_string: &'static [ToStringPart],
}

impl FileTypeDef {
    pub fn exact_lines(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.signatures.iter().filter_map(|s| match s {
            HeaderSignature::ExactLine(l) => Some(*l),
            _ => None,
        })
    }

    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == name)
    }
}
