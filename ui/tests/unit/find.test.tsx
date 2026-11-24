// M12 search (S-01 to S-14): the find panel, the Search options, the highlight path, F3, and the
// Find across files window. The mock backend plays the engine; the matcher itself is Rust's.
import { GridCellKind } from "@glideapps/glide-data-grid";
import { act, cleanup, fireEvent, render, screen, waitFor as rtlWaitFor } from "@testing-library/react";
import { Binary, Utf8, Table, makeData, makeVector, vectorFromArray, type Vector } from "apache-arrow";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MockBackend } from "../../src/backend/mock";
import type { FindResponse } from "../../src/backend/tauri";
import { renderCell, type CellContext } from "../../src/grid/cells";
import { PageData } from "../../src/grid/pageCache";
import { HIGHLIGHT_BACKGROUND, HIGHLIGHT_TEXT, clipSpans, drawCellUncachedText, drawHighlightedText, resetFontAdvances } from "../../src/grid/textDraw";
import { emitNativeMenu } from "../../src/shell/nativeMenu";
import { StatusBar } from "../../src/shell/StatusBar";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { FindPanel, FindWindow, ackOpenResult, isFindWindow, openFindResult, searchModel } from "../../src/shell/find";
import { highlightDecorator, shiftForLineBreaks } from "../../src/shell/find/highlight";
import { FIND_COLUMNS, statusLine, termsOf, visibleRows } from "../../src/shell/find/findResults";
import { DEFAULT_SEARCH_OPTIONS, FIND_DELAY_MS, HISTORY_MAX, applySearch, pushHistory, queryOf } from "../../src/shell/find/searchModel";
import { SEARCH_HELP_TEXT } from "../../src/shell/find/SearchHelp";
import { EMPTY_VIEW } from "../../src/shell/extensions";
import { openStore, tick, waitFor } from "./helpers";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

// ---- the model -------------------------------------------------------------------------------

describe("search model (S-01, S-02, S-06)", () => {
  it("starts from Filter, Contains, Mixed (S-02)", () => {
    expect(DEFAULT_SEARCH_OPTIONS).toEqual({ mode: "filter", condition: "contains", parser: "mixed" });
  });
  it("makes no query from blank text", () => {
    expect(queryOf("   ", DEFAULT_SEARCH_OPTIONS)).toBeNull();
    expect(queryOf("chrome", DEFAULT_SEARCH_OPTIONS)).toEqual({ text: "chrome", ...DEFAULT_SEARCH_OPTIONS });
  });
  it("keeps the history most recent first, without repeats, capped (S-06)", () => {
    expect(pushHistory(["b", "a"], "a")).toEqual(["a", "b"]);
    expect(pushHistory(["a"], "  ")).toEqual(["a"]);
    let h: string[] = [];
    for (let i = 0; i < HISTORY_MAX + 5; i++) h = pushHistory(h, `q${i}`);
    expect(h).toHaveLength(HISTORY_MAX);
    expect(h[0]).toBe(`q${HISTORY_MAX + 4}`);
  });
  it("seeds a tab from its layout once: the layout's condition and parser, Filter for the mode", () => {
    searchModel.seed("seed1", { text: "", mode: "highlight", condition: "startsWith", parser: "and" });
    expect(searchModel.get("seed1").options).toEqual({ mode: "filter", condition: "startsWith", parser: "and" });
    searchModel.seed("seed1", { text: "", mode: "highlight", condition: "like", parser: "or" });
    expect(searchModel.get("seed1").options.condition).toBe("startsWith");
    searchModel.prune([]);
    expect(searchModel.get("seed1").seeded).toBe(false);
  });
});

// ---- the panel -------------------------------------------------------------------------------

async function setup(rows = 200) {
  const { store, backend, id } = await openStore(rows);
  const api = store.tab(id);
  const scrolled: Array<{ col: number; row: number }> = [];
  const view = () => {
    const t = store.getSnapshot().tabs.find((x) => x.id === id)!;
    const Panel = () => <FindPanel tab={api} state={t} backend={backend} scrollTo={(c) => scrolled.push(c)} />;
    return <Panel />;
  };
  const r = render(view());
  const rerender = () => r.rerender(view());
  return { store, backend, id, api, scrolled, rerender };
}

describe("find panel (S-01)", () => {
  beforeEach(() => searchModel.prune([]));

  it("shows the box with × (once there is text), ▾, and the Find button; no Close", async () => {
    await setup();
    expect(screen.getByTestId("find-input")).toBeTruthy();
    expect(screen.queryByTestId("find-clear")).toBeNull();
    fireEvent.change(screen.getByTestId("find-input"), { target: { value: "chrome" } });
    expect(screen.getByTestId("find-clear").textContent).toBe("×");
    expect(screen.getByTestId("find-history-toggle").textContent).toBe("▾");
    expect(screen.getByTestId("find-button").textContent).toBe("Find");
    expect(screen.queryByText(/close/i)).toBeNull();
  });

  it("the delay is 1,250 ms (S-01)", () => {
    expect(FIND_DELAY_MS).toBe(1250);
  });

  it("searches 1,250 ms after the last keystroke, in Filter mode with the default options", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const s = await setup();
    const input = screen.getByTestId("find-input");
    fireEvent.change(input, { target: { value: "chr" } });
    await act(async () => { vi.advanceTimersByTime(1200); });
    fireEvent.change(input, { target: { value: "chrome" } });
    await act(async () => { vi.advanceTimersByTime(1200); });
    expect(s.backend.viewLog).toHaveLength(1); // only the open's empty view so far
    await act(async () => { vi.advanceTimersByTime(100); }); // 1,300 ms after the last key
    vi.useRealTimers();
    await waitFor(() => s.backend.viewLog.length === 2);
    expect(s.backend.viewLog[1]!.find).toEqual({ text: "chrome", mode: "filter", condition: "contains", parser: "mixed" });
  });

  it("leaving the tab within the delay still runs the pending search on that tab", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const s = await setup();
    fireEvent.change(screen.getByTestId("find-input"), { target: { value: "chrome" } });
    await act(async () => { vi.advanceTimersByTime(500); });
    cleanup(); // the panel unmounts: another tab became active
    await act(async () => { vi.advanceTimersByTime(800); });
    vi.useRealTimers();
    await waitFor(() => s.backend.viewLog.length === 2);
    expect(s.backend.viewLog[1]!.find?.text).toBe("chrome");
  });

  describe("a search pending across a tab round trip", () => {
    const remount = (s: Awaited<ReturnType<typeof setup>>) => {
      cleanup(); // another tab became active
      render(<FindPanel tab={s.api} state={s.store.getSnapshot().tabs.find((x) => x.id === s.id)!} backend={s.backend} scrollTo={() => {}} />);
    };

    it("is replaced by a later Return on the returned panel", async () => {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      const s = await setup();
      fireEvent.change(screen.getByTestId("find-input"), { target: { value: "chrome" } });
      await act(async () => { vi.advanceTimersByTime(300); });
      remount(s);
      fireEvent.change(screen.getByTestId("find-input"), { target: { value: "firefox" } });
      fireEvent.keyDown(screen.getByTestId("find-input"), { key: "Enter" });
      await act(async () => { vi.advanceTimersByTime(2000); });
      vi.useRealTimers();
      await waitFor(() => s.backend.viewLog.length === 2);
      expect(s.backend.viewLog.map((v) => v.find?.text ?? null)).toEqual([null, "firefox"]);
      expect((screen.getByTestId("find-input") as HTMLInputElement).value).toBe("firefox");
    });

    it("is cancelled by the clear button on the returned panel", async () => {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      const s = await setup();
      fireEvent.change(screen.getByTestId("find-input"), { target: { value: "chrome" } });
      await act(async () => { vi.advanceTimersByTime(300); });
      remount(s);
      fireEvent.click(screen.getByTestId("find-clear"));
      await act(async () => { vi.advanceTimersByTime(2000); });
      vi.useRealTimers();
      await waitFor(() => s.backend.viewLog.length === 2);
      await new Promise((r) => setTimeout(r, 50));
      expect(s.backend.viewLog.map((v) => v.find?.text ?? null)).toEqual([null, null]);
      expect(searchModel.get(s.id).text).toBe("");
    });
  });

  it("a Find result's open answers Rust once the term is applied, so the Find window's overlay can close", async () => {
    const seen: string[] = [];
    mockIPC((cmd, args) => { if (cmd === "plugin:event|emit") seen.push((args as { event: string }).event); });
    await ackOpenResult();
    clearMocks();
    expect(seen).toEqual(["find-open-result-done"]);
  });

  it("Return and the Find button search at once", async () => {
    const s = await setup();
    const input = screen.getByTestId("find-input");
    fireEvent.change(input, { target: { value: "alpha" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => s.backend.viewLog.length === 2, 400); // well before the 1,250 ms delay
    expect(s.backend.viewLog[1]!.find?.text).toBe("alpha");
    fireEvent.change(input, { target: { value: "beta" } });
    fireEvent.click(screen.getByTestId("find-button"));
    await waitFor(() => s.backend.viewLog.length === 3, 400);
    expect(s.backend.viewLog[2]!.find?.text).toBe("beta");
  });

  it("× clears the box and the search", async () => {
    const s = await setup();
    await applySearch(s.api, "alpha");
    s.rerender();
    fireEvent.click(screen.getByTestId("find-clear"));
    await waitFor(() => s.backend.viewLog.length === 3);
    expect(s.backend.viewLog[2]!.find).toBeNull();
    expect((screen.getByTestId("find-input") as HTMLInputElement).value).toBe("");
  });

  it("▾ lists this session's queries and picking one searches it (S-06)", async () => {
    const s = await setup();
    await applySearch(s.api, "one");
    await applySearch(s.api, "two");
    fireEvent.click(screen.getByTestId("find-history-toggle"));
    expect(screen.getAllByTestId("find-history-item").map((x) => x.textContent)).toEqual(["two", "one"]);
    fireEvent.click(screen.getAllByTestId("find-history-item")[1]!);
    await waitFor(() => s.backend.viewLog.length === 4);
    expect(s.backend.viewLog[3]!.find?.text).toBe("one");
    expect(screen.queryByTestId("find-history")).toBeNull();
  });

  it("reads the layout's find options when the tab first shows (S-02)", async () => {
    const { store, backend, id } = await openStore(50);
    backend.layoutFindResult = { text: "", mode: "highlight", condition: "equals", parser: "exact" };
    const api = store.tab(id);
    const t = store.getSnapshot().tabs[0]!;
    render(<FindPanel tab={api} state={t} backend={backend} scrollTo={() => {}} />);
    await waitFor(() => searchModel.get(id).seeded);
    expect(searchModel.get(id).options).toEqual({ mode: "filter", condition: "equals", parser: "exact" });
  });
});

// ---- Search options --------------------------------------------------------------------------

describe("Search options (S-02, S-13)", () => {
  beforeEach(() => searchModel.prune([]));

  it("has Behavior, Condition, and Match criteria radios; Condition is locked while Match criteria is Mixed", async () => {
    const { store, id } = await openStore(50);
    const api = store.tab(id);
    render(<StatusBar state={store.getSnapshot()} tab={api} />);
    fireEvent.click(screen.getByTestId("search-options"));
    const labels = (group: string) => [...screen.getByTestId(`search-${group}`).querySelectorAll("label")].map((l) => l.textContent!.trim());
    expect(labels("mode")).toEqual(["Filter", "Search"]);
    expect(labels("condition")).toEqual(["Contains", "Starts with", "Like", "Equals"]);
    expect(labels("parser")).toEqual(["Mixed", "Or", "And", "Exact"]);
    expect((screen.getByTestId("search-mode-filter") as HTMLInputElement).checked).toBe(true);
    expect((screen.getByTestId("search-parser-mixed") as HTMLInputElement).checked).toBe(true);
    expect((screen.getByTestId("search-condition") as HTMLFieldSetElement).disabled).toBe(true);
    fireEvent.click(screen.getByTestId("search-parser-and"));
    expect((screen.getByTestId("search-condition") as HTMLFieldSetElement).disabled).toBe(false);
  });

  it("changing an option re-runs the applied search under it", async () => {
    const { store, backend, id } = await openStore(50);
    const api = store.tab(id);
    await applySearch(api, "alpha");
    render(<StatusBar state={store.getSnapshot()} tab={api} />);
    fireEvent.click(screen.getByTestId("search-options"));
    fireEvent.click(screen.getByTestId("search-mode-highlight"));
    await waitFor(() => backend.viewLog.length === 3);
    expect(backend.viewLog[2]!.find).toEqual({ text: "alpha", mode: "highlight", condition: "contains", parser: "mixed" });
    // With nothing applied, a change only sets the option.
    searchModel.prune([]);
    await api.dispatchView({ type: "find.set", query: null });
    const n = backend.viewLog.length;
    fireEvent.click(screen.getByTestId("search-parser-or"));
    await tick(20);
    expect(backend.viewLog).toHaveLength(n);
    expect(searchModel.get(id).options.parser).toBe("or");
  });

  it("the header button opens Search help with TLE's text (S-13)", async () => {
    const { store, id } = await openStore(50);
    render(<StatusBar state={store.getSnapshot()} tab={store.tab(id)} />);
    fireEvent.click(screen.getByTestId("search-options"));
    const btn = screen.getByTestId("search-help");
    expect(btn.getAttribute("title")).toBe("Power filter\nClick here for filter syntax and general usage");
    fireEvent.click(btn);
    const win = screen.getByRole("dialog", { name: "Search help" });
    expect(win.querySelector("strong")!.textContent).toBe("Search help");
    const text = screen.getByTestId("search-help-text").textContent!;
    expect(text).toContain('When Match criteria is set to "Mixed"');
    expect(text).toContain("ColumnDisplayName:FilterString");
    expect(text).toContain('Precede a condition with "+"');
    expect(text).toContain('Precede a condition with "-"');
    expect(text).toContain("Changing the Match criteria to Or, And, or Exact");
    expect(SEARCH_HELP_TEXT.endsWith("these types of operations.")).toBe(true);
  });
});

// ---- F3 --------------------------------------------------------------------------------------

describe("F3 and Shift+F3 (S-03)", () => {
  beforeEach(() => searchModel.prune([]));

  async function searchView() {
    const s = await setup();
    s.backend.matchRows = [10, 40, 90];
    await s.api.dispatchView({ type: "find.set", query: { text: "x", mode: "highlight", condition: "contains", parser: "mixed" } });
    s.rerender();
    return s;
  }

  it("F3 selects the next matching row and Shift+F3 the previous, wrapping", async () => {
    const s = await searchView();
    fireEvent.keyDown(document, { key: "F3" });
    await waitFor(() => s.scrolled.length === 1);
    expect(s.scrolled[0]!.row).toBe(10);
    s.rerender();
    fireEvent.keyDown(document, { key: "F3" });
    await waitFor(() => s.scrolled.length === 2);
    expect(s.scrolled[1]!.row).toBe(40);
    s.rerender();
    fireEvent.keyDown(document, { key: "F3", shiftKey: true });
    await waitFor(() => s.scrolled.length === 3);
    expect(s.scrolled[2]!.row).toBe(10);
    s.rerender();
    fireEvent.keyDown(document, { key: "F3", shiftKey: true });
    await waitFor(() => s.scrolled.length === 4);
    expect(s.scrolled[3]!.row).toBe(90); // wrapped
  });

  it("the panel's ◀ and ▶ buttons step too, and appear only in Search mode", async () => {
    const s = await searchView();
    fireEvent.click(screen.getByTestId("find-next"));
    await waitFor(() => s.scrolled.length === 1);
    expect(s.scrolled[0]!.row).toBe(10);
    await s.api.dispatchView({ type: "find.set", query: { text: "x", mode: "filter", condition: "contains", parser: "mixed" } });
    s.rerender();
    expect(screen.queryByTestId("find-next")).toBeNull();
    fireEvent.keyDown(document, { key: "F3" });
    await tick(20);
    expect(s.scrolled).toHaveLength(1); // Filter mode: F3 does nothing
  });

  it("a new matching row after a stale answer is not selected", async () => {
    const s = await searchView();
    const real = s.backend.nextMatch.bind(s.backend);
    s.backend.nextMatch = async (req) => {
      const r = await real(req);
      await s.api.dispatchView({ type: "find.set", query: null }); // the view moves on mid-request
      return r;
    };
    fireEvent.keyDown(document, { key: "F3" });
    await tick(30);
    expect(s.scrolled).toHaveLength(0);
  });
});

// ---- highlight -------------------------------------------------------------------------------

function highlightBytes(spans: Array<[col: number, start: number, len: number]>): Uint8Array {
  const b = new Uint8Array(spans.length * 10);
  const dv = new DataView(b.buffer);
  spans.forEach(([c, s, l], i) => {
    dv.setUint16(i * 10, c, true);
    dv.setUint32(i * 10 + 2, s, true);
    dv.setUint32(i * 10 + 6, l, true);
  });
  return b;
}

/** A one-row page: requested columns first (as the engine builds them), then the reserved ones. */
function pageWith(cols: Record<string, string>, spans: Uint8Array): PageData {
  const arrays: Record<string, Vector> = {};
  for (const [k, v] of Object.entries(cols)) arrays[k] = vectorFromArray([v], new Utf8());
  const bin = makeVector(makeData({ type: new Binary(), length: 1, nullCount: 0, valueOffsets: new Int32Array([0, spans.length]), data: spans }));
  return new PageData(0, new Table({ ...arrays, __line: vectorFromArray([1]), __highlights: bin }));
}

describe("match highlight (S-14)", () => {
  it("PageData reads the spans of one column by its place among the requested columns", () => {
    const p = pageWith({ Name: "alpha beta", Notes: "beta" }, highlightBytes([[0, 6, 4], [1, 0, 4], [0, 0, 5]]));
    expect(p.highlights("Name", 0)).toEqual([{ start: 6, length: 4 }, { start: 0, length: 5 }]);
    expect(p.highlights("Notes", 0)).toEqual([{ start: 0, length: 4 }]);
    expect(p.highlights("Missing", 0)).toBeUndefined();
    expect(pageWith({ Name: "x" }, new Uint8Array(0)).highlights("Name", 0)).toBeUndefined();
  });

  const ctxFor = (page: PageData, column = "Name"): CellContext => ({ column, ty: "text", row: 0, page, i: 0 });

  it("the decorator adds spans to a text cell and leaves colors alone", () => {
    const p = pageWith({ Name: "alpha beta" }, highlightBytes([[0, 6, 4]]));
    const cell = highlightDecorator({ kind: "text", text: "alpha beta", align: "left", style: { background: "#abc" } }, ctxFor(p));
    expect(cell).toMatchObject({ highlights: [{ start: 6, length: 4 }], style: { background: "#abc" } });
  });

  it("the decorator skips Line, Tag, Zone, loading, and cells with no spans", () => {
    const p = pageWith({ Name: "a", ZoneIdContents: "a" }, highlightBytes([[0, 0, 1], [1, 0, 1]]));
    const text = { kind: "text", text: "a", align: "left" } as const;
    expect(highlightDecorator(text, ctxFor(p, "__line"))).toBe(text);
    expect(highlightDecorator(text, ctxFor(p, "ZoneIdContents"))).toBe(text);
    expect(highlightDecorator({ kind: "bool", value: true }, ctxFor(p))).toEqual({ kind: "bool", value: true });
    expect(highlightDecorator(text, { ...ctxFor(p), page: null })).toBe(text);
    expect(highlightDecorator(text, ctxFor(pageWith({ Name: "a" }, new Uint8Array(0))))).toBe(text);
  });

  it("is registered on the decorator chain, so renderCell attaches the spans", () => {
    const p = pageWith({ Name: "alpha" }, highlightBytes([[0, 0, 5]]));
    const cell = renderCell(ctxFor(p));
    expect(cell).toMatchObject({ kind: "text", highlights: [{ start: 0, length: 5 }] });
  });

  it("a CRLF shows as one space, so the spans after it move back one unit", () => {
    expect(shiftForLineBreaks("ab\r\ncd", [{ start: 4, length: 2 }])).toEqual([{ start: 3, length: 2 }]);
    expect(shiftForLineBreaks("ab\ncd", [{ start: 3, length: 2 }])).toEqual([{ start: 3, length: 2 }]);
    expect(shiftForLineBreaks("a\r\nb\r\nc", [{ start: 0, length: 7 }])).toEqual([{ start: 0, length: 5 }]);
  });

  it("clips, sorts, and joins spans", () => {
    expect(clipSpans(undefined, 5)).toEqual([]);
    expect(clipSpans([{ start: 3, length: 4 }, { start: 0, length: 2 }, { start: 9, length: 1 }, { start: 1, length: 0 }], 6)).toEqual([
      { start: 0, length: 2 }, { start: 3, length: 3 },
    ]);
    expect(clipSpans([{ start: 0, length: 3 }, { start: 2, length: 3 }, { start: 5, length: 1 }], 10)).toEqual([{ start: 0, length: 6 }]);
  });
});

/** A recording canvas: fillText per character, fillRect, and the fillStyle each was drawn with. */
function canvas() {
  const ops: Array<{ op: "text" | "rect"; s?: string; x: number; y?: number; w?: number; h?: number; style: string }> = [];
  const ctx = {
    font: "16px Test", textAlign: "start", direction: "ltr", textBaseline: "alphabetic", fillStyle: "#222222",
    save() {}, restore() {},
    measureText: (s: string) => ({ width: 10 * [...s].length, actualBoundingBoxAscent: 8, actualBoundingBoxDescent: 2 }),
    fillText(s: string, x: number, y: number) { ops.push({ op: "text", s, x, y, style: String(ctx.fillStyle) }); },
    fillRect(x: number, y: number, w: number, h: number) { ops.push({ op: "rect", x, y, w, h, style: String(ctx.fillStyle) }); },
  };
  return { ctx: ctx as unknown as CanvasRenderingContext2D & { fillStyle: string }, ops };
}

describe("highlight drawing (S-14)", () => {
  beforeEach(resetFontAdvances);
  const rect = { x: 100, y: 40, width: 400, height: 24 };

  it("paints only the matched run gold with black text; the rest keeps the cell's color", () => {
    const { ctx, ops } = canvas();
    drawHighlightedText(ctx, "abcdef", [{ start: 2, length: 2 }], 108.5, 60, "left", rect);
    const rects = ops.filter((o) => o.op === "rect");
    expect(rects).toEqual([{ op: "rect", x: 128.5, y: 41, w: 20, h: 22, style: HIGHLIGHT_BACKGROUND }]);
    const color = (c: string) => ops.find((o) => o.op === "text" && o.s === c)!.style;
    expect(["a", "b", "e", "f"].map(color)).toEqual(["#222222", "#222222", "#222222", "#222222"]);
    expect(["c", "d"].map(color)).toEqual([HIGHLIGHT_TEXT, HIGHLIGHT_TEXT]);
    expect(HIGHLIGHT_BACKGROUND).toBe("#FFD200");
    expect(HIGHLIGHT_TEXT).toBe("#000000");
    expect(ctx.fillStyle).toBe("#222222"); // restored
  });

  it("draws every character through single-character fillText (no new cached strings)", () => {
    const { ctx, ops } = canvas();
    drawHighlightedText(ctx, "hello world", [{ start: 0, length: 5 }, { start: 6, length: 5 }], 108.5, 60, "left", rect);
    expect(ops.filter((o) => o.op === "text").every((o) => o.s!.length === 1)).toBe(true);
  });

  it("right-aligned text ends at the anchor, with the highlight over its own run", () => {
    const { ctx, ops } = canvas();
    drawHighlightedText(ctx, "12345", [{ start: 3, length: 2 }], 491.5, 60, "right", rect);
    const r = ops.find((o) => o.op === "rect")!;
    expect(r.x + r.w!).toBeCloseTo(491.5, 9);
    expect(r.w).toBe(20);
  });

  it("the background stays inside the cell", () => {
    const { ctx, ops } = canvas();
    drawHighlightedText(ctx, "x".repeat(60), [{ start: 0, length: 60 }], 108.5, 60, "left", { ...rect, width: 80 });
    const r = ops.find((o) => o.op === "rect")!;
    expect(r.x + r.w!).toBeLessThanOrEqual(180);
  });

  it("drawCellUncachedText draws a cell with spans through the highlight path, clipped to the shown text", () => {
    const { ctx, ops } = canvas();
    const theme = { cellHorizontalPadding: 8, baseFontFull: "16px Test" };
    // 400 / 4 = 100 characters shown; the second span starts past them.
    drawCellUncachedText(
      { cell: { kind: GridCellKind.Text, displayData: "z".repeat(150), highlights: [{ start: 1, length: 2 }, { start: 120, length: 5 }] }, ctx, rect, theme, hoverAmount: 0 } as never,
      () => { throw new Error("Glide draw"); },
    );
    expect(ops.filter((o) => o.op === "rect")).toHaveLength(1);
  });

  it("a cell with no spans draws exactly as before (no fillRect)", () => {
    const { ctx, ops } = canvas();
    drawCellUncachedText(
      { cell: { kind: GridCellKind.Text, displayData: "abc" }, ctx, rect, theme: { cellHorizontalPadding: 8, baseFontFull: "16px Test" }, hoverAmount: 0 } as never,
      () => { throw new Error("Glide draw"); },
    );
    expect(ops.some((o) => o.op === "rect")).toBe(false);
    expect(ops.filter((o) => o.op === "text").map((o) => o.s).join("")).toBe("abc");
  });
});

// ---- Find across files -----------------------------------------------------------------------

describe("Find across files, pure parts (S-08, S-09)", () => {
  it("terms: one per line, trimmed, blanks and repeats (any case) dropped", () => {
    expect(termsOf("  chrome \r\n\nCHROME\nfirefox\n  \nedge")).toEqual(["chrome", "firefox", "edge"]);
    expect(termsOf("  ")).toEqual([]);
  });
  it('status: "Found N result[s] in S.SSSSS seconds", plus the not-searched note', () => {
    const rows = [
      { fileId: 1, fileName: "a.csv", fullFileName: "/x/a.csv", term: "t", hits: 1200 },
      { fileId: 2, fileName: "b.csv", fullFileName: "/x/b.csv", term: "t", hits: 34 },
    ];
    expect(statusLine({ rows, notSearched: [], stopped: [], seconds: 1.234567 })).toBe("Found 1,234 results in 1.23457 seconds");
    expect(statusLine({ rows: [rows[1]!].map((r) => ({ ...r, hits: 1 })), notSearched: [], stopped: [], seconds: 0.5 })).toBe("Found 1 result in 0.50000 seconds");
    expect(statusLine({ rows: [], notSearched: ["a.xlsx", "b.xls"], stopped: [], seconds: 0 })).toBe(
      "Found 0 results in 0.00000 seconds (not searched: a.xlsx, b.xls: Excel files can't be searched)",
    );
    expect(statusLine({ rows: [], notSearched: [], stopped: ["d.csv"], seconds: 0 })).toBe(
      "Found 0 results in 0.00000 seconds (not searched: d.csv: its rows can't be shown, see Messages)",
    );
  });
  it("the grid filters by the shown text and sorts", () => {
    const rows = [
      { fileId: 1, fileName: "b.csv", fullFileName: "/b.csv", term: "Chrome", hits: 5 },
      { fileId: 2, fileName: "a.csv", fullFileName: "/a.csv", term: "edge", hits: 12 },
      { fileId: 3, fileName: "c.csv", fullFileName: "/c.csv", term: "chrome", hits: 1200 },
    ];
    expect(visibleRows(rows, { term: "CHROME" }, null).map((r) => r.fileId)).toEqual([1, 3]);
    expect(visibleRows(rows, { hits: "1,2" }, null).map((r) => r.fileId)).toEqual([3]);
    expect(visibleRows(rows, {}, { column: "fileName", descending: false }).map((r) => r.fileId)).toEqual([2, 1, 3]);
    expect(visibleRows(rows, {}, { column: "hits", descending: true }).map((r) => r.fileId)).toEqual([3, 2, 1]);
    expect(FIND_COLUMNS.map((c) => c.title)).toEqual(["File Name", "Term", "Hits"]);
  });
});

describe("Find window (S-07, S-12)", () => {
  const response: FindResponse = {
    rows: [
      { fileId: 7, fileName: "a.csv", fullFileName: "/x/a.csv", term: "chrome", hits: 3 },
      { fileId: 8, fileName: "b.csv", fullFileName: "/x/b.csv", term: "edge", hits: 1 },
    ],
    notSearched: ["c.xlsx"],
    stopped: [],
    seconds: 0.25,
  };

  function mount(api?: Partial<{ writeClipboard: (t: string) => Promise<void>; findAcrossFiles: (t: string[]) => Promise<FindResponse>; openFindResult: (f: number, t: string) => Promise<void> }>) {
    const calls = { find: [] as string[][], open: [] as Array<[number, string]> };
    const full = {
      findAcrossFiles: async (t: string[]) => { calls.find.push(t); return response; },
      openFindResult: async (f: number, t: string) => { calls.open.push([f, t]); },
      ...api,
    };
    render(<FindWindow api={full} />);
    return calls;
  }

  it("Find and Clear terms stay disabled until the Terms box holds text", () => {
    mount();
    expect((screen.getByTestId("find-run") as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByTestId("find-clear-terms") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByTestId("find-terms"), { target: { value: " " } });
    expect((screen.getByTestId("find-run") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByTestId("find-terms"), { target: { value: "chrome" } });
    expect((screen.getByTestId("find-run") as HTMLButtonElement).disabled).toBe(false);
    expect((screen.getByTestId("find-clear-terms") as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(screen.getByTestId("find-clear-terms"));
    expect((screen.getByTestId("find-terms") as HTMLTextAreaElement).value).toBe("");
    expect((screen.getByTestId("find-run") as HTMLButtonElement).disabled).toBe(true);
  });

  it("captions the grid, searches the cleaned terms, shows the rows and the status line", async () => {
    const calls = mount();
    expect(screen.getByTestId("find-grid-caption").textContent).toBe("Search results (double click to view)");
    fireEvent.change(screen.getByTestId("find-terms"), { target: { value: "chrome\n\nCHROME\n edge " } });
    fireEvent.click(screen.getByTestId("find-run"));
    await rtlWaitFor(() => expect(screen.getAllByTestId("find-result-row")).toHaveLength(2));
    expect(calls.find).toEqual([["chrome", "edge"]]);
    const cells = [...screen.getAllByTestId("find-result-row")[0]!.querySelectorAll("td")].map((c) => c.textContent);
    expect(cells).toEqual(["a.csv", "chrome", "3"]);
    expect(screen.getByTestId("find-status").textContent).toBe(
      "Found 4 results in 0.25000 seconds (not searched: c.xlsx: Excel files can't be searched)",
    );
    expect([...screen.getByTestId("find-results").querySelectorAll("thead tr:first-child th")].map((c) => c.textContent)).toEqual(["File Name", "Term", "Hits"]);
  });

  it("shows a wait overlay during the search and again while a result opens", async () => {
    let release!: () => void;
    let releaseOpen!: () => void;
    mount({
      findAcrossFiles: () => new Promise((r) => { release = () => r(response); }),
      openFindResult: () => new Promise((r) => { releaseOpen = () => r(); }),
    });
    fireEvent.change(screen.getByTestId("find-terms"), { target: { value: "chrome" } });
    fireEvent.click(screen.getByTestId("find-run"));
    await rtlWaitFor(() => expect(screen.getByTestId("find-wait")).toBeTruthy());
    expect((screen.getByTestId("find-run") as HTMLButtonElement).disabled).toBe(true);
    await act(async () => release());
    await rtlWaitFor(() => expect(screen.queryByTestId("find-wait")).toBeNull());
    fireEvent.doubleClick(screen.getAllByTestId("find-result-row")[0]!);
    await rtlWaitFor(() => expect(screen.getByTestId("find-wait")).toBeTruthy());
    await act(async () => releaseOpen());
    await rtlWaitFor(() => expect(screen.queryByTestId("find-wait")).toBeNull());
  });

  it("a double click on a result opens that file on that term", async () => {
    const calls = mount();
    fireEvent.change(screen.getByTestId("find-terms"), { target: { value: "chrome" } });
    fireEvent.click(screen.getByTestId("find-run"));
    await rtlWaitFor(() => expect(screen.getAllByTestId("find-result-row")).toHaveLength(2));
    fireEvent.doubleClick(screen.getAllByTestId("find-result-row")[1]!);
    await rtlWaitFor(() => expect(calls.open).toEqual([[8, "edge"]]));
  });

  it("the grid's column filters narrow the rows; a failure shows 'Search failed'", async () => {
    mount();
    fireEvent.change(screen.getByTestId("find-terms"), { target: { value: "x" } });
    fireEvent.click(screen.getByTestId("find-run"));
    await rtlWaitFor(() => expect(screen.getAllByTestId("find-result-row")).toHaveLength(2));
    fireEvent.change(screen.getByTestId("find-filter-term"), { target: { value: "edg" } });
    expect(screen.getAllByTestId("find-result-row")).toHaveLength(1);
    cleanup();
    mount({ findAcrossFiles: async () => { throw new Error("boom"); } });
    fireEvent.change(screen.getByTestId("find-terms"), { target: { value: "x" } });
    fireEvent.click(screen.getByTestId("find-run"));
    await rtlWaitFor(() => expect(screen.getByTestId("find-status").textContent).toBe("Search failed: boom"));
  });

  it("Copy (the menu's ⌘C, routed here while the window has focus) puts the selected Terms text on the clipboard", async () => {
    const copied: string[] = [];
    mount({ writeClipboard: async (t: string) => { copied.push(t); } });
    const box = screen.getByTestId("find-terms") as HTMLTextAreaElement;
    fireEvent.change(box, { target: { value: "chrome edge" } });
    box.focus();
    box.setSelectionRange(0, 6);
    act(() => emitNativeMenu("edit.copy"));
    expect(copied).toEqual(["chrome"]);
    act(() => emitNativeMenu("tools.tag"));
    expect(copied).toHaveLength(1);
  });

  it("loads in the Find webview only: ?window=find", () => {
    expect(isFindWindow()).toBe(false);
    window.history.pushState({}, "", "/?window=find");
    expect(isFindWindow()).toBe(true);
    window.history.pushState({}, "", "/");
  });
});

describe("a Find result opens its tab (S-07)", () => {
  beforeEach(() => searchModel.prune([]));

  it("activates that file's tab, clears its column filters, and sets the term in the panel's mode", async () => {
    const { store, backend } = await openStore(100);
    const first = store.getSnapshot().tabs[0]!;
    await store.openFile("mock:50");
    const second = store.getSnapshot().tabs[1]!;
    expect(store.getSnapshot().activeId).toBe(second.id);
    // The first tab has a column filter and the panel is in Search mode with Starts with and And.
    const api = store.tab(first.id);
    await api.dispatchView({ type: "sort.set", field: "FileName", direction: "ascending" });
    store.tab(first.id);
    searchModel.setOptions(first.id, { mode: "highlight", condition: "startsWith", parser: "and" });
    const filter = { kind: "compare", field: "FileSize", op: "gt", value: { t: "int64", v: "5" } };
    backend.viewLog.length = 0;
    // The view reducer for `filter.*` belongs to the filter feature; the test reducer stands in.
    const { registerViewReducer } = await import("../../src/shell/extensions");
    registerViewReducer("test.filter", (v) => ({ ...v, filter: filter as never }));
    await api.dispatchView({ type: "test.filter" });
    expect(api.state.view.filter).not.toBeNull();
    expect(await openFindResult(store, { fileId: first.fileId, term: "chrome" })).toBe(true);
    expect(store.getSnapshot().activeId).toBe(first.id);
    const view = store.tab(first.id).state.view;
    expect(view.filter).toBeNull();
    expect(view.find).toEqual({ text: "chrome", mode: "highlight", condition: "startsWith", parser: "and" });
    expect(view.sort).toEqual([{ field: "FileName", direction: "ascending" }]); // only the filters clear
  });

  it("does nothing for a file that is no longer open", async () => {
    const { store } = await openStore(10);
    expect(await openFindResult(store, { fileId: 999, term: "x" })).toBe(false);
    expect(store.getSnapshot().tabs[0]!.view).toEqual(EMPTY_VIEW);
  });
});


// ---- S-05: search covers the visible columns ---------------------------------------------------

describe("column visibility reaches the engine (S-05)", () => {
  beforeEach(() => searchModel.prune([]));

  it("showing a hidden column tells the engine and re-runs the applied search; hiding it does the same", async () => {
    const { store, backend, id } = await openStore(50);
    const api = store.tab(id);
    await applySearch(api, "x"); // generation moves; an applied search exists
    const viewsBefore = backend.viewLog.length;
    api.showColumn("SecurityId"); // hidden in the mock layout
    await waitFor(() => backend.visibleLog.length === 1);
    expect(backend.visibleLog[0]).toContain("SecurityId");
    await waitFor(() => backend.viewLog.length === viewsBefore + 1);
    expect(backend.viewLog.at(-1)!.find?.text).toBe("x");
    api.hideColumn("SecurityId");
    await waitFor(() => backend.visibleLog.length === 2);
    expect(backend.visibleLog[1]).not.toContain("SecurityId");
    await waitFor(() => backend.viewLog.length === viewsBefore + 2);
  });

  it("with no search applied the engine is told but the view is not rebuilt; a width change tells nothing", async () => {
    const { store, backend, id } = await openStore(50);
    const api = store.tab(id);
    const views = backend.viewLog.length;
    api.resizeColumn("FileName", 200);
    api.showColumn("SecurityId");
    await waitFor(() => backend.visibleLog.length === 1);
    await tick(30);
    expect(backend.viewLog).toHaveLength(views);
    expect(backend.visibleLog).toHaveLength(1);
  });
});
