//! Core data types. Serde-only; no I/O.

use crate::wire;
use serde::{Deserialize, Serialize};

/// Stable file-type identifier, e.g. `"TLEFileEZTools.Boot"`. Also the layout key.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileTypeId(pub String);

/// 1-based Line number of an accepted record. `u32` everywhere (store column `line UINTEGER`,
/// Arrow `__line` UInt32), so a file holds at most 4,294,967,295 records.
pub type Line = u32;

/// Opaque handle for one open file (one tab's document).
///
/// A counter, not a 64-bit identifier: it crosses IPC as a JSON number, so it stays within
/// `0..=FileId::MAX` (2^53 - 1, JavaScript's largest safe integer). `FileIdAllocator` enforces
/// the bound when it hands ids out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileId(pub u64);

impl FileId {
    /// Largest id that survives a JavaScript number: 2^53 - 1.
    pub const MAX: u64 = (1 << 53) - 1;
}

/// Hands out `FileId`s in increasing order from 1, and refuses past `FileId::MAX`.
#[derive(Debug)]
pub struct FileIdAllocator {
    last: std::sync::atomic::AtomicU64,
}

impl Default for FileIdAllocator {
    fn default() -> Self {
        Self::after(0)
    }
}

impl FileIdAllocator {
    /// An allocator whose next id is `last + 1`.
    pub fn after(last: u64) -> Self {
        Self {
            last: std::sync::atomic::AtomicU64::new(last),
        }
    }

    /// The next id, or `None` once `FileId::MAX` has been handed out.
    pub fn allocate(&self) -> Option<FileId> {
        use std::sync::atomic::Ordering::Relaxed;
        self.last
            .try_update(Relaxed, Relaxed, |n| (n < FileId::MAX).then_some(n + 1))
            .ok()
            .map(|n| FileId(n + 1))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ColumnType {
    Text,
    Int64,
    UInt64,
    Double,
    Bool,
    Ticks,
    Duration,
}

/// 100 ns ticks since 0001-01-01T00:00:00 UTC (.NET `DateTime.Ticks`).
/// Crosses IPC as a decimal string (`wire`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Ticks(#[serde(with = "wire::i64_str")] pub i64);

/// One typed cell. Every column is nullable (D-1). The 64-bit variants cross IPC as decimal
/// strings so no digit is lost in JavaScript (`wire`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", content = "v", rename_all = "camelCase")]
pub enum Value {
    Null,
    Text(String),
    Int64(#[serde(with = "wire::i64_str")] i64),
    UInt64(#[serde(with = "wire::u64_str")] u64),
    Double(#[serde(with = "wire::f64_wire")] f64),
    Bool(bool),
    Ticks(Ticks),
    /// `TimeSpan` ticks.
    Duration(#[serde(with = "wire::i64_str")] i64),
}

/// Typed values for one record, in column order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RowValues(pub Vec<Value>);

/// A source file on disk (read-only). Memory mapping lives in `ingest`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFile {
    pub path: String,
    pub size: u64,
    /// Modification time, seconds since the Unix epoch (change detection, §3.2 rule 4).
    pub mtime: i64,
}

/// Borrowed view of one raw record plus its 1-based Line number.
#[derive(Clone, Copy, Debug)]
pub struct RecordRef<'a> {
    pub line: Line,
    pub bytes: &'a [u8],
}

/// Byte offset of every accepted record: 8 B/row (§3.2). The Line number is the 1-based
/// position of the record in this index, so it costs nothing to store. Never crosses IPC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecordIndex {
    offsets: Vec<u64>,
}

impl RecordIndex {
    /// Bytes of index memory per record.
    pub const BYTES_PER_ROW: usize = std::mem::size_of::<u64>();

    pub fn with_capacity(rows: usize) -> Self {
        Self {
            offsets: Vec::with_capacity(rows),
        }
    }

    pub fn push(&mut self, offset: u64) {
        self.offsets.push(offset);
    }

    pub fn len(&self) -> usize {
        self.offsets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.offsets.is_empty()
    }

    /// Byte offset of the record with this 1-based Line number.
    pub fn offset_of(&self, line: Line) -> Option<u64> {
        let pos = usize::try_from(line.checked_sub(1)?).ok()?;
        self.offsets.get(pos).copied()
    }

    /// Line number of the record at this 0-based position, if it exists and fits in `Line`.
    pub fn line_at(&self, pos: usize) -> Option<Line> {
        if pos < self.offsets.len() {
            Line::try_from(pos + 1).ok()
        } else {
            None
        }
    }

    pub fn offsets(&self) -> &[u64] {
        &self.offsets
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SortDirection {
    Ascending,
    Descending,
}

/// One sort key (§3.7.2 `sort`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SortSpec {
    pub field: String,
    pub direction: SortDirection,
}

/// One grouping column. §3.7.2 writes `groups` as an array of column names, so this is
/// transparent: it serializes as a bare string.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GroupSpec(pub String);

/// Orders the groups of one level by their Count summary instead of by the group value
/// (the group chip menu's Sort by Summary).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SummarySort {
    /// The group column whose level is ordered by count.
    pub field: String,
    pub direction: SortDirection,
}

/// Criteria AST (§3.6.1) for filters and format rules. Every filter UI produces these and
/// prints them back to criteria text (§3.6.2). The parser, printer, SQL compiler, and Rust
/// evaluator live in `query`.
///
/// One expression tree: predicates and operands are both nodes, so `[A] + 1 > 3` and
/// `StartsWith([Color], 'LogFile')` fit without a second type.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FilterNode {
    /// A literal: text, number, `True`/`False`, `null`, a `#date#` (as `ticks`), or a `{guid}` (as `text`).
    Literal {
        value: Value,
    },
    /// `[Name]`, matched to column names ignoring case.
    Column {
        name: String,
    },
    And {
        children: Vec<FilterNode>,
    },
    Or {
        children: Vec<FilterNode>,
    },
    Not {
        child: Box<FilterNode>,
    },
    /// `=`/`==`, `!=`/`<>`, `<`, `<=`, `>`, `>=`.
    Compare {
        cmp: CompareOp,
        left: Box<FilterNode>,
        right: Box<FilterNode>,
    },
    /// `operand In (v1, v2, ...)`. `Not In` is `Not` around this node.
    In {
        operand: Box<FilterNode>,
        values: Vec<FilterNode>,
    },
    /// `operand Between (low, high)`, inclusive.
    Between {
        operand: Box<FilterNode>,
        low: Box<FilterNode>,
        high: Box<FilterNode>,
    },
    /// `operand Like pattern`. `Not Like` is `Not` around this node.
    Like {
        operand: Box<FilterNode>,
        pattern: Box<FilterNode>,
    },
    /// `operand Is Null`. `Is Not Null` is `Not` around this node.
    IsNull {
        operand: Box<FilterNode>,
    },
    /// `+ - * / %`.
    Arithmetic {
        arith: ArithOp,
        left: Box<FilterNode>,
        right: Box<FilterNode>,
    },
    /// A supported function call such as `StartsWith([Color], 'LogFile')`. `name` keeps the
    /// criteria spelling; the compiler matches it ignoring case.
    Function {
        name: String,
        args: Vec<FilterNode>,
    },
    /// An aggregate, custom function, or Outlook-interval function. It matches nothing, the
    /// filter panel shows it in red, and it is never dropped (§3.6.1). `text` is the source text.
    Unsupported {
        text: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompareOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArithOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
}

/// Whether search filters rows or highlights matches (§3.6.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FindMode {
    Filter,
    Highlight,
}

/// Per-keyword default condition (`*` Contains, `^` StartsWith, `~` Like, `=` Equals).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FindCondition {
    Contains,
    StartsWith,
    Like,
    Equals,
}

/// Find-panel parser mode (§3.6.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FindParser {
    Mixed,
    And,
    Or,
    Exact,
}

/// Tab search and Find Across Files query (§3.6.3, §3.7.2 `find`). Matching ignores case
/// (F-13), so there is no case flag. Syntax parsing lives in `query`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindQuery {
    pub text: String,
    pub mode: FindMode,
    pub condition: FindCondition,
    pub parser: FindParser,
}

impl Default for FindQuery {
    /// Empty text, Highlight mode, Contains, Mixed (the layout defaults).
    fn default() -> Self {
        Self {
            text: String::new(),
            mode: FindMode::Highlight,
            condition: FindCondition::Contains,
            parser: FindParser::Mixed,
        }
    }
}

/// Format-rule appearance (§3.7.2). Colors are `#RRGGBB`; `null` text color means "pick for
/// contrast" (D-17).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Appearance {
    pub background: Option<String>,
    pub text: Option<String>,
    pub bold: bool,
    /// The rule's own font (C-05): family, size, and style flags beyond bold. `None` when the
    /// rule leaves the font alone, or only sets bold (which keeps the layout's Tahoma 8.25 pt).
    #[serde(default)]
    pub font: Option<RuleFont>,
}

/// Font a format rule applies to the cells it formats, replacing the grid font.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleFont {
    pub family: Option<String>,
    /// Size in hundredths of a point (8.25 pt is 825), so the type stays `Eq`.
    pub size_centipoints: Option<u32>,
    pub italic: bool,
    pub strikeout: bool,
    pub underline: bool,
}

/// Rule kind for `FormatRule::kind`. v1 files carry `expression`; the other C-02 kinds
/// (cells that contain, top/bottom, average, unique/duplicate, scales) arrive with M5 and M17
/// as additional values of this string, so `kind` stays a string rather than a closed enum.
pub const FORMAT_RULE_KIND_EXPRESSION: &str = "expression";
/// Unique/Duplicate Rules kinds: the rule formats cells whose value occurs more than once
/// (`duplicate`) or exactly once (`unique`) in its column; `expression` is `None`.
pub const FORMAT_RULE_KIND_DUPLICATE: &str = "duplicate";
pub const FORMAT_RULE_KIND_UNIQUE: &str = "unique";

/// Conditional-formatting rule (§2.7, §3.7.2 `formatRules`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatRule {
    pub name: String,
    pub column: String,
    /// DevExpress `ColumnApplyTo`: the column a rule's formatting is applied to, when it
    /// differs from the one the expression reads (`column`). `None` when the rule has none.
    pub column_apply_to: Option<String>,
    pub apply_to_row: bool,
    pub enabled: bool,
    pub kind: String,
    /// Criteria-language text for `kind == "expression"`; `None` for other kinds.
    pub expression: Option<String>,
    pub appearance: Appearance,
    /// TLE's `Tag = Marker` (C-07): true on a rule the rule copy appended from the global rules, so
    /// a save's `RemoveFrom` takes out exactly those. A flag rather than an id: TLE's marker is
    /// one shared object, so every copy is interchangeable, and a flag survives an edit in the
    /// rule manager (the UI sends the rule back as received). Over the wire only; the layout
    /// writer never serializes it and the layout readers set it false.
    #[serde(default)]
    pub global_copy: bool,
}

/// One column entry of a layout (§3.7.2 `columns`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnLayout {
    pub field: String,
    pub visible: bool,
    pub index: u32,
    pub width: Option<u32>,
    pub pinned: bool,
}

/// A layout's saved filter (§3.7.2 `filter`): criteria text plus the enabled flag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutFilter {
    pub criteria: String,
    pub enabled: bool,
}

/// Current `LayoutModel::format_version`.
pub const LAYOUT_FORMAT_VERSION: u32 = 1;

/// Native layout model (§3.7.2). Field-for-field with the JSON file on disk. A session's
/// per-file `view` is this object without `fileTypeId`, so sessions reuse it with that key
/// removed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutModel {
    pub format_version: u32,
    pub file_type_id: FileTypeId,
    pub columns: Vec<ColumnLayout>,
    pub sort: Vec<SortSpec>,
    pub groups: Vec<GroupSpec>,
    pub filter: Option<LayoutFilter>,
    pub find: FindQuery,
    /// The layout's own Search options Behavior: `None` when the file has none (an unset
    /// Behavior opens as Filter, S-02), `Some` when it names Filter or Search.
    #[serde(default)]
    pub find_behavior: Option<FindMode>,
    pub format_rules: Vec<FormatRule>,
    pub show_auto_filter_row: bool,
    pub show_group_panel: bool,
    pub recent_filters: Vec<String>,
}

/// What only the grid knows when a layout saves: the columns as shown (order, visibility,
/// widths) and the Search options. Sort, groups, filter, and find text come from the tab's
/// installed view in the engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutSnapshot {
    /// Every data column in display order (Line and Tag excluded).
    pub columns: Vec<SnapshotColumn>,
    /// `None` while the layout had no Behavior and the tab still shows the default (Filter).
    pub behavior: Option<FindMode>,
    pub condition: FindCondition,
    pub parser: FindParser,
    /// The first pinned column's caption (G-11), when columns are pinned.
    pub first_pinned: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotColumn {
    pub field: String,
    pub visible: bool,
    pub width: Option<u32>,
}

impl LayoutModel {
    /// An empty layout for a type: no columns, no sort, no filter, panels hidden.
    pub fn plain(file_type_id: FileTypeId) -> Self {
        Self {
            format_version: LAYOUT_FORMAT_VERSION,
            file_type_id,
            columns: Vec::new(),
            sort: Vec::new(),
            groups: Vec::new(),
            filter: None,
            find: FindQuery::default(),
            find_behavior: None,
            format_rules: Vec::new(),
            show_auto_filter_row: false,
            show_group_panel: false,
            recent_filters: Vec::new(),
        }
    }
}

/// Everything that determines which rows show and in what order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewState {
    pub filter: Option<FilterNode>,
    pub sort: Vec<SortSpec>,
    pub groups: Vec<GroupSpec>,
    pub find: Option<FindQuery>,
    pub tagged_only: bool,
    /// Group levels ordered by count. Absent in older files and sessions: empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub group_summary_sort: Vec<SummarySort>,
}

/// Settings keys and defaults (§3.9). The ten TLE keys live in `Settings/TLE_settings.xml` under
/// TLE's own element names (matches TLE), read at start and written only at exit. The
/// one app-only key lives in `Settings/TimelineReviewer_settings.json`. The debug-messages
/// toggle is not saved, as in TLE (A-11).
pub mod settings_keys {
    // TLE_settings.xml, in §3.9's order.
    pub const COPY_COLUMN_HEADERS: &str = "CopyColumnHeaders";
    pub const COPY_RIGHT_CLICK: &str = "CopyRightClick";
    pub const DATE_TIME_FORMAT: &str = "DateTimeFormat";
    pub const DETAILS_ON_TOP: &str = "DetailsOnTop";
    pub const DETAILS_PANE: &str = "DetailsPane";
    pub const FIRST_PINNED_COLUMNS: &str = "FirstPinnedColumns";
    pub const FONT_NAME: &str = "FontName";
    pub const FONT_SIZE: &str = "FontSize";
    pub const MULTILINE_TABS: &str = "MultilineTabs";
    pub const THEME: &str = "Theme";

    /// The ten TLE keys.
    pub const TLE_KEYS: [&str; 10] = [
        COPY_COLUMN_HEADERS,
        COPY_RIGHT_CLICK,
        DATE_TIME_FORMAT,
        DETAILS_ON_TOP,
        DETAILS_PANE,
        FIRST_PINNED_COLUMNS,
        FONT_NAME,
        FONT_SIZE,
        MULTILINE_TABS,
        THEME,
    ];

    // TimelineReviewer_settings.json.
    pub const STORE_MEMORY_LIMIT_MIB: &str = "storeMemoryLimitMiB";

    /// The app-only keys.
    pub const APP_KEYS: [&str; 1] = [STORE_MEMORY_LIMIT_MIB];

    pub const DEFAULT_COPY_COLUMN_HEADERS: bool = true;
    pub const DEFAULT_COPY_RIGHT_CLICK: bool = false;
    pub const DEFAULT_DATE_TIME_FORMAT: &str = "yyyy-MM-dd HH:mm:ss";
    pub const DEFAULT_DETAILS_ON_TOP: bool = false;
    pub const DEFAULT_DETAILS_PANE: bool = false;
    /// The setting stays `Consolas`; D-23 picks the substitute at display time.
    pub const DEFAULT_FONT_NAME: &str = "Consolas";
    /// Display-time substitutes when Consolas is missing, in order (D-23).
    pub const FONT_FALLBACKS: [&str; 2] = ["ui-monospace", "Menlo"];
    pub const DEFAULT_FONT_SIZE: u32 = 12;
    pub const DEFAULT_MULTILINE_TABS: bool = true;
    /// TLE's default skin name; it maps to Light (D-12).
    pub const DEFAULT_THEME: &str = "Office 2019 Colorful";
    /// What Light and Dark write back (D-12); System writes `System`.
    pub const THEME_LIGHT: &str = "Office 2019 Colorful";
    pub const THEME_DARK: &str = "Office 2019 Black";
    pub const THEME_SYSTEM: &str = "System";
    pub const DEFAULT_STORE_MEMORY_LIMIT_MIB: u32 = 1024;

    /// The appearance a theme name maps to on read: names containing "Black", "Dark" or
    /// "Bezier" are Dark, "System" is System, anything else is Light (D-12).
    pub fn appearance_for_theme(name: &str) -> &'static str {
        if name == THEME_SYSTEM {
            "system"
        } else if ["Black", "Dark", "Bezier"].iter().any(|k| name.contains(k)) {
            "dark"
        } else {
            "light"
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MessageLevel {
    Info,
    Warning,
    Error,
}

/// One line of the Messages log (§3.1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub level: MessageLevel,
    pub text: String,
    pub file: Option<FileId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_keys_match_spec_3_9() {
        assert_eq!(
            settings_keys::TLE_KEYS,
            [
                "CopyColumnHeaders",
                "CopyRightClick",
                "DateTimeFormat",
                "DetailsOnTop",
                "DetailsPane",
                "FirstPinnedColumns",
                "FontName",
                "FontSize",
                "MultilineTabs",
                "Theme",
            ]
        );
        assert_eq!(settings_keys::APP_KEYS, ["storeMemoryLimitMiB"]);
    }

    #[test]
    fn settings_defaults_match_the_original_and_the_spec() {
        use settings_keys::*;
        assert_eq!(DEFAULT_DATE_TIME_FORMAT, "yyyy-MM-dd HH:mm:ss");
        assert_eq!((DEFAULT_FONT_NAME, DEFAULT_FONT_SIZE), ("Consolas", 12));
        assert_eq!(FONT_FALLBACKS, ["ui-monospace", "Menlo"]);
        assert_eq!(DEFAULT_THEME, "Office 2019 Colorful");
        assert_eq!(appearance_for_theme(DEFAULT_THEME), "light");
        assert_eq!(
            [
                DEFAULT_COPY_COLUMN_HEADERS,
                DEFAULT_MULTILINE_TABS,
                DEFAULT_COPY_RIGHT_CLICK,
                DEFAULT_DETAILS_ON_TOP,
                DEFAULT_DETAILS_PANE,
            ],
            [true, true, false, false, false]
        );
        assert_eq!(DEFAULT_STORE_MEMORY_LIMIT_MIB, 1024);
    }

    #[test]
    fn theme_names_map_to_appearances() {
        use settings_keys::*;
        assert_eq!(appearance_for_theme(THEME_DARK), "dark");
        assert_eq!(appearance_for_theme("Bezier"), "dark");
        assert_eq!(appearance_for_theme("Visual Studio 2013 Dark"), "dark");
        assert_eq!(appearance_for_theme("The Bezier"), "dark");
        assert_eq!(appearance_for_theme("Basic"), "light");
        assert_eq!(appearance_for_theme(THEME_SYSTEM), "system");
    }

    #[test]
    fn record_index_is_8_bytes_per_row_and_lines_are_positions() {
        assert_eq!(RecordIndex::BYTES_PER_ROW, 8);
        let mut idx = RecordIndex::with_capacity(3);
        for off in [10, 25, 40] {
            idx.push(off);
        }
        assert_eq!(idx.len(), 3);
        assert_eq!(idx.offset_of(1), Some(10));
        assert_eq!(idx.offset_of(3), Some(40));
        assert_eq!(idx.offset_of(0), None);
        assert_eq!(idx.offset_of(4), None);
        assert_eq!(idx.line_at(0), Some(1));
        assert_eq!(idx.line_at(3), None);
    }

    #[test]
    fn layout_model_round_trips_spec_3_7_2_example() {
        let json = r##"{
          "formatVersion": 1,
          "fileTypeId": "TLEFileEZTools.EvtxECmd",
          "columns": [{"field": "Line", "visible": true, "index": 0, "width": 64, "pinned": true}],
          "sort": [{"field": "TimeCreated", "direction": "ascending"}],
          "groups": ["Channel"],
          "filter": {"criteria": "[EventId] In (4624, 4625)", "enabled": true},
          "find": {"text": "", "mode": "highlight", "condition": "contains", "parser": "mixed"},
          "formatRules": [{"name": "Format0", "column": "LongDescription", "columnApplyTo": "Channel", "applyToRow": false, "enabled": true,
                           "kind": "expression", "expression": "StartsWith([Color], 'LogFile')",
                           "appearance": {"background": "#F3F1EA", "text": null, "bold": false}}],
          "showAutoFilterRow": true,
          "showGroupPanel": true,
          "recentFilters": ["[ArtifactName] = 'Registry'"]
        }"##;
        let model: LayoutModel = serde_json::from_str(json).unwrap();
        // `globalCopy` is absent from the §3.7.2 file shape (it never reaches a layout file):
        // it reads as false, and the wire form always carries it.
        assert!(!model.format_rules[0].global_copy);
        let mut expect: serde_json::Value = serde_json::from_str(json).unwrap();
        expect["formatRules"][0]["globalCopy"] = false.into();
        // `font` (a rule's own font) is absent from older files: null, and the wire form carries it.
        expect["formatRules"][0]["appearance"]["font"] = serde_json::Value::Null;
        // `findBehavior` (the layout's own Behavior) is absent from older payloads: null.
        assert_eq!(model.find_behavior, None);
        expect["findBehavior"] = serde_json::Value::Null;
        assert_eq!(serde_json::to_value(&model).unwrap(), expect);
    }

    #[test]
    fn sixty_four_bit_values_do_not_cross_as_json_numbers() {
        let ticks = 638_975_232_001_234_567_i64;
        assert!(ticks > (1_i64 << 53));
        for v in [
            Value::Ticks(Ticks(ticks)),
            Value::Int64(i64::MIN),
            Value::UInt64(u64::MAX),
            Value::Duration(ticks),
        ] {
            let json = serde_json::to_value(&v).unwrap();
            assert!(json["v"].is_string(), "{json}");
            assert_eq!(serde_json::from_value::<Value>(json).unwrap(), v);
        }
        // A bare JSON number is rejected rather than silently rounded.
        let bad = serde_json::json!({"t": "ticks", "v": 638975232001234567_i64});
        assert!(serde_json::from_value::<Value>(bad).is_err());
    }
}
