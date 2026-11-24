// Adapter-agnostic grid container: turns a tab's state into `GridAdapterProps` and wires the
// page cache to repaint. `Component` is the grid implementation (GlideGrid by default).

import { useCallback, useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { AutoFilterRow, FILTER_ROW_HEIGHT } from "../shell/filter/AutoFilterRow";
import { criteriaOf } from "../shell/filter/actions";
import { columnConjunct } from "../shell/filter/model";
import { filterUi } from "../shell/filter/state";
import type { TabApi, TabState } from "../shell/store";
import type { Bounds, GridAdapterProps, GridComponent, GridHandle } from "./adapter";
import { GROUP_INDENT, isMultilineColumn, renderCell, type CellModel } from "./cells";
import { headerDrag } from "../shell/group/dragChannel";
import { LINE, TAG, displayColumns, pinnedCount, titleOf } from "./columns";
import { gridFont, gridRowHeight, subscribeGridFont } from "./font";
import { buildRowHeightIndex, mergeTallRows } from "./rowHeightIndex";

/** The row height at the default 16 px (12 pt) font; rows are one line unless a Zone column shows (X6).
 * A different font size scales it (`gridRowHeight`). */
export const ROW_HEIGHT = 24;
export const HEADER_HEIGHT = 26;

export interface GridViewProps {
  tab: TabApi;
  state: TabState;
  Component: GridComponent;
  width: number;
  height: number;
  dark: boolean;
  onHeaderMenu: (column: string, anchor: Bounds) => void;
  /** Receives the grid handle (the test hook and the frame timer use it). */
  handleRef?: (h: GridHandle | null) => void;
  /** A data cell was clicked twice (G-26); `col` counts the row-indicator column as 0. */
  onCellActivated?: (col: number, row: number) => void;
}

/** G-25: column 0 of the adapter grid is the row-indicator column; data columns start at 1. */
export const INDICATOR = "__indicator";
export const INDICATOR_WIDTH = 18;
/** A group row's left padding before its chevron (the theme's cell padding). */
const GROUP_PAD = 8;

export function GridView({ tab, state, Component, width, height, dark, onHeaderMenu, handleRef, onCellActivated }: GridViewProps) {
  const handle = useRef<GridHandle | null>(null);
  const names = useMemo(() => displayColumns(state.columns), [state.columns]);
  // The font size sets the row height (G-24); a change re-renders the grid.
  useSyncExternalStore(subscribeGridFont, gridFont);
  const lineHeight = gridRowHeight();

  // F-01, F-06: the auto filter row shows while the view option is on; a column's funnel lights while
  // the column has a filter of its own.
  useSyncExternalStore(filterUi.subscribe, filterUi.get);
  const showRow = filterUi.tab(tab.id).autoRow; // per tab (G-23)
  const stripH = showRow ? FILTER_ROW_HEIGHT : 0;
  const criteria = criteriaOf(tab);
  const filtered = useMemo(
    () => new Set(names.filter((n) => n !== LINE && n !== TAG && columnConjunct(criteria, n) !== null)),
    [names, criteria],
  );

  const columns = useMemo(
    () => [
      { id: INDICATOR, title: "", width: INDICATOR_WIDTH, ty: "text" as const },
      ...names.map((n) => {
        const s = state.view.sort.find((x) => x.field === n);
        return {
          id: n,
          title: titleOf(n),
          width: state.columns.widths[n] ?? 120,
          ty: state.columns.types[n] ?? "text",
          sort: s ? { direction: s.direction, order: null } : undefined,
          // Line and Tag filter through the auto filter row only (the Tag checkbox, F-05).
          filter: n === LINE || n === TAG ? undefined : { active: filtered.has(n) },
        };
      }),
    ],
    [names, state.columns, state.view.sort, filtered],
  );

  // X6: a row grows to its tallest Zone cell. Heights come from the tall rows Rust sent for this view
  // (`state.tall`), never from the page cache, so a row's height does not change when its page
  // arrives. The index is built once per view (generation, row count, or Zone column set change).
  const zoneCols = useMemo(() => names.filter(isMultilineColumn), [names]);
  const rowHeight = useMemo(() => {
    const lists = zoneCols.flatMap((c) => (state.tall[c] ? [state.tall[c]] : []));
    const merged = mergeTallRows(lists);
    return merged.rows.length === 0 ? lineHeight : buildRowHeightIndex(state.rowCount, lineHeight, merged);
  }, [zoneCols, state.tall, state.rowCount, lineHeight]);

  // Anchor restore: when the index or row count changes, keep the same top row on screen. The row is
  // captured while rendering, before Glide takes in the new heights and moves its own visible region.
  const topRow = useRef(0);
  const heightsSeen = useRef<typeof rowHeight | null>(null);
  const rowsSeen = useRef(state.rowCount);
  const anchor = useRef<number | null>(null);
  if (heightsSeen.current !== rowHeight || rowsSeen.current !== state.rowCount) {
    if (heightsSeen.current !== null || rowsSeen.current !== state.rowCount) anchor.current = Math.min(topRow.current, Math.max(0, state.rowCount - 1));
    heightsSeen.current = rowHeight;
    rowsSeen.current = state.rowCount;
  }
  useEffect(() => {
    const row = anchor.current;
    anchor.current = null;
    if (row !== null) handle.current?.scrollToRowTop(row);
  }, [rowHeight, state.rowCount]);
  const onVisibleRows = useCallback(
    (first: number, last: number) => {
      topRow.current = first;
      tab.visibleRows(first, last);
    },
    [tab],
  );

  const focusRow = state.selection.focus?.row ?? -1;
  // Cells read the cache, not React state, so a page landing repaints without re-rendering the tree.
  const getCell = useCallback(
    (col: number, row: number): CellModel => {
      if (col === 0) return { kind: "indicator", active: row === focusRow };
      const column = names[col - 1];
      if (column === undefined) return { kind: "loading" };
      const hit = tab.cache.locate(row);
      return renderCell({ column, ty: state.columns.types[column] ?? "text", row, page: hit?.page ?? null, i: hit?.i ?? 0, first: col === 1, focused: row === focusRow, fileId: state.fileId });
    },
    // `state.generation` and `names` change when the data under a row does.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [tab, names, state.columns.types, state.generation, state.fileId, focusRow],
  );

  useEffect(() => tab.listen(() => handle.current?.invalidate()), [tab]);

  const setHandle = useCallback(
    (h: GridHandle | null) => {
      handle.current = h;
      handleRef?.(h);
    },
    [handleRef],
  );

  const dataCol = (col: number): string | undefined => names[col - 1];
  /** The group row at view `row` (R-03), or null for a data row or a row whose page has not landed. */
  const groupRowAt = (row: number): { level: number; expanded: boolean } | null => {
    const hit = row >= 0 ? tab.cache.locate(row) : undefined;
    return hit && hit.page.kind(hit.i) === 1 ? { level: hit.page.depth(hit.i), expanded: hit.page.expanded(hit.i) } : null;
  };
  const sel = state.selection;
  const shift = (c: { col: number; row: number } | null) => (c ? { ...c, col: c.col + 1 } : null);
  // One selection object per selection change, so the adapter's memo holds between unrelated renders.
  const adapterSelection = useMemo(
    () => ({ focus: shift(sel.focus), edge: shift(sel.edge), ranges: sel.ranges.map((r) => ({ ...r, col: r.col + 1 })) }),
    [sel],
  );
  const props: GridAdapterProps = {
    columns,
    pinnedCount: pinnedCount(state.columns) + 1,
    rowCount: state.rowCount,
    rowHeight,
    headerHeight: HEADER_HEIGHT + stripH,
    filterRowHeight: stripH,
    onHeaderFilter: (col, anchor) => {
      const n = dataCol(col);
      if (n) filterUi.openPopup(tab.id, n, anchor);
    },
    width,
    height,
    dark,
    getCell,
    selection: adapterSelection,
    onSelectionChange: (g) => {
      // The indicator column isn't selectable: clip ranges to the data columns.
      const ranges = g.ranges
        .map((r) => {
          const col = Math.max(r.col, 1);
          return { ...r, col: col - 1, width: r.width - (col - r.col) };
        })
        .filter((r) => r.width > 0);
      const f = g.focus && g.focus.col >= 1 ? { ...g.focus, col: g.focus.col - 1 } : null;
      const e = g.edge ? { ...g.edge, col: Math.max(g.edge.col - 1, 0) } : null;
      tab.setSelection(f ? { focus: f, edge: e, ranges } : { focus: null, edge: null, ranges: [] });
    },
    onKey: (k) => {
      // R-03: Right opens and Left closes the focused group row.
      const g = !k.shift && !k.meta && !k.ctrl && !k.alt && (k.key === "ArrowRight" || k.key === "ArrowLeft") ? groupRowAt(focusRow) : null;
      if (g && (k.key === "ArrowRight") !== g.expanded) {
        void tab.setGroupExpandedAt(focusRow, k.key === "ArrowRight");
        return null;
      }
      if (g) return null;
      const to = tab.key(k, { cols: names.length, rows: state.rowCount, pageRows: Math.max(1, Math.floor(height / gridRowHeight()) - 1) });
      return to ? { ...to, col: to.col + 1 } : to;
    },
    onVisibleRows,
    onHeaderClick: (col, mods) => {
      const n = dataCol(col);
      if (n) void tab.dispatchView({ type: "sort.toggle", field: n, additive: mods.shift });
    },
    onHeaderMenu: (col, anchor) => {
      const n = dataCol(col);
      if (n) onHeaderMenu(n, anchor);
    },
    onColumnResize: (col, w) => {
      const n = dataCol(col);
      if (n) tab.resizeColumn(n, w);
    },
    onColumnMove: (from, to) => {
      if (from >= 1 && to >= 1) tab.moveColumn(from - 1, to - 1);
    },
    // T-01: a click on the Tag cell flips that row's tag; the page cell repaints when the engine confirms.
    onCellClick: (col, row, rowX) => {
      const g = row >= 0 ? groupRowAt(row) : null;
      if (g) {
        // R-03: a click on the chevron opens or closes the group.
        if (rowX !== undefined && rowX >= GROUP_PAD + g.level * GROUP_INDENT - 2 && rowX <= GROUP_PAD + (g.level + 1) * GROUP_INDENT + 2) {
          void tab.setGroupExpandedAt(row, !g.expanded);
        }
        return;
      }
      if (dataCol(col) === TAG && row >= 0) void tab.tagRows([{ first: row, last: row }]);
    },
    onCellRightDown: (col, row) => {
      if (col >= 1 && row >= 0) tab.rightDown();
    },
    // A double click on a group row opens or closes it; on a data cell it opens the Cell contents window (G-26).
    onCellActivated: (col, row) => {
      const g = groupRowAt(row);
      if (g) void tab.setGroupExpandedAt(row, !g.expanded);
      else onCellActivated?.(col, row);
    },
    onHeaderDrag: (e) => {
      const field = dataCol(e.col);
      if (field && field !== LINE && field !== TAG) headerDrag.emit({ tabId: tab.id, field, clientX: e.clientX, clientY: e.clientY, phase: e.phase });
    },
    tooltip: (col, row) => {
      const column = dataCol(col);
      const hit = tab.cache.locate(row);
      if (!column || !hit) return undefined;
      return column === LINE ? String(hit.page.line(hit.i)) : column === TAG ? undefined : hit.page.text(column, hit.i);
    },
  };
  const scroller = useCallback(() => handle.current?.scroller() ?? null, []);
  return (
    <div style={{ position: "relative", width, height }}>
      <Component ref={setHandle} {...props} />
      {showRow ? (
        <AutoFilterRow
          tab={tab}
          columns={columns.map((c) => ({ id: c.id, width: c.width }))}
          pinnedCount={props.pinnedCount}
          scroller={scroller}
          top={HEADER_HEIGHT}
          width={width}
          indicatorId={INDICATOR}
        />
      ) : null}
    </div>
  );
}
