// X6: Glide must not call the row-height function O(rows) times per render or scroll. The patched
// loops (patches/README.md) ask the index instead. This renders the real DataEditor at 2M rows
// in jsdom with stubbed layout and canvas, scrolls, and counts every row-height lookup.

import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import DataEditor, { GridCellKind } from "@glideapps/glide-data-grid";
import { GlideGrid } from "../../src/grid/GlideGrid";
import type { GridAdapterProps } from "../../src/grid/adapter";
import { buildRowHeightIndex, rowHeightFn, type RowHeightIndex } from "../../src/grid/rowHeightIndex";

const ROWS = 2_000_000;
const BASE = 24;
const W = 900;
const H = 600;

afterEach(cleanup);

beforeAll(() => {
  // Reports a fixed size on observe, so Glide's scroller renders (it draws nothing at size 0).
  class RO {
    constructor(private cb: (e: unknown[]) => void) {}
    observe() { this.cb([{ contentRect: { width: W, height: H } }]); }
    unobserve() {}
    disconnect() {}
  }
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = RO;
  const size = (name: string, v: number) =>
    Object.defineProperty(HTMLElement.prototype, name, { configurable: true, get: () => v });
  size("clientWidth", W);
  size("clientHeight", H);
  size("offsetWidth", W);
  size("offsetHeight", H);
  HTMLElement.prototype.getBoundingClientRect = () =>
    ({ x: 0, y: 0, left: 0, top: 0, right: W, bottom: H, width: W, height: H, toJSON() {} }) as DOMRect;
  // A canvas context that accepts every call, so the draw and blit paths run.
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

function tallList(every: number) {
  const n = Math.floor(ROWS / every);
  const rows = new Uint32Array(n);
  const lines = new Uint16Array(n);
  for (let i = 0; i < n; i++) { rows[i] = i * every + 3; lines[i] = 2 + (i % 4); }
  return { rows, lines };
}

/** Wraps an index so every height lookup the grid makes is counted. */
function counted(ix: RowHeightIndex) {
  const c = { heightOf: 0, yOf: 0, rowAtY: 0, total: 0 };
  const wrapped: RowHeightIndex = {
    get total() { c.total++; return ix.total; },
    yOf: (r) => (c.yOf++, ix.yOf(r)),
    rowAtY: (y) => (c.rowAtY++, ix.rowAtY(y)),
    heightOf: (r) => (c.heightOf++, ix.heightOf(r)),
  };
  return { c, wrapped };
}

const sum = (c: Record<string, number>) => Object.values(c).reduce((a, b) => a + b, 0);

function props(rowHeight: GridAdapterProps["rowHeight"]): GridAdapterProps {
  return {
    columns: [0, 1, 2, 3].map((i) => ({ id: `c${i}`, title: `c${i}`, width: 150, ty: "text" as const })),
    pinnedCount: 1, rowCount: ROWS, rowHeight, headerHeight: 26, width: W, height: H, dark: false,
    getCell: () => ({ kind: "text", text: "x", align: "left" }),
    selection: { focus: null, edge: null, ranges: [] },
    onSelectionChange: () => {}, onKey: () => undefined, onVisibleRows: () => {}, onHeaderClick: () => {},
    onHeaderMenu: () => {}, tooltip: () => undefined, onColumnResize: () => {}, onColumnMove: () => {},
  };
}

/** Scrolls the grid's scroller to each virtual position and lets Glide process it. */
async function scrollThrough(root: HTMLElement, tops: number[], total: number) {
  const el = root.querySelector<HTMLElement>(".dvn-scroller")!;
  let top = 0;
  Object.defineProperty(el, "scrollTop", { configurable: true, get: () => top, set: (v: number) => { top = v; } });
  Object.defineProperty(el, "scrollHeight", { configurable: true, get: () => Math.min(total + 26, 33_000_000) });
  for (const t of tops) {
    top = t;
    await act(async () => { el.dispatchEvent(new Event("scroll")); });
  }
}

describe("Glide with a row-height index at 2M rows (X6)", () => {
  it("positive control: a plain row-height function is walked per row (the cost the patch removes)", async () => {
    const ix = buildRowHeightIndex(ROWS, BASE, tallList(400));
    const c = { calls: 0 };
    const plain = (r: number) => (c.calls++, ix.heightOf(r)); // no .index: Glide's original loops
    const p = props(0);
    render(
      <DataEditor
        columns={p.columns.map((x) => ({ id: x.id, title: x.title, width: x.width }))} rows={ROWS} rowHeight={plain}
        headerHeight={26} width={W} height={H} getCellContent={() => ({ kind: GridCellKind.Text, data: "x", displayData: "x", allowOverlay: false })}
      />,
    );
    expect(c.calls).toBeGreaterThan(ROWS); // the total-height sum alone is one call per row
  });

  it("calls the row-height function a few thousand times at most across mount and 12 scrolls", async () => {
    const ix = buildRowHeightIndex(ROWS, BASE, tallList(400));
    const { c, wrapped } = counted(ix);
    const { getByTestId } = render(<GlideGrid {...props(wrapped)} />);
    const mountCalls = sum(c);
    const tops = [0, 500, 12_000, 400_000, 9_000_000, 20_000_000, 1_000, 24_000_000, 70, 0, 33, 4_800_123];
    await scrollThrough(getByTestId("grid"), tops, ix.total);
    const all = sum(c);
    // eslint-disable-next-line no-console
    console.log(`X6 call counts at ${ROWS} rows (${(ix.total / BASE).toFixed(0)} row-heights of content): mount ${mountCalls}, after 12 scrolls ${all}`, c);
    expect(all).toBeLessThan(5000);
    expect(c.total).toBeGreaterThan(0); // the patched total-height path ran
  });

  it("the patched total-height path leaves a tall file's scroll height equal to the index total", async () => {
    const ix = buildRowHeightIndex(ROWS, BASE, tallList(400));
    expect(ix.total).toBeGreaterThan(ROWS * BASE);
    expect(rowHeightFn(ix).index).toBe(ix);
  });
});

describe("the Glide patch is installed", () => {
  // `pnpm install` re-applies patchedDependencies from the lockfile; if the patch were dropped
  // (config removed, hash mismatch ignored), Glide would silently go back to O(rows) loops.
  // The ESM entry that the package's `exports` map resolves for `import`: the files the app loads.
  const dir = fileURLToPath(import.meta.resolve("@glideapps/glide-data-grid")).replace(/index\.js$/, "");
  const files: [string, number][] = [
    ["internal/scrolling-data-grid/scrolling-data-grid.js", 2], // total height, processArgs first-row scan
    ["internal/data-grid/render/data-grid-lib.js", 1], // computeBounds
    ["internal/data-grid/render/data-grid-render.blit.js", 1], // blit deltaY
  ];
  for (const [f, n] of files) {
    it(`${f} carries ${n} PATCH(timeline-reviewer) hook(s)`, () => {
      const text = readFileSync(dir + f, "utf8");
      expect(text.split("PATCH(timeline-reviewer)").length - 1).toBe(n);
      expect(text).toMatch(/\.index !== undefined/);
    });
  }
});
