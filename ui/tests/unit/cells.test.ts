import { describe, expect, it, afterEach } from "vitest";
import { MockBackend } from "../../src/backend/mock";
import { baseCell, decoratorIds, registerCellDecorator, renderCell, showLineBreaks, type CellContext } from "../../src/grid/cells";
import { LINE, TAG } from "../../src/grid/columns";
import { PageCache } from "../../src/grid/pageCache";

async function page() {
  const backend = new MockBackend();
  const s = await backend.openFile({ path: "mock:2000" });
  const r = await backend.setViewState({ fileId: s.fileId, view: { filter: null, sort: [], groups: [], find: null, taggedOnly: false } });
  const cache = new PageCache({ backend, fileId: s.fileId });
  cache.setColumns(["FileName", "FileSize", "IsDirectory", "InUse", "Created"]);
  cache.reset(r.generation, r.rowCount);
  await cache.ensure(0);
  return cache;
}
const ctx = (cache: PageCache, column: string, ty: CellContext["ty"], row: number): CellContext => {
  const h = cache.locate(row)!;
  return { column, ty, row, page: h.page, i: h.i };
};

describe("typed rendering", () => {
  it("Line is a right-aligned number and Tag is a checkbox (G-01, G-02)", async () => {
    const c = await page();
    expect(baseCell(ctx(c, LINE, "uInt64", 6))).toEqual({ kind: "text", text: "7", align: "right" });
    expect(baseCell(ctx(c, TAG, "bool", 49))).toEqual({ kind: "bool", value: true }); // line 50 is tagged
    expect(baseCell(ctx(c, TAG, "bool", 0))).toEqual({ kind: "bool", value: false });
  });
  it("numbers right-align, text and timestamps left-align", async () => {
    const c = await page();
    expect(baseCell(ctx(c, "FileSize", "uInt64", 0))).toMatchObject({ kind: "text", align: "right" });
    expect(baseCell(ctx(c, "FileName", "text", 0))).toMatchObject({ kind: "text", align: "left" });
    expect(baseCell(ctx(c, "Created", "ticks", 0))).toMatchObject({ kind: "text", align: "left" });
  });
  it("bool columns are checkboxes, blank is indeterminate", async () => {
    const c = await page();
    expect(baseCell(ctx(c, "IsDirectory", "bool", 10))).toEqual({ kind: "bool", value: true }); // line 11
    expect(baseCell(ctx(c, "IsDirectory", "bool", 0))).toEqual({ kind: "bool", value: false });
    expect(baseCell(ctx(c, "InUse", "bool", 4))).toEqual({ kind: "bool", value: null }); // line 5: blank
  });
  it("draws embedded line breaks as spaces in non-Zone columns (X6)", async () => {
    const c = await page();
    expect(showLineBreaks("a\r\nb\nc\rd")).toBe("a b c d");
    expect(baseCell(ctx(c, "FileName", "text", 96))).toMatchObject({ text: "multi line 97" });
  });
  it("is a loading cell until the page lands", () => {
    expect(baseCell({ column: "FileName", ty: "text", row: 0, page: null, i: 0 })).toEqual({ kind: "loading" });
  });
});

describe("cell-decorator chain", () => {
  const undo: (() => void)[] = [];
  afterEach(() => undo.splice(0).forEach((f) => f()));
  it("runs decorators in order and lets a new file add one without editing shared code", async () => {
    const c = await page();
    undo.push(registerCellDecorator("test.b", 20, (cell) => (cell.kind === "text" ? { ...cell, text: cell.text + "B" } : cell)));
    undo.push(registerCellDecorator("test.a", 10, (cell) => (cell.kind === "text" ? { ...cell, text: cell.text + "A", style: { background: "#fee" } } : cell)));
    expect(decoratorIds()).toEqual(["test.a", "test.b"]);
    const out = renderCell(ctx(c, LINE, "uInt64", 0));
    expect(out).toMatchObject({ text: "1AB", style: { background: "#fee" } });
  });
  it("skips the chain for a loading cell and unregisters", () => {
    const off = registerCellDecorator("test.x", 1, () => ({ kind: "text", text: "x", align: "left" }));
    expect(renderCell({ column: LINE, ty: "uInt64", row: 0, page: null, i: 0 })).toEqual({ kind: "loading" });
    off();
    expect(decoratorIds()).toEqual([]);
  });
});
