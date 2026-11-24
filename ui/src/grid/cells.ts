// Adapter-neutral cell model, typed rendering (SPEC G-02, D-2), and the cell-decorator
// chain. Wave D adds format rules and find highlights as decorators in their own files, so no
// shared file needs editing.

import type { ColumnType } from "../ipc/types";
import { LINE, TAG } from "./columns";
import type { PageData } from "./pageCache";

export interface CellStyle {
  background?: string;
  color?: string;
  bold?: boolean;
  /** A format rule's canvas font, replacing the grid font on the cell (C-05); absent keeps the grid font. */
  font?: string;
  strikeout?: boolean;
  underline?: boolean;
}
export interface Highlight { start: number; length: number }

export type CellModel =
  | { kind: "loading" }
  | { kind: "text"; text: string; align: "left" | "right"; multiline?: boolean; style?: CellStyle; highlights?: Highlight[]; indent?: number }
  | { kind: "bool"; value: boolean | null; style?: CellStyle }
  /** R-03: a group header row. Every cell of the row is this; the adapter spans them into one band. `level`
   * is the nesting (0 is the top); `focused` marks the focused row. */
  | { kind: "group"; label: string; level: number; expanded: boolean; focused: boolean }
  /** G-25: the far-left indicator column; `active` marks the focused row with a triangle. */
  | { kind: "indicator"; active: boolean };

export interface CellContext {
  /** Column name (`__line` and `__tag` for the fixed columns). */
  column: string;
  ty: ColumnType;
  row: number;
  page: PageData | null;
  /** Index of `row` inside `page`. */
  i: number;
  /** The leftmost data column: under groups its cells make room for the group indent (R-03). */
  first?: boolean;
  /** The row is focused (a group row draws its highlight). */
  focused?: boolean;
  /** The tab's file, for the style table the format-rule decorator reads. */
  fileId?: number;
}

/** R-03: one indent step is about one chevron wide; each group level takes one. */
export const GROUP_INDENT = 16;

/** D-2: rows keep one line; an embedded line break draws as a space (the full value is in the tooltip). */
/** X6 (supersedes D-2): the original forces RowAutoHeight on but only columns whose name
 * contains "Zone" get multi-line rendering; every other column draws line breaks as spaces. */
export const isMultilineColumn = (name: string): boolean => name.includes("Zone");
/** Lines in a cell's text (1 for single-line columns). */
export const lineCount = (text: string): number => text.split(/\r\n|\r|\n/).length;

export const showLineBreaks = (s: string): string => s.replace(/\r\n|\r|\n/g, " ");

const NUMERIC: ReadonlySet<ColumnType> = new Set(["int64", "uInt64", "double"]);
export const isNumeric = (ty: ColumnType): boolean => NUMERIC.has(ty);

function parseBool(s: string): boolean | null {
  const t = s.trim().toLowerCase();
  return t === "true" ? true : t === "false" ? false : null;
}

/** Cells built and how many were loading placeholders; the P12 fling reports the share (SPEC 3.13 step 7). */
export const cellStats = { cells: 0, loading: 0 };

/** The base cell for a column and row, before decorators. */
export function baseCell(c: CellContext): CellModel {
  const cell = baseCellInner(c);
  cellStats.cells++;
  if (cell.kind === "loading") cellStats.loading++;
  return cell;
}

function baseCellInner(c: CellContext): CellModel {
  if (!c.page) return { kind: "loading" };
  if (c.page.kind(c.i) === 1) {
    return { kind: "group", label: c.page.groupLabel(c.i), level: c.page.depth(c.i), expanded: c.page.expanded(c.i), focused: c.focused === true };
  }
  // Data rows under groups: the first column gives up the whole group depth (R-03).
  const depth = c.first ? c.page.depth(c.i) : 0;
  const indent = depth > 0 ? { indent: depth * GROUP_INDENT } : {};
  if (c.column === TAG) return { kind: "bool", value: c.page.tag(c.i) };
  if (c.column === LINE) return { kind: "text", text: String(c.page.line(c.i)), align: "right", ...indent };
  const raw = c.page.text(c.column, c.i);
  if (raw === undefined) return { kind: "loading" };
  if (c.ty === "bool") return { kind: "bool", value: parseBool(raw) };
  if (isMultilineColumn(c.column)) return { kind: "text", text: raw.replace(/\r\n|\r/g, "\n"), align: "left", multiline: true, ...indent };
  return { kind: "text", text: showLineBreaks(raw), align: isNumeric(c.ty) ? "right" : "left", ...indent };
}

export type CellDecorator = (cell: CellModel, ctx: CellContext) => CellModel;
interface Entry { id: string; order: number; fn: CellDecorator }

const chain: Entry[] = [];

/** Add a decorator. Lower `order` runs first; re-registering an id replaces it. Returns an unregister function. */
export function registerCellDecorator(id: string, order: number, fn: CellDecorator): () => void {
  const at = chain.findIndex((e) => e.id === id);
  if (at >= 0) chain.splice(at, 1);
  chain.push({ id, order, fn });
  chain.sort((a, b) => a.order - b.order);
  return () => {
    const i = chain.findIndex((e) => e.id === id);
    if (i >= 0) chain.splice(i, 1);
  };
}

export const decoratorIds = (): string[] => chain.map((e) => e.id);

/** Base cell run through every registered decorator. A loading cell skips the chain. */
export function renderCell(c: CellContext): CellModel {
  let cell = baseCell(c);
  if (cell.kind === "loading" || cell.kind === "group") return cell;
  for (const e of chain) cell = e.fn(cell, c);
  return cell;
}
