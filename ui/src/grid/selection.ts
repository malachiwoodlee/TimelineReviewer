// Range-based cell selection and grid keyboard navigation (SPEC G-14, G-15, section 3.11).
// A selection is a list of rectangles plus a focus cell, never a cell list, so selecting a
// 25M-row column stays one rectangle (SPEC section 3.14).

import { isAdditive } from "../platform";

export interface Cell { col: number; row: number }
export interface Range { col: number; row: number; width: number; height: number }
export interface SelectionState {
  focus: Cell | null;
  /** The moving corner of the last range; ⇧-arrows move it while `focus` stays the anchor. */
  edge: Cell | null;
  /** The last range grows with ⇧-arrows; earlier ones come from ⌘-click. */
  ranges: Range[];
}
export interface GridDims { cols: number; rows: number; pageRows: number }

export const EMPTY_SELECTION: SelectionState = { focus: null, edge: null, ranges: [] };

export const clamp = (v: number, lo: number, hi: number): number => Math.max(lo, Math.min(hi, v));

export function cellCount(sel: SelectionState): number {
  // Ranges from keyboard growth may overlap; the status bar counts the union of at most the
  // ranges' sum, which is exact for the non-overlapping ranges ⌘-click makes.
  return sel.ranges.reduce((n, r) => n + r.width * r.height, 0);
}

export function rangeOf(a: Cell, b: Cell): Range {
  const col = Math.min(a.col, b.col);
  const row = Math.min(a.row, b.row);
  return { col, row, width: Math.abs(a.col - b.col) + 1, height: Math.abs(a.row - b.row) + 1 };
}

export function selectCell(c: Cell): SelectionState {
  return { focus: c, edge: c, ranges: [{ col: c.col, row: c.row, width: 1, height: 1 }] };
}

/** Click: plain replaces; ⇧ extends from the focus; ⌘ (Ctrl on Linux) adds a range. */
export function click(sel: SelectionState, c: Cell, mods: { shift: boolean; meta: boolean; ctrl?: boolean }): SelectionState {
  if (mods.shift && sel.focus) {
    return { focus: sel.focus, edge: c, ranges: [...sel.ranges.slice(0, -1), rangeOf(sel.focus, c)] };
  }
  if (isAdditive(mods)) return { focus: c, edge: c, ranges: [...sel.ranges, { col: c.col, row: c.row, width: 1, height: 1 }] };
  return selectCell(c);
}

/** ⇧⌘A: every value in the focused cell's column. */
export function selectColumnValues(sel: SelectionState, dims: GridDims): SelectionState {
  if (!sel.focus || dims.rows === 0) return sel;
  return { focus: sel.focus, edge: sel.focus, ranges: [{ col: sel.focus.col, row: 0, width: 1, height: dims.rows }] };
}

export interface KeyInfo { key: string; shift: boolean; meta: boolean; ctrl: boolean; alt: boolean }

export interface NavResult { selection: SelectionState; scrollTo: Cell | null; handled: boolean }

/** The grid keys of SPEC section 3.11: arrows, Home/End, ⌘ arrows, PageUp/PageDown, ⇧ to extend, ⇧⌘A. */
export function navigate(sel: SelectionState, k: KeyInfo, dims: GridDims): NavResult {
  const none: NavResult = { selection: sel, scrollTo: null, handled: false };
  if (dims.cols === 0 || dims.rows === 0) return none;
  const mod = k.meta || k.ctrl;
  if (mod && k.shift && k.key.toLowerCase() === "a") {
    return { selection: selectColumnValues(sel.focus ? sel : selectCell({ col: 0, row: 0 }), dims), scrollTo: null, handled: true };
  }
  const f = (k.shift ? sel.edge : null) ?? sel.focus ?? { col: 0, row: 0 };
  let to: Cell | null = null;
  switch (k.key) {
    case "ArrowUp": to = { col: f.col, row: mod ? 0 : f.row - 1 }; break;
    case "ArrowDown": to = { col: f.col, row: mod ? dims.rows - 1 : f.row + 1 }; break;
    case "ArrowLeft": to = { col: mod ? 0 : f.col - 1, row: f.row }; break;
    case "ArrowRight": to = { col: mod ? dims.cols - 1 : f.col + 1, row: f.row }; break;
    case "Home": to = { col: 0, row: mod ? 0 : f.row }; break; // Home: first column
    case "End": to = { col: dims.cols - 1, row: mod ? dims.rows - 1 : f.row }; break;
    case "PageUp": to = { col: f.col, row: f.row - dims.pageRows }; break;
    case "PageDown": to = { col: f.col, row: f.row + dims.pageRows }; break;
    default: return none;
  }
  const dest: Cell = { col: clamp(to.col, 0, dims.cols - 1), row: clamp(to.row, 0, dims.rows - 1) };
  if (k.shift) {
    const anchor = sel.focus ?? dest;
    return { selection: { focus: anchor, edge: dest, ranges: [...sel.ranges.slice(0, -1), rangeOf(anchor, dest)] }, scrollTo: dest, handled: true };
  }
  return { selection: selectCell(dest), scrollTo: dest, handled: true };
}
