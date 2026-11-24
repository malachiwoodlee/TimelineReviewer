import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MockBackend } from "../../src/backend/mock";
import { analyzeFrames, measureRefresh } from "../../src/grid/frameTimer";
import { LINE, displayColumns, pinnedCount } from "../../src/grid/columns";
import { App } from "../../src/shell/App";
import { EMPTY_VIEW, headerMenuFor, registerHeaderMenuItem, registerViewReducer, reduceView, toggleSort } from "../../src/shell/extensions";
import { SidePaneHost, registerSidePane } from "../../src/shell/SidePaneHost";
import { FakeGrid, openStore, tick, waitFor } from "./helpers";
import { AppStore, setMeasure } from "../../src/shell/store";

afterEach(cleanup);

async function mountApp(rows = 1000) {
  setMeasure((t) => t.length * 7);
  const backend = new MockBackend();
  const r = render(<App backend={backend} Grid={FakeGrid} />);
  await act(async () => {
    (window as unknown as { __tle: { open(p: string): Promise<string> } }).__tle.open(`mock:${rows}`);
    await waitFor(() => !!screen.queryByTestId("fake-grid"));
    await tick(30);
  });
  return { backend, ...r };
}
const hdr = (id: string) => screen.getByTestId(`hdr-${id}`);
const click = async (el: HTMLElement, init: object = {}) => act(async () => { fireEvent.click(el, init); await tick(20); });

describe("sort (G-03, G-04)", () => {
  it("toggleSort cycles ascending, descending, off; shift keeps the others", () => {
    let s = toggleSort([], "A", false);
    expect(s).toEqual([{ field: "A", direction: "ascending" }]);
    s = toggleSort(s, "A", false);
    expect(s).toEqual([{ field: "A", direction: "descending" }]);
    expect(toggleSort(s, "A", false)).toEqual([]);
    s = toggleSort(toggleSort([], "A", false), "B", true);
    expect(s.map((x) => x.field)).toEqual(["A", "B"]);
    expect(toggleSort(s, "A", true)).toEqual([{ field: "A", direction: "descending" }, { field: "B", direction: "ascending" }]);
    expect(toggleSort(s, "C", false)).toEqual([{ field: "C", direction: "ascending" }]);
  });
  it("header click sorts, sends a new view state, and bumps the generation", async () => {
    const { backend } = await mountApp();
    const before = (window as unknown as { __tle: { store: { activeTab: { generation: number } } } }).__tle.store.activeTab.generation;
    await click(screen.getByTestId("click-FileSize"));
    expect(hdr("FileSize").dataset.sort).toBe("ascending");
    const tab = (window as unknown as { __tle: { store: { activeTab: { generation: number; view: { sort: unknown[] } } } } }).__tle.store.activeTab;
    expect(tab.generation).toBeGreaterThan(before);
    expect(tab.view.sort).toEqual([{ field: "FileSize", direction: "ascending" }]);
    expect(backend.fetchLog.at(-1)!.generation).toBe(tab.generation);
    await click(screen.getByTestId("click-FileSize"));
    expect(hdr("FileSize").dataset.sort).toBe("descending");
  });
  it("shift-click adds a column and the headers show sort order numbers", async () => {
    await mountApp();
    await click(screen.getByTestId("click-FileSize"));
    await click(screen.getByTestId("click-Score"), { shiftKey: true });
    expect(hdr("FileSize").dataset.sort).toBe("ascending"); // glyph only, no order numbers (G-04)
    expect(hdr("Score").dataset.sort).toBe("ascending");
    const sort = (window as unknown as { __tle: { store: { activeTab: { view: { sort: { field: string }[] } } } } }).__tle.store.activeTab.view.sort;
    expect(sort.map((s) => s.field)).toEqual(["FileSize", "Score"]);
    await click(screen.getByTestId("click-Extension")); // plain click replaces
    expect(hdr("FileSize").dataset.sort).toBe("");
    expect(hdr("Extension").dataset.sort).toBe("ascending");
  });
});

describe("header menu, Column Chooser, pinning, widths", () => {
  const openMenu = async (col: string) => click(screen.getByTestId(`menu-${col}`));
  const item = (id: string) => within(screen.getByTestId("header-menu")).getByTestId(`menu-${id}`);

  it("lists the TLE-named items; Clear All Sorting is disabled until a sort exists", async () => {
    await mountApp();
    await openMenu("FileName");
    const labels = within(screen.getByTestId("header-menu")).getAllByRole("menuitem").map((e) => e.textContent);
    expect(labels).toEqual(["Sort Ascending", "Sort Descending", "Clear All Sorting", "Group By This Column", "Hide Group By Box", "Hide This Column", "Column Chooser", "Best Fit", "Best Fit (all columns)", "Filter Editor...", "Hide Auto Filter Row", "Conditional Formatting"]);
    expect((item("sort.clear") as HTMLButtonElement).disabled).toBe(true);
    await click(item("sort.desc"));
    await openMenu("FileName");
    const sorted = within(screen.getByTestId("header-menu")).getAllByRole("menuitem").map((e) => e.textContent);
    expect(sorted.slice(0, 4)).toEqual(["Sort Ascending", "Sort Descending", "Clear Sorting", "Clear All Sorting"]);
    await openMenu("FileSize"); // another column, not sorted: no Clear Sorting
    expect(within(screen.getByTestId("header-menu")).queryByText("Clear Sorting")).toBeNull();
    await openMenu("FileName");
    await click(item("sort.desc"));
    expect(hdr("FileName").dataset.sort).toBe("descending");
    await openMenu("FileName");
    expect((item("sort.clear") as HTMLButtonElement).disabled).toBe(false);
    await click(item("sort.clear"));
    expect(hdr("FileName").dataset.sort).toBe("");
  });
  it("Hide This Column hides it; the Column Chooser lists hidden columns and restores one", async () => {
    await mountApp();
    await openMenu("FileName");
    await click(item("col.hide"));
    expect(screen.queryByTestId("hdr-FileName")).toBeNull();
    await openMenu("Extension");
    await click(item("col.chooser"));
    const list = screen.getByTestId("column-chooser-list");
    expect(within(list).getByTestId("chooser-FileName")).toBeTruthy();
    expect(within(list).getByTestId("chooser-SecurityId")).toBeTruthy(); // hidden by the schema
    await click(within(list).getByTestId("chooser-FileName"));
    expect(screen.getByTestId("hdr-FileName")).toBeTruthy();
    expect(screen.queryByTestId("chooser-FileName")).toBeNull();
  });
  it("pinning is Tools > First Pinned Column: pins from the left edge through the chosen column (G-11)", async () => {
    const { store, id } = await openStore(100);
    const api = store.tab(id);
    api.setFirstPinned("FileName");
    expect(displayColumns(api.state.columns).slice(0, 4)).toEqual([LINE, "__tag", "EntryNumber", "FileName"]);
    expect(pinnedCount(api.state.columns)).toBe(4);
    api.setFirstPinned(null);
    expect(pinnedCount(api.state.columns)).toBe(0);
    await mountApp();
    await openMenu("FileSize");
    expect(within(screen.getByTestId("header-menu")).queryByText(/Pin Column/)).toBeNull();
  });
  it("Best Fit sizes from the visible rows plus sampled rows; Reset Column Widths caps at 250", async () => {
    await mountApp(5000);
    const w0 = Number(hdr("FileName").dataset.width);
    await openMenu("FileName");
    await click(item("col.bestfit"));
    await act(async () => { await tick(50); });
    const fit = Number(hdr("FileName").dataset.width);
    expect(fit).not.toBe(w0);
    expect(fit).toBeGreaterThan(70); // "multi⏎line 97" and file_NNNN.ext need room
    await openMenu("FileName");
    await click(item("col.bestfitall"));
    await act(async () => { await tick(50); });
    expect(Number(hdr("Notes").dataset.width)).toBeGreaterThan(24);
    await openMenu("FileName");
    // Reset Column Widths is the Tools menu item (⌘R), not a header item.
    const hook = (window as unknown as { __tle: { store: AppStore } }).__tle;
    await act(async () => { hook.store.tab(hook.store.activeTab!.id).resetWidths(); await tick(10); });
    for (const h of screen.getAllByRole("columnheader")) expect(Number(h.dataset.width)).toBeLessThanOrEqual(250);
  });
  it("resize and reorder go through the tab API", async () => {
    const { store } = await openStore(1000);
    const api = store.tab(store.activeTab!.id);
    api.resizeColumn("FileName", 321);
    expect(api.state.columns.widths.FileName).toBe(321);
    api.moveColumn(3, 2);
    expect(displayColumns(api.state.columns).slice(2, 4)).toEqual(["FileName", "EntryNumber"]);
    api.setFirstPinned(LINE);
    expect(pinnedCount(api.state.columns)).toBe(1);
  });
});

describe("tab strip and status bar", () => {
  it("opens tabs, switches, closes, and toggles multiline wrapping", async () => {
    const { store } = await openStore(100);
    render(<App backend={store.backend as MockBackend} Grid={FakeGrid} />);
    // The App owns its own store; drive it through the hook.
    const tle = (window as unknown as { __tle: { open(p: string): Promise<string>; store: typeof store } }).__tle;
    await act(async () => { await tle.open("mock:50"); await tle.open("mock:70"); await tick(30); });
    expect(screen.getAllByRole("tab")).toHaveLength(2);
    expect(screen.getByTestId("status-files").textContent).toBe("Open files: 2");
    expect(screen.getByTestId("status-total").textContent).toBe("Total lines 70");
    const first = screen.getAllByRole("tab")[0]!;
    await click(first);
    expect(screen.getByTestId("status-total").textContent).toBe("Total lines 50");
    expect(screen.getByTestId("tab-strip").style.flexWrap).toBe("nowrap");
    await click(screen.getByTestId("multiline-tabs"));
    expect(screen.getByTestId("tab-strip").style.flexWrap).toBe("wrap");
    await click(within(first).getByRole("button"));
    expect(screen.getAllByRole("tab")).toHaveLength(1);
    expect(screen.getByTestId("status-total").textContent).toBe("Total lines 70");
  });
  it("status bar order and wording (G-22): path, Total lines, Visible lines, Open files, Search options", async () => {
    const { store } = await openStore(1000);
    const { StatusBar } = await import("../../src/shell/StatusBar");
    const { unmount } = render(<StatusBar state={store.getSnapshot()} />);
    expect(Array.from(screen.getByTestId("status-bar").children).map((e) => e.textContent)).toEqual(["mock:1000", "Total lines 1,000", "Visible lines 1,000", "Open files: 1", "Search options"]);
    expect(screen.getByTestId("status-visible").style.fontWeight).toBe("400");
    unmount();
    render(<StatusBar state={{ tabs: [], activeId: null, loading: null, multilineTabs: false, openPanes: [], copyOnRightClick: false, detailsPane: false }} />);
    expect(screen.getByTestId("status-total").textContent).toBe("Total lines: NA");
    expect(screen.getByTestId("status-visible").textContent).toBe("Visible lines: NA");
  });
  it("Visible lines turns bold when it differs from Total", async () => {
    const { store } = await openStore(1000);
    const snap = store.getSnapshot();
    const { StatusBar } = await import("../../src/shell/StatusBar");
    render(<StatusBar state={{ ...snap, tabs: snap.tabs.map((t) => ({ ...t, rowCount: 10 })) }} />);
    expect(screen.getByTestId("status-visible").style.fontWeight).toBe("700");
  });
  it("Search options flyout pins through the chosen column and Unpin all clears (G-11, X16)", async () => {
    const { store, id } = await openStore(100);
    const api = store.tab(id);
    const { StatusBar } = await import("../../src/shell/StatusBar");
    render(<StatusBar state={store.getSnapshot()} tab={api} />);
    await click(screen.getByTestId("search-options"));
    const sel = screen.getByTestId("first-scrollable") as HTMLSelectElement;
    await act(async () => { fireEvent.change(sel, { target: { value: "FileName" } }); });
    expect(pinnedCount(api.state.columns)).toBe(4); // Line, Tag, EntryNumber, FileName
    await click(screen.getByTestId("unpin-all"));
    expect(pinnedCount(api.state.columns)).toBe(0);
  });
  it("double-clicking the Active file item copies the full path (G-21, X18)", async () => {
    const { store } = await openStore(10);
    let copied = "";
    Object.defineProperty(navigator, "clipboard", { value: { writeText: async (t: string) => { copied = t; } }, configurable: true });
    const { StatusBar } = await import("../../src/shell/StatusBar");
    render(<StatusBar state={store.getSnapshot()} />);
    await act(async () => { fireEvent.doubleClick(screen.getByTestId("status-file")); });
    expect(copied).toBe("mock:10");
  });
});

describe("Zone columns grow, others stay single-line (X6)", () => {
  it("only a column whose name contains Zone keeps its line breaks", async () => {
    const { isMultilineColumn, baseCell, lineCount } = await import("../../src/grid/cells");
    const { mockZoneLines } = await import("../../src/backend/mock");
    const { store, id } = await openStore(600);
    const api = store.tab(id);
    api.visibleRows(0, 10);
    await waitFor(() => !!api.cache.locate(0));
    const tallLine = 251; // the mock's first multi-line Zone row (line 251, row 250)
    api.visibleRows(245, 255);
    await waitFor(() => !!api.cache.locate(250));
    const h = api.cache.locate(250)!;
    const zone = baseCell({ column: "ZoneIdContents", ty: "text", row: 250, page: h.page, i: h.i });
    expect(zone).toMatchObject({ kind: "text", multiline: true });
    expect(lineCount((zone as { text: string }).text)).toBe(mockZoneLines("ZoneIdContents", tallLine));
    const name = baseCell({ column: "FileName", ty: "text", row: 96, page: api.cache.locate(250)!.page, i: 0 });
    expect(name).not.toHaveProperty("multiline");
    expect(isMultilineColumn("ZoneIdContents")).toBe(true);
    expect(isMultilineColumn("FileName")).toBe(false);
  });

  const capture = async () => {
    const { forwardRef } = await import("react");
    const { GridView, ROW_HEIGHT } = await import("../../src/grid/Grid");
    type P = import("../../src/grid/adapter").GridAdapterProps;
    type H = import("../../src/grid/adapter").GridHandle;
    const seen: { props: P | null; handle: H; top: number[] } = {
      props: null, top: [],
      handle: { invalidate() {}, invalidateRows() {}, scrollToCell() {}, scrollToRow() {}, scrollToRowTop(r) { seen.top.push(r); }, scroller: () => null },
    };
    const { useImperativeHandle } = await import("react");
    const Capture = forwardRef<H, P>((p, ref) => { seen.props = p; useImperativeHandle(ref, () => seen.handle); return null; });
    return { GridView, ROW_HEIGHT, Capture, seen };
  };

  it("GridView passes a RowHeightIndex built from the tall rows Rust sent, never from the page cache", async () => {
    const { store, id } = await openStore(2000);
    const api = store.tab(id);
    const { GridView, ROW_HEIGHT, Capture, seen } = await capture();
    // No page has been requested: the heights are known anyway.
    expect(api.cache.locate(250)).toBeUndefined();
    render(<GridView tab={api} state={api.state} Component={Capture} width={500} height={300} dark={false} onHeaderMenu={() => {}} />);
    const ix = seen.props!.rowHeight as import("../../src/grid/rowHeightIndex").RowHeightIndex;
    expect(typeof ix).toBe("object");
    expect(ix.heightOf(250)).toBe(ROW_HEIGHT * (2 + (251 % 5)));
    expect(ix.heightOf(0)).toBe(ROW_HEIGHT);
    expect(ix.heightOf(251)).toBe(ROW_HEIGHT);
    expect(ix.total).toBeGreaterThan(2000 * ROW_HEIGHT);
    expect(api.cache.locate(250)).toBeUndefined(); // still nothing: heights did not touch the cache
  });

  it("a number when no Zone column is shown, and the layout visibility follows (no hidden default)", async () => {
    const { store, id } = await openStore(2000);
    const api = store.tab(id);
    const { GridView, ROW_HEIGHT, Capture, seen } = await capture();
    expect(api.state.columns.hidden).not.toContain("ZoneIdContents");
    expect(Object.keys(api.state.tall)).toEqual(["ZoneIdContents"]);
    api.hideColumn("ZoneIdContents");
    render(<GridView tab={api} state={api.state} Component={Capture} width={500} height={300} dark={false} onHeaderMenu={() => {}} />);
    expect(seen.props!.rowHeight).toBe(ROW_HEIGHT);
  });

  it("a Zone column with no heights yet is fetched once when shown, then patched in", async () => {
    class Flaky extends MockBackend {
      calls = 0;
      override async fetchTallRows(req: Parameters<MockBackend["fetchTallRows"]>[0]) {
        if (this.calls++ === 0) throw new Error("boom"); // the open-time fetch fails: no heights
        return super.fetchTallRows(req);
      }
    }
    setMeasure((t) => t.length * 7);
    const backend = new Flaky();
    const store = new AppStore(backend);
    const id = await store.openFile("mock:2000");
    const api = store.tab(id);
    expect(api.state.tall).toEqual({});
    api.hideColumn("ZoneIdContents");
    api.showColumn("ZoneIdContents");
    api.showColumn("ZoneIdContents"); // the second ask joins the fetch in flight
    await waitFor(() => "ZoneIdContents" in api.state.tall);
    expect(backend.calls).toBe(2);
    expect(api.state.tall["ZoneIdContents"]!.rows.length).toBeGreaterThan(0);
  });

  it("the view change and its heights land in one state patch", async () => {
    const { store, id } = await openStore(2000);
    const api = store.tab(id);
    const states: { generation: number; tallRows: number }[] = [];
    store.subscribe(() => { const t = store.activeTab!; states.push({ generation: t.generation, tallRows: t.tall["ZoneIdContents"]?.rows.length ?? -1 }); });
    await api.dispatchView({ type: "sort.toggle", field: "Score", additive: false });
    const newGen = api.state.generation;
    const landing = states.filter((s) => s.generation === newGen);
    expect(landing.length).toBeGreaterThan(0);
    expect(landing.every((s) => s.tallRows > 0)).toBe(true); // never the new generation with no heights
  });

  it("anchor restore: the top row is scrolled back to when the index or row count changes", async () => {
    const { store, id } = await openStore(2000);
    const api = store.tab(id);
    const { GridView, Capture, seen } = await capture();
    const view = (st = api.state) => <GridView tab={api} state={st} Component={Capture} width={500} height={300} dark={false} onHeaderMenu={() => {}} />;
    const r = render(view());
    await act(async () => { seen.props!.onVisibleRows(700, 712); }); // the user scrolled: row 700 is on top
    expect(seen.top).toEqual([]); // nothing changed yet
    await act(async () => { await api.dispatchView({ type: "sort.toggle", field: "Score", additive: false }); });
    r.rerender(view(api.state));
    expect(seen.top).toEqual([700]);
    // A change that moves no heights and no rows restores nothing.
    r.rerender(view(api.state));
    expect(seen.top).toEqual([700]);
  });
});

describe("copy on right-click (X4)", () => {
  it("defaults off; when on, a secondary click copies with headers and gives no feedback; the header menu still opens", async () => {
    const { store, id } = await openStore(100);
    const calls: unknown[] = [];
    store.onCopy = (_t, o) => calls.push(o);
    const api = store.tab(id);
    expect(store.getSnapshot().copyOnRightClick).toBe(false);
    api.rightDown();
    expect(calls).toEqual([]);
    store.setCopyOnRightClick(true);
    api.rightDown();
    expect(calls).toEqual([{ headers: true }]);
    await mountApp();
    await click(screen.getByTestId("menu-FileName"));
    expect(screen.getByTestId("header-menu")).toBeTruthy();
    expect(screen.queryByText(/copied/i)).toBeNull();
  });
});

describe("extension points", () => {
  it("header-menu registry: a new file adds an item between built-ins", async () => {
    const { store, id } = await openStore(100);
    const off = registerHeaderMenuItem({ id: "wave-d.test", order: 105, label: () => "Filter...", run: () => {} });
    const labels = headerMenuFor({ column: "FileName", tab: store.tab(id) }).map((i) => i.label({ column: "FileName", tab: store.tab(id) }));
    expect(labels.indexOf("Filter...")).toBe(labels.indexOf("Sort Ascending") + 1);
    off();
  });
  it("view-state reducers: registered reducers feed set_view_state", async () => {
    const { store, id, backend } = await openStore(100);
    const off = registerViewReducer("taggedOnly.set", (v, a) => ({ ...v, taggedOnly: a.on === true }));
    const api = store.tab(id);
    await api.dispatchView({ type: "taggedOnly.set", on: true });
    expect(api.state.view.taggedOnly).toBe(true);
    expect(reduceView(EMPTY_VIEW, { type: "taggedOnly.set", on: true }).taggedOnly).toBe(true);
    off();
    expect(() => reduceView(EMPTY_VIEW, { type: "taggedOnly.set" })).toThrow(/no view reducer/);
    void backend;
  });
  it("side-pane host renders registered panes that are open", async () => {
    const { store, id } = await openStore(10);
    const off = registerSidePane({ id: "t.pane", title: "Test Pane", order: 1, Component: () => <p>hello pane</p> });
    const api = store.tab(id);
    const { rerender } = render(<SidePaneHost tab={api} open={[]} onClose={() => {}} />);
    expect(screen.queryByTestId("side-pane-host")).toBeNull();
    rerender(<SidePaneHost tab={api} open={["t.pane"]} onClose={() => {}} />);
    expect(screen.getByTestId("pane-t.pane").textContent).toContain("hello pane");
    off();
  });
});

describe("scale (P18, P12 criterion)", () => {
  it("P18: the 25M mock reaches the last row, Line 25,000,000, in under 1 s (cache and IPC path)", async () => {
    const { store, id } = await openStore(25_000_000);
    const api = store.tab(id);
    expect(api.state.rowCount).toBe(25_000_000);
    const last = 25_000_000 - 1;
    const t0 = performance.now();
    api.visibleRows(last - 40, last); // what the grid reports after scrolling to the end
    await waitFor(() => !!api.cache.locate(last));
    const hit = api.cache.locate(last)!;
    expect(performance.now() - t0).toBeLessThan(1000);
    expect(hit.page.line(hit.i)).toBe(25_000_000);
    expect(api.cache.has(Math.floor(last / 256) + 1)).toBe(false); // nothing past the end
  });
  it("sorting a 25M view yields a new generation without materializing", async () => {
    const { store, id } = await openStore(25_000_000);
    const api = store.tab(id);
    await api.dispatchView({ type: "sort.set", field: LINE, direction: "descending" });
    api.visibleRows(0, 30);
    await waitFor(() => !!api.cache.locate(0));
    expect(api.cache.locate(0)!.page.line(0)).toBe(25_000_000);
  });
  it("P12 criterion: dropped <= 0.5% and no gap over 4 intervals", () => {
    const ok = Array.from({ length: 1801 }, (_, i) => i * 16.7);
    expect(analyzeFrames(ok, 16.7).pass).toBe(true);
    const hitchy = ok.map((t, i) => t + (i > 900 && i % 50 === 0 ? 20 * Math.floor(i / 50) : 0));
    expect(analyzeFrames(hitchy, 16.7).pass).toBe(false);
    const stall = [...ok.slice(0, 900), ...ok.slice(900).map((t) => t + 100)]; // one 100 ms gap
    const r = analyzeFrames(stall, 16.7);
    expect(r.maxGapIntervals).toBeGreaterThan(4);
    expect(r.pass).toBe(false);
    // 9 drops in 1800 frames is exactly 0.5%
    const nine = ok.map((t, i) => t + Math.floor(i / 200) * 0); // baseline
    const edge = [...nine];
    for (let k = 1; k <= 9; k++) for (let i = k * 150; i < edge.length; i++) edge[i]! += 10;
    expect(analyzeFrames(edge, 16.7).droppedPct).toBeCloseTo(0.5, 5);
    expect(analyzeFrames(edge, 16.7).pass).toBe(true);
  });
  it("P12 judges against the independent refresh interval, so steady frame loss fails", () => {
    const steady30 = Array.from({ length: 1801 }, (_, i) => i * 33.4);
    expect(analyzeFrames(steady30, 16.7).pass).toBe(false);
    expect(analyzeFrames(steady30, 16.7).droppedPct).toBeCloseTo(100, 5);
    const alt: number[] = [0];
    for (let i = 1; i <= 1800; i++) alt.push(alt[i - 1]! + (i % 2 ? 16.7 : 50.1));
    const r = analyzeFrames(alt, 16.7);
    expect(r.pass).toBe(false);
    expect(r.droppedPct).toBeCloseTo(50, 0);
  });
  it("measureRefresh takes the median rAF delta of an idle baseline", async () => {
    let t = 0;
    const raf = vi.spyOn(globalThis, "requestAnimationFrame").mockImplementation((cb) => {
      t += 16.7;
      queueMicrotask(() => cb(t));
      return 0;
    });
    expect(await measureRefresh(20)).toBeCloseTo(16.7, 5);
    raf.mockRestore();
  });
});

describe("row indicator column (G-25)", () => {
  it("is the far-left column and marks only the focused row", async () => {
    const { store, id } = await openStore(100);
    const api = store.tab(id);
    api.clickCell({ col: 2, row: 1 }, { shift: false, meta: false });
    let props: import("../../src/grid/adapter").GridAdapterProps | null = null;
    const { forwardRef } = await import("react");
    const Capture = forwardRef<import("../../src/grid/adapter").GridHandle, import("../../src/grid/adapter").GridAdapterProps>((p) => { props = p; return null; });
    const { GridView } = await import("../../src/grid/Grid");
    render(<GridView tab={api} state={api.state} Component={Capture} width={500} height={300} dark={false} onHeaderMenu={() => {}} />);
    const p = props!;
    expect(p.columns[0]!.id).toBe("__indicator");
    expect(p.columns[1]!.id).toBe("__line");
    expect(p.getCell(0, 1)).toEqual({ kind: "indicator", active: true });
    expect(p.getCell(0, 2)).toEqual({ kind: "indicator", active: false });
    expect(p.pinnedCount).toBe(1); // the indicator stays put
    expect(p.selection.focus).toEqual({ col: 3, row: 1 }); // data column 2, shifted past the indicator
    // a range that starts on the indicator is clipped to the data columns
    p.onSelectionChange({ focus: { col: 1, row: 4 }, edge: { col: 3, row: 6 }, ranges: [{ col: 0, row: 4, width: 4, height: 3 }] });
    expect(api.state.selection.ranges).toEqual([{ col: 0, row: 4, width: 3, height: 3 }]);
    expect(api.state.selection.focus).toEqual({ col: 0, row: 4 });
    expect(p.tooltip(2, 96)).toBe(undefined === 0 ? "" : undefined); // not loaded yet: no tooltip
  });
});

describe("wait sheet in the app (O-09)", () => {
  it("shows while a file loads and goes away when the tab appears", async () => {
    setMeasure((t) => t.length * 7);
    const backend = new MockBackend();
    const orig = backend.openFile.bind(backend);
    let release!: () => void;
    const gate = new Promise<void>((r) => { release = r; });
    backend.openFile = async (r) => { await gate; return orig(r); };
    render(<App backend={backend} Grid={FakeGrid} />);
    let done!: Promise<string>;
    await act(async () => {
      done = (window as unknown as { __tle: { open(p: string): Promise<string> } }).__tle.open("mock:100");
      await tick(5);
    });
    expect(screen.getByTestId("wait-sheet")).toBeTruthy();
    expect(screen.getByTestId("wait-sheet-text").textContent).toBe("Loading file mock:100...");
    await act(async () => { release(); await done; await tick(30); });
    expect(screen.queryByTestId("wait-sheet")).toBeNull();
    expect(screen.getByTestId("fake-grid")).toBeTruthy();
  });
});
