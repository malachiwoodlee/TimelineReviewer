// The Details pane's data and commands (SPEC D-01 to D-03, D-06, F-15): which fields it lists, how a
// row's values are fetched, what copying puts on the clipboard, and what "apply value as filter" does.

import { tableFromIPC } from "apache-arrow";
import type { Backend } from "../backend/backend";
import { isAdditive } from "../platform";
import { LINE, TAG, dataColumns, hiddenColumns, titleOf, type ColumnState } from "../grid/columns";
import { PageData } from "../grid/pageCache";
import type { TabApi, TabState } from "../shell/store";
import { setAutoText, setColumnFilter } from "../shell/filter/actions";
import { autoNode, opNeedsValue } from "../shell/filter/model";
import { filterUi } from "../shell/filter/state";

/** Pane width in logical pixels for a tab area `total` wide: half of it, between 100 and 450. */
export const paneWidth = (total: number): number => Math.min(450, Math.max(100, Math.floor(total / 2)));

export const FIELD_WIDTH = 150;
export const VALUE_WIDTH = 300;
/** A value's box grows to its text, up to the pane's height less this. */
export const VALUE_HEIGHT_MARGIN = 60;
/** The pane catches up with the selection, filter, sort, or data this long after a change. */
export const UPDATE_DELAY_MS = 75;

export interface DetailsRow {
  /** The grid column's name. */
  column: string;
  /** The text in the Field cell. */
  field: string;
  value: string;
}

/** The hidden columns in the file's own order, not the order dragging has given them. */
function hiddenInFileOrder(c: ColumnState): string[] {
  const hidden = hiddenColumns(c);
  if (!c.absolute) return hidden;
  const at = new Map(c.absolute.map((n, i) => [n, i] as const));
  return [...hidden].sort((a, b) => (at.get(a) ?? Infinity) - (at.get(b) ?? Infinity));
}

/** The columns the pane lists: the shown ones in grid order (group levels in their places), then the
 * hidden ones in the file's own column order. */
export const fieldOrder = (c: ColumnState): string[] => [...dataColumns(c), ...hiddenInFileOrder(c)];

/** The names to ask the engine for: every listed column except the fixed Line and Tag. */
export const fetchColumns = (c: ColumnState): string[] => fieldOrder(c).filter((n) => n !== LINE && n !== TAG);

/** A grid column's display text in row `i` of `page`. A check box column reads True or False, as a
 * copy of the grid does. */
export function cellText(page: PageData, column: string, i: number): string {
  if (column === LINE) return String(page.line(i));
  if (column === TAG) return page.tag(i) ? "True" : "False";
  return page.text(column, i) ?? "";
}

/** The pane's rows for row 0 of a one-row page; a group row has no fields. */
export function rowsOf(page: PageData, c: ColumnState): DetailsRow[] {
  if (page.count === 0 || page.kind(0) !== 0) return [];
  return fieldOrder(c).map((column) => ({ column, field: titleOf(column), value: cellText(page, column, 0) }));
}

/** Reads view row `row` of `tab` with every column, hidden ones included. */
export async function fetchDetailsRow(backend: Backend, tab: TabState, row: number): Promise<DetailsRow[]> {
  const buf = await backend.fetchPage({
    fileId: tab.fileId, generation: tab.generation, start: row, count: 1, columns: fetchColumns(tab.columns),
  });
  return rowsOf(new PageData(row, tableFromIPC(buf)), tab.columns);
}

/** Which cells of the pane are selected: whole rows of the Field column, the Value column, or both. */
export interface PaneSelection {
  rows: ReadonlySet<number>;
  cols: "field" | "value" | "both";
  /** The row last clicked or focused, the one a lone copy reads. */
  focus: number | null;
}

export const NO_SELECTION: PaneSelection = { rows: new Set(), cols: "both", focus: null };

/** Every row, both columns (⌘A in the pane). */
export function selectAllRows(count: number): PaneSelection {
  return { rows: new Set(Array.from({ length: count }, (_, r) => r)), cols: "both", focus: count > 0 ? 0 : null };
}

/** Selection after a click on row `i` in the Field column, the Value column, or (⌥-click) both: plain
 * replaces, ⇧ extends from the focused row, ⌘ toggles. */
export function clickRow(sel: PaneSelection, i: number, cols: PaneSelection["cols"], mods: { shift: boolean; meta: boolean; ctrl?: boolean }): PaneSelection {
  if (mods.shift && sel.focus !== null) {
    const [a, b] = sel.focus < i ? [sel.focus, i] : [i, sel.focus];
    const rows = new Set<number>();
    for (let r = a; r <= b; r++) rows.add(r);
    return { rows, cols, focus: sel.focus };
  }
  if (isAdditive(mods)) {
    const rows = new Set(sel.rows);
    if (rows.has(i)) rows.delete(i);
    else rows.add(i);
    return { rows, cols, focus: i };
  }
  return { rows: new Set([i]), cols, focus: i };
}

/** What ⌘C puts on the clipboard: the selected cells with their column headers, tab between the two
 * columns and a line break after each row; with nothing selected, the focused row's Value under its
 * header. Null when there is nothing to copy. */
export function copyText(rows: readonly DetailsRow[], sel: PaneSelection): string | null {
  const picked = [...sel.rows].filter((i) => i < rows.length).sort((a, b) => a - b);
  if (picked.length === 0) {
    const r = sel.focus === null ? undefined : rows[sel.focus];
    return r ? `Value\n${r.value}` : null;
  }
  const line = (cells: string[]) => cells.join("\t");
  const head = sel.cols === "field" ? ["Field"] : sel.cols === "value" ? ["Value"] : ["Field", "Value"];
  const body = picked.map((i) => line(sel.cols === "field" ? [rows[i]!.field] : sel.cols === "value" ? [rows[i]!.value] : [rows[i]!.field, rows[i]!.value]));
  return [line(head), ...body].join("\n");
}

/** Apply value as filter (F-15, ⇧⌘F) for a row of the pane. A shown column's auto filter cell takes the
 * value, as it does from the grid. A hidden column has no cell, so a Contains criterion on its display
 * text joins the filter that is active. The Tag column has no text and does nothing. */
export async function applyRowAsFilter(tab: TabApi, row: DetailsRow): Promise<void> {
  const s = tab.state;
  if (row.column === TAG) return;
  if (!s.columns.hidden.includes(row.column)) {
    const current = filterUi.opFor(tab.id, row.column);
    const op = opNeedsValue(current) ? current : "contains";
    filterUi.setOp(tab.id, row.column, op);
    await setAutoText(tab, row.column, op, row.value);
    return;
  }
  // The criterion is Contains on the cell's display text, as the auto filter cell would build it, so a
  // timestamp or number matches the text the pane shows rather than its exact stored value.
  const node = autoNode("contains", row.column, s.columns.types[row.column] ?? "text", row.value);
  if (!node) return;
  await setColumnFilter(tab, row.column, node);
}

/** What the controller reaches while the pane is on screen. */
export interface PaneHandle {
  root: HTMLElement;
  /** ⌘C text for the pane's selection; null when there is none. */
  copy(): string | null;
  /** ⇧⌘F for the focused row. */
  apply(): Promise<void>;
}

let current: PaneHandle | null = null;

export function registerPane(h: PaneHandle | null): void {
  current = h;
}

/** The clipboard text when ⌘C came from inside the pane with no text selected in a value box; null
 * otherwise, so a selection in a value box copies as text. */
export function detailsCopyText(active: Element | null): string | null {
  if (!current || !active || !current.root.contains(active)) return null;
  if ((active instanceof HTMLTextAreaElement || active instanceof HTMLInputElement) && active.selectionStart !== active.selectionEnd) return null;
  return current.copy();
}

/** ⇧⌘F while focus is in the pane: applies the focused row's value and returns true; false when
 * focus is elsewhere, so the grid's own command runs. */
export async function applyDetailsPaneValue(): Promise<boolean> {
  const h = current;
  if (!h || typeof document === "undefined" || !h.root.contains(document.activeElement)) return false;
  await h.apply();
  return true;
}

