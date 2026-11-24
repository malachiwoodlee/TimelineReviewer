// Strict decoders for the IPC contract (SPEC section 3.14). Each one checks the exact key set
// and every value's type, so a field that Rust adds or renames fails loudly here instead of
// passing through an `as` cast. The contract test runs every Rust sample through them.

import type {
  Appearance, ArithOp, ColumnInfo, ColumnLayout, ColumnType, CompareOp, FetchPageRequest,
  FetchTallRowsRequest,
  FileSchema, FilterNode, FindCondition, FindMode, FindParser, FindQuery, FormatRule, IpcError,
  LayoutFilter, LayoutModel, Message, MessageLevel, NativeEvent, OpenFileRequest, RuleFont,
  SetViewStateRequest, SortDirection, SortSpec, StreamEvent, TallRows, Value, ViewReady, ViewState,
} from "./types";
import { INT64_MAX, INT64_MIN, UINT64_MAX, toBigInt } from "./types";

type Obj = Record<string, unknown>;

export class ContractError extends Error {}

function fail(where: string, msg: string): never {
  throw new ContractError(`${where}: ${msg}`);
}

function obj(x: unknown, where: string, keys: readonly string[]): Obj {
  if (typeof x !== "object" || x === null || Array.isArray(x)) fail(where, "not an object");
  const o = x as Obj;
  const have = Object.keys(o).sort();
  const want = [...keys].sort();
  if (have.length !== want.length || have.some((k, i) => k !== want[i])) {
    fail(where, `keys [${have.join(",")}] differ from expected [${want.join(",")}]`);
  }
  return o;
}

const str = (x: unknown, where: string): string =>
  typeof x === "string" ? x : fail(where, `expected string, got ${typeof x}`);
const bool = (x: unknown, where: string): boolean =>
  typeof x === "boolean" ? x : fail(where, `expected boolean, got ${typeof x}`);
/** A bounded counter (row counts, generations, byte totals): a safe-integer JSON number. */
const count = (x: unknown, where: string): number =>
  typeof x === "number" && Number.isSafeInteger(x) && x >= 0
    ? x
    : fail(where, "expected a non-negative safe integer");
const NON_FINITE: Record<string, number> = { NaN: NaN, Infinity: Infinity, "-Infinity": -Infinity };
/** A double: a JSON number, or one of the three non-finite strings (SPEC section 3.14). */
const wireDouble = (x: unknown, where: string): number => {
  if (typeof x === "number") return x;
  if (typeof x === "string" && Object.hasOwn(NON_FINITE, x)) return NON_FINITE[x]!;
  return fail(where, `expected number or "NaN"/"Infinity"/"-Infinity", got ${JSON.stringify(x)}`);
};
/** The wire form of a double: non-finite values become strings, since JSON cannot hold them. */
export const encodeDouble = (n: number): number | string =>
  Number.isFinite(n) ? n : Number.isNaN(n) ? "NaN" : n > 0 ? "Infinity" : "-Infinity";
/** The wire form of a Value (only doubles differ from the in-memory shape). */
export const encodeValue = (v: Value): unknown =>
  v.t === "double" ? { t: "double", v: encodeDouble(v.v) } : v;
const nullable = <T>(x: unknown, where: string, f: (y: unknown, w: string) => T): T | null =>
  x === null ? null : f(x, where);
const arr = <T>(x: unknown, where: string, f: (y: unknown, w: string) => T): T[] =>
  Array.isArray(x) ? x.map((y, i) => f(y, `${where}[${i}]`)) : fail(where, "not an array");
const oneOf = <T extends string>(x: unknown, where: string, allowed: readonly T[]): T =>
  typeof x === "string" && (allowed as readonly string[]).includes(x)
    ? (x as T)
    : fail(where, `${JSON.stringify(x)} is not one of ${allowed.join("|")}`);

/** A 64-bit integer string. JSON numbers are rejected: they lose digits above 2^53. */
function int64(x: unknown, where: string, lo: bigint, hi: bigint): string {
  if (typeof x !== "string") fail(where, `64-bit values must be decimal strings, got ${typeof x}`);
  const n = toBigInt(x);
  if (n < lo || n > hi) fail(where, "out of 64-bit range");
  return x;
}

const COLUMN_TYPES = ["text", "int64", "uInt64", "double", "bool", "ticks", "duration"] as const;
const COMPARE_OPS = ["eq", "ne", "lt", "le", "gt", "ge"] as const;
const ARITH_OPS = ["add", "sub", "mul", "div", "mod"] as const;
const SORT_DIRS = ["ascending", "descending"] as const;
const FIND_MODES = ["filter", "highlight"] as const;
const FIND_CONDITIONS = ["contains", "startsWith", "like", "equals"] as const;
const FIND_PARSERS = ["mixed", "and", "or", "exact"] as const;
const LEVELS = ["info", "warning", "error"] as const;

export function decodeValue(x: unknown, where = "Value"): Value {
  if (typeof x === "object" && x !== null && (x as Obj).t === "null") {
    obj(x, where, ["t"]);
    return { t: "null" };
  }
  const o = obj(x, where, ["t", "v"]);
  switch (o.t) {
    case "text": return { t: "text", v: str(o.v, `${where}.v`) };
    case "int64": return { t: "int64", v: int64(o.v, `${where}.v`, INT64_MIN, INT64_MAX) };
    case "uInt64": return { t: "uInt64", v: int64(o.v, `${where}.v`, 0n, UINT64_MAX) };
    case "double": return { t: "double", v: wireDouble(o.v, `${where}.v`) };
    case "bool": return { t: "bool", v: bool(o.v, `${where}.v`) };
    case "ticks": return { t: "ticks", v: int64(o.v, `${where}.v`, INT64_MIN, INT64_MAX) };
    case "duration": return { t: "duration", v: int64(o.v, `${where}.v`, INT64_MIN, INT64_MAX) };
    default: return fail(where, `unknown value tag ${JSON.stringify(o.t)}`);
  }
}

export function decodeFilterNode(x: unknown, where = "FilterNode"): FilterNode {
  if (typeof x !== "object" || x === null) fail(where, "not an object");
  const node = (y: unknown, w: string) => decodeFilterNode(y, w);
  const op = (x as Obj).op;
  switch (op) {
    case "literal": {
      const o = obj(x, where, ["op", "value"]);
      return { op, value: decodeValue(o.value, `${where}.value`) };
    }
    case "column": {
      const o = obj(x, where, ["op", "name"]);
      return { op, name: str(o.name, `${where}.name`) };
    }
    case "and":
    case "or": {
      const o = obj(x, where, ["op", "children"]);
      return { op, children: arr(o.children, `${where}.children`, node) };
    }
    case "not": {
      const o = obj(x, where, ["op", "child"]);
      return { op, child: node(o.child, `${where}.child`) };
    }
    case "compare": {
      const o = obj(x, where, ["op", "cmp", "left", "right"]);
      return {
        op,
        cmp: oneOf<CompareOp>(o.cmp, `${where}.cmp`, COMPARE_OPS),
        left: node(o.left, `${where}.left`),
        right: node(o.right, `${where}.right`),
      };
    }
    case "in": {
      const o = obj(x, where, ["op", "operand", "values"]);
      return {
        op,
        operand: node(o.operand, `${where}.operand`),
        values: arr(o.values, `${where}.values`, node),
      };
    }
    case "between": {
      const o = obj(x, where, ["op", "operand", "low", "high"]);
      return {
        op,
        operand: node(o.operand, `${where}.operand`),
        low: node(o.low, `${where}.low`),
        high: node(o.high, `${where}.high`),
      };
    }
    case "like": {
      const o = obj(x, where, ["op", "operand", "pattern"]);
      return {
        op,
        operand: node(o.operand, `${where}.operand`),
        pattern: node(o.pattern, `${where}.pattern`),
      };
    }
    case "isNull": {
      const o = obj(x, where, ["op", "operand"]);
      return { op, operand: node(o.operand, `${where}.operand`) };
    }
    case "arithmetic": {
      const o = obj(x, where, ["op", "arith", "left", "right"]);
      return {
        op,
        arith: oneOf<ArithOp>(o.arith, `${where}.arith`, ARITH_OPS),
        left: node(o.left, `${where}.left`),
        right: node(o.right, `${where}.right`),
      };
    }
    case "function": {
      const o = obj(x, where, ["op", "name", "args"]);
      return { op, name: str(o.name, `${where}.name`), args: arr(o.args, `${where}.args`, node) };
    }
    case "unsupported": {
      const o = obj(x, where, ["op", "text"]);
      return { op, text: str(o.text, `${where}.text`) };
    }
    default:
      return fail(where, `unknown filter op ${JSON.stringify(op)}`);
  }
}

export function decodeSortSpec(x: unknown, where = "SortSpec"): SortSpec {
  const o = obj(x, where, ["field", "direction"]);
  return {
    field: str(o.field, `${where}.field`),
    direction: oneOf<SortDirection>(o.direction, `${where}.direction`, SORT_DIRS),
  };
}

export function decodeFindQuery(x: unknown, where = "FindQuery"): FindQuery {
  const o = obj(x, where, ["text", "mode", "condition", "parser"]);
  return {
    text: str(o.text, `${where}.text`),
    mode: oneOf<FindMode>(o.mode, `${where}.mode`, FIND_MODES),
    condition: oneOf<FindCondition>(o.condition, `${where}.condition`, FIND_CONDITIONS),
    parser: oneOf<FindParser>(o.parser, `${where}.parser`, FIND_PARSERS),
  };
}

export function decodeViewState(x: unknown, where = "ViewState"): ViewState {
  // The summary sort is omitted on the wire while empty.
  const keys = ["filter", "sort", "groups", "find", "taggedOnly"];
  if (typeof x === "object" && x !== null && "groupSummarySort" in x) keys.push("groupSummarySort");
  const o = obj(x, where, keys);
  const view: ViewState = {
    filter: nullable(o.filter, `${where}.filter`, decodeFilterNode),
    sort: arr(o.sort, `${where}.sort`, decodeSortSpec),
    groups: arr(o.groups, `${where}.groups`, str),
    find: nullable(o.find, `${where}.find`, decodeFindQuery),
    taggedOnly: bool(o.taggedOnly, `${where}.taggedOnly`),
  };
  if (o.groupSummarySort !== undefined) view.groupSummarySort = arr(o.groupSummarySort, `${where}.groupSummarySort`, decodeSortSpec);
  return view;
}

function decodeAppearance(x: unknown, where: string): Appearance {
  const o = obj(x, where, ["background", "text", "bold", "font"]);
  return {
    background: nullable(o.background, `${where}.background`, str),
    text: nullable(o.text, `${where}.text`, str),
    bold: bool(o.bold, `${where}.bold`),
    font: nullable(o.font, `${where}.font`, decodeRuleFont),
  };
}

function decodeRuleFont(x: unknown, where: string): RuleFont {
  const o = obj(x, where, ["family", "sizeCentipoints", "italic", "strikeout", "underline"]);
  return {
    family: nullable(o.family, `${where}.family`, str),
    sizeCentipoints: nullable(o.sizeCentipoints, `${where}.sizeCentipoints`, count),
    italic: bool(o.italic, `${where}.italic`),
    strikeout: bool(o.strikeout, `${where}.strikeout`),
    underline: bool(o.underline, `${where}.underline`),
  };
}

function decodeFormatRule(x: unknown, where: string): FormatRule {
  const o = obj(x, where, [
    "name", "column", "columnApplyTo", "applyToRow", "enabled", "kind", "expression", "appearance", "globalCopy",
  ]);
  return {
    name: str(o.name, `${where}.name`),
    column: str(o.column, `${where}.column`),
    columnApplyTo: nullable(o.columnApplyTo, `${where}.columnApplyTo`, str),
    applyToRow: bool(o.applyToRow, `${where}.applyToRow`),
    enabled: bool(o.enabled, `${where}.enabled`),
    kind: str(o.kind, `${where}.kind`),
    expression: nullable(o.expression, `${where}.expression`, str),
    appearance: decodeAppearance(o.appearance, `${where}.appearance`),
    globalCopy: bool(o.globalCopy, `${where}.globalCopy`),
  };
}

function decodeColumnLayout(x: unknown, where: string): ColumnLayout {
  const o = obj(x, where, ["field", "visible", "index", "width", "pinned"]);
  return {
    field: str(o.field, `${where}.field`),
    visible: bool(o.visible, `${where}.visible`),
    index: count(o.index, `${where}.index`),
    width: nullable(o.width, `${where}.width`, count),
    pinned: bool(o.pinned, `${where}.pinned`),
  };
}

function decodeLayoutFilter(x: unknown, where: string): LayoutFilter {
  const o = obj(x, where, ["criteria", "enabled"]);
  return { criteria: str(o.criteria, `${where}.criteria`), enabled: bool(o.enabled, `${where}.enabled`) };
}

export function decodeLayoutModel(x: unknown, where = "LayoutModel"): LayoutModel {
  const o = obj(x, where, [
    "formatVersion", "fileTypeId", "columns", "sort", "groups", "filter", "find", "findBehavior", "formatRules",
    "showAutoFilterRow", "showGroupPanel", "recentFilters",
  ]);
  return {
    formatVersion: count(o.formatVersion, `${where}.formatVersion`),
    fileTypeId: str(o.fileTypeId, `${where}.fileTypeId`),
    columns: arr(o.columns, `${where}.columns`, decodeColumnLayout),
    sort: arr(o.sort, `${where}.sort`, decodeSortSpec),
    groups: arr(o.groups, `${where}.groups`, str),
    filter: nullable(o.filter, `${where}.filter`, decodeLayoutFilter),
    find: decodeFindQuery(o.find, `${where}.find`),
    findBehavior: nullable(o.findBehavior, `${where}.findBehavior`, (v, w) => oneOf<FindMode>(v, w, FIND_MODES)),
    formatRules: arr(o.formatRules, `${where}.formatRules`, decodeFormatRule),
    showAutoFilterRow: bool(o.showAutoFilterRow, `${where}.showAutoFilterRow`),
    showGroupPanel: bool(o.showGroupPanel, `${where}.showGroupPanel`),
    recentFilters: arr(o.recentFilters, `${where}.recentFilters`, str),
  };
}

export function decodeOpenFileRequest(x: unknown, where = "OpenFileRequest"): OpenFileRequest {
  const o = obj(x, where, ["path"]);
  return { path: str(o.path, `${where}.path`) };
}

function decodeColumnInfo(x: unknown, where: string): ColumnInfo {
  const o = obj(x, where, ["name", "ty", "visible"]);
  return {
    name: str(o.name, `${where}.name`),
    ty: oneOf<ColumnType>(o.ty, `${where}.ty`, COLUMN_TYPES),
    visible: bool(o.visible, `${where}.visible`),
  };
}

export function decodeFileSchema(x: unknown, where = "FileSchema"): FileSchema {
  const o = obj(x, where, ["fileId", "fileType", "columns"]);
  return {
    fileId: count(o.fileId, `${where}.fileId`),
    fileType: str(o.fileType, `${where}.fileType`),
    columns: arr(o.columns, `${where}.columns`, decodeColumnInfo),
  };
}

export function decodeSetViewStateRequest(x: unknown, where = "SetViewStateRequest"): SetViewStateRequest {
  const o = obj(x, where, ["fileId", "view"]);
  return { fileId: count(o.fileId, `${where}.fileId`), view: decodeViewState(o.view, `${where}.view`) };
}

export function decodeViewReady(x: unknown, where = "ViewReady"): ViewReady {
  const o = obj(x, where, ["generation", "rowCount", "groupCount"]);
  return {
    generation: count(o.generation, `${where}.generation`),
    rowCount: count(o.rowCount, `${where}.rowCount`),
    groupCount: count(o.groupCount, `${where}.groupCount`),
  };
}

export function decodeFetchPageRequest(x: unknown, where = "FetchPageRequest"): FetchPageRequest {
  const o = obj(x, where, ["fileId", "generation", "start", "count", "columns"]);
  return {
    fileId: count(o.fileId, `${where}.fileId`),
    generation: count(o.generation, `${where}.generation`),
    start: count(o.start, `${where}.start`),
    count: count(o.count, `${where}.count`),
    columns: arr(o.columns, `${where}.columns`, str),
  };
}

export function decodeFetchTallRowsRequest(x: unknown, where = "FetchTallRowsRequest"): FetchTallRowsRequest {
  const o = obj(x, where, ["fileId", "generation", "columns"]);
  return {
    fileId: count(o.fileId, `${where}.fileId`),
    generation: count(o.generation, `${where}.generation`),
    columns: arr(o.columns, `${where}.columns`, str),
  };
}

/**
 * Strict decoder for the binary `fetch_tall_rows` response (layout: `encode_tall_rows` in
 * crates/core/src/ipc.rs). Little-endian: a u32 column count, then per column a u32 count K, K u32
 * row indices, K u16 line counts, and zero padding to 4 bytes. It rejects a wrong column count, a
 * short or long buffer, nonzero padding, rows that are not strictly increasing, and line counts
 * under 2. The result holds copies, so the source buffer can be released.
 */
export function decodeTallRows(buf: ArrayBuffer, expectedColumns: number, where = "TallRows"): TallRows[] {
  const view = new DataView(buf);
  const bytes = new Uint8Array(buf);
  let at = 0;
  const u32 = (): number => {
    if (at + 4 > buf.byteLength) fail(where, "truncated");
    const v = view.getUint32(at, true);
    at += 4;
    return v;
  };
  const n = u32();
  if (n !== expectedColumns) fail(where, `${n} columns, expected ${expectedColumns}`);
  const out: TallRows[] = [];
  for (let c = 0; c < n; c++) {
    const w = `${where}[${c}]`;
    const k = u32();
    // Bound k by what the buffer can still hold before allocating.
    if (at + k * 6 > buf.byteLength) fail(w, "truncated");
    const rows = new Uint32Array(k);
    const lines = new Uint16Array(k);
    for (let i = 0; i < k; i++) rows[i] = view.getUint32(at + i * 4, true);
    at += k * 4;
    for (let i = 0; i < k; i++) lines[i] = view.getUint16(at + i * 2, true);
    at += k * 2;
    while (at % 4 !== 0) {
      if (at >= buf.byteLength || bytes[at] !== 0) fail(w, "nonzero or missing padding");
      at++;
    }
    for (let i = 0; i < k; i++) {
      if (i > 0 && rows[i]! <= rows[i - 1]!) fail(w, "rows are not strictly increasing");
      if (lines[i]! < 2) fail(w, "a tall row has fewer than 2 lines");
    }
    out.push({ rows, lines });
  }
  if (at !== buf.byteLength) fail(where, "trailing bytes");
  return out;
}

export function decodeIpcError(x: unknown, where = "IpcError"): IpcError {
  if (typeof x !== "object" || x === null) fail(where, "not an object");
  const kind = (x as Obj).kind;
  switch (kind) {
    case "staleGeneration":
    case "unknownFile":
      obj(x, where, ["kind"]);
      return { kind };
    case "failed": {
      const o = obj(x, where, ["kind", "message"]);
      return { kind, message: str(o.message, `${where}.message`) };
    }
    default:
      return fail(where, `unknown error kind ${JSON.stringify(kind)}`);
  }
}

export function decodeMessage(x: unknown, where = "Message"): Message {
  const o = obj(x, where, ["level", "text", "file"]);
  return {
    level: oneOf<MessageLevel>(o.level, `${where}.level`, LEVELS),
    text: str(o.text, `${where}.text`),
    file: nullable(o.file, `${where}.file`, count),
  };
}

export function decodeStreamEvent(x: unknown, where = "StreamEvent"): StreamEvent {
  if (typeof x !== "object" || x === null) fail(where, "not an object");
  const event = (x as Obj).event;
  switch (event) {
    case "ingestProgress": {
      const o = obj(x, where, ["event", "fileId", "rows", "bytesDone", "bytesTotal"]);
      return {
        event,
        fileId: count(o.fileId, `${where}.fileId`),
        rows: count(o.rows, `${where}.rows`),
        bytesDone: count(o.bytesDone, `${where}.bytesDone`),
        bytesTotal: count(o.bytesTotal, `${where}.bytesTotal`),
      };
    }
    case "viewReady": {
      const o = obj(x, where, ["event", "fileId", "ready"]);
      return { event, fileId: count(o.fileId, `${where}.fileId`), ready: decodeViewReady(o.ready, `${where}.ready`) };
    }
    case "log": {
      const o = obj(x, where, ["event", "message"]);
      return { event, message: decodeMessage(o.message, `${where}.message`) };
    }
    case "styleChanged": {
      const o = obj(x, where, ["event", "fileId"]);
      return { event, fileId: count(o.fileId, `${where}.fileId`) };
    }
    default:
      return fail(where, `unknown stream event ${JSON.stringify(event)}`);
  }
}

export function decodeNativeEvent(x: unknown, where = "NativeEvent"): NativeEvent {
  if (typeof x !== "object" || x === null) fail(where, "not an object");
  const event = (x as Obj).event;
  switch (event) {
    case "menu": {
      const o = obj(x, where, ["event", "id"]);
      return { event, id: str(o.id, `${where}.id`) };
    }
    case "filesOpened": {
      const o = obj(x, where, ["event", "paths", "sessions"]);
      return { event, paths: arr(o.paths, `${where}.paths`, str), sessions: arr(o.sessions, `${where}.sessions`, str) };
    }
    case "appearanceChanged": {
      const o = obj(x, where, ["event", "dark"]);
      return { event, dark: bool(o.dark, `${where}.dark`) };
    }
    default:
      return fail(where, `unknown native event ${JSON.stringify(event)}`);
  }
}
