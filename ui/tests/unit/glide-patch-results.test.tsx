// The Glide row-height patch must give the SAME RESULTS as Glide's own loops (patches/README.md).
// A patched hunk is an optimization; a wrong sign or a row of offset would draw cells in the wrong
// place without any call-count test noticing. So each of the four hunks is checked against Glide's
// original logic over random sparse sets of tall rows:
//
// - computeBounds, blitLastFrame: called directly. The reference is the same function given a plain
//   row-height function (no `.index`), which takes Glide's untouched loop, plus a naive model.
// - processArgs (the first visible row) and the total height: rendered through the real DataEditor,
//   once with a plain function and once with a function carrying the index; every reported visible
//   region, translate, and the scroll height must be identical.
//
// The one place the original loop is wrong, computeBounds for a row above cellYOffset (it sums the
// wrong rows), is checked against the naive exact sum instead; the patch returns the exact value.

import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { fileURLToPath, pathToFileURL } from "node:url";
import DataEditor, { GridCellKind } from "@glideapps/glide-data-grid";
import { buildRowHeightIndex, rowHeightFn, type RowHeightIndex } from "../../src/grid/rowHeightIndex";

const BASE = 24;
const W = 900;
const H = 600;
const HEADER = 26;

afterEach(cleanup);

/** mulberry32: a seeded generator, so a failure names a seed that reproduces it. */
function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** A random sparse tall-row set: `density` of the rows are 2 to 7 lines tall; the first and last rows
 * are tall in some sets, since the edges are where an off-by-one hides. */
function randomTall(rows: number, density: number, rand: () => number, edges: boolean) {
  const picked: number[] = [];
  for (let r = 0; r < rows; r++) if (rand() < density || (edges && (r === 0 || r === rows - 1))) picked.push(r);
  return { rows: Uint32Array.from(picked), lines: Uint16Array.from(picked.map(() => 2 + Math.floor(rand() * 6))) };
}

interface Model { rows: number; ix: RowHeightIndex; heights: number[]; plain: (r: number) => number; indexed: ReturnType<typeof rowHeightFn> }

function model(rows: number, density: number, seed: number, edges = false): Model {
  const rand = rng(seed);
  const tall = randomTall(rows, density, rand, edges);
  const ix = buildRowHeightIndex(rows, BASE, tall);
  const heights = Array.from({ length: rows }, (_, r) => ix.heightOf(r));
  return { rows, ix, heights, plain: (r) => heights[r]!, indexed: rowHeightFn(ix) };
}

const sumHeights = (m: Model, from: number, to: number) => {
  let s = 0;
  for (let r = from; r < to; r++) s += m.heights[r]!;
  return s;
};

// Density 0 (no tall rows), sparse, medium, and dense sets, with and without tall edge rows.
const SETS: Array<[density: number, seed: number, edges: boolean]> = [
  [0, 1, false], [0.002, 2, false], [0.002, 3, true], [0.01, 4, false], [0.05, 5, true],
  [0.2, 6, false], [0.5, 7, true], [1, 8, false], [0.03, 9, false], [0.03, 10, true], [0.15, 11, true], [0.0005, 12, true],
];
const ROWS = 3000;

// ---- computeBounds and blitLastFrame, called directly -----------------------------------------

type ComputeBounds = (...a: unknown[]) => { x: number; y: number; width: number; height: number };
type BlitLastFrame = (...a: unknown[]) => { regions: { x: number; y: number; width: number; height: number }[] };
let computeBounds: ComputeBounds;
let blitLastFrame: BlitLastFrame;

beforeAll(async () => {
  const dir = fileURLToPath(import.meta.resolve("@glideapps/glide-data-grid")).replace(/index\.js$/, "");
  const load = (f: string) => import(/* @vite-ignore */ pathToFileURL(dir + f).href);
  computeBounds = (await load("internal/data-grid/render/data-grid-lib.js")).computeBounds;
  blitLastFrame = (await load("internal/data-grid/render/data-grid-render.blit.js")).blitLastFrame;
  // Layout stubs for the DataEditor renders below.
  class RO {
    constructor(private cb: (e: unknown[]) => void) {}
    observe() { this.cb([{ contentRect: { width: W, height: H } }]); }
    unobserve() {}
    disconnect() {}
  }
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = RO;
  const size = (name: string, v: number) => Object.defineProperty(HTMLElement.prototype, name, { configurable: true, get: () => v });
  size("clientWidth", W); size("clientHeight", H); size("offsetWidth", W); size("offsetHeight", H);
  HTMLElement.prototype.getBoundingClientRect = () => ({ x: 0, y: 0, left: 0, top: 0, right: W, bottom: H, width: W, height: H, toJSON() {} }) as DOMRect;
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

const COLS = [{ width: 100 }, { width: 100 }];

function bounds(m: Model, fn: unknown, row: number, cellYOffset: number) {
  // computeBounds(col, row, width, height, groupHeaderHeight, totalHeaderHeight, cellXOffset, cellYOffset,
  //   translateX, translateY, rows, freezeColumns, freezeTrailingRows, mappedColumns, rowHeight)
  return computeBounds(1, row, W, 100_000, 0, HEADER, 0, cellYOffset, 0, 0, m.rows, 0, 0, COLS, fn);
}

describe("computeBounds: the patched walk gives Glide's results", () => {
  for (const [density, seed, edges] of SETS) {
    it(`density ${density}, seed ${seed}${edges ? ", tall edge rows" : ""}`, () => {
      const m = model(ROWS, density, seed, edges);
      const rand = rng(seed * 7919);
      const offsets = [0, 1, m.rows - 1, ...Array.from({ length: 40 }, () => Math.floor(rand() * m.rows))];
      for (const off of offsets) {
        const rowsToCheck = [off, off + 1, m.rows - 1, ...Array.from({ length: 12 }, () => Math.floor(rand() * m.rows))];
        for (const row of rowsToCheck) {
          if (row < 0 || row >= m.rows) continue;
          const patched = bounds(m, m.indexed, row, off);
          const where = `row ${row} from cellYOffset ${off}`;
          if (row >= off) {
            // Glide's original loop, given a function without `.index`, and the naive sum agree with the patch.
            const original = bounds(m, m.plain, row, off);
            expect(patched, where).toEqual(original);
            expect(patched.y, where).toBe(HEADER + sumHeights(m, off, row));
          } else {
            // Above the first visible row the original sums the wrong rows (README); the patch is exact.
            expect(patched.y, where).toBe(HEADER - sumHeights(m, row, off));
          }
          expect(patched.height, where).toBe(m.heights[row]! + 1);
        }
      }
    });
  }
});

/** A canvas context that records the blit. */
function blitCtx() {
  const calls: unknown[][] = [];
  const ctx = { imageSmoothingEnabled: true, setTransform() {}, scale() {}, drawImage: (...a: unknown[]) => { calls.push(a); } };
  return { ctx, calls };
}

function blit(m: Model, fn: unknown, from: number, to: number, ty: [number, number]) {
  const { ctx, calls } = blitCtx();
  const last = { cellXOffset: 0, cellYOffset: from, translateX: 0, translateY: ty[0] };
  // blitLastFrame(ctx, blitSource, blitSourceScroll, targetScroll, last, cellXOffset, cellYOffset, translateX, translateY,
  //   freezeTrailingRows, width, height, rows, totalHeaderHeight, dpr, mappedColumns, effectiveCols, getRowHeight, doubleBuffer)
  const r = blitLastFrame(ctx, {}, undefined, undefined, last, 0, to, 0, ty[1], 0, W, 4000, m.rows, HEADER, 1, [], [], fn, false);
  return { regions: r.regions, draw: calls[0] };
}

describe("blitLastFrame: the patched deltaY gives Glide's results", () => {
  for (const [density, seed, edges] of SETS) {
    it(`density ${density}, seed ${seed}${edges ? ", tall edge rows" : ""}`, () => {
      const m = model(ROWS, density, seed, edges);
      const rand = rng(seed * 104729);
      let drew = 0;
      for (let i = 0; i < 60; i++) {
        const from = Math.floor(rand() * m.rows);
        const to = Math.max(0, Math.min(m.rows - 1, from + Math.floor(rand() * 13) - 6));
        const ty: [number, number] = [Math.floor(rand() * 5) - 2, Math.floor(rand() * 5) - 2];
        const where = `from ${from} to ${to} translate ${ty}`;
        const patched = blit(m, m.indexed, from, to, ty);
        const original = blit(m, m.plain, from, to, ty);
        expect(patched, where).toEqual(original);
        // The naive model: scrolling down by n rows moves the pixels up by the heights of those rows.
        const rowsMoved = sumHeights(m, Math.min(from, to), Math.max(from, to));
        const deltaY = (to > from ? -rowsMoved : rowsMoved) + ty[1] - ty[0];
        if (patched.draw) {
          drew++;
          const d = patched.draw as number[];
          // drawImage(source, sx, sy, sw, sh, dx, dy, dw, dh): deltaY < 0 reads from -deltaY below the header.
          if (deltaY < 0) expect(d[2], where).toBe(-deltaY + HEADER + 1);
          else if (deltaY > 0) expect(d[6], where).toBe(deltaY + HEADER + 1);
        }
      }
      expect(drew).toBeGreaterThan(0); // the generated scrolls reach the blit path
    });
  }
});

// ---- processArgs and the total height, through the real DataEditor ----------------------------

interface Seen { range: { x: number; y: number; width: number; height: number }; tx: number; ty: number }

async function scrolled(fn: unknown, rows: number, tops: number[], smooth: boolean, total: number) {
  const seen: Seen[] = [];
  const { container, unmount } = render(
    <DataEditor
      columns={[0, 1, 2].map((i) => ({ id: `c${i}`, title: `c${i}`, width: 150 }))}
      rows={rows}
      rowHeight={fn as (r: number) => number}
      headerHeight={HEADER}
      width={W}
      height={H}
      smoothScrollY={smooth}
      getCellContent={() => ({ kind: GridCellKind.Text, data: "x", displayData: "x", allowOverlay: false })}
      onVisibleRegionChanged={(range, tx, ty) => { seen.push({ range: { ...range }, tx, ty }); }}
    />,
  );
  const scroller = container.querySelector<HTMLElement>(".dvn-scroller")!;
  const padders = Array.from(container.querySelectorAll<HTMLElement>(".dvn-stack > div")).reduce((s, d) => s + parseFloat(d.style.height || "0"), 0);
  let top = 0;
  Object.defineProperty(scroller, "scrollTop", { configurable: true, get: () => top, set: (v: number) => { top = v; } });
  Object.defineProperty(scroller, "scrollHeight", { configurable: true, get: () => total + HEADER });
  for (const t of tops) {
    top = t;
    await act(async () => { scroller.dispatchEvent(new Event("scroll")); });
  }
  unmount();
  return { seen, padders };
}

describe("processArgs and the total height: the patched hunks give Glide's results", () => {
  for (const smooth of [false, true]) {
    for (const [density, seed, edges] of SETS) {
      it(`${smooth ? "smooth" : "row-snapped"} scroll, density ${density}, seed ${seed}${edges ? ", tall edge rows" : ""}`, async () => {
        const rows = 1500;
        const m = model(rows, density, seed, edges);
        const total = m.ix.total;
        const rand = rng(seed * 31 + (smooth ? 1 : 0));
        const maxTop = Math.max(0, total + HEADER - H);
        // Tops at the very start and end, at row boundaries and a pixel either side of them, and at random.
        const tops = [0, 1, maxTop, maxTop - 1];
        for (let i = 0; i < 14; i++) {
          const r = Math.floor(rand() * rows);
          const y = m.ix.yOf(r);
          tops.push(Math.max(0, Math.min(maxTop, y - 1)), Math.max(0, Math.min(maxTop, y)), Math.max(0, Math.min(maxTop, y + 1 + Math.floor(rand() * 20))));
          tops.push(Math.floor(rand() * (maxTop + 1)));
        }
        const patched = await scrolled(m.indexed, rows, tops, smooth, total);
        const original = await scrolled(m.plain, rows, tops, smooth, total);
        expect(patched.seen.length).toBeGreaterThan(3);
        expect(patched.seen).toEqual(original.seen);
        // Total scroll height: header plus every row, the same with the index as with the O(rows) sum.
        expect(original.padders).toBe(HEADER + sumHeights(m, 0, rows));
        expect(patched.padders).toBe(original.padders);
      });
    }
  }
});
