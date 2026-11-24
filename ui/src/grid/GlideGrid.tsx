// The Glide Data Grid (6.0.4-alpha24) implementation of the grid adapter. This is the only file
// that imports Glide.

import DataEditor, {
  CompactSelection, GridCellKind,
  type DataEditorRef, type DrawHeaderCallback, type GridCell, type GridColumn, type GridSelection, type Item, type Rectangle, type Theme,
} from "@glideapps/glide-data-grid";
import "@glideapps/glide-data-grid/dist/index.css";
import { forwardRef, useCallback, useEffect, useImperativeHandle, useMemo, useRef, useSyncExternalStore } from "react";
import type { GridAdapterProps, GridColumnSpec, GridHandle } from "./adapter";
import type { CellModel } from "./cells";
import { MAX_DRAG_WIDTH, MIN_WIDTH } from "./columns";
import { gridFont, gridFontFamily, gridFontSize, gridHeaderFontSize, subscribeGridFont } from "./font";
import { domScrollSteps, rowHeightFn, scrollTopForRow } from "./rowHeightIndex";
import { clearSelection } from "../shell/noSelect";
import { GroupHover } from "./groupHover";
import { drawCellUncachedText, type GroupMark } from "./textDraw";
import type { SelectionState } from "./selection";

/** Glide's edge detection buffer: a press within this many px of a header border resizes (data-grid.js). */
const HEADER_EDGE_PX = 5;

/** The width of the funnel's hit area at a header's right edge (F-06). */
const FUNNEL_WIDTH = 22;

// X7 and D-23: the font lives in ./font so Best Fit measures with what the grid draws.
const LIGHT: Partial<Theme> = {
  bgCell: "#ffffff", bgHeader: "#f3f3f5", bgHeaderHasFocus: "#e8e8ec", bgHeaderHovered: "#e8e8ec",
  textDark: "#1d1d1f", textHeader: "#1d1d1f", borderColor: "#e0e0e4", accentColor: "#0a64ff",
  accentLight: "rgba(10,100,255,0.12)",
};
const DARK: Partial<Theme> = {
  bgCell: "#1e1e20", bgHeader: "#2a2a2d", bgHeaderHasFocus: "#333337", bgHeaderHovered: "#333337",
  textDark: "#f2f2f4", textHeader: "#f2f2f4", borderColor: "#3a3a3e", accentColor: "#4c8dff",
  accentLight: "rgba(76,141,255,0.2)",
};

/** The palette with the font the user chose (G-24). */
export const themeFor = (dark: boolean): Partial<Theme> => ({
  ...(dark ? DARK : LIGHT), // Glide draws `${baseFontStyle} ${fontFamily}`: the style is the size alone, so the family is not doubled.
  baseFontStyle: gridFontSize(), headerFontStyle: gridHeaderFontSize(), fontFamily: gridFontFamily(),
});

export function headerTitle(c: GridColumnSpec): string {
  if (!c.sort) return c.title;
  const arrow = c.sort.direction === "ascending" ? "▲" : "▼";
  return `${c.title} ${arrow}`;
}

/** R-03: the group band, and its focused look (light blue). */
const GROUP_BAND = { light: "#eef0f5", lightFocus: "#cfe2ff", dark: "#2a2d35", darkFocus: "#254a7a" };

export function toGlideCell(c: CellModel, lastCol = 0, dark = false, hovered = false, at?: { col: number; frozen: number }): GridCell {
  switch (c.kind) {
    case "loading":
      return { kind: GridCellKind.Loading, allowOverlay: false };
    case "group": {
      // One label over the whole row: Glide draws a spanned cell once, over every column of the span.
      // With pinned columns a span across the freeze boundary would draw in both regions and split the
      // label, so the band is two spans: the frozen one carries the label, the scrolling one is band only.
      const bg = dark ? (c.focused ? GROUP_BAND.darkFocus : GROUP_BAND.dark) : c.focused ? GROUP_BAND.lightFocus : GROUP_BAND.light;
      const split = at !== undefined && at.frozen > 1 && lastCol >= at.frozen;
      const scrolling = split && at.col >= at.frozen;
      const span: [number, number] = split ? (scrolling ? [at.frozen, lastCol] : [1, at.frozen - 1]) : [1, lastCol];
      const cell: GridCell = {
        kind: GridCellKind.Text, data: c.label, displayData: c.label, allowOverlay: false, readonly: true,
        themeOverride: { bgCell: bg },
        ...(lastCol >= 1 ? { span } : {}),
      };
      (cell as { group?: GroupMark }).group = {
        level: c.level, expanded: c.expanded, focused: c.focused, ...(hovered ? { hovered } : {}), ...(scrolling ? { labelless: true } : {}),
      };
      return cell;
    }
    case "indicator":
      return {
        kind: GridCellKind.Text, data: "", displayData: c.active ? "▶" : "", allowOverlay: false, readonly: true,
        contentAlign: "center",
      };
    case "bool":
      return {
        kind: GridCellKind.Boolean, data: c.value, allowOverlay: false, readonly: true,
        // Glide's theme merge throws on an undefined color: set the key only when the rule has a fill.
        themeOverride: c.style?.background ? { bgCell: c.style.background } : undefined,
      } as GridCell;
    case "text": {
      const t: Partial<Theme> = {};
      if (c.style?.background) t.bgCell = c.style.background;
      if (c.style?.color) t.textDark = c.style.color;
      // A rule font replaces the grid font (C-05); bold alone keeps the grid font.
      // The rule's font string carries its own family, so Glide's appended family is emptied.
      if (c.style?.font) { t.baseFontStyle = c.style.font; t.fontFamily = ""; }
      else if (c.style?.bold) t.baseFontStyle = `bold ${gridFontSize()}`;
      const cell: GridCell = {
        kind: GridCellKind.Text, data: c.text, displayData: c.text, allowOverlay: false, readonly: true,
        contentAlign: c.align === "right" ? "right" : "left",
        allowWrapping: c.multiline === true,
        themeOverride: Object.keys(t).length ? t : undefined,
      };
      // Match spans (S-14): drawCellUncachedText reads them off the cell.
      if (c.highlights?.length && !c.multiline) (cell as { highlights?: typeof c.highlights }).highlights = c.highlights;
      // R-03: a data row under groups gives the leftmost column's left edge to the group indent.
      if (c.indent) (cell as { indent?: number }).indent = c.indent;
      // Strikeout and underline are lines drawn after the text (Glide has no such font style).
      if (c.style?.strikeout || c.style?.underline) {
        (cell as { lines?: { strikeout: boolean; underline: boolean } }).lines = {
          strikeout: c.style.strikeout === true,
          underline: c.style.underline === true,
        };
      }
      return cell;
    }
  }
}

function toGlideSelection(s: SelectionState): GridSelection {
  const last = s.ranges[s.ranges.length - 1];
  if (!s.focus || !last) return { columns: CompactSelection.empty(), rows: CompactSelection.empty() };
  const rect = (r: { col: number; row: number; width: number; height: number }): Rectangle => ({ x: r.col, y: r.row, width: r.width, height: r.height });
  return {
    current: { cell: [s.focus.col, s.focus.row], range: rect(last), rangeStack: s.ranges.slice(0, -1).map(rect) },
    columns: CompactSelection.empty(),
    rows: CompactSelection.empty(),
  };
}

function fromGlideSelection(g: GridSelection): SelectionState {
  const cur = g.current;
  if (!cur) return { focus: null, edge: null, ranges: [] };
  const toRange = (r: Rectangle) => ({ col: r.x, row: r.y, width: r.width, height: r.height });
  const ranges = [...cur.rangeStack.map(toRange), toRange(cur.range)];
  const [col, row] = cur.cell;
  const r = cur.range;
  // The moving corner is the range corner opposite the anchor cell.
  const edge = { col: col === r.x ? r.x + r.width - 1 : r.x, row: row === r.y ? r.y + r.height - 1 : r.y };
  return { focus: { col, row }, edge, ranges };
}

export const GlideGrid = forwardRef<GridHandle, GridAdapterProps>(function GlideGrid(p, ref) {
  const grid = useRef<DataEditorRef | null>(null);
  // The theme carries the chosen font; a font change builds a new one and the grid repaints.
  const font = useSyncExternalStore(subscribeGridFont, gridFont);
  const theme = useMemo(() => themeFor(p.dark), [p.dark, font]);
  const region = useRef<Rectangle>({ x: 0, y: 0, width: 0, height: 0 });
  const root = useRef<HTMLDivElement | null>(null);
  const tip = useRef<string | undefined>(undefined);
  const restoreToken = useRef(0);
  const scrollToken = useRef(0);

  // A header dragged out of the grid (the group panel drop): Glide moves columns with window-level pointer
  // events, so the drag is followed the same way. The column Glide proposes to move is ignored while the
  // pointer is outside the grid.
  const dragOut = useRef(false);
  const colCount = useRef(p.columns.length);
  colCount.current = p.columns.length;
  const onHeaderDragRef = useRef(p.onHeaderDrag);
  onHeaderDragRef.current = p.onHeaderDrag;
  const headerContent = p.headerHeight - (p.filterRowHeight ?? 0);
  useEffect(() => {
    const el = root.current;
    if (!el) return;
    let drag: { col: number; x: number; y: number } | null = null;
    const report = (phase: "move" | "drop" | "cancel", e: PointerEvent) =>
      drag && onHeaderDragRef.current?.({ col: drag.col, clientX: e.clientX, clientY: e.clientY, phase });
    const down = (e: PointerEvent) => {
      const box = el.getBoundingClientRect();
      // Glide refreshes its hover only on pointermove, and only when the cell changes: after a scroll
      // under a still pointer both the hovered column and its isEdge are stale. So neither is read here.
      // The column and the edge both come from the press point against Glide's own column bounds, with
      // its zone (5 px either side of a border): a press in the zone is a resize, never a group drag.
      const bounds = (c: number) => grid.current?.getBounds(c, -1);
      const near = (c: number, side: "left" | "right") => {
        const b = bounds(c);
        if (!b) return false;
        const d = side === "right" ? b.x + b.width - e.clientX : e.clientX - b.x; // px from that border, inward
        return d >= 0 && d <= HEADER_EDGE_PX;
      };
      let col = -1;
      if (e.button === 0 && e.clientY - box.top < headerContent) {
        // Ascending, so a frozen column wins over a scrolled one drawn beneath it.
        for (let c = 0; c < colCount.current; c++) {
          const b = bounds(c);
          if (b && e.clientX >= b.x && e.clientX < b.x + b.width) { col = c; break; }
        }
      }
      const edge = col >= 0 && (near(col, "right") || (col >= 1 && near(col, "left")) || near(col + 1, "left"));
      drag = col >= 1 && !edge ? { col, x: e.clientX, y: e.clientY } : null;
    };
    const move = (e: PointerEvent) => {
      if (!drag) return;
      const box = el.getBoundingClientRect();
      const inside = e.clientX >= box.left && e.clientX <= box.right && e.clientY >= box.top && e.clientY <= box.bottom;
      if (inside) {
        if (dragOut.current) report("cancel", e);
        dragOut.current = false;
      } else if (dragOut.current || Math.hypot(e.clientX - drag.x, e.clientY - drag.y) > 4) {
        dragOut.current = true;
        // The pointer left the canvas over page chrome: keep it from painting a selection there.
        clearSelection();
        report("move", e);
      }
    };
    const up = (e: PointerEvent) => {
      if (drag && dragOut.current) {
        report("drop", e);
        clearSelection();
      }
      drag = null;
      // Glide's own pointerup may run after this one and propose a move: keep ignoring it for this tick.
      setTimeout(() => { dragOut.current = false; }, 0);
    };
    el.addEventListener("pointerdown", down, true);
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    return () => {
      el.removeEventListener("pointerdown", down, true);
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
  }, [headerContent]);

  // With a funnel in the header (F-06) the header menu is the secondary click, as in TLE; without one
  // (a host that does not offer filtering) Glide's own menu button stays.
  const hasMenu = !p.onHeaderFilter;
  const columns: GridColumn[] = useMemo(
    () => p.columns.map((c) => ({ id: c.id, title: headerTitle(c), width: c.width, hasMenu })),
    [p.columns, hasMenu],
  );

  // The header's own height is the whole header less the strip the shell lays over its bottom (the auto
  // filter row). Glide draws the title centered in the whole rect, so the content is lifted into the top
  // part and clipped to it; the funnel is drawn here too.
  const drawHeader = useCallback<DrawHeaderCallback>(
    (args, drawContent) => {
      const { ctx, rect, theme, columnIndex, isHovered } = args;
      const strip = p.filterRowHeight ?? 0;
      if (strip > 0) {
        ctx.save();
        ctx.beginPath();
        ctx.rect(rect.x, rect.y, rect.width, rect.height - strip);
        ctx.clip();
        ctx.translate(0, -strip / 2);
        drawContent();
        ctx.restore();
      } else {
        drawContent();
      }
      const spec = p.columns[columnIndex];
      if (!spec?.filter) return;
      const h = rect.height - strip;
      const cx = rect.x + rect.width - FUNNEL_WIDTH / 2;
      const cy = rect.y + h / 2;
      ctx.save();
      ctx.fillStyle = isHovered ? theme.bgHeaderHovered : theme.bgHeader;
      ctx.fillRect(rect.x + rect.width - FUNNEL_WIDTH, rect.y + 1, FUNNEL_WIDTH - 1, h - 2);
      ctx.fillStyle = spec.filter.active ? theme.accentColor : theme.textHeader;
      ctx.globalAlpha = spec.filter.active ? 1 : 0.55;
      ctx.beginPath();
      ctx.moveTo(cx - 5, cy - 4);
      ctx.lineTo(cx + 5, cy - 4);
      ctx.lineTo(cx + 1, cy + 0.5);
      ctx.lineTo(cx + 1, cy + 5);
      ctx.lineTo(cx - 1, cy + 3.5);
      ctx.lineTo(cx - 1, cy + 0.5);
      ctx.closePath();
      ctx.fill();
      ctx.restore();
    },
    [p.columns, p.filterRowHeight],
  );

  /** Scrolls the scroller so `row` is fully visible (minimal when near, centred when far). Returns false
   * when the scroller is not there. */
  const scrollRowIntoView = (row: number): boolean => {
    const el = root.current?.querySelector<HTMLElement>(".dvn-scroller");
    const rh = p.rowHeight;
    if (!el) return false;
    const idx = typeof rh === "number" ? null : rh;
    const yOf = (r: number) => (typeof rh === "number" ? r * rh : idx!.yOf(r));
    const height = typeof rh === "number" ? rh : idx!.heightOf(row);
    const total = typeof rh === "number" ? p.rowCount * rh : idx!.total;
    const virtHeight = total + p.headerHeight;
    const client = el.clientHeight;
    const hybrid = virtHeight > el.scrollHeight + 5;
    // The virtual Y now: the DOM offset below the cap, otherwise the first drawn row's top.
    const current = hybrid ? yOf(region.current.y) : el.scrollTop;
    const target = scrollTopForRow(row, yOf(row), height, current, client - p.headerHeight, total, hybrid ? 2 * height : 0);
    // One write below the DOM cap; above it the steps go one per frame so Glide sees each as its own
    // scroll event (it reads a big move as a percentage and a small one as pixels). A newer scroll
    // request cancels the rest.
    const steps = domScrollSteps(target, current, el.scrollTop, el.scrollHeight, virtHeight, client);
    const token = ++scrollToken.current;
    const run = (i: number) => {
      if (token !== scrollToken.current || i >= steps.length) return;
      // The patched InfiniteScroller keeps 1:1 delta tracking while wheel events arrive; this write is
      // ours, not the wheel's, so it must always re-sync from the percentage (patches/README.md).
      (el as { __tleProgrammaticAt?: number }).__tleProgrammaticAt = performance.now();
      el.scrollTop = steps[i]!;
      if (i + 1 < steps.length) requestAnimationFrame(() => requestAnimationFrame(() => run(i + 1)));
    };
    run(0);
    return true;
  };

  useImperativeHandle(ref, () => ({
    invalidate() {
      const r = region.current;
      const cells: { cell: Item }[] = [];
      for (let row = r.y; row < r.y + r.height; row++) {
        for (let c = 0; c < p.columns.length; c++) {
          if (c < p.pinnedCount || (c >= r.x && c <= r.x + r.width)) cells.push({ cell: [c, row] });
        }
      }
      if (cells.length) grid.current?.updateCells(cells);
    },
    invalidateRows(first, last) {
      const r = region.current;
      const lo = Math.max(first, r.y);
      const hi = Math.min(last, r.y + r.height);
      const cells: { cell: Item }[] = [];
      for (let row = lo; row <= hi; row++) {
        for (let c = 0; c < p.columns.length; c++) {
          if (c < p.pinnedCount || (c >= r.x && c <= r.x + r.width)) cells.push({ cell: [c, row] });
        }
      }
      if (cells.length) grid.current?.updateCells(cells);
    },
    scrollToCell(c) {
      // The vertical offset is ours : the row's top and height come from the row-height
      // index the grid draws with, and `domScrollTopFor` maps the target into Glide's scroller, which
      // caps the DOM height above ~1.4M rows and reads big jumps as percentages. Glide's own scrollTo
      // adds a virtual distance to the DOM offset, which is wrong in that mode, and its
      // scroll-to-active-cell effect lands about twice too far (scrollToActiveCell is off).
      scrollRowIntoView(c.row);
      const r = region.current;
      if (c.col < p.pinnedCount || (c.col >= r.x && c.col <= r.x + r.width)) return;
      // Glide's scrollTo is a queued request its own effect applies after this call, on both axes
      // (e2e saw it overwrite a correct scrollTop), so the vertical offset is set again after it.
      grid.current?.scrollTo(c.col, c.row, "horizontal");
      requestAnimationFrame(() => requestAnimationFrame(() => scrollRowIntoView(c.row)));
    },
    scrollToRow: (row) => grid.current?.scrollTo(0, row, "vertical"),
    scrollToRowTop(row) {
      // Glide re-derives its visible region from the new heights on the next frame, and scrollTo
      // measures against that region, so wait two frames. A later row-count change cancels this one.
      const token = ++restoreToken.current;
      requestAnimationFrame(() =>
        requestAnimationFrame(() => {
          if (token === restoreToken.current) grid.current?.scrollTo(0, row, "vertical", 0, 0, { vAlign: "start" });
        }),
      );
    },
    scroller: () => root.current?.querySelector<HTMLElement>(".dvn-scroller") ?? null,
  }), [p.columns.length, p.pinnedCount, p.rowHeight, p.rowCount, p.headerHeight]);

  // Glide takes a number, or a function. The function carries `.index` for the patched loops
  // (patches/README.md), so a tall-row file never costs O(rows) per render or scroll.
  const rowHeight = useMemo(() => (typeof p.rowHeight === "number" ? p.rowHeight : rowHeightFn(p.rowHeight)), [p.rowHeight]);

  const glideSelection = useMemo(() => toGlideSelection(p.selection), [p.selection]);

  const lastCol = p.columns.length - 1;
  // The group row under the pointer, if any: Glide tracks hover only for cells that ask for it, so the
  // row is remembered here and its cells repainted when it changes.
  const hover = useRef<GroupHover | null>(null);
  hover.current ??= new GroupHover((cells) => grid.current?.updateCells(cells));
  hover.current.lastCol = lastCol;
  const getCellContent = useCallback(
    ([col, row]: Item): GridCell => toGlideCell(p.getCell(col, row), lastCol, p.dark, row === hover.current?.row, { col, frozen: p.pinnedCount }),
    [p.getCell, lastCol, p.dark, p.pinnedCount],
  );
  const setHoverGroup = (row: number) => hover.current?.set(row);
  // New data under the same row numbers (a sort, a page arriving, a regroup) can leave the outline on a row
  // that is no longer a group row under the pointer.
  useEffect(() => hover.current?.clear(), [p.getCell, p.rowCount]);

  const onVisible = useCallback(
    (r: Rectangle) => {
      // A scroll moves rows under a still pointer, and Glide shifts the drawn pixels, outline included.
      if (r.x !== region.current.x || r.y !== region.current.y) hover.current?.clear();
      region.current = r;
      p.onVisibleRows(r.y, r.y + r.height);
    },
    [p.onVisibleRows],
  );

  return (
    <div ref={root} data-testid="grid" style={{ width: p.width, height: p.height }} onMouseLeave={() => hover.current?.clear()}>
      <DataEditor
        ref={grid}
        width={p.width}
        height={p.height}
        columns={columns}
        rows={p.rowCount}
        rowHeight={rowHeight}
        headerHeight={p.headerHeight}
        // Glide's own scroll-to-the-active-cell fires from an effect after every selection change and
        // lands about twice too far (scrollTop 36,394 for row 779 in a 24 px grid). The
        // shell scrolls through scrollToCell and the key handler instead.
        scrollToActiveCell={false}
        freezeColumns={p.pinnedCount}
        getCellContent={getCellContent}
        drawCell={drawCellUncachedText} // keeps WebKit's shaped-text cache small 
        onVisibleRegionChanged={onVisible}
        gridSelection={glideSelection}
        onGridSelectionChange={(g) => {
          const sel = fromGlideSelection(g);
          p.onSelectionChange(sel);
          // A click on a partly visible row, or Tab onto an off-screen cell: bring the row fully into
          // view, as scrollToActiveCell would (it is off; see above). Nothing moves for a visible row.
          if (sel.focus) scrollRowIntoView(sel.focus.row);
        }}
        drawHeader={drawHeader}
        onHeaderClicked={(col, e) => {
          if (e.isEdge) return; // the edge drags a resize
          const spec = p.columns[col];
          const content = e.bounds.height - (p.filterRowHeight ?? 0);
          // A click on the funnel opens the column popup instead of sorting.
          if (p.onHeaderFilter && spec?.filter && e.localEventX >= e.bounds.width - FUNNEL_WIDTH && e.localEventY <= content) {
            p.onHeaderFilter(col, { x: e.bounds.x, y: e.bounds.y, width: e.bounds.width, height: content });
            return;
          }
          p.onHeaderClick(col, { shift: e.shiftKey });
        }}
        onHeaderMenuClick={(col, b) => p.onHeaderMenu(col, { x: b.x, y: b.y, width: b.width, height: b.height })}
        onHeaderContextMenu={(col, e) => {
          e.preventDefault();
          p.onHeaderMenu(col, { x: e.bounds.x, y: e.bounds.y, width: e.bounds.width, height: e.bounds.height });
        }}
        // Glide clamps a drag to 50..500 px by default. Best Fit runs to 800 and a layout can name any
        // width, so a drag on a wide column snapped it to 500 and one under 50 snapped up (tle-3mx).
        minColumnWidth={MIN_WIDTH}
        maxColumnWidth={MAX_DRAG_WIDTH}
        onColumnResize={(_c, size, idx) => p.onColumnResize(idx, size)}
        onColumnMoved={(from, to) => {
          if (!dragOut.current) p.onColumnMove(from, to);
        }}
        onKeyDown={(e) => {
          const to = p.onKey({ key: e.key, shift: e.shiftKey, meta: e.metaKey, ctrl: e.ctrlKey, alt: e.altKey });
          if (to === undefined) return;
          e.cancel();
          if (to) grid.current?.scrollTo(to.col, to.row);
        }}
        onCellClicked={(cell, e) => {
          // The x within the row, counted from the first data column: a spanned group row is one band.
          let before = 0;
          for (let c = 1; c < cell[0]; c++) before += p.columns[c]?.width ?? 0;
          p.onCellClick?.(cell[0], cell[1], e.localEventX + before);
        }}
        cellActivationBehavior="double-click"
        onCellActivated={(cell, e) => {
          if (e.inputType === "pointer") p.onCellActivated?.(cell[0], cell[1]);
        }}
        onCellContextMenu={(cell, e) => {
          e.preventDefault();
          p.onCellRightDown?.(cell[0], cell[1]);
        }}
        onItemHovered={(a) => {
          setHoverGroup(a.kind === "cell" && a.location[0] >= 1 && p.getCell(a.location[0], a.location[1]).kind === "group" ? a.location[1] : -1);
          const t = a.kind === "cell" ? p.tooltip(a.location[0], a.location[1]) : undefined;
          // The tooltip is the root's title attribute; set it on the element so a hover repaints nothing in React (P12).
          if (tip.current === t) return;
          tip.current = t;
          if (t === undefined) root.current?.removeAttribute("title");
          else root.current?.setAttribute("title", t);
        }}
        getRowThemeOverride={(row) => (row % 2 === 1 ? { bgCell: p.dark ? "#242427" : "#f7f8fa" } : undefined)} // G-12
        theme={theme}
        smoothScrollX
        smoothScrollY
        rowMarkers="none"
        rangeSelect="multi-rect"
        columnSelect="none"
        verticalBorder
      />
    </div>
  );
});
