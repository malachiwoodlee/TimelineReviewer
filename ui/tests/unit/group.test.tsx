// M13 grouping: the group model, the view reducers, grouped columns, group and indented cells, the
// store's expand and collapse, and the group panel.
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Table, makeVector, vectorFromArray } from "apache-arrow";
import { afterEach, describe, expect, it, vi } from "vitest";
import { fieldOrder } from "../../src/details/paneModel";
import { MockBackend, encodeTallRows } from "../../src/backend/mock";
import type { FindResponse, FindRow } from "../../src/backend/tauri";
import { FindWindow } from "../../src/shell/find";
import { groupFindRows } from "../../src/shell/find/findResults";
import { FIND_DRAG_TYPE } from "../../src/shell/find/FindGroupPanel";
import type { Backend } from "../../src/backend/backend";
import { GROUP_INDENT, renderCell } from "../../src/grid/cells";
import { toGlideCell } from "../../src/grid/GlideGrid";
import {
  LINE, TAG, dataColumns, displayColumns, initColumns, moveColumn, pinnedCount, requestColumns, searchColumns, setGrouped,
} from "../../src/grid/columns";
import { PageData } from "../../src/grid/pageCache";
import { GroupHover, hoverDamage } from "../../src/grid/groupHover";
import { GROUP_STEP, drawCellUncachedText, fitText, hoverOutlineRect, resetFontAdvances } from "../../src/grid/textDraw";
import { PAGE_COLUMNS, type ViewState } from "../../src/ipc/types";
import { EMPTY_VIEW, reduceView } from "../../src/shell/extensions";
import { EMPTY_PANEL_TEXT, GroupPanel, chipLabel } from "../../src/shell/group/GroupPanel";
import { headerDrag } from "../../src/shell/group/dragChannel";
import { NO_SELECT_STYLE } from "../../src/shell/noSelect";
import {
  CHIP_HEIGHT, MAX_CHIP_WIDTH, PANEL_PAD, STEP_X, STEP_Y, addGroup, chipBoxes, connectorPath, dropIndex, groupDirection, moveGroup, panelHeight,
  removeGroup, toggledDirection, truncateToWidth, withDirection, withSummarySort,
} from "../../src/shell/group/groupModel";
import { chipMenuFor } from "../../src/shell/chipMenuItems";
import { viewOptions } from "../../src/shell/viewOptions";
import { openStore, tick, waitFor } from "./helpers";

afterEach(() => {
  cleanup();
  viewOptions.reset();
});

describe("group levels (R-01, R-02)", () => {
  it("add appends, moves an existing level, and inserts at an index", () => {
    expect(addGroup(["A", "B"], "C")).toEqual(["A", "B", "C"]);
    expect(addGroup(["A", "B", "C"], "A")).toEqual(["B", "C", "A"]);
    expect(addGroup(["A", "B"], "C", 0)).toEqual(["C", "A", "B"]);
    expect(addGroup(["A", "B"], "C", 99)).toEqual(["A", "B", "C"]);
  });
  it("moving swaps levels 4 and 5 (the capture)", () => {
    expect(moveGroup(["A", "B", "C", "D", "E"], "D", 4)).toEqual(["A", "B", "C", "E", "D"]);
  });
  it("UnGroup on A, B, or C of three levels closes the gap and keeps the order", () => {
    expect(removeGroup(["A", "B", "C"], "A")).toEqual(["B", "C"]);
    expect(removeGroup(["A", "B", "C"], "B")).toEqual(["A", "C"]);
    expect(removeGroup(["A", "B", "C"], "C")).toEqual(["A", "B"]);
  });
  it("a level's direction is its sort entry, ascending without one; edits keep the other sorts", () => {
    const sort = [{ field: "X", direction: "descending" as const }];
    expect(groupDirection(sort, "X")).toBe("descending");
    expect(groupDirection(sort, "Y")).toBe("ascending");
    expect(toggledDirection(sort, "Y")).toBe("descending");
    expect(withDirection(sort, "Y", "descending")).toEqual([...sort, { field: "Y", direction: "descending" }]);
    expect(withDirection(sort, "X", "ascending")).toEqual([{ field: "X", direction: "ascending" }]);
  });
  it("summary sorts are set, replaced, and dropped per field", () => {
    const a = withSummarySort(undefined, "A", "descending");
    expect(a).toEqual([{ field: "A", direction: "descending" }]);
    expect(withSummarySort(a, "A", "ascending")).toEqual([{ field: "A", direction: "ascending" }]);
    expect(withSummarySort(a, "A", null)).toEqual([]);
  });
});

describe("the staircase (R-01)", () => {
  it("each level sits one step down and right, and the panel grows one step per level", () => {
    const b = chipBoxes(3);
    expect(b[1]).toEqual({ x: b[0]!.x + STEP_X, y: b[0]!.y + STEP_Y });
    expect(b[2]).toEqual({ x: b[0]!.x + 2 * STEP_X, y: b[0]!.y + 2 * STEP_Y });
    expect(panelHeight(5) - panelHeight(4)).toBe(STEP_Y);
    expect(panelHeight(5)).toBe(PANEL_PAD * 2 + CHIP_HEIGHT + 4 * STEP_Y);
    expect(panelHeight(0)).toBe(panelHeight(1));
  });
  it("an elbow joins each chip to its parent: down from the parent, then right into the child", () => {
    const [p, c] = chipBoxes(2) as [{ x: number; y: number }, { x: number; y: number }];
    expect(connectorPath(1)).toBe(`M ${p.x + 10} ${p.y + CHIP_HEIGHT} V ${c.y + CHIP_HEIGHT / 2} H ${c.x}`);
  });
  it("a long name is cut with an ellipsis at the maximum chip width", () => {
    const m = (s: string) => s.length * 7;
    expect(truncateToWidth("Short", 100, m)).toBe("Short");
    const cut = truncateToWidth("AVeryLongColumnNameThatDoesNotFitAtAll", 100, m);
    expect(cut.endsWith("…")).toBe(true);
    expect(m(cut)).toBeLessThanOrEqual(100);
    expect(chipLabel("x".repeat(80), m).endsWith("…")).toBe(true);
    expect(m(chipLabel("x".repeat(80), m)) + 28).toBeLessThanOrEqual(MAX_CHIP_WIDTH + 1);
  });
  it("a drop takes the level after every chip whose center is above the pointer", () => {
    expect(dropIndex(0, 3)).toBe(0);
    expect(dropIndex(PANEL_PAD + STEP_Y + 1, 3)).toBe(1);
    expect(dropIndex(999, 3)).toBe(3);
  });
});

describe("view reducers", () => {
  const v = (p: Partial<ViewState> = {}): ViewState => ({ ...EMPTY_VIEW, ...p });
  it("group.add inserts at the drop index; group.move reorders; group.remove drops the level's summary sort", () => {
    let view = reduceView(v(), { type: "group.add", field: "A" });
    view = reduceView(view, { type: "group.add", field: "B" });
    view = reduceView(view, { type: "group.add", field: "C", index: 0 });
    expect(view.groups).toEqual(["C", "A", "B"]);
    view = reduceView(view, { type: "group.move", field: "C", index: 2 });
    expect(view.groups).toEqual(["A", "B", "C"]);
    view = reduceView(view, { type: "group.summarySort", field: "B", direction: "descending" });
    expect(view.groupSummarySort).toEqual([{ field: "B", direction: "descending" }]);
    view = reduceView(view, { type: "group.remove", field: "B" });
    expect(view.groups).toEqual(["A", "C"]);
    expect(view.groupSummarySort).toEqual([]);
  });
  it("a group level keeps its direction through a header click on another column, Sort Ascending, and Clear All Sorting", () => {
    const base = v({ groups: ["Host"], sort: [{ field: "Host", direction: "descending" }] });
    const hostDesc = { field: "Host", direction: "descending" };
    expect(reduceView(base, { type: "sort.toggle", field: "Value" }).sort).toEqual([hostDesc, { field: "Value", direction: "ascending" }]);
    expect(reduceView(base, { type: "sort.toggle", field: "Value", additive: true }).sort).toEqual([hostDesc, { field: "Value", direction: "ascending" }]);
    expect(reduceView(base, { type: "sort.set", field: "Value", direction: "descending" }).sort).toEqual([hostDesc, { field: "Value", direction: "descending" }]);
    expect(reduceView(reduceView(base, { type: "sort.toggle", field: "Value" }), { type: "sort.clear" }).sort).toEqual([hostDesc]);
    // The next click on the same column cycles only that column.
    const sorted = reduceView(base, { type: "sort.toggle", field: "Value" });
    expect(reduceView(sorted, { type: "sort.toggle", field: "Value" }).sort).toEqual([hostDesc, { field: "Value", direction: "descending" }]);
    expect(reduceView(reduceView(sorted, { type: "sort.toggle", field: "Value" }), { type: "sort.toggle", field: "Value" }).sort).toEqual([hostDesc]);
  });
  it("chip direction edits keep the other sort columns; Clear groups clears the summary sorts too", () => {
    const base = v({ groups: ["A"], sort: [{ field: "Z", direction: "ascending" }] });
    const flipped = reduceView(base, { type: "group.sortToggle", field: "A" });
    expect(flipped.sort).toEqual([{ field: "Z", direction: "ascending" }, { field: "A", direction: "descending" }]);
    expect(reduceView(flipped, { type: "group.sortSet", field: "A", direction: "ascending" }).sort[1]).toEqual({ field: "A", direction: "ascending" });
    const cleared = reduceView(reduceView(base, { type: "group.summarySort", field: "A", direction: "ascending" }), { type: "group.clear" });
    expect(cleared.groups).toEqual([]);
    expect(cleared.groupSummarySort).toEqual([]);
  });
});

describe("grouped columns leave the grid and return in place (R-01)", () => {
  const schema = {
    fileId: 1, fileType: "Mock",
    columns: ["A", "B", "C", "D"].map((name) => ({ name, ty: "text" as const, visible: true })),
  };
  it("a grouped column is not displayed, requested, or pinned, and comes back at its index on UnGroup", () => {
    const base = initColumns(schema);
    expect(displayColumns(base)).toEqual([LINE, TAG, "A", "B", "C", "D"]);
    const g = setGrouped(base, ["B", "D"]);
    expect(displayColumns(g)).toEqual([LINE, TAG, "A", "C"]);
    expect(requestColumns(g)).toEqual(["A", "C"]);
    expect(displayColumns(setGrouped(g, ["D"]))).toEqual([LINE, TAG, "A", "B", "C"]);
    expect(displayColumns(setGrouped(g, []))).toEqual(displayColumns(base));
  });
  it("search still covers the grouped columns", () => {
    expect(searchColumns(setGrouped(initColumns(schema), ["B"]))).toEqual(["A", "B", "C", "D"]);
  });
  it("a grouped column is still a data column: exports, the Filter Editor, and the Details pane list it in place", () => {
    const g = setGrouped(initColumns(schema), ["B", "D"]);
    expect(dataColumns(g)).toEqual([LINE, TAG, "A", "B", "C", "D"]);
    expect(fieldOrder(g)).toEqual([LINE, TAG, "A", "B", "C", "D"]);
    // A user-hidden column stays out of the data columns; a pin keeps its front place.
    const hidden = { ...g, hidden: ["C"], pinned: ["A"] };
    expect(dataColumns(hidden)).toEqual(["A", LINE, TAG, "B", "D"]);
    expect(fieldOrder(hidden)).toEqual(["A", LINE, TAG, "B", "D", "C"]);
  });
  it("moving a visible column keeps a grouped column in its slot of the order", () => {
    const g = setGrouped(initColumns(schema), ["B"]);
    // display: Line Tag A C D; move D (4) before A (2)
    const moved = moveColumn(g, 4, 2);
    expect(displayColumns(moved)).toEqual([LINE, TAG, "D", "A", "C"]);
    expect(displayColumns(setGrouped(moved, []))).toEqual([LINE, TAG, "D", "B", "A", "C"]);
    expect(pinnedCount(moved)).toBe(0);
  });
});

/** A page of rows: `kinds` 1 is a group row. */
function page(rows: { kind: number; depth: number; label?: string; expanded?: boolean; line?: number; name?: string }[]): PageData {
  const n = rows.length;
  const utf8 = (vals: string[]) => vectorFromArray(vals);
  const table = new Table({
    Name: utf8(rows.map((r) => r.name ?? "")),
    [PAGE_COLUMNS.line]: makeVector(Uint32Array.from(rows.map((r) => r.line ?? 0))),
    [PAGE_COLUMNS.tag]: makeVector(new Uint8Array(n)),
    [PAGE_COLUMNS.kind]: makeVector(Uint8Array.from(rows.map((r) => r.kind))),
    [PAGE_COLUMNS.depth]: makeVector(Uint8Array.from(rows.map((r) => r.depth))),
    [PAGE_COLUMNS.groupLabel]: utf8(rows.map((r) => r.label ?? "")),
    [PAGE_COLUMNS.expanded]: makeVector(Uint8Array.from(rows.map((r) => (r.expanded ? 1 : 0)))),
  });
  return new PageData(0, table);
}

describe("group rows and indented data rows (R-03)", () => {
  const p = page([
    { kind: 1, depth: 0, label: "Host: a  (Count: 2,535)", expanded: true },
    { kind: 1, depth: 1, label: "User: b  (Count: 7)" },
    { kind: 0, depth: 2, line: 5, name: "x" },
  ]);
  const ctx = (column: string, i: number, extra = {}) => ({ column, ty: "text" as const, row: i, page: p, i, ...extra });
  it("a group row is a group cell with its label, level, state, and focus; the decorators skip it", () => {
    expect(renderCell(ctx("Name", 0, { focused: true }))).toEqual({ kind: "group", label: "Host: a  (Count: 2,535)", level: 0, expanded: true, focused: true });
    expect(renderCell(ctx("Name", 1))).toMatchObject({ kind: "group", level: 1, expanded: false, focused: false });
  });
  it("data rows under groups indent the leftmost column by the total depth, one step per level; others do not", () => {
    expect(renderCell(ctx(LINE, 2, { first: true }))).toMatchObject({ kind: "text", text: "5", indent: 2 * GROUP_INDENT });
    expect(renderCell(ctx("Name", 2, { first: true }))).toMatchObject({ indent: 2 * GROUP_INDENT });
    expect((renderCell(ctx("Name", 2)) as { indent?: number }).indent).toBeUndefined();
  });
  it("an ungrouped row has no indent", () => {
    const flat = page([{ kind: 0, depth: 0, line: 1, name: "x" }]);
    const c = renderCell({ column: LINE, ty: "uInt64", row: 0, page: flat, i: 0, first: true });
    expect((c as { indent?: number }).indent).toBeUndefined();
  });
  it("the draw step and the cell indent are one chevron wide", () => {
    expect(GROUP_STEP).toBe(GROUP_INDENT);
  });
});

interface Call { s: string; x: number }
function fakeCtx() {
  const calls: Call[] = [];
  const ctx = {
    font: "16px Test", textAlign: "start", direction: "ltr", textBaseline: "alphabetic", fillStyle: "#000",
    save() {}, restore() {}, beginPath() {}, rect() {}, clip() {},
    measureText: (s: string) => ({ width: 10 * [...s].length, actualBoundingBoxAscent: 8, actualBoundingBoxDescent: 2 }),
    fillText(s: string, x: number) { calls.push({ s, x }); },
  };
  return { ctx: ctx as unknown as CanvasRenderingContext2D, calls };
}
const theme = { cellHorizontalPadding: 8, textDark: "#111" } as never;
const draw = (cell: object, rect = { x: 100, y: 0, width: 200, height: 24 }) => {
  resetFontAdvances();
  const f = fakeCtx();
  drawCellUncachedText({ cell, ctx: f.ctx, rect, theme, hoverAmount: 0 } as never, () => { throw new Error("Glide's drawing"); });
  // "›" and "…" are outside the per-character range, so they draw padded; the padding is blank.
  return f.calls.map((c) => c.s).join("").replace(/ /g, "");
};
const textCell = (displayData: string, extra = {}) => ({ kind: "text", data: displayData, displayData, allowOverlay: false, readonly: true, ...extra });

describe("drawing group rows and indented cells", () => {
  it("a group row draws its chevron and label, uncached, character by character", () => {
    const wide = { x: 100, y: 0, width: 400, height: 24 };
    expect(draw(textCell("Host: a  (Count: 3)", { group: { level: 0, expanded: false, focused: false } }), wide)).toBe("›Host:a(Count:3)");
    expect(draw(textCell("Host: a  (Count: 3)", { group: { level: 1, expanded: true, focused: false } }), wide)).toBe("˅Host:a(Count:3)");
    // Characters that start past the cell's right edge are not drawn.
    expect(draw(textCell("Host: a  (Count: 3)", { group: { level: 0, expanded: false, focused: false } }))).toBe("›Host:a(Count:3");
  });
  it("the hovered group row gets a thin blue outline inside the band; other group rows get none", () => {
    const outlines = (hovered?: boolean) => {
      resetFontAdvances();
      const f = fakeCtx();
      const strokes: number[][] = [];
      Object.assign(f.ctx, { strokeStyle: "#000", lineWidth: 0, strokeRect: (...a: number[]) => { strokes.push(a); } });
      const th = { cellHorizontalPadding: 8, textDark: "#111", accentColor: "#0a64ff" } as never;
      drawCellUncachedText(
        { cell: textCell("g", { group: { level: 0, expanded: false, focused: false, ...(hovered ? { hovered } : {}) } }), ctx: f.ctx, rect: { x: 10, y: 20, width: 300, height: 24 }, theme: th, hoverAmount: 0 } as never,
        () => {},
      );
      return { strokes, style: (f.ctx as unknown as { strokeStyle: string }).strokeStyle };
    };
    expect(outlines().strokes).toEqual([]);
    const h = outlines(true);
    expect(h.strokes).toEqual([[11.5, 21.5, 297, 21]]);
    expect(h.style).toBe("#000"); // the caller's stroke style is restored
  });
  it("the outline lies inside what a damage repaint wipes (one pixel in from the band's top and left)", () => {
    const rect = { x: 10, y: 20, width: 300, height: 24 };
    const o = hoverOutlineRect(rect);
    // A 1 px stroke centered on the path covers half a pixel each side of it.
    const [left, top, right, bottom] = [o.x - 0.5, o.y - 0.5, o.x + o.width + 0.5, o.y + o.height + 0.5];
    // Glide's damage clip: from x + 1 and y + 1, to the band's far edges.
    expect(left).toBeGreaterThanOrEqual(rect.x + 1);
    expect(top).toBeGreaterThanOrEqual(rect.y + 1);
    expect(right).toBeLessThanOrEqual(rect.x + rect.width);
    expect(bottom).toBeLessThanOrEqual(rect.y + rect.height);
  });
  it("exactly one group row is outlined as the pointer moves, and none after it leaves, scrolls, or data changes", () => {
    const repaints: string[][] = [];
    const hover = new GroupHover((cells) => repaints.push(cells.map((c) => `${c.cell[0]},${c.cell[1]}`)));
    hover.lastCol = 3;
    hover.set(4);
    expect(hover.row).toBe(4);
    expect(repaints).toEqual([["1,4", "2,4", "3,4"]]);
    hover.set(4); // the same row again repaints nothing
    expect(repaints.length).toBe(1);
    hover.set(5); // the row it leaves and the row it takes, nothing else
    expect(hover.row).toBe(5);
    expect(repaints[1]).toEqual(["1,4", "2,4", "3,4", "1,5", "2,5", "3,5"]);
    hover.set(-1); // onto a data row or off the grid
    expect(hover.row).toBe(-1);
    expect(repaints[2]).toEqual(["1,5", "2,5", "3,5"]);
    hover.clear(); // already clear: no repaint
    expect(repaints.length).toBe(3);
    hover.set(7);
    hover.clear(); // mouse leave, scroll, or new data
    expect(hover.row).toBe(-1);
    expect(repaints[4]).toEqual(["1,7", "2,7", "3,7"]);
  });
  it("hoverDamage lists every data column of both rows, so each pinned band is repainted", () => {
    expect(hoverDamage(-1, -1, 4)).toEqual([]);
    const cols = (d: { cell: [number, number] }[]) => d.map((c) => c.cell);
    expect(cols(hoverDamage(2, 3, 2))).toEqual([[1, 2], [2, 2], [1, 3], [2, 3]]);
    expect(cols(hoverDamage(2, 2, 2))).toEqual([[1, 2], [2, 2]]);
  });
  it("toGlideCell marks a group cell hovered only when asked", () => {
    const model = { kind: "group", label: "g", level: 0, expanded: false, focused: false } as const;
    expect((toGlideCell(model, 3, false) as unknown as { group: { hovered?: boolean } }).group.hovered).toBeUndefined();
    expect((toGlideCell(model, 3, false, true) as unknown as { group: { hovered?: boolean } }).group.hovered).toBe(true);
  });
  it("with pinned columns the band is two spans and only the frozen one carries the label", () => {
    const model = { kind: "group", label: "g", level: 0, expanded: false, focused: false } as const;
    type Out = { span?: [number, number]; group: { labelless?: boolean } };
    // Glide columns 0 to 5: the indicator and one pinned column are frozen (frozen = 2).
    const frozen = toGlideCell(model, 5, false, false, { col: 1, frozen: 2 }) as unknown as Out;
    const scrolling = toGlideCell(model, 5, false, false, { col: 4, frozen: 2 }) as unknown as Out;
    expect(frozen.span).toEqual([1, 1]);
    expect(frozen.group.labelless).toBeUndefined();
    expect(scrolling.span).toEqual([2, 5]);
    expect(scrolling.group.labelless).toBe(true);
    // Nothing pinned (only the indicator frozen), or every column pinned: one span over the row.
    expect((toGlideCell(model, 5, false, false, { col: 3, frozen: 1 }) as unknown as Out).span).toEqual([1, 5]);
    expect((toGlideCell(model, 3, false, false, { col: 2, frozen: 4 }) as unknown as Out).span).toEqual([1, 3]);
  });
  it("the scrolling part of a split band draws no chevron or label", () => {
    expect(draw(textCell("Host: a", { group: { level: 0, expanded: false, focused: false, labelless: true } }))).toBe("");
    expect(draw(textCell("Host: a", { group: { level: 0, expanded: false, focused: false } }))).toBe("›Host:a");
  });
  it("each level moves the chevron right by one step", () => {
    const at = (level: number) => {
      resetFontAdvances();
      const f = fakeCtx();
      drawCellUncachedText({ cell: textCell("x", { group: { level, expanded: false, focused: false } }), ctx: f.ctx, rect: { x: 0, y: 0, width: 300, height: 24 }, theme, hoverAmount: 0 } as never, () => {});
      return f.calls[0]!.x;
    };
    expect(at(1) - at(0)).toBe(GROUP_STEP);
    expect(at(2) - at(1)).toBe(GROUP_STEP);
  });
  it("an indented cell keeps its text when it fits and shows an ellipsis when the group depth leaves no room", () => {
    expect(draw(textCell("12"), { x: 0, y: 0, width: 80, height: 24 })).toBe("12");
    expect(draw(textCell("1234", { indent: 3 * GROUP_INDENT, contentAlign: "right" }), { x: 0, y: 0, width: 80, height: 24 })).toBe("…");
    expect(draw(textCell("1", { indent: 3 * GROUP_INDENT, contentAlign: "right" }), { x: 0, y: 0, width: 120, height: 24 })).toBe("1");
  });
  it("fitText cuts to the width", () => {
    resetFontAdvances();
    const f = fakeCtx();
    expect(fitText(f.ctx, "abcdef", 100)).toBe("abcdef");
    expect(fitText(f.ctx, "abcdefghijkl", 60)).toBe("abcde…");
    expect(fitText(f.ctx, "abc", 5)).toBe("…");
  });
});

/** A mock whose expand and collapse change the row count, as the engine's do. */
class GroupBackend extends MockBackend implements Backend {
  expandLog: { row?: number; expanded: boolean; generation: number }[] = [];
  private generation = 1000;
  // The mock only knows its own generations; the expanded views carry the engine's.
  override fetchTallRows = async (req: { columns: string[] }) => encodeTallRows(req.columns.map(() => ({ rows: [], lines: [] })));
  async setGroupExpandedAt(req: { fileId: number; generation: number; row: number; expanded: boolean }) {
    this.expandLog.push({ row: req.row, expanded: req.expanded, generation: req.generation });
    return { generation: ++this.generation, rowCount: req.expanded ? 12 : 3, groupCount: 3 };
  }
  async setAllGroupsExpanded(req: { fileId: number; generation: number; expanded: boolean }) {
    this.expandLog.push({ expanded: req.expanded, generation: req.generation });
    return { generation: ++this.generation, rowCount: req.expanded ? 30 : 3, groupCount: 3 };
  }
}

describe("the store: grouping and expansion", () => {
  async function open() {
    const { store, id, backend } = await openStore(100);
    void backend;
    return { store, id };
  }
  it("grouping a column removes it from the grid's columns and from the page request; UnGroup restores both", async () => {
    const { store, id } = await open();
    const api = store.tab(id);
    expect(displayColumns(api.state.columns)).toContain("FileName");
    await api.dispatchView({ type: "group.add", field: "FileName" });
    expect(api.state.columns.grouped).toEqual(["FileName"]);
    expect(displayColumns(api.state.columns)).not.toContain("FileName");
    expect(requestColumns(api.state.columns)).not.toContain("FileName");
    await api.dispatchView({ type: "group.remove", field: "FileName" });
    expect(displayColumns(api.state.columns)).toContain("FileName");
  });
  it("an expand takes the engine's new generation and row count, and a collapse all does too", async () => {
    const backend = new GroupBackend();
    const { AppStore, setMeasure } = await import("../../src/shell/store");
    setMeasure((t) => t.length * 7);
    const store = new AppStore(backend);
    const id = await store.openFile("mock:100");
    const api = store.tab(id);
    await api.dispatchView({ type: "group.add", field: "FileName" });
    const g0 = api.state.generation;
    await api.setGroupExpandedAt(1, true);
    expect(backend.expandLog.at(-1)).toEqual({ row: 1, expanded: true, generation: g0 });
    expect(api.state.rowCount).toBe(12);
    expect(api.state.generation).toBeGreaterThan(g0);
    await api.setAllGroupsExpanded(false);
    expect(backend.expandLog.at(-1)).toMatchObject({ expanded: false, generation: api.state.generation - 1 });
    expect(api.state.rowCount).toBe(3);
  });
  it("without engine support an expand does nothing", async () => {
    const { store, id } = await open();
    const api = store.tab(id);
    const before = api.state.generation;
    await api.setGroupExpandedAt(0, true);
    await api.setAllGroupsExpanded(true);
    expect(api.state.generation).toBe(before);
  });
});

describe("the group panel", () => {
  async function panel() {
    const { store, id } = await openStore(100);
    const api = store.tab(id);
    const ui = render(<GroupPanel tab={api} state={api.state} />);
    return { store, id, api, ui };
  }
  it("shows the empty-panel text with no groups", async () => {
    await panel();
    expect(screen.getByTestId("group-panel-empty").textContent).toBe(EMPTY_PANEL_TEXT);
    expect(EMPTY_PANEL_TEXT).toBe("Drag a column header here to group by that column");
  });
  it("hides with Hide Group By Box and comes back with Show Group By Box", async () => {
    await panel();
    viewOptions.toggleGroupBox();
    await tick(5);
    expect(screen.queryByTestId("group-panel")).toBeNull();
    viewOptions.toggleGroupBox();
    await tick(5);
    expect(screen.queryByTestId("group-panel")).not.toBeNull();
  });
  async function grouped(fields: string[]) {
    const { store, id } = await openStore(100);
    const api = store.tab(id);
    for (const f of fields) await api.dispatchView({ type: "group.add", field: f });
    const view = () => ({ tab: api, state: api.state });
    const ui = render(<GroupPanel {...view()} />);
    return { api, ui, rerender: () => ui.rerender(<GroupPanel {...view()} />) };
  }
  it("draws a chip per level with its direction arrow, in a staircase", async () => {
    const { api } = await grouped(["FileName", "FileSize"]);
    const a = screen.getByTestId("group-chip-FileName");
    const b = screen.getByTestId("group-chip-FileSize");
    expect(a.textContent).toBe("FileName▲");
    expect(Number.parseInt(b.style.left)).toBe(Number.parseInt(a.style.left) + STEP_X);
    expect(Number.parseInt(b.style.top)).toBe(Number.parseInt(a.style.top) + STEP_Y);
    expect(screen.getByTestId("group-panel").style.height).toBe(`${panelHeight(2)}px`);
    void api;
  });
  it("a click on a chip flips the level's direction", async () => {
    const { api, rerender } = await grouped(["FileName"]);
    const chip = screen.getByTestId("group-chip-FileName");
    fireEvent.pointerDown(chip, { button: 0, clientX: 5, clientY: 5 });
    fireEvent.pointerUp(window, { clientX: 5, clientY: 5 });
    await waitFor(() => api.state.view.sort.length === 1);
    expect(api.state.view.sort[0]).toEqual({ field: "FileName", direction: "descending" });
    rerender();
    expect(screen.getByTestId("group-chip-FileName").textContent).toBe("FileName▼");
  });
  it("a right-click opens the chip menu in the captured order, with the Sort by Summary submenu", async () => {
    const { api } = await grouped(["FileName"]);
    fireEvent.contextMenu(screen.getByTestId("group-chip-FileName"), { clientX: 10, clientY: 10 });
    const menu = screen.getByTestId("header-menu");
    const labels = [...menu.querySelectorAll("[role=menuitem]")].map((e) => e.textContent);
    const ctx = { column: "FileName", tab: api };
    expect(labels).toEqual(chipMenuFor(ctx).map((i) => i.label(ctx)));
    expect(labels.slice(0, 5)).toEqual(["Full Expand", "Full Collapse", "Sort Ascending", "Sort Descending", "Sort by Summary"]);
    fireEvent.click(screen.getByTestId("menu-chip.sort.summary"));
    expect(screen.getByTestId("submenu-chip.sort.summary")).toBeTruthy();
  });
  it("a submenu that would leave the window opens to the left, and one past the bottom moves up", async () => {
    const proto = HTMLElement.prototype;
    const real = proto.getBoundingClientRect;
    proto.getBoundingClientRect = function (this: HTMLElement) {
      const sub = this.getAttribute("data-testid")?.startsWith("submenu-");
      const r = sub ? { left: 1000, top: 700, right: window.innerWidth + 30, bottom: window.innerHeight + 20, width: 190, height: 100 } : { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 };
      return { ...r, x: r.left, y: r.top, toJSON() {} } as DOMRect;
    };
    try {
      const { api } = await grouped(["FileName"]);
      void api;
      fireEvent.contextMenu(screen.getByTestId("group-chip-FileName"), { clientX: 10, clientY: 10 });
      fireEvent.click(screen.getByTestId("menu-chip.sort.summary"));
      const sub = screen.getByTestId("submenu-chip.sort.summary");
      expect(sub.style.right).toBe("100%");
      expect(sub.style.left).toBe("");
      expect(sub.style.top).toBe("-24px"); // -4 less the 20 px past the bottom edge
    } finally {
      proto.getBoundingClientRect = real;
    }
  });
  it("UnGroup on the chip menu removes the level", async () => {
    const { api } = await grouped(["FileName", "FileSize"]);
    fireEvent.contextMenu(screen.getByTestId("group-chip-FileName"), { clientX: 10, clientY: 10 });
    fireEvent.click(screen.getByTestId("menu-chip.ungroup"));
    await waitFor(() => api.state.view.groups.length === 1);
    expect(api.state.view.groups).toEqual(["FileSize"]);
  });
  it("a header dropped on the panel groups its column at the drop position", async () => {
    const { api } = await grouped(["FileName"]);
    const el = screen.getByTestId("group-panel");
    el.getBoundingClientRect = () => ({ left: 0, top: 100, right: 500, bottom: 140, width: 500, height: 40, x: 0, y: 100, toJSON() {} }) as DOMRect;
    headerDrag.emit({ tabId: api.id, field: "FileSize", clientX: 50, clientY: 102, phase: "move" });
    await tick(5);
    expect(screen.getByTestId("group-drop-line")).toBeTruthy();
    headerDrag.emit({ tabId: api.id, field: "FileSize", clientX: 50, clientY: 102, phase: "drop" });
    await waitFor(() => api.state.view.groups.length === 2);
    expect(api.state.view.groups).toEqual(["FileSize", "FileName"]);
  });
  it("a header dropped away from the panel does nothing", async () => {
    const { api } = await grouped([]);
    const el = screen.getByTestId("group-panel");
    el.getBoundingClientRect = () => ({ left: 0, top: 100, right: 500, bottom: 140, width: 500, height: 40, x: 0, y: 100, toJSON() {} }) as DOMRect;
    headerDrag.emit({ tabId: api.id, field: "FileSize", clientX: 50, clientY: 400, phase: "drop" });
    await tick(20);
    expect(api.state.view.groups).toEqual([]);
  });
  it("a chip dragged out of the panel ungroups; dragged to another step it reorders", async () => {
    const { api } = await grouped(["FileName", "FileSize", "Created"]);
    const el = screen.getByTestId("group-panel");
    el.getBoundingClientRect = () => ({ left: 0, top: 100, right: 500, bottom: 200, width: 500, height: 100, x: 0, y: 100, toJSON() {} }) as DOMRect;
    const drag = (field: string, to: { x: number; y: number }) => {
      fireEvent.pointerDown(screen.getByTestId(`group-chip-${field}`), { button: 0, clientX: 150, clientY: 110 });
      fireEvent.pointerMove(window, { clientX: to.x, clientY: to.y });
      fireEvent.pointerUp(window, { clientX: to.x, clientY: to.y });
    };
    drag("FileName", { x: 50, y: 100 + panelHeight(3) - 4 }); // below the last step: the last level
    await waitFor(() => api.state.view.groups[2] === "FileName");
    expect(api.state.view.groups).toEqual(["FileSize", "Created", "FileName"]);
    drag("Created", { x: 900, y: 900 }); // outside
    await waitFor(() => api.state.view.groups.length === 2);
    expect(api.state.view.groups).toEqual(["FileSize", "FileName"]);
  });
  it("a chip press prevents default and clears the selection at drag start and end, and a click still toggles the sort", async () => {
    const { api } = await grouped(["FileName"]);
    const remove = vi.spyOn(window.getSelection()!, "removeAllRanges");
    const chip = screen.getByTestId("group-chip-FileName");
    expect(fireEvent.pointerDown(chip, { button: 0, clientX: 150, clientY: 110 })).toBe(false); // false: default prevented
    expect(remove).toHaveBeenCalledTimes(1);
    expect(fireEvent.mouseDown(chip)).toBe(false);
    fireEvent.pointerUp(window, { clientX: 150, clientY: 110 });
    expect(remove).toHaveBeenCalledTimes(2);
    await waitFor(() => api.state.view.sort.some((s) => s.field === "FileName" && s.direction === "descending"));
    remove.mockRestore();
  });
  it("the chips and the panel set both user-select spellings", async () => {
    await grouped(["FileName"]);
    const panel = screen.getByTestId("group-panel");
    // jsdom's CSSOM drops the prefixed property from inline styles, so the prefixed spelling is checked on the
    // shared style object the panel spreads in, and the unprefixed one on the rendered element.
    expect(NO_SELECT_STYLE).toEqual({ WebkitUserSelect: "none", userSelect: "none" });
    expect(panel.style.getPropertyValue("user-select")).toBe("none");
    const css = panel.querySelector("style")!.textContent!;
    expect(css).toMatch(/\.group-chip\{[^}]*-webkit-user-select:none/);
    expect(css).toMatch(/\.group-chip\{[^}]*[;{]user-select:none/);
  });
});

// ---- Find across files: the results grid's group panel ----

describe("Find window grouping (S-07)", () => {
  const rows: FindRow[] = [
    { fileId: 1, fileName: "b.csv", fullFileName: "/x/b.csv", term: "edge", hits: 1 },
    { fileId: 2, fileName: "a.csv", fullFileName: "/x/a.csv", term: "chrome", hits: 3 },
    { fileId: 3, fileName: "a.csv", fullFileName: "/y/a.csv", term: "edge", hits: 2 },
    { fileId: 4, fileName: "A.csv", fullFileName: "/z/A.csv", term: "edge", hits: 2 },
  ];
  it("groups start closed, lowercase before uppercase, with the Count label", () => {
    const g = groupFindRows(rows, ["fileName"], new Set());
    expect(g.entries.map((e) => (e.kind === "group" ? e.label : "row"))).toEqual([
      "File Name: a.csv  (Count: 2)", "File Name: A.csv  (Count: 1)", "File Name: b.csv  (Count: 1)",
    ]);
  });
  it("an open group lists its rows, and nested groups indent one level under their parent", () => {
    const first = groupFindRows(rows, ["fileName", "term"], new Set()).entries[0]!;
    expect(first.kind === "group" && first.key).toBe("/fileName=a.csv");
    const open = new Set(["/fileName=a.csv", "/fileName=a.csv/term=edge"]);
    const g = groupFindRows(rows, ["fileName", "term"], open);
    expect(g.entries.slice(0, 4).map((e) => (e.kind === "group" ? `${e.level}:${e.label}` : `row@${e.index}/${e.depth}`))).toEqual([
      "0:File Name: a.csv  (Count: 2)", "1:Term: chrome  (Count: 1)", "1:Term: edge  (Count: 1)", "row@1/2",
    ]);
    // `index` is the row's place in the returned rows, which the window opens by.
    expect(g.rows[1]!.term).toBe("edge");
  });
  it("Hits groups by number", () => {
    const g = groupFindRows(rows, ["hits"], new Set());
    expect(g.entries.map((e) => (e.kind === "group" ? e.label : ""))).toEqual(["Hits: 1  (Count: 1)", "Hits: 2  (Count: 2)", "Hits: 3  (Count: 1)"]);
  });
  const response: FindResponse = { rows, notSearched: [], stopped: [], seconds: 0.1 };
  async function mount() {
    const api = { findAcrossFiles: async () => response, openFindResult: async () => {} };
    render(<FindWindow api={api} />);
    fireEvent.change(screen.getByTestId("find-terms"), { target: { value: "edge" } });
    fireEvent.click(screen.getByTestId("find-run"));
    await waitFor(() => screen.queryAllByTestId("find-result-row").length === 4);
  }
  const dt = (id: string) => ({ types: [FIND_DRAG_TYPE], getData: () => id, setData() {}, effectAllowed: "", dropEffect: "move" });
  it("Find chips and header cells clear the selection on dragstart and dragend without cancelling the native drag", async () => {
    await mount();
    fireEvent.drop(screen.getByTestId("find-group-panel"), { dataTransfer: dt("fileName"), clientY: 5 });
    await waitFor(() => screen.queryByTestId("find-group-chip-fileName") !== null);
    const remove = vi.spyOn(window.getSelection()!, "removeAllRanges");
    const chip = screen.getByTestId("find-group-chip-fileName");
    // fireEvent returns false when preventDefault was called: the drag must stay alive.
    expect(fireEvent.dragStart(chip, { dataTransfer: dt("fileName") })).toBe(true);
    expect(remove).toHaveBeenCalledTimes(1);
    fireEvent.dragEnd(chip, { dataTransfer: { dropEffect: "move" } });
    expect(remove).toHaveBeenCalledTimes(2);
    const th = screen.getByTestId("find-col-term");
    expect(fireEvent.dragStart(th, { dataTransfer: dt("term") })).toBe(true);
    fireEvent.dragEnd(th, { dataTransfer: { dropEffect: "move" } });
    expect(remove).toHaveBeenCalledTimes(4);
    expect(chip.style.getPropertyValue("user-select")).toBe("none");
    expect(screen.getByTestId("find-group-panel").style.getPropertyValue("user-select")).toBe("none");
    expect(th.style.getPropertyValue("user-select")).toBe("none");
    remove.mockRestore();
  });
  it("dropping a header on the panel groups by that column and takes it out of the table", async () => {
    await mount();
    expect(screen.getByTestId("find-group-empty").textContent).toBe(EMPTY_PANEL_TEXT);
    fireEvent.drop(screen.getByTestId("find-group-panel"), { dataTransfer: dt("fileName"), clientY: 5 });
    await waitFor(() => screen.queryAllByTestId("find-group-row").length === 3);
    expect([...screen.getByTestId("find-results").querySelectorAll("thead tr:first-child th")].map((c) => c.textContent)).toEqual(["Term", "Hits"]);
    expect(screen.queryAllByTestId("find-result-row")).toHaveLength(0);
    fireEvent.click(screen.getAllByTestId("find-group-row")[0]!);
    await waitFor(() => screen.queryAllByTestId("find-result-row").length === 2);
    expect(screen.getAllByTestId("find-group-row")[0]!.textContent).toBe("˅File Name: a.csv  (Count: 2)");
    // A double click on a grouped result opens that file.
    expect(screen.getByTestId("find-group-chip-fileName").textContent).toBe("File Name");
  });
  it("a chip released over nothing leaves the panel", async () => {
    await mount();
    fireEvent.drop(screen.getByTestId("find-group-panel"), { dataTransfer: dt("term"), clientY: 5 });
    await waitFor(() => screen.queryByTestId("find-group-chip-term") !== null);
    fireEvent.dragEnd(screen.getByTestId("find-group-chip-term"), { dataTransfer: { dropEffect: "none" } });
    await waitFor(() => screen.queryByTestId("find-group-chip-term") === null);
    expect(screen.queryAllByTestId("find-result-row")).toHaveLength(4);
  });
});
