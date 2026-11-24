// Hand-written mirror of crates/core/src/{types,ipc}.rs (SPEC sections 3.7.2, 3.14). FROZEN at M1.
// tests/unit/ipc-contract.test.ts decodes the samples that `cargo test -p timeline-reviewer-core`
// writes to tests/unit/ipc-samples.json through the strict decoders in ./decode.ts, so a
// field added or renamed on either side breaks one test.

export type FileId = number;

/** A 64-bit integer as a decimal string. JSON numbers lose digits above 2^53, so Int64, UInt64,
 * ticks, and durations cross IPC as strings (crates/core/src/wire.rs). Convert with `toBigInt`. */
export type Int64String = string;

export function toBigInt(v: Int64String): bigint {
  if (!/^-?\d+$/.test(v)) throw new Error(`not a 64-bit integer string: ${JSON.stringify(v)}`);
  return BigInt(v);
}

export const INT64_MIN = -(2n ** 63n);
export const INT64_MAX = 2n ** 63n - 1n;
export const UINT64_MAX = 2n ** 64n - 1n;

export type ColumnType = "text" | "int64" | "uInt64" | "double" | "bool" | "ticks" | "duration";

/** One typed cell. `ticks` are 100 ns units since 0001-01-01; `duration` is TimeSpan ticks. */
export type Value =
  | { t: "null" }
  | { t: "text"; v: string }
  | { t: "int64"; v: Int64String }
  | { t: "uInt64"; v: Int64String }
  /** Non-finite values travel as "NaN" / "Infinity" / "-Infinity"; decoded to JS numbers. */
  | { t: "double"; v: number }
  | { t: "bool"; v: boolean }
  | { t: "ticks"; v: Int64String }
  | { t: "duration"; v: Int64String };

export type SortDirection = "ascending" | "descending";
export interface SortSpec { field: string; direction: SortDirection }
/** A grouping column: a bare column name (SPEC section 3.7.2 `groups`). */
export type GroupSpec = string;

export type CompareOp = "eq" | "ne" | "lt" | "le" | "gt" | "ge";
export type ArithOp = "add" | "sub" | "mul" | "div" | "mod";

/** Criteria AST (SPEC section 3.6.1). One expression tree for predicates and operands. */
export type FilterNode =
  | { op: "literal"; value: Value }
  | { op: "column"; name: string }
  | { op: "and"; children: FilterNode[] }
  | { op: "or"; children: FilterNode[] }
  | { op: "not"; child: FilterNode }
  | { op: "compare"; cmp: CompareOp; left: FilterNode; right: FilterNode }
  | { op: "in"; operand: FilterNode; values: FilterNode[] }
  | { op: "between"; operand: FilterNode; low: FilterNode; high: FilterNode }
  | { op: "like"; operand: FilterNode; pattern: FilterNode }
  | { op: "isNull"; operand: FilterNode }
  | { op: "arithmetic"; arith: ArithOp; left: FilterNode; right: FilterNode }
  | { op: "function"; name: string; args: FilterNode[] }
  | { op: "unsupported"; text: string };

export type FindMode = "filter" | "highlight";
export type FindCondition = "contains" | "startsWith" | "like" | "equals";
export type FindParser = "mixed" | "and" | "or" | "exact";
export interface FindQuery {
  text: string;
  mode: FindMode;
  condition: FindCondition;
  parser: FindParser;
}

/** A rule's own font (C-05). Size is in hundredths of a point (8.25 pt is 825). */
export interface RuleFont {
  family: string | null;
  sizeCentipoints: number | null;
  italic: boolean;
  strikeout: boolean;
  underline: boolean;
}
export interface Appearance { background: string | null; text: string | null; bold: boolean; font: RuleFont | null }
export interface FormatRule {
  name: string;
  column: string;
  /** DevExpress ColumnApplyTo: the column the formatting applies to, or null. */
  columnApplyTo: string | null;
  applyToRow: boolean;
  enabled: boolean;
  /** Currently always "expression"; other C-02 kinds arrive as additional values. */
  kind: string;
  expression: string | null;
  appearance: Appearance;
  /** TLE's Tag = Marker: a copy of a global rule. Keep it through edits; never written to a layout file. */
  globalCopy: boolean;
}
export interface ColumnLayout {
  field: string;
  visible: boolean;
  index: number;
  width: number | null;
  pinned: boolean;
}
export interface LayoutFilter { criteria: string; enabled: boolean }

/** SPEC section 3.7.2, field for field. */
export interface LayoutModel {
  formatVersion: number;
  fileTypeId: string;
  columns: ColumnLayout[];
  sort: SortSpec[];
  groups: GroupSpec[];
  filter: LayoutFilter | null;
  find: FindQuery;
  /** The layout's own Behavior; null when the file has none (opens as Filter). */
  findBehavior: FindMode | null;
  formatRules: FormatRule[];
  showAutoFilterRow: boolean;
  showGroupPanel: boolean;
  recentFilters: string[];
}

export interface ViewState {
  filter: FilterNode | null;
  sort: SortSpec[];
  groups: GroupSpec[];
  find: FindQuery | null;
  taggedOnly: boolean;
  /** Group levels ordered by their Count summary (the chip menu's Sort by Summary); absent means none. */
  groupSummarySort?: SortSpec[];
}

export const DEFAULT_PAGE_SIZE = 256;

/** Tauri event that carries every NativeEvent (core::ipc::NATIVE_EVENT_NAME). */
export const NATIVE_EVENT_NAME = "native-event";

/** Column names of the Arrow page (SPEC section 3.14; core::ipc::page_columns). */
export const PAGE_COLUMNS = {
  line: "__line",
  tag: "__tag",
  kind: "__kind",
  depth: "__depth",
  groupLabel: "__group_label",
  expanded: "__expanded",
  rowStyle: "__row_style",
  cellStyle: "__cell_style",
  highlights: "__highlights",
} as const;

export interface OpenFileRequest { path: string }
export interface ColumnInfo { name: string; ty: ColumnType; visible: boolean }
export interface FileSchema { fileId: FileId; fileType: string; columns: ColumnInfo[] }
export interface SetViewStateRequest { fileId: FileId; view: ViewState }
export interface ViewReady { generation: number; rowCount: number; groupCount: number }
export interface FetchPageRequest {
  fileId: FileId;
  generation: number;
  start: number;
  count: number;
  columns: string[];
}

/** `fetch_tall_rows` arguments (SPEC section 3.13 row heights): the visible `*Zone*` columns. */
export interface FetchTallRowsRequest { fileId: FileId; generation: number; columns: string[] }

/** One column's tall rows in one view generation: strictly increasing view row indices and their
 * line counts (2 to 65,535, the Uint16 clamp). Decoded from the binary `fetch_tall_rows`
 * response by `decodeTallRows` (crates/core/src/ipc.rs `encode_tall_rows` documents the layout). */
export interface TallRows { rows: Uint32Array; lines: Uint16Array }

export type IpcError =
  | { kind: "staleGeneration" }
  | { kind: "unknownFile" }
  | { kind: "failed"; message: string };

export type MessageLevel = "info" | "warning" | "error";
export interface Message { level: MessageLevel; text: string; file: FileId | null }

export type StreamEvent =
  | { event: "ingestProgress"; fileId: FileId; rows: number; bytesDone: number; bytesTotal: number }
  | { event: "viewReady"; fileId: FileId; ready: ViewReady }
  | { event: "log"; message: Message }
  /** The file's format rules now style rows differently without a new view (a Unique/Duplicate set finished building). */
  | { event: "styleChanged"; fileId: FileId };

export type NativeEvent =
  | { event: "menu"; id: string }
  | { event: "filesOpened"; paths: string[]; sessions: string[] }
  | { event: "appearanceChanged"; dark: boolean };
