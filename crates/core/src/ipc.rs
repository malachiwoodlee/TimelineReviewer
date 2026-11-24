//! IPC contract (SPEC §3.14). `ui/src/ipc/types.ts` mirrors these by hand; the contract
//! test serializes `samples` and the UI suite decodes the same JSON.

use crate::{
    Appearance, ArithOp, ColumnLayout, ColumnType, CompareOp, FORMAT_RULE_KIND_EXPRESSION, FileId,
    FileTypeId, FilterNode, FindCondition, FindMode, FindParser, FindQuery, FormatRule, GroupSpec,
    LayoutFilter, LayoutModel, Message, MessageLevel, SortDirection, SortSpec, Ticks, Value,
    ViewState,
};
use serde::{Deserialize, Serialize};

/// Default rows per page (§3.14).
pub const DEFAULT_PAGE_SIZE: u32 = 256;

/// Name of the Tauri event that carries every [`NativeEvent`] (payload: the event itself).
pub const NATIVE_EVENT_NAME: &str = "native-event";

/// Column names of the Arrow page (§3.14). Every page holds one `Utf8` column per requested
/// visible column plus these. The UI mirrors them in `PAGE_COLUMNS`.
pub mod page_columns {
    /// UInt32: the record's Line number.
    pub const LINE: &str = "__line";
    /// Boolean: tag state.
    pub const TAG: &str = "__tag";
    /// UInt8: 0 data row, 1 group header.
    pub const KIND: &str = "__kind";
    /// UInt8: group nesting depth.
    pub const DEPTH: &str = "__depth";
    /// Utf8: label of a group row.
    pub const GROUP_LABEL: &str = "__group_label";
    /// Boolean: group row expanded.
    pub const EXPANDED: &str = "__expanded";
    /// UInt16: index into the per-snapshot style table.
    pub const ROW_STYLE: &str = "__row_style";
    /// Binary: one u16 style index per requested column.
    pub const CELL_STYLE: &str = "__cell_style";
    /// Binary: packed (column u16, start u32, length u32) spans.
    pub const HIGHLIGHTS: &str = "__highlights";

    /// The engine's own name for a field the wire spells as a page column: `__line` is `Line`
    /// and `__tag` is `Tag` (the grid's fixed header fields). Every other name passes through.
    /// The one alias table; the engine applies it once where a view or column name enters.
    pub fn field_name(name: &str) -> &str {
        if name == LINE {
            "Line"
        } else if name == TAG {
            "Tag"
        } else {
            name
        }
    }

    pub const ALL: [&str; 9] = [
        LINE,
        TAG,
        KIND,
        DEPTH,
        GROUP_LABEL,
        EXPANDED,
        ROW_STYLE,
        CELL_STYLE,
        HIGHLIGHTS,
    ];
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenFileRequest {
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    pub ty: ColumnType,
    pub visible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSchema {
    pub file_id: FileId,
    pub file_type: String,
    pub columns: Vec<ColumnInfo>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetViewStateRequest {
    pub file_id: FileId,
    pub view: ViewState,
}

/// Response of `set_view_state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewReady {
    pub generation: u64,
    pub row_count: u64,
    pub group_count: u64,
}

/// `fetch_page` arguments. The response is one raw Arrow IPC stream message (binary).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchPageRequest {
    pub file_id: FileId,
    pub generation: u64,
    pub start: u64,
    pub count: u32,
    pub columns: Vec<String>,
}

/// `fetch_tall_rows` arguments (§3.13 row heights, §3.14). `columns` names the visible `*Zone*`
/// columns. The response is binary: see [`encode_tall_rows`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchTallRowsRequest {
    pub file_id: FileId,
    pub generation: u64,
    pub columns: Vec<String>,
}

/// The tall rows of one `*Zone*` column in one view generation: view row indices (strictly
/// increasing) and each row's line count (at least 2, at most [`MAX_TALL_LINES`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TallRows {
    pub rows: Vec<u32>,
    pub lines: Vec<u16>,
}

/// The `Uint16` line count clamps here (§3.13: no line cap, so the wire type is the limit).
pub const MAX_TALL_LINES: u16 = u16::MAX;

/// Why a `fetch_tall_rows` payload failed to encode or decode.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TallRowsError {
    #[error("tall rows: {0}")]
    Invalid(String),
}

fn invalid<T>(msg: impl Into<String>) -> Result<T, TallRowsError> {
    Err(TallRowsError::Invalid(msg.into()))
}

impl TallRows {
    fn check(&self) -> Result<(), TallRowsError> {
        if self.rows.len() != self.lines.len() {
            return invalid("rows and lines differ in length");
        }
        if self.rows.windows(2).any(|w| w[0] >= w[1]) {
            return invalid("rows are not strictly increasing");
        }
        if self.lines.iter().any(|&l| l < 2) {
            return invalid("a tall row has fewer than 2 lines");
        }
        Ok(())
    }
}

/// Wire form of the `fetch_tall_rows` response (all little-endian, every section 4-byte aligned
/// so the UI reads it through typed-array views):
///
/// - `u32` column count `N`, equal to the request's column count, in request order
/// - per column: `u32` tall-row count `K`; `K` x `u32` row indices; `K` x `u16` line counts;
///   zero padding to a 4-byte boundary
///
/// That is 6 bytes per tall row. A dense list is the engine's concern: it may send block prefix
/// sums instead once the engine defines them (§3.14); this version carries the sparse form.
pub fn encode_tall_rows(columns: &[TallRows]) -> Result<Vec<u8>, TallRowsError> {
    let mut out = Vec::new();
    out.extend_from_slice(
        &u32::try_from(columns.len())
            .or_else(|_| invalid("too many columns"))?
            .to_le_bytes(),
    );
    for c in columns {
        c.check()?;
        out.extend_from_slice(
            &u32::try_from(c.rows.len())
                .or_else(|_| invalid("too many rows"))?
                .to_le_bytes(),
        );
        for r in &c.rows {
            out.extend_from_slice(&r.to_le_bytes());
        }
        for l in &c.lines {
            out.extend_from_slice(&l.to_le_bytes());
        }
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }
    Ok(out)
}

/// Inverse of [`encode_tall_rows`]; rejects short or trailing bytes, bad padding, and lists
/// that break the [`TallRows`] invariants.
pub fn decode_tall_rows(bytes: &[u8]) -> Result<Vec<TallRows>, TallRowsError> {
    let mut at = 0usize;
    let u32_at = |at: &mut usize| -> Result<u32, TallRowsError> {
        let b = bytes
            .get(*at..*at + 4)
            .map_or_else(|| invalid("truncated"), Ok)?;
        *at += 4;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let n = u32_at(&mut at)?;
    let mut out = Vec::new();
    for _ in 0..n {
        let k = u32_at(&mut at)? as usize;
        let mut c = TallRows::default();
        for _ in 0..k {
            c.rows.push(u32_at(&mut at)?);
        }
        for _ in 0..k {
            let b = bytes
                .get(at..at + 2)
                .map_or_else(|| invalid("truncated"), Ok)?;
            c.lines.push(u16::from_le_bytes([b[0], b[1]]));
            at += 2;
        }
        while !at.is_multiple_of(4) {
            if bytes.get(at) != Some(&0) {
                return invalid("nonzero or missing padding");
            }
            at += 1;
        }
        c.check()?;
        out.push(c);
    }
    if at != bytes.len() {
        return invalid("trailing bytes");
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum IpcError {
    #[error("stale view generation")]
    StaleGeneration,
    #[error("unknown file")]
    UnknownFile,
    #[error("{message}")]
    Failed { message: String },
}

/// Ordered Rust-to-UI stream payloads (sent over `tauri::ipc::Channel`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "event",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum StreamEvent {
    IngestProgress {
        file_id: FileId,
        rows: u64,
        bytes_done: u64,
        bytes_total: u64,
    },
    ViewReady {
        file_id: FileId,
        ready: ViewReady,
    },
    Log {
        message: Message,
    },
    /// What the file's format rules style changed without a new view (a Unique/Duplicate set
    /// finished building): the UI fetches the pages it shows again.
    StyleChanged {
        file_id: FileId,
    },
}

/// Native events (`emit`) from Rust to the UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum NativeEvent {
    Menu {
        id: String,
    },
    /// `paths` open as data files; `sessions` go to session open (command line, Finder, Dock).
    /// The UI opens the sessions first, then the files (D-18).
    FilesOpened {
        paths: Vec<String>,
        #[serde(default)]
        sessions: Vec<String>,
    },
    AppearanceChanged {
        dark: bool,
    },
}

/// A node of every `FilterNode` shape, for the contract test.
fn filter_samples() -> serde_json::Value {
    let col = |name: &str| FilterNode::Column { name: name.into() };
    let text = |t: &str| FilterNode::Literal {
        value: Value::Text(t.into()),
    };
    let num = |n: i64| FilterNode::Literal {
        value: Value::Int64(n),
    };
    let boxed = |n: FilterNode| Box::new(n);
    serde_json::json!({
        "literal": FilterNode::Literal { value: Value::Ticks(Ticks(BIG_TICKS)) },
        "column": col("ArtifactName"),
        "and": FilterNode::And { children: vec![col("A"), col("B")] },
        "or": FilterNode::Or { children: vec![col("A"), col("B")] },
        "not": FilterNode::Not { child: boxed(col("A")) },
        "compare": FilterNode::Compare { cmp: CompareOp::Ge, left: boxed(col("A")), right: boxed(num(3)) },
        "in": FilterNode::In { operand: boxed(col("EventId")), values: vec![num(4624), num(4625)] },
        "between": FilterNode::Between { operand: boxed(col("A")), low: boxed(num(1)), high: boxed(num(9)) },
        "like": FilterNode::Like { operand: boxed(col("A")), pattern: boxed(text("%x%")) },
        "isNull": FilterNode::IsNull { operand: boxed(col("A")) },
        "arithmetic": FilterNode::Arithmetic { arith: ArithOp::Mod, left: boxed(col("A")), right: boxed(num(2)) },
        "function": FilterNode::Function { name: "StartsWith".into(), args: vec![col("Color"), text("LogFile")] },
        "unsupported": FilterNode::Unsupported { text: "Sum([A])".into() },
    })
}

/// 638975232001234567 ticks: above 2^53, so a JSON number would round it.
pub const BIG_TICKS: i64 = 638_975_232_001_234_567;

/// The layout object used in the contract sample; exercises every §3.7.2 field.
pub fn sample_layout() -> LayoutModel {
    LayoutModel {
        format_version: crate::LAYOUT_FORMAT_VERSION,
        file_type_id: FileTypeId("TLEFileEZTools.EvtxECmd".into()),
        columns: vec![ColumnLayout {
            field: "Line".into(),
            visible: true,
            index: 0,
            width: Some(64),
            pinned: true,
        }],
        sort: vec![SortSpec {
            field: "TimeCreated".into(),
            direction: SortDirection::Ascending,
        }],
        groups: vec![GroupSpec("Channel".into())],
        filter: Some(LayoutFilter {
            criteria: "[EventId] In (4624, 4625)".into(),
            enabled: true,
        }),
        find: FindQuery::default(),
        find_behavior: Some(FindMode::Filter),
        format_rules: vec![FormatRule {
            name: "Format0".into(),
            column: "LongDescription".into(),
            column_apply_to: Some("Channel".into()),
            apply_to_row: false,
            enabled: true,
            kind: FORMAT_RULE_KIND_EXPRESSION.into(),
            expression: Some("StartsWith([Color], 'LogFile')".into()),
            appearance: Appearance {
                background: Some("#F3F1EA".into()),
                text: None,
                bold: false,
                font: None,
            },
            global_copy: true,
        }],
        show_auto_filter_row: true,
        show_group_panel: true,
        recent_filters: vec!["[ArtifactName] = 'Registry'".into()],
    }
}

/// Two columns for the contract sample: a sparse one and an empty one.
pub fn sample_tall_rows() -> Vec<TallRows> {
    vec![
        TallRows {
            rows: vec![3, 10, 2_000_000],
            lines: vec![2, 7, MAX_TALL_LINES],
        },
        TallRows::default(),
    ]
}

fn sample_tall_rows_payload() -> Vec<u8> {
    encode_tall_rows(&sample_tall_rows()).expect("sample is valid")
}

/// Sample values for the contract test. Add one per IPC type that crosses the boundary.
pub fn samples() -> serde_json::Value {
    let file_id = FileId(7);
    let ready = ViewReady {
        generation: 3,
        row_count: 2_000_000,
        group_count: 0,
    };
    let find = FindQuery {
        text: "svchost".into(),
        mode: FindMode::Filter,
        condition: FindCondition::StartsWith,
        parser: FindParser::Exact,
    };
    let view = ViewState {
        filter: Some(FilterNode::Function {
            name: "Contains".into(),
            args: vec![
                FilterNode::Column {
                    name: "LongDescription".into(),
                },
                FilterNode::Literal {
                    value: Value::Text("107".into()),
                },
            ],
        }),
        sort: vec![SortSpec {
            field: "Line".into(),
            direction: SortDirection::Descending,
        }],
        groups: vec![GroupSpec("Channel".into())],
        find: Some(find.clone()),
        tagged_only: true,
        group_summary_sort: Vec::new(),
    };
    serde_json::json!({
        "openFileRequest": OpenFileRequest { path: "/tmp/a.csv".into() },
        "fileSchema": FileSchema {
            file_id,
            file_type: "TLEFileEZTools.Boot".into(),
            columns: vec![ColumnInfo { name: "Line".into(), ty: ColumnType::UInt64, visible: true }],
        },
        "setViewStateRequest": SetViewStateRequest { file_id, view: ViewState::default() },
        "setViewStateRequestFull": SetViewStateRequest { file_id, view },
        "viewReady": ready,
        "fetchPageRequest": FetchPageRequest {
            file_id, generation: 3, start: 0, count: DEFAULT_PAGE_SIZE, columns: vec!["Line".into()],
        },
        "fetchTallRowsRequest": FetchTallRowsRequest {
            file_id, generation: 3, columns: vec!["ZoneIdContents".into(), "ZoneInfo".into()],
        },
        "tallRowsPayload": sample_tall_rows_payload(),
        "findQuery": find,
        "layoutModel": sample_layout(),
        "values": [
            Value::Null,
            Value::Text("a".into()),
            Value::Int64(i64::MIN),
            Value::UInt64(u64::MAX),
            Value::Double(1.5),
            Value::Bool(true),
            Value::Ticks(Ticks(BIG_TICKS)),
            Value::Duration(-BIG_TICKS),
            Value::Double(f64::NAN),
            Value::Double(f64::INFINITY),
            Value::Double(f64::NEG_INFINITY),
        ],
        "filterNodes": filter_samples(),
        "pageColumns": page_columns::ALL,
        "nativeEventName": NATIVE_EVENT_NAME,
        "ipcErrorStale": IpcError::StaleGeneration,
        "ipcErrorUnknownFile": IpcError::UnknownFile,
        "ipcErrorFailed": IpcError::Failed { message: "boom".into() },
        "streamIngestProgress": StreamEvent::IngestProgress { file_id, rows: 10, bytes_done: 100, bytes_total: 1000 },
        "streamViewReady": StreamEvent::ViewReady { file_id, ready },
        "streamLog": StreamEvent::Log {
            message: Message { level: MessageLevel::Warning, text: "skipped 3 rows".into(), file: Some(file_id) },
        },
        "streamStyleChanged": StreamEvent::StyleChanged { file_id },
        "nativeMenu": NativeEvent::Menu { id: "file.open".into() },
        "nativeFilesOpened": NativeEvent::FilesOpened { paths: vec!["/tmp/a.csv".into()], sessions: vec!["/tmp/s.tle_sess".into()] },
        "nativeAppearanceChanged": NativeEvent::AppearanceChanged { dark: true },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_event_wire_shape() {
        let json = serde_json::to_value(NativeEvent::Menu {
            id: "file.open".into(),
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({"event": "menu", "id": "file.open"})
        );
    }

    #[test]
    fn tall_rows_wire_shape_and_round_trip() {
        let bytes = encode_tall_rows(&sample_tall_rows()).unwrap();
        // N=2; col 0: K=3, rows 3/10/2000000, lines 2/7/65535 + 2 pad bytes; col 1: K=0.
        let mut want: Vec<u8> = vec![2, 0, 0, 0, 3, 0, 0, 0];
        for r in [3u32, 10, 2_000_000] {
            want.extend(r.to_le_bytes());
        }
        for l in [2u16, 7, 65_535] {
            want.extend(l.to_le_bytes());
        }
        want.extend([0, 0, 0, 0, 0, 0]);
        assert_eq!(bytes, want);
        assert_eq!(bytes.len(), 4 + (4 + 3 * 6 + 2) + 4);
        assert_eq!(decode_tall_rows(&bytes).unwrap(), sample_tall_rows());
    }

    #[test]
    fn tall_rows_reject_bad_input() {
        let bad = |t: TallRows| encode_tall_rows(&[t]).is_err();
        assert!(bad(TallRows {
            rows: vec![5, 5],
            lines: vec![2, 2]
        }));
        assert!(bad(TallRows {
            rows: vec![5, 4],
            lines: vec![2, 2]
        }));
        assert!(bad(TallRows {
            rows: vec![5],
            lines: vec![1]
        }));
        assert!(bad(TallRows {
            rows: vec![5],
            lines: vec![]
        }));
        let good = encode_tall_rows(&sample_tall_rows()).unwrap();
        assert!(decode_tall_rows(&good[..good.len() - 1]).is_err());
        let mut trailing = good.clone();
        trailing.push(0);
        assert!(decode_tall_rows(&trailing).is_err());
        let mut pad = good;
        pad[4 + 4 + 18] = 1; // first padding byte of column 0
        assert!(decode_tall_rows(&pad).is_err());
    }

    #[test]
    fn samples_round_trip_and_match_ts_fixture() {
        let s = samples();
        let back: FetchPageRequest = serde_json::from_value(s["fetchPageRequest"].clone()).unwrap();
        assert_eq!(back.count, DEFAULT_PAGE_SIZE);
        // 64-bit values travel as strings (B4): no JSON number above 2^53 appears anywhere.
        assert_eq!(s["values"][6]["v"], "638975232001234567");
        assert_eq!(
            s["filterNodes"]["literal"]["value"]["v"],
            "638975232001234567"
        );
        // Non-finite doubles travel as strings (JSON has no literal for them).
        assert_eq!(s["values"][8]["v"], "NaN");
        assert_eq!(s["values"][9]["v"], "Infinity");
        assert_eq!(s["values"][10]["v"], "-Infinity");
        let layout: LayoutModel = serde_json::from_value(s["layoutModel"].clone()).unwrap();
        assert_eq!(layout, sample_layout());
        let view: SetViewStateRequest =
            serde_json::from_value(s["setViewStateRequestFull"].clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            s["setViewStateRequestFull"]
        );
        // Writes the fixture the UI contract test decodes. `cargo test` regenerates it.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../ui/tests/unit/ipc-samples.json");
        let text = serde_json::to_string_pretty(&s).unwrap() + "\n";
        if std::env::var_os("CI").is_some() {
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                text,
                "run cargo test -p timeline-reviewer-core and commit"
            );
        } else {
            std::fs::write(&path, text).unwrap();
        }
    }
}
