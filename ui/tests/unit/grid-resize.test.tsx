// tle-3mx: dragging a header border resizes the column (TLE parity). Real DataEditor in jsdom with stubbed
// layout; pointer events go to the canvas the way WebKit sends them.

import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeAll, expect, it } from "vitest";
import { GlideGrid } from "../../src/grid/GlideGrid";
import type { GridAdapterProps } from "../../src/grid/adapter";

const W = 900;
const H = 400;

afterEach(cleanup);

beforeAll(() => {
  class RO {
    constructor(private cb: (e: unknown[]) => void) {}
    observe() { this.cb([{ contentRect: { width: W, height: H } }]); }
    unobserve() {}
    disconnect() {}
  }
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = RO;
  const size = (name: string, v: number) => Object.defineProperty(HTMLElement.prototype, name, { configurable: true, get: () => v });
  size("clientWidth", W); size("clientHeight", H); size("offsetWidth", W); size("offsetHeight", H);
  HTMLElement.prototype.getBoundingClientRect = () =>
    ({ x: 0, y: 0, left: 0, top: 0, right: W, bottom: H, width: W, height: H, toJSON() {} }) as DOMRect;
  const makeCtx = (canvas: HTMLCanvasElement) => new Proxy({} as Record<string, unknown>, {
    get(t, k: string) {
      if (k === "measureText") return () => ({ width: 8, actualBoundingBoxAscent: 8, actualBoundingBoxDescent: 2, fontBoundingBoxAscent: 9, fontBoundingBoxDescent: 3 });
      if (k === "createLinearGradient" || k === "createPattern") return () => ({ addColorStop() {} });
      if (k === "canvas") return canvas;
      return k in t ? t[k] : () => undefined;
    },
    set(t, k: string, v) { t[k] = v; return true; },
  });
  HTMLCanvasElement.prototype.getContext = function (this: HTMLCanvasElement) { return makeCtx(this); } as unknown as HTMLCanvasElement["getContext"];
  (globalThis as unknown as { requestAnimationFrame: unknown }).requestAnimationFrame ??= (f: () => void) => setTimeout(f, 0);
});

function ptr(type: string, target: EventTarget, x: number, y: number) {
  const e = new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0, buttons: type === "pointerup" ? 0 : 1 });
  target.dispatchEvent(e);
}

it("a drag on a header border reports the new width through onColumnResize", async () => {
  const resized: Array<[number, number]> = [];
  const p: GridAdapterProps = {
    columns: [0, 1, 2].map((i) => ({ id: `c${i}`, title: `c${i}`, width: 150, ty: "text" as const })),
    pinnedCount: 0, rowCount: 50, rowHeight: 24, headerHeight: 26, width: W, height: H, dark: false,
    getCell: () => ({ kind: "text", text: "x", align: "left" }),
    selection: { focus: null, edge: null, ranges: [] },
    onSelectionChange: () => {}, onKey: () => undefined, onVisibleRows: () => {}, onHeaderClick: () => {},
    onHeaderMenu: () => {}, onHeaderFilter: () => {}, tooltip: () => undefined, onColumnResize: (c, w) => resized.push([c, w]), onColumnMove: () => {},
  };
  const { container } = render(<GlideGrid {...p} />);
  const canvas = container.querySelector("canvas")!;
  // A scroll event makes Glide compute its visible region; jsdom has no layout to do it.
  await act(async () => { container.querySelector(".dvn-scroller")!.dispatchEvent(new Event("scroll")); });
  const steps: Array<[string, number]> = [["pointermove", 148], ["pointerdown", 148], ["pointermove", 180], ["pointermove", 230], ["pointerup", 230]];
  for (const [type, x] of steps) await act(async () => { ptr(type, canvas, x, 10); });
  expect(resized.length).toBeGreaterThan(0);
  expect(resized[resized.length - 1]).toEqual([0, 230]);
});

// The whole path: real Glide in the App, a drag, the tab's column state, a re-sort.
it.each([0, 1, 2, 3])("end to end: dragging the border of display column %i sets the tab's width and a re-sort keeps it", async (k) => {
  const { App } = await import("../../src/shell/App");
  const { MockBackend } = await import("../../src/backend/mock");
  const { setMeasure } = await import("../../src/shell/store");
  const { displayColumns } = await import("../../src/grid/columns");
  const { tick, waitFor } = await import("./helpers");
  setMeasure((t) => t.length * 7);
  const { container } = render(<App backend={new MockBackend()} />);
  const tle = (window as unknown as { __tle: { open(p: string): Promise<string>; store: { activeTab: { id: string } | null; tab(id: string): { state: { columns: Parameters<typeof displayColumns>[0] }; dispatchView(a: unknown): Promise<void> } } } }).__tle;
  await act(async () => { tle.open("mock:100"); await waitFor(() => !!container.querySelector("canvas") && !!tle.store.activeTab); await tick(30); });
  const tab = tle.store.tab(tle.store.activeTab!.id);
  const names = displayColumns(tab.state.columns);
  const name = names[k]!;
  const w = (n: string) => tab.state.columns.widths[n] ?? 120;
  const before = w(name);
  const start = 18 + names.slice(0, k).reduce((s, n) => s + w(n), 0); // the indicator column is 18 px
  const edge = start + before - 2;
  const canvas = container.querySelector("canvas")!;
  await act(async () => { container.querySelector(".dvn-scroller")!.dispatchEvent(new Event("scroll")); await tick(10); });
  const steps: Array<[string, number]> = [["pointermove", edge], ["pointerdown", edge], ["pointermove", edge + 30], ["pointermove", edge + 60], ["pointerup", edge + 60]];
  for (const [type, x] of steps) await act(async () => { ptr(type, canvas, x, 10); await tick(5); });
  const want = edge + 60 - start;
  expect(want).not.toBe(before);
  expect(tab.state.columns.widths[name]).toBe(want);
  await act(async () => { await tab.dispatchView({ type: "sort.toggle", field: names[3]!, additive: false }); await tick(30); });
  expect(tab.state.columns.widths[name]).toBe(want);
});

// Glide clamps a drag to its own 50..500 px unless told otherwise. Layout and Best Fit widths run past
// both ends (Best Fit goes to 800, Tag is 44), and TLE has no such cap.
function mountWith(widths: number[]) {
  const resized: Array<[number, number]> = [];
  const p: GridAdapterProps = {
    columns: widths.map((w, i) => ({ id: `c${i}`, title: `c${i}`, width: w, ty: "text" as const })),
    pinnedCount: 0, rowCount: 50, rowHeight: 24, headerHeight: 26, width: W, height: H, dark: false,
    getCell: () => ({ kind: "text", text: "x", align: "left" }),
    selection: { focus: null, edge: null, ranges: [] },
    onSelectionChange: () => {}, onKey: () => undefined, onVisibleRows: () => {}, onHeaderClick: () => {},
    onHeaderMenu: () => {}, onHeaderFilter: () => {}, tooltip: () => undefined, onColumnResize: (c, w) => resized.push([c, w]), onColumnMove: () => {},
  };
  const { container } = render(<GlideGrid {...p} />);
  return { resized, container };
}

async function drag(container: HTMLElement, from: number, to: number) {
  const canvas = container.querySelector("canvas")!;
  await act(async () => { container.querySelector(".dvn-scroller")!.dispatchEvent(new Event("scroll")); });
  const mid = Math.round((from + to) / 2);
  const steps: Array<[string, number]> = [["pointermove", from], ["pointerdown", from], ["pointermove", mid], ["pointermove", to], ["pointerup", to]];
  for (const [type, x] of steps) await act(async () => { ptr(type, canvas, x, 10); });
}

it("widens a column that is already past Glide's 500 px default cap", async () => {
  const { resized, container } = mountWith([700, 150]);
  await drag(container, 698, 760);
  expect(resized[resized.length - 1]).toEqual([0, 760]);
});

it("narrows a column below Glide's 50 px default floor, down to the app's own minimum", async () => {
  const { resized, container } = mountWith([150, 44, 150]);
  await drag(container, 192, 170); // column 1 spans 150..194; its border is at 194
  expect(resized[resized.length - 1]).toEqual([1, 24]);
});

// Best Fit samples pages asynchronously; the open-time one can still be running when the user drags.
it("a width dragged while Best Fit is still sampling is not overwritten by it", async () => {
  const { openStore, tick } = await import("./helpers");
  const { displayColumns } = await import("../../src/grid/columns");
  const { store, id } = await openStore(100);
  await tick(30);
  const tab = store.tab(id);
  const name = displayColumns(tab.state.columns)[3]!;
  const fitted = tab.bestFit(name, true); // the open-time (automatic) call
  tab.resizeColumn(name, 333); // the drag lands while the sample is awaited
  await fitted;
  expect(tab.state.columns.widths[name]).toBe(333);
  await tab.bestFit(name); // an explicit Best Fit afterwards still applies
  expect(tab.state.columns.widths[name]).not.toBe(333);
});

it("an explicit Best Fit always applies and supersedes an automatic one still sampling", async () => {
  const { openStore, tick } = await import("./helpers");
  const { displayColumns } = await import("../../src/grid/columns");
  const { store, id } = await openStore(100);
  await tick(30);
  const tab = store.tab(id);
  const name = displayColumns(tab.state.columns)[3]!;
  await tab.bestFit(name);
  const fit = tab.state.columns.widths[name]!;
  tab.resizeColumn(name, fit + 111);
  const auto = tab.bestFit(name, true);
  const explicit = tab.bestFit(name);
  tab.resizeColumn(name, fit + 222); // a drag while both sample
  await auto;
  await explicit;
  expect(tab.state.columns.widths[name]).toBe(fit); // the explicit call wrote; the automatic one wrote nothing
});

// Glide reports a hover only when the cell changes, not when isEdge does, so the grid must decide
// "resize or group drag" from the press itself.
type DragEvt = { col: number; phase: string };
async function pressAndDragOut(setup: number[], press: number) {
  const seen: DragEvt[] = [];
  const p: GridAdapterProps = {
    columns: [0, 1, 2].map((i) => ({ id: `c${i}`, title: `c${i}`, width: 150, ty: "text" as const })),
    pinnedCount: 0, rowCount: 50, rowHeight: 24, headerHeight: 26, width: W, height: H, dark: false,
    getCell: () => ({ kind: "text", text: "x", align: "left" }),
    selection: { focus: null, edge: null, ranges: [] },
    onSelectionChange: () => {}, onKey: () => undefined, onVisibleRows: () => {}, onHeaderClick: () => {},
    onHeaderMenu: () => {}, onHeaderFilter: () => {}, tooltip: () => undefined, onColumnResize: () => {}, onColumnMove: () => {},
    onHeaderDrag: (e) => seen.push({ col: e.col, phase: e.phase }),
  };
  const { container } = render(<GlideGrid {...p} />);
  const canvas = container.querySelector("canvas")!;
  await act(async () => { container.querySelector(".dvn-scroller")!.dispatchEvent(new Event("scroll")); });
  for (const x of setup) await act(async () => { ptr("pointermove", canvas, x, 10); });
  await act(async () => { ptr("pointerdown", canvas, press, 10); });
  await act(async () => { ptr("pointermove", canvas, press, -50); }); // up and off the grid
  await act(async () => { ptr("pointermove", canvas, press, -80); });
  await act(async () => { ptr("pointerup", canvas, press, -80); });
  return seen;
}

it("a resize press on column 1's border, reached from inside column 1, never starts a group drag", async () => {
  // hover: x=200 is column 1's body; x=297 is its edge zone (same cell, so Glide reports nothing new)
  const seen = await pressAndDragOut([200, 297], 297);
  expect(seen).toEqual([]);
});

it("a header entered through its edge zone still group-drags from its body", async () => {
  // x=296 is column 1's edge zone (hover cached with edge true); x=220 is its body (same cell, no new report)
  const seen = await pressAndDragOut([296, 220], 220);
  expect(seen.map((s) => s.col)).toEqual(expect.arrayContaining([1]));
  expect(seen.some((s) => s.phase === "drop")).toBe(true);
});

// Glide refreshes hover only on pointermove. After a scroll under a still pointer, the hovered column
// is stale, so the press must find its column from its own position.
async function scrollThenPress(press: number) {
  const seen: DragEvt[] = [];
  const p: GridAdapterProps = {
    columns: [0, 1, 2, 3, 4].map((i) => ({ id: `c${i}`, title: `c${i}`, width: 300, ty: "text" as const })),
    pinnedCount: 0, rowCount: 50, rowHeight: 24, headerHeight: 26, width: W, height: H, dark: false,
    getCell: () => ({ kind: "text", text: "x", align: "left" }),
    selection: { focus: null, edge: null, ranges: [] },
    onSelectionChange: () => {}, onKey: () => undefined, onVisibleRows: () => {}, onHeaderClick: () => {},
    onHeaderMenu: () => {}, onHeaderFilter: () => {}, tooltip: () => undefined, onColumnResize: () => {}, onColumnMove: () => {},
    onHeaderDrag: (e) => seen.push({ col: e.col, phase: e.phase }),
  };
  const { container } = render(<GlideGrid {...p} />);
  const canvas = container.querySelector("canvas")!;
  const scroller = container.querySelector<HTMLElement>(".dvn-scroller")!;
  let left = 0;
  Object.defineProperty(scroller, "scrollLeft", { configurable: true, get: () => left, set: (v: number) => { left = v; } });
  Object.defineProperty(scroller, "scrollWidth", { configurable: true, get: () => 1500 });
  await act(async () => { scroller.dispatchEvent(new Event("scroll")); });
  await act(async () => { ptr("pointermove", canvas, 400, 10); }); // hover column 1
  left = 300; // one column right; the pointer has not moved
  await act(async () => { scroller.dispatchEvent(new Event("scroll")); });
  await act(async () => { ptr("pointerdown", canvas, press, 10); });
  await act(async () => { ptr("pointermove", canvas, press, -50); });
  await act(async () => { ptr("pointermove", canvas, press, -80); });
  await act(async () => { ptr("pointerup", canvas, press, -80); });
  return seen;
}

it("after a scroll under a still pointer, a press on the new column's border resizes and groups nothing", async () => {
  // Scrolled one column, column 2 spans 300..600; its right border is at 600.
  expect(await scrollThenPress(598)).toEqual([]);
});

it("after a scroll under a still pointer, a body press drags the column under it, not the stale one", async () => {
  const seen = await scrollThenPress(450); // column 2's body
  expect(seen.length).toBeGreaterThan(0);
  expect(new Set(seen.map((s) => s.col))).toEqual(new Set([2]));
});

it("an explicit Best Fit on one column does not stop the automatic one from fitting the others", async () => {
  const { openStore, tick } = await import("./helpers");
  const { displayColumns } = await import("../../src/grid/columns");
  const { store, id } = await openStore(100);
  await tick(30);
  const tab = store.tab(id);
  const [a, b] = [displayColumns(tab.state.columns)[3]!, displayColumns(tab.state.columns)[4]!];
  await tab.bestFit([a, b]);
  const fit = { a: tab.state.columns.widths[a]!, b: tab.state.columns.widths[b]! };
  tab.resizeColumn(a, fit.a + 111);
  tab.resizeColumn(b, fit.b + 111);
  const auto = tab.bestFit([a, b], true); // open-time: both columns
  const explicit = tab.bestFit([a]); // the user picks Best Fit on a before either lands
  await auto;
  await explicit;
  expect(tab.state.columns.widths[a]).toBe(fit.a);
  expect(tab.state.columns.widths[b]).toBe(fit.b);
});

// A frozen column is drawn over the scrolled ones; a press there belongs to the frozen column.
it("with a pinned column and a partial scroll, a press on the pinned column drags that column, not the one beneath", async () => {
  const seen: DragEvt[] = [];
  const p: GridAdapterProps = {
    // Column 0 is frozen (0..300); the rest scroll beneath it.
    columns: [0, 1, 2, 3, 4].map((i) => ({ id: `c${i}`, title: `c${i}`, width: 300, ty: "text" as const })),
    pinnedCount: 2, rowCount: 50, rowHeight: 24, headerHeight: 26, width: W, height: H, dark: false,
    getCell: () => ({ kind: "text", text: "x", align: "left" }),
    selection: { focus: null, edge: null, ranges: [] },
    onSelectionChange: () => {}, onKey: () => undefined, onVisibleRows: () => {}, onHeaderClick: () => {},
    onHeaderMenu: () => {}, onHeaderFilter: () => {}, tooltip: () => undefined, onColumnResize: () => {}, onColumnMove: () => {},
    onHeaderDrag: (e) => seen.push({ col: e.col, phase: e.phase }),
  };
  const { container } = render(<GlideGrid {...p} />);
  const canvas = container.querySelector("canvas")!;
  const scroller = container.querySelector<HTMLElement>(".dvn-scroller")!;
  let left = 0;
  Object.defineProperty(scroller, "scrollLeft", { configurable: true, get: () => left, set: (v: number) => { left = v; } });
  Object.defineProperty(scroller, "scrollWidth", { configurable: true, get: () => 1500 });
  left = 450; // half a column: a scrolled column's bounds now overlap the frozen ones
  await act(async () => { scroller.dispatchEvent(new Event("scroll")); });
  // x=400 is inside frozen column 1 (300..600; column 0 is the indicator slot, which never drags).
  const steps: Array<[string, number, number]> = [["pointerdown", 400, 10], ["pointermove", 400, -50], ["pointermove", 400, -80], ["pointerup", 400, -80]];
  for (const [t, x, y] of steps) await act(async () => { ptr(t, canvas, x, y); });
  expect(seen.length).toBeGreaterThan(0);
  expect(new Set(seen.map((s) => s.col))).toEqual(new Set([1]));
});

it("a width dragged during an automatic Best Fit keeps that column only; the other columns still fit", async () => {
  const { openStore, tick } = await import("./helpers");
  const { displayColumns } = await import("../../src/grid/columns");
  const { store, id } = await openStore(100);
  await tick(30);
  const tab = store.tab(id);
  const [a, b] = [displayColumns(tab.state.columns)[3]!, displayColumns(tab.state.columns)[4]!];
  await tab.bestFit([a, b]);
  const fit = { a: tab.state.columns.widths[a]!, b: tab.state.columns.widths[b]! };
  tab.resizeColumn(b, fit.b + 111); // b is off-fit when the auto run starts
  const auto = tab.bestFit([a, b], true);
  tab.resizeColumn(a, fit.a + 222); // the drag lands while it samples
  await auto;
  expect(tab.state.columns.widths[a]).toBe(fit.a + 222);
  expect(tab.state.columns.widths[b]).toBe(fit.b);
});
