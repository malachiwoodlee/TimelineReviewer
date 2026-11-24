// Mock backend for M8: rows come from a formula on the Line number, pages go out as real Arrow IPC
// streams in the SPEC section 3.14 page format, and view generations behave like the Rust side
// (a request for an old generation rejects with staleGeneration). Nothing here reads a file.
//
// Sorting: up to SORT_MATERIALIZE_LIMIT rows the mock sorts for real. Above that (the 2M and 25M
// scale fixtures) it can't hold a sorted index, so sort orders are fixed permutations of the rows:
// good enough to exercise generations and repaint at scale, not a correct sort of the data.

import {
  Binary, Bool, Table, Utf8, type Vector, makeData, makeVector, tableToIPC,
} from "apache-arrow";
import type {
  ColumnInfo, FetchPageRequest, FetchTallRowsRequest, FileSchema, FindQuery, OpenFileRequest, SetViewStateRequest, SortSpec, ViewReady, ViewState,
} from "../ipc/types";
import { PAGE_COLUMNS } from "../ipc/types";
import { IpcRejection, type Backend, type LayoutOpen, type LocateLineRequest, type NextMatchRequest, type NextTaggedRequest } from "./backend";

export const SORT_MATERIALIZE_LIMIT = 200_000;

export const MOCK_COLUMNS: ColumnInfo[] = [
  { name: "EntryNumber", ty: "int64", visible: true },
  { name: "FileName", ty: "text", visible: true },
  { name: "Extension", ty: "text", visible: true },
  { name: "FileSize", ty: "uInt64", visible: true },
  { name: "IsDirectory", ty: "bool", visible: true },
  { name: "Created", ty: "ticks", visible: true },
  { name: "Duration", ty: "duration", visible: true },
  { name: "Score", ty: "double", visible: true },
  { name: "ParentPath", ty: "text", visible: true },
  { name: "InUse", ty: "bool", visible: true },
  { name: "Notes", ty: "text", visible: true },
  { name: "SecurityId", ty: "int64", visible: false },
  { name: "ZoneIdContents", ty: "text", visible: true },
];

const EXT = ["txt", "dll", "exe", "log", "json", "evtx", "lnk", "pf"];
const pad = (n: number, w: number) => String(n).padStart(w, "0");

/** Display text of one cell, as Rust would format it. `line` is 1-based. */
export function mockCellText(column: string, line: number): string {
  switch (column) {
    case "EntryNumber": return String(line * 3 + 5);
    case "FileName": return line % 97 === 0 ? `multi\nline ${line}` : `file_${line}.${EXT[line % EXT.length]}`;
    case "Extension": return EXT[line % EXT.length]!;
    case "FileSize": return String((line * 7919) % 10_000_019);
    case "IsDirectory": return line % 11 === 0 ? "true" : "false";
    case "Created": {
      const s = line % 86_400;
      return `2024-03-${pad(1 + (line % 28), 2)} ${pad(Math.floor(s / 3600), 2)}:${pad(Math.floor(s / 60) % 60, 2)}:${pad(s % 60, 2)}`;
    }
    case "Duration": return `00:${pad(line % 60, 2)}:${pad((line * 7) % 60, 2)}.${pad(line % 1000, 3)}0000`;
    case "Score": return ((line * 31) % 10_000 / 100).toFixed(2);
    case "ParentPath": return `.\\Windows\\System32\\dir${line % 40}`;
    case "InUse": return line % 5 === 0 ? "" : line % 3 === 0 ? "false" : "true";
    case "Notes": return line % 4 === 0 ? "" : `note ${line % 1000}`;
    case "SecurityId": return String(100 + (line % 900));
    case "ZoneIdContents": return zoneText(line);
    default: return "";
  }
}

/** Lines in a Zone cell: sparse and realistic, about 1 row in 251 has a multi-line value (2 to 6 lines). */
export function mockZoneLines(column: string, line: number): number {
  if (!column.includes("Zone")) return 1;
  return line % 251 === 0 ? 2 + (line % 5) : 1;
}

function zoneText(line: number): string {
  const n = mockZoneLines("ZoneIdContents", line);
  if (n === 1) return `[ZoneTransfer] ZoneId=3`;
  const out = ["[ZoneTransfer]", "ZoneId=3"];
  while (out.length < n) out.push(`HostUrl${out.length - 1}=https://example.test/${line}`);
  return out.join("\n");
}

const NUMERIC_COLUMNS = new Set(["EntryNumber", "FileSize", "Score", "SecurityId"]);

export interface MockOptions {
  /** Delay before a page reply, to exercise in-flight handling. */
  pageLatencyMs?: number;
  /**
   * When the mock checks the request's generation. "reply" (default) checks after the latency, so a
   * stale request rejects. "request" checks on arrival and then serves the page it built then, as a
   * backend that had already started the work would: the reply lands valid-looking, and only the
   * client's own tag check can drop it.
   */
  checkGenerationAt?: "request" | "reply";
  /** Rows when the path carries no `mock:<rows>` count. */
  defaultRows?: number;
}

interface MockFile {
  rows: number;
  generation: number;
  view: ViewState;
  order: Int32Array | null; // position -> source index (0-based), small files with a sort only
  permutation: ((pos: number) => number) | null;
  /** Tag changes by Line; a Line absent here keeps the generated default (every 50th). */
  tagged: Map<number, boolean>;
  /** Rows the view shows: `rows`, or only the tagged ones when the view is tagged-only. */
  shown: number;
}

const isTagged = (f: MockFile, line: number): boolean => f.tagged.get(line) ?? line % 50 === 0;

function gcd(a: number, b: number): number {
  while (b) [a, b] = [b, a % b];
  return a;
}

function fnv(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619) >>> 0;
  return h;
}

function permutationFor(n: number, sort: SortSpec[]): ((pos: number) => number) | null {
  const s = sort[0];
  if (!s) return null;
  const rev = s.direction === "descending";
  if (s.field === PAGE_COLUMNS.line) return rev ? (p) => n - 1 - p : null; // a true sort
  let a = Math.floor(n * 0.6180339887) | 1;
  while (gcd(a, n) !== 1) a += 2;
  const b = fnv(s.field + s.direction) % n;
  return (p) => (a * (rev ? n - 1 - p : p) + b) % n; // a * p stays under 2^53 for n <= 25M
}

function compareBy(sort: SortSpec[]): (x: number, y: number) => number {
  return (x, y) => {
    for (const s of sort) {
      const dir = s.direction === "descending" ? -1 : 1;
      let c: number;
      if (s.field === PAGE_COLUMNS.line) c = x - y;
      else {
        const tx = mockCellText(s.field, x + 1);
        const ty = mockCellText(s.field, y + 1);
        c = NUMERIC_COLUMNS.has(s.field) ? Number(tx) - Number(ty) : tx < ty ? -1 : tx > ty ? 1 : 0;
      }
      if (c) return c * dir;
    }
    return x - y;
  };
}

export function parseMockRows(path: string, fallback: number): number {
  const m = /^mock:(?:excel:)?(\d+)/.exec(path);
  return m ? Number(m[1]) : fallback;
}

export class MockBackend implements Backend {
  private files = new Map<number, MockFile>();
  private nextId = 1;
  /** Pages served, per file, for tests. */
  tallLog: { fileId: number; generation: number; columns: string[] }[] = [];
  fetchLog: { fileId: number; generation: number; start: number; count: number; columns: string[] }[] = [];

  constructor(private readonly opts: MockOptions = {}) {}

  async openFile(req: OpenFileRequest): Promise<FileSchema> {
    const fileId = this.nextId++;
    const rows = parseMockRows(req.path, this.opts.defaultRows ?? 10_000);
    this.files.set(fileId, {
      rows,
      generation: 1,
      view: { filter: null, sort: [], groups: [], find: null, taggedOnly: false },
      order: null,
      permutation: null,
      tagged: new Map(),
      shown: rows,
    });
    return { fileId, fileType: /^mock:excel/.test(req.path) ? "Excel" : "Mock", columns: MOCK_COLUMNS.map((c) => ({ ...c })) };
  }

  /** Tags or untags Lines, as the engine's `set_tags` does. The view's order is untouched. */
  setTags(fileId: number, lines: number[], tagged: boolean): void {
    const f = this.file(fileId);
    for (const l of lines) if (l >= 1 && l <= f.rows) f.tagged.set(l, tagged);
  }

  taggedLines(fileId: number): number[] {
    const f = this.file(fileId);
    const out: number[] = [];
    for (let l = 1; l <= f.rows; l++) if (isTagged(f, l)) out.push(l);
    return out;
  }

  /** The row count and generation of a freshly opened file (what the engine's first viewReady carries). */
  initialView(fileId: number): ViewReady {
    const f = this.file(fileId);
    return { generation: f.generation, rowCount: f.rows, groupCount: 0 };
  }

  async setViewState(req: SetViewStateRequest): Promise<ViewReady> {
    const f = this.file(req.fileId);
    this.viewLog.push(req.view);
    f.generation += 1;
    f.view = req.view;
    f.order = null;
    f.permutation = null;
    f.shown = f.rows;
    if (req.view.taggedOnly) {
      // Only the tagged Lines, in Line order or the sort order, as the engine's tagged-only view.
      const idx: number[] = [];
      for (let l = 1; l <= f.rows; l++) if (isTagged(f, l)) idx.push(l - 1);
      if (req.view.sort.length) idx.sort(compareBy(req.view.sort));
      f.order = Int32Array.from(idx);
      f.shown = idx.length;
    } else if (req.view.sort.length) {
      if (f.rows <= SORT_MATERIALIZE_LIMIT) {
        const idx = Array.from({ length: f.rows }, (_, i) => i);
        idx.sort(compareBy(req.view.sort));
        f.order = Int32Array.from(idx);
      } else {
        f.permutation = permutationFor(f.rows, req.view.sort);
      }
    }
    return { generation: f.generation, rowCount: f.shown, groupCount: 0 };
  }

  async fetchPage(req: FetchPageRequest): Promise<ArrayBuffer> {
    const f = this.file(req.fileId);
    this.fetchLog.push({ fileId: req.fileId, generation: req.generation, start: req.start, count: req.count, columns: req.columns });
    if (this.opts.checkGenerationAt === "request") {
      if (req.generation !== f.generation) throw new IpcRejection({ kind: "staleGeneration" });
      const page = buildPage(f, req);
      if (this.opts.pageLatencyMs) await new Promise((r) => setTimeout(r, this.opts.pageLatencyMs));
      return page;
    }
    if (this.opts.pageLatencyMs) await new Promise((r) => setTimeout(r, this.opts.pageLatencyMs));
    if (req.generation !== f.generation) throw new IpcRejection({ kind: "staleGeneration" });
    return buildPage(f, req);
  }

  /** Tall rows per Zone column in the current view, in the `fetch_tall_rows` wire layout. At 25M rows
   * with a permuted sort this walks every position once (about 0.3 s): fine for a mock. */
  async fetchTallRows(req: FetchTallRowsRequest): Promise<ArrayBuffer> {
    const f = this.file(req.fileId);
    this.tallLog.push({ fileId: req.fileId, generation: req.generation, columns: req.columns });
    if (this.opts.pageLatencyMs) await new Promise((r) => setTimeout(r, this.opts.pageLatencyMs));
    if (req.generation !== f.generation) throw new IpcRejection({ kind: "staleGeneration" });
    const lists = req.columns.map((c) => {
      const rows: number[] = [];
      const lines: number[] = [];
      if (c.includes("Zone")) {
        for (let pos = 0; pos < f.rows; pos++) {
          const n = mockZoneLines(c, sourceIndex(f, pos) + 1);
          if (n > 1) {
            rows.push(pos);
            lines.push(Math.min(n, 65_535));
          }
        }
      }
      return { rows, lines };
    });
    return encodeTallRows(lists);
  }

  /** Row of line `line` (1-based) in the current view, or null when the view does not hold it. */
  async locateLine(req: LocateLineRequest): Promise<number | null> {
    const f = this.file(req.fileId);
    if (req.generation !== f.generation) throw new IpcRejection({ kind: "staleGeneration" });
    if (!Number.isInteger(req.line) || req.line < 1 || req.line > f.rows) return null;
    const src = req.line - 1;
    if (f.order) return f.order.indexOf(src);
    if (!f.permutation) return src;
    for (let pos = 0; pos < f.rows; pos++) if (f.permutation(pos) === src) return pos;
    return null;
  }

  /** The engine's `next_tagged`: from the row after `afterRow`, wrapping, stopping at the first hit. */
  async nextTagged(req: NextTaggedRequest): Promise<number | null> {
    const f = this.file(req.fileId);
    if (this.opts.pageLatencyMs) await new Promise((r) => setTimeout(r, this.opts.pageLatencyMs));
    if (req.generation !== f.generation) throw new IpcRejection({ kind: "staleGeneration" });
    const n = f.shown;
    const start = Math.min(req.afterRow === null ? 0 : req.afterRow + 1, n);
    this.nextTaggedScanned = 0;
    for (let k = 0; k < n; k++) {
      const row = (start + k) % n;
      this.nextTaggedScanned++;
      if (isTagged(f, sourceIndex(f, row) + 1)) return row;
    }
    return null;
  }
  /** Rows the last `nextTagged` looked at, for tests. */
  nextTaggedScanned = 0;

  /** View rows a Search-mode query matches, set by tests: the mock has no matcher. */
  matchRows: number[] = [];
  /** The engine's `next_match`: the next (or previous) entry of `matchRows` beside `fromRow`, wrapping. */
  async nextMatch(req: NextMatchRequest): Promise<number | null> {
    const f = this.file(req.fileId);
    if (req.generation !== f.generation) throw new IpcRejection({ kind: "staleGeneration" });
    const rows = [...this.matchRows].sort((a, b) => a - b);
    if (rows.length === 0) return null;
    if (req.backward) return [...rows].reverse().find((r) => r < (req.fromRow ?? Infinity)) ?? rows[rows.length - 1]!;
    return rows.find((r) => r > (req.fromRow ?? -1)) ?? rows[0]!;
  }

  /** The visible-column sets `setVisibleColumns` received, in order, for tests. */
  visibleLog: string[][] = [];
  async setVisibleColumns(_fileId: number, columns: string[]): Promise<void> {
    this.visibleLog.push([...columns]);
  }

  /** What a tab starts from (`layoutOpen`); tests set it. Absent, the tab starts plain. */
  layoutOpen?: (fileId: number) => Promise<LayoutOpen>;

  /** The layout find options `layoutFind` answers with, set by tests. */
  layoutFindResult: FindQuery | null = null;
  async layoutFind(_fileId: number): Promise<FindQuery | null> {
    return this.layoutFindResult;
  }

  /** The view states `setViewState` received, in order, for tests. */
  viewLog: ViewState[] = [];

  async closeFile(fileId: number): Promise<void> {
    this.files.delete(fileId);
  }

  private file(id: number): MockFile {
    const f = this.files.get(id);
    if (!f) throw new IpcRejection({ kind: "unknownFile" });
    return f;
  }
}

function sourceIndex(f: MockFile, pos: number): number {
  if (f.order) return f.order[pos]!;
  if (f.permutation) return f.permutation(pos);
  return pos;
}

const EMPTY = new Uint8Array(0);

/** The wire layout of crates/core `encode_tall_rows`. */
export function encodeTallRows(cols: { rows: number[]; lines: number[] }[]): ArrayBuffer {
  let size = 4;
  for (const c of cols) size += 4 + ((c.rows.length * 6 + 3) & ~3);
  const buf = new ArrayBuffer(size);
  const v = new DataView(buf);
  let at = 0;
  v.setUint32(at, cols.length, true);
  at += 4;
  for (const c of cols) {
    v.setUint32(at, c.rows.length, true);
    at += 4;
    for (const r of c.rows) { v.setUint32(at, r, true); at += 4; }
    for (const l of c.lines) { v.setUint16(at, l, true); at += 2; }
    at = (at + 3) & ~3;
  }
  return buf;
}

// Vectors built from raw buffers. `vectorFromArray` goes through arrow's builders, which compile
// their setters with `new Function`; the CSP (`script-src 'self'`, no unsafe-eval) refuses that.
const enc = new TextEncoder();

function utf8Vector(values: (string | null)[]): Vector {
  const n = values.length;
  const offsets = new Int32Array(n + 1);
  const chunks: Uint8Array[] = new Array(n);
  let at = 0;
  for (let i = 0; i < n; i++) {
    chunks[i] = enc.encode(values[i] ?? "");
    offsets[i] = at;
    at += chunks[i]!.length;
  }
  offsets[n] = at;
  const data = new Uint8Array(at);
  at = 0;
  for (const c of chunks) { data.set(c, at); at += c.length; }
  const nulls = values.reduce((k, v) => k + (v === null ? 1 : 0), 0);
  const nullBitmap = nulls === 0 ? undefined : bitmap(n, (i) => values[i] !== null);
  return makeVector(makeData({ type: new Utf8(), length: n, nullCount: nulls, nullBitmap, valueOffsets: offsets, data }));
}

/** An Arrow validity or boolean bitmap: bit i of the result is `bit(i)`. */
function bitmap(n: number, bit: (i: number) => boolean): Uint8Array {
  const out = new Uint8Array((n + 7) >> 3);
  for (let i = 0; i < n; i++) if (bit(i)) out[i >> 3]! |= 1 << (i & 7);
  return out;
}

function boolVector(values: boolean[]): Vector {
  const n = values.length;
  return makeVector(makeData({ type: new Bool(), length: n, data: bitmap(n, (i) => values[i]!) }));
}

/** `n` empty Binary values. */
function emptyBinaryVector(n: number): Vector {
  return makeVector(makeData({ type: new Binary(), length: n, valueOffsets: new Int32Array(n + 1), data: EMPTY }));
}

function buildPage(f: MockFile, req: FetchPageRequest): ArrayBuffer {
  const n = Math.max(0, Math.min(req.count, f.shown - req.start));
  const lines = new Uint32Array(n);
  const tags: boolean[] = new Array(n);
  const src = new Array<number>(n);
  for (let i = 0; i < n; i++) {
    const s = sourceIndex(f, req.start + i);
    src[i] = s;
    lines[i] = s + 1;
    tags[i] = isTagged(f, s + 1);
  }
  const cols: Record<string, Vector> = {};
  for (const c of req.columns) {
    cols[c] = utf8Vector(src.map((s) => mockCellText(c, s + 1)));
  }
  const table = new Table({
    ...cols,
    [PAGE_COLUMNS.line]: makeVector(lines),
    [PAGE_COLUMNS.tag]: boolVector(tags),
    [PAGE_COLUMNS.kind]: makeVector(new Uint8Array(n)),
    [PAGE_COLUMNS.depth]: makeVector(new Uint8Array(n)),
    [PAGE_COLUMNS.groupLabel]: utf8Vector(new Array<string | null>(n).fill(null)),
    [PAGE_COLUMNS.expanded]: boolVector(new Array<boolean>(n).fill(false)),
    [PAGE_COLUMNS.rowStyle]: makeVector(new Uint16Array(n)),
    [PAGE_COLUMNS.cellStyle]: emptyBinaryVector(n),
    [PAGE_COLUMNS.highlights]: emptyBinaryVector(n),
  });
  const bytes = tableToIPC(table, "stream");
  return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) as ArrayBuffer;
}

