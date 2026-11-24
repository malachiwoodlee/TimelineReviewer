import { describe, expect, it } from "vitest";
import { cellCount, click, EMPTY_SELECTION, navigate, selectCell, selectColumnValues, type GridDims, type KeyInfo } from "../../src/grid/selection";

const dims: GridDims = { cols: 10, rows: 1000, pageRows: 30 };
const key = (k: string, o: Partial<KeyInfo> = {}): KeyInfo => ({ key: k, shift: false, meta: false, ctrl: false, alt: false, ...o });

describe("range-based selection (G-14)", () => {
  it("click selects one cell; shift-click extends from the focus; meta-click adds a range", () => {
    let s = click(EMPTY_SELECTION, { col: 2, row: 5 }, { shift: false, meta: false });
    expect(s.ranges).toEqual([{ col: 2, row: 5, width: 1, height: 1 }]);
    s = click(s, { col: 4, row: 9 }, { shift: true, meta: false });
    expect(s.ranges).toEqual([{ col: 2, row: 5, width: 3, height: 5 }]);
    expect(s.focus).toEqual({ col: 2, row: 5 });
    s = click(s, { col: 8, row: 0 }, { shift: false, meta: true });
    expect(s.ranges).toHaveLength(2);
    expect(cellCount(s)).toBe(15 + 1);
  });
  it("selecting a whole 25M-row column is one rectangle", () => {
    const s = selectColumnValues(selectCell({ col: 3, row: 7 }), { cols: 10, rows: 25_000_000, pageRows: 30 });
    expect(s.ranges).toEqual([{ col: 3, row: 0, width: 1, height: 25_000_000 }]);
    expect(cellCount(s)).toBe(25_000_000);
  });
});

describe("grid keyboard navigation (G-15, SPEC 3.11)", () => {
  const at = (col: number, row: number) => selectCell({ col, row });
  it("arrows move one cell and clamp at the edges", () => {
    expect(navigate(at(2, 5), key("ArrowDown"), dims).selection.focus).toEqual({ col: 2, row: 6 });
    expect(navigate(at(0, 0), key("ArrowUp"), dims).selection.focus).toEqual({ col: 0, row: 0 });
    expect(navigate(at(9, 0), key("ArrowRight"), dims).selection.focus).toEqual({ col: 9, row: 0 });
  });
  it("⌘← / Home go to the first column, ⌘→ / End the last (macOS map)", () => {
    expect(navigate(at(5, 40), key("ArrowLeft", { meta: true }), dims).selection.focus).toEqual({ col: 0, row: 40 });
    expect(navigate(at(5, 40), key("Home"), dims).selection.focus).toEqual({ col: 0, row: 40 });
    expect(navigate(at(5, 40), key("ArrowRight", { meta: true }), dims).selection.focus).toEqual({ col: 9, row: 40 });
    expect(navigate(at(5, 40), key("End"), dims).selection.focus).toEqual({ col: 9, row: 40 });
  });
  it("⌘↑ / ⌘↓ go to the first and last row and ask the grid to scroll there", () => {
    const up = navigate(at(5, 40), key("ArrowUp", { meta: true }), dims);
    expect(up.selection.focus).toEqual({ col: 5, row: 0 });
    expect(up.scrollTo).toEqual({ col: 5, row: 0 });
    expect(navigate(at(5, 40), key("ArrowDown", { meta: true }), dims).selection.focus).toEqual({ col: 5, row: 999 });
  });
  it("Page keys move a screenful", () => {
    expect(navigate(at(1, 100), key("PageDown"), dims).selection.focus).toEqual({ col: 1, row: 130 });
    expect(navigate(at(1, 10), key("PageUp"), dims).selection.focus).toEqual({ col: 1, row: 0 });
  });
  it("⇧ arrows grow the range from the anchor, repeatedly", () => {
    let s = at(2, 2);
    s = navigate(s, key("ArrowDown", { shift: true }), dims).selection;
    s = navigate(s, key("ArrowDown", { shift: true }), dims).selection;
    s = navigate(s, key("ArrowRight", { shift: true }), dims).selection;
    expect(s.ranges).toEqual([{ col: 2, row: 2, width: 2, height: 3 }]);
    expect(s.focus).toEqual({ col: 2, row: 2 });
    s = navigate(s, key("ArrowUp", { shift: true, meta: true }), dims).selection;
    expect(s.ranges).toEqual([{ col: 2, row: 0, width: 2, height: 3 }]);
  });
  it("⇧⌘A selects every value in the focused column", () => {
    const r = navigate(at(4, 7), key("a", { shift: true, meta: true }), dims);
    expect(r.selection.ranges).toEqual([{ col: 4, row: 0, width: 1, height: 1000 }]);
    expect(r.handled).toBe(true);
  });
  it("ignores other keys", () => {
    expect(navigate(at(1, 1), key("x"), dims).handled).toBe(false);
    expect(navigate(at(1, 1), key("ArrowDown"), { cols: 0, rows: 0, pageRows: 1 }).handled).toBe(false);
  });
});
