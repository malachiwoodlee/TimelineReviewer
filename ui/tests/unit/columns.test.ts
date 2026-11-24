import { describe, expect, it } from "vitest";
import { MOCK_COLUMNS } from "../../src/backend/mock";
import {
  LINE, TAG, bestFitWidth, hasLineTag, setFirstPinned, displayColumns, hiddenColumns, hideColumn, initColumns, moveColumn, pinColumn, pinnedCount,
  requestColumns, resetWidths, resizeColumn, showColumn, titleOf, unpinColumn,
} from "../../src/grid/columns";

const init = () => initColumns({ fileId: 1, fileType: "Mock", columns: MOCK_COLUMNS });

describe("column model", () => {
  void setFirstPinned;
  it("starts with Line then Tag, then the file's columns; schema-hidden columns are hidden (G-01)", () => {
    const s = init();
    expect(s.order.slice(0, 3)).toEqual([LINE, TAG, "EntryNumber"]);
    expect(hiddenColumns(s)).toEqual(["SecurityId"]); // Zone columns follow the layout like any other (X6)
    expect(requestColumns(s)).not.toContain(LINE);
    expect(requestColumns(s)).not.toContain("SecurityId");
  });
  it("Excel files get no Line or Tag column (D-4)", () => {
    const s = initColumns({ fileId: 2, fileType: "Excel", columns: MOCK_COLUMNS });
    expect(s.order[0]).toBe("EntryNumber");
    expect(displayColumns(s)).not.toContain(LINE);
    expect(displayColumns(s)).not.toContain(TAG);
    expect(hasLineTag("Excel")).toBe(false);
    expect(hasLineTag("Mock")).toBe(true);
  });
  it("hides a column and brings it back to its old place (G-06, G-07)", () => {
    let s = init();
    s = hideColumn(s, "FileName");
    expect(displayColumns(s)).not.toContain("FileName");
    expect(hiddenColumns(s)).toContain("FileName");
    s = showColumn(s, "FileName");
    expect(displayColumns(s).indexOf("FileName")).toBe(3);
  });
  it("resizes with a floor (G-08)", () => {
    const s = resizeColumn(resizeColumn(init(), "FileName", 333.4), "Score", 1);
    expect(s.widths.FileName).toBe(333);
    expect(s.widths.Score).toBe(24);
  });
  it("reorders by display index (G-08)", () => {
    const s = moveColumn(init(), 4, 2);
    expect(displayColumns(s).slice(0, 5)).toEqual([LINE, TAG, "Extension", "EntryNumber", "FileName"]);
  });
  it("pins columns: they display first and the grid freezes that many (G-11)", () => {
    let s = pinColumn(init(), "FileSize");
    expect(displayColumns(s)[0]).toBe("FileSize");
    expect(pinnedCount(s)).toBe(1);
    s = pinColumn(s, LINE);
    expect(displayColumns(s).slice(0, 2)).toEqual([LINE, "FileSize"]);
    s = unpinColumn(s, "FileSize");
    expect(pinnedCount(s)).toBe(1);
    expect(displayColumns(s)[0]).toBe(LINE);
  });
  it("dragging across the pin boundary pins and unpins", () => {
    let s = pinColumn(init(), LINE);
    s = moveColumn(s, 3, 0); // an unpinned column dropped into the pinned strip
    expect(pinnedCount(s)).toBe(2);
    s = moveColumn(s, 0, 4);
    expect(pinnedCount(s)).toBe(1);
  });
  it("Reset Widths restores defaults and caps at 250 (G-10)", () => {
    let s = resizeColumn(init(), "FileName", 600);
    s = resizeColumn(s, "Score", 40);
    s = resetWidths(s);
    expect(s.widths.FileName).toBeLessThanOrEqual(250);
    expect(s.widths.Score).toBe(110);
    expect(Math.max(...Object.values(s.widths))).toBeLessThanOrEqual(250);
  });
  it("Best Fit sizes to the title or the widest sampled text (G-09)", () => {
    const m = (t: string) => t.length * 7;
    expect(bestFitWidth("Name", ["a", "a much longer value here"], m)).toBe(24 * 7 + 24);
    expect(bestFitWidth("A very long column title", ["x"], m)).toBe(24 * 7 + 40);
    expect(bestFitWidth("T", ["y".repeat(500)], m)).toBe(800);
  });
});

describe("the engine's schema lists Line and Tag first", () => {
  it("they become the fixed Line and Tag fields once, not a second pair of columns", () => {
    const col = (name: string, ty: "uInt64" | "bool" | "text") => ({ name, ty, visible: true });
    const real = initColumns({ fileId: 1, fileType: "TLEFileEZTools.MFT", columns: [col("Line", "uInt64"), col("Tag", "bool"), col("K", "text"), col("V", "text")] });
    expect(displayColumns(real).map(titleOf)).toEqual(["Line", "Tag", "K", "V"]);
    const mock = initColumns({ fileId: 1, fileType: "TLEFileEZTools.MFT", columns: [col("K", "text"), col("V", "text")] });
    expect(displayColumns(mock).map(titleOf)).toEqual(["Line", "Tag", "K", "V"]);
    const excel = initColumns({ fileId: 1, fileType: "Excel", columns: [col("K", "text")] });
    expect(displayColumns(excel).map(titleOf)).toEqual(["K"]);
  });
});
