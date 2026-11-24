// The grid adapter interface. Everything outside ui/src/grid/GlideGrid.tsx talks to the grid
// through these types, so a custom canvas grid (SPEC section 3.13 fallback) replaces Glide by
// implementing `GridComponent` and changing one import in shell/App.tsx. No Glide type appears here.

import type { ForwardRefExoticComponent, RefAttributes } from "react";
import type { ColumnType } from "../ipc/types";
import type { CellModel } from "./cells";
import type { RowHeightIndex } from "./rowHeightIndex";
import type { Cell, KeyInfo, SelectionState } from "./selection";

export interface GridColumnSpec {
  id: string;
  title: string;
  width: number;
  ty: ColumnType;
  /** Present when the column is in the sort; `order` is its 1-based place when several columns sort. */
  sort?: { direction: "ascending" | "descending"; order: number | null };
  /** Present when the header draws the filter funnel (F-06); `active` colors it while the column is filtered. */
  filter?: { active: boolean };
}

export interface Bounds { x: number; y: number; width: number; height: number }

export interface GridAdapterProps {
  columns: GridColumnSpec[];
  /** Leading columns that stay put while the rest scroll (G-11). */
  pinnedCount: number;
  rowCount: number;
  /** A number, or a `RowHeightIndex` when some rows grow (X6: Zone columns). The index answers
   * total height, row to y, and y to row in O(log n); the adapter must not walk rows to get them. */
  rowHeight: number | RowHeightIndex;
  headerHeight: number;
  width: number;
  height: number;
  dark: boolean;
  /** Called for each visible cell on paint; must be cheap. */
  getCell: (col: number, row: number) => CellModel;
  selection: SelectionState;
  onSelectionChange: (sel: SelectionState) => void;
  /** A grid key. Returns the cell to scroll to, null when handled with no scroll, undefined when not a grid key. */
  onKey: (k: KeyInfo) => Cell | null | undefined;
  /** Rows now on screen, inclusive. */
  onVisibleRows: (first: number, last: number) => void;
  onHeaderClick: (col: number, mods: { shift: boolean }) => void;
  /** The header menu was requested (menu button or secondary click); `anchor` is in viewport pixels. */
  onHeaderMenu: (col: number, anchor: Bounds) => void;
  onColumnResize: (col: number, width: number) => void;
  /** Header drag-reorder, in display indices. */
  onColumnMove: (from: number, to: number) => void;
  /** G-18: full cell value for the hover tooltip; undefined shows none. */
  tooltip: (col: number, row: number) => string | undefined;
  /** A primary click on a data cell (the Tag checkbox toggles from here). `rowX` is the click's x within the
   * row, from the left edge of the first data column (a group row's chevron is hit-tested with it). */
  onCellClick?: (col: number, row: number, rowX?: number) => void;
  /** A header dragged out of the grid (G group panel): `col` is the dragged column; `clientX/Y` the pointer in
   * the page; `phase` "move" while it travels outside the grid, "drop" on release outside, "cancel" when it
   * comes back inside. The grid ignores the column move while a drag is outside. */
  onHeaderDrag?: (e: { col: number; clientX: number; clientY: number; phase: "move" | "drop" | "cancel" }) => void;
  /** A data cell was clicked twice with the mouse (G-26). A key press does not count. */
  onCellActivated?: (col: number, row: number) => void;
  /** Any secondary mouse-down on a data cell (X4 copy-on-right-click). Header right-click goes to onHeaderMenu. */
  onCellRightDown?: (col: number, row: number) => void;
  /** The part of `headerHeight`, at its bottom, that the shell covers with the auto filter row (F-01). The
   * header text and funnel draw in the rest. */
  filterRowHeight?: number;
  /** A click on a header's funnel (F-06); `anchor` is the header cell's box in viewport pixels. */
  onHeaderFilter?: (col: number, anchor: Bounds) => void;
}

export interface GridHandle {
  /** Repaint every visible cell. */
  invalidate(): void;
  /** Repaint the visible cells of rows [first, last]. */
  invalidateRows(first: number, last: number): void;
  scrollToCell(cell: Cell): void;
  scrollToRow(row: number): void;
  /** Scroll so `row` is the first visible row, once the grid has taken in a new height index or row
   * count (the anchor restore after a view change). */
  scrollToRowTop(row: number): void;
  /** The element that scrolls vertically, for the frame-timer and the e2e fling. */
  scroller(): HTMLElement | null;
}

export type GridComponent = ForwardRefExoticComponent<GridAdapterProps & RefAttributes<GridHandle>>;
