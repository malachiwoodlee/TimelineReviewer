// Column model: order, widths, hidden, pinned (SPEC section 2 rows G-01 and G-06 to G-11).
// Pure functions over an immutable state, so the reducers are testable without a grid.

import type { ColumnType, FileSchema } from "../ipc/types";
import { PAGE_COLUMNS } from "../ipc/types";

export const LINE: string = PAGE_COLUMNS.line;
export const TAG: string = PAGE_COLUMNS.tag;

/** G-10: columns wider than this shrink to it on Reset Widths. */
export const MAX_RESET_WIDTH = 250;
export const MIN_WIDTH = 24;
/** The widest a drag can make a column. TLE sets no cap; this only keeps one column's canvas bounded. */
export const MAX_DRAG_WIDTH = 20_000;
export const BEST_FIT_MAX_ROWS = 1000;

export interface ColumnState {
  /** Every column, hidden ones included, Line then Tag first (G-01). */
  order: string[];
  /** Every column in the file's own order, which dragging never changes. Absent means `order`. */
  absolute?: string[];
  hidden: string[];
  /** Pinned columns; they display first, in `order` order (G-11). */
  pinned: string[];
  widths: Record<string, number>;
  /** Column types by name; Line is a number, Tag a bool. */
  types: Record<string, ColumnType>;
  /** Columns that are group levels: they leave the grid while grouped and come back at their place in
   * `order` (R-01). Absent means none. */
  grouped?: string[];
}

/** True for a column the grid does not show: hidden by the user, or a group level. */
const away = (s: ColumnState, n: string): boolean => s.hidden.includes(n) || (s.grouped?.includes(n) ?? false);

export function defaultWidth(name: string, ty: ColumnType): number {
  if (name === LINE) return 80;
  if (name === TAG) return 44;
  switch (ty) {
    case "bool": return 70;
    case "int64":
    case "uInt64":
    case "double": return 110;
    case "ticks": return 200;
    case "duration": return 130;
    default: return 180;
  }
}

export function titleOf(name: string): string {
  return name === LINE ? "Line" : name === TAG ? "Tag" : name;
}

/** D-4 reverted, G-01: every file gets Line and Tag except Excel files. */
export const hasLineTag = (fileType: string): boolean => !/^excel/i.test(fileType);

export function initColumns(schema: FileSchema): ColumnState {
  const types: Record<string, ColumnType> = { [LINE]: "uInt64", [TAG]: "bool" };
  const order = hasLineTag(schema.fileType) ? [LINE, TAG] : [];
  const hidden: string[] = [];
  // The engine's schema lists Line and Tag first (`schema_of`); the grid draws them as the fixed
  // `__line` and `__tag` fields, so they are not columns of their own (the mock sends neither).
  const engineFirst = hasLineTag(schema.fileType) && schema.columns[0]?.name === "Line" && schema.columns[1]?.name === "Tag" ? 2 : 0;
  for (const c of schema.columns.slice(engineFirst)) {
    types[c.name] = c.ty;
    order.push(c.name);
    if (!c.visible) hidden.push(c.name);
  }
  const widths: Record<string, number> = {};
  for (const n of order) widths[n] = defaultWidth(n, types[n]!);
  return { order, absolute: [...order], hidden, pinned: [], widths, types };
}

/** Shown columns in display order: pinned first, then the rest. */
export function displayColumns(s: ColumnState): string[] {
  const vis = s.order.filter((n) => !away(s, n));
  return [...vis.filter((n) => s.pinned.includes(n)), ...vis.filter((n) => !s.pinned.includes(n))];
}

/** The columns the user has not hidden, in the order they have when nothing is grouped: group levels
 * stay in their places. Exports, the Filter Editor, and the Details pane use this, since a grouped
 * column is still a data column even though the grid does not show it. */
export function dataColumns(s: ColumnState): string[] {
  return displayColumns({ ...s, grouped: [] });
}

export function pinnedCount(s: ColumnState): number {
  return s.order.filter((n) => s.pinned.includes(n) && !away(s, n)).length;
}

/** The same columns with `groups` as the group levels (a name that is not a column is ignored). */
export function setGrouped(s: ColumnState, groups: readonly string[]): ColumnState {
  const grouped = groups.filter((g) => s.order.includes(g));
  const same = grouped.length === (s.grouped?.length ?? 0) && grouped.every((g, i) => s.grouped?.[i] === g);
  return same ? s : { ...s, grouped };
}

export function hiddenColumns(s: ColumnState): string[] {
  return s.order.filter((n) => s.hidden.includes(n));
}

/** Columns the page request names: every shown column except Line and Tag (they are fixed fields). */
export function requestColumns(s: ColumnState): string[] {
  return displayColumns(s).filter((n) => n !== LINE && n !== TAG);
}

/** The columns search covers: every column the user has not hidden, group levels included (S-05). */
export function searchColumns(s: ColumnState): string[] {
  return s.order.filter((n) => !s.hidden.includes(n) && n !== LINE && n !== TAG);
}

export function resizeColumn(s: ColumnState, name: string, width: number): ColumnState {
  return { ...s, widths: { ...s.widths, [name]: Math.max(MIN_WIDTH, Math.round(width)) } };
}

/** Move the column at display index `from` to display index `to`. Crossing the pin boundary pins or unpins it. */
export function moveColumn(s: ColumnState, from: number, to: number): ColumnState {
  const disp = displayColumns(s);
  if (from < 0 || from >= disp.length || to < 0 || to >= disp.length || from === to) return s;
  const pc = pinnedCount(s);
  const moved = disp[from]!;
  const next = [...disp];
  next.splice(from, 1);
  next.splice(to, 0, moved);
  const pinned = new Set(s.pinned);
  if (to < pc) pinned.add(moved);
  else pinned.delete(moved);
  // Visible columns refill the visible slots of `order` in their new sequence; hidden ones stay put.
  let k = 0;
  const order = s.order.map((n) => (away(s, n) ? n : next[k++]!));
  return { ...s, order, pinned: order.filter((n) => pinned.has(n)) };
}

export function hideColumn(s: ColumnState, name: string): ColumnState {
  if (s.hidden.includes(name)) return s;
  return { ...s, hidden: [...s.hidden, name] };
}

export function showColumn(s: ColumnState, name: string): ColumnState {
  return { ...s, hidden: s.hidden.filter((n) => n !== name) };
}

/** G-11 (the Search options popover's First Pinned Column, X16): the columns from the left edge through `name` are pinned; null clears. */
export function setFirstPinned(s: ColumnState, name: string | null): ColumnState {
  if (name === null) return { ...s, pinned: [] };
  const shown = s.order.filter((n) => !away(s, n));
  const at = shown.indexOf(name);
  return at < 0 ? s : { ...s, pinned: shown.slice(0, at + 1) };
}

export function pinColumn(s: ColumnState, name: string): ColumnState {
  return s.pinned.includes(name) ? s : { ...s, pinned: s.order.filter((n) => n === name || s.pinned.includes(n)) };
}

export function unpinColumn(s: ColumnState, name: string): ColumnState {
  return { ...s, pinned: s.pinned.filter((n) => n !== name) };
}

/** G-10: default widths, with anything wider than 250 pt capped at 250. */
export function resetWidths(s: ColumnState): ColumnState {
  const widths: Record<string, number> = {};
  for (const n of s.order) widths[n] = Math.min(MAX_RESET_WIDTH, defaultWidth(n, s.types[n]!));
  return { ...s, widths };
}

export type Measure = (text: string) => number;
const PAD = 24;

/** G-09: the width that fits the title and the sampled cell texts. */
export function bestFitWidth(title: string, texts: Iterable<string>, measure: Measure, max = 800): number {
  let w = measure(title) + PAD + 16; // room for the sort arrow and the menu button
  for (const t of texts) w = Math.max(w, measure(t) + PAD);
  return Math.max(MIN_WIDTH, Math.min(max, Math.ceil(w)));
}

export function setWidths(s: ColumnState, widths: Record<string, number>): ColumnState {
  return { ...s, widths: { ...s.widths, ...widths } };
}
