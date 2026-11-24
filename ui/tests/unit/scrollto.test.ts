// : the target of ⌘N and ⌘G. The scroll offset comes from the row-height index in CSS px,
// so tall Zone rows are measured as drawn and the device pixel ratio never enters.
import { afterEach, describe, expect, it } from "vitest";
import { buildRowHeightIndex, scrollTopForRow } from "../../src/grid/rowHeightIndex";

const BASE = 24;
const dpr = window.devicePixelRatio;
afterEach(() => Object.defineProperty(window, "devicePixelRatio", { configurable: true, value: dpr }));

// Rows 100 and 300 are 4 lines tall, rows 700 and 701 are 3 lines: variable heights as in MFT.
const tall = { rows: Uint32Array.from([100, 300, 700, 701]), lines: Uint16Array.from([4, 4, 3, 3]) };
const idx = buildRowHeightIndex(10_000, BASE, tall);
const target = (row: number, scrollTop: number, viewport = 960) =>
  scrollTopForRow(row, idx.yOf(row), idx.heightOf(row), scrollTop, viewport, idx.total);

describe("scrollTopForRow", () => {
  it("keeps the scroll position when the row is fully visible", () => {
    expect(target(5, 0)).toBe(0);
    const y = idx.yOf(60);
    expect(target(60, y - 100)).toBe(y - 100);
  });

  it("a row far below lands in the middle of the window, measured with the tall rows above it", () => {
    // Line 780 = row 779: 4 + 4... rows 100, 300, 700, 701 add 3 + 3 + 2 + 2 = 10 extra lines above it.
    const y = 779 * BASE + 10 * BASE;
    expect(idx.yOf(779)).toBe(y);
    const t = target(779, 0);
    expect(t).toBe(Math.round(y + BASE / 2 - 480));
    // The row sits inside the window it scrolled to, nowhere near twice as far.
    expect(y).toBeGreaterThanOrEqual(t);
    expect(y + BASE).toBeLessThanOrEqual(t + 960);
    expect(t).toBeLessThan(2 * 779 * BASE / 1.5);
  });

  it("a row just below scrolls the least distance; just above too", () => {
    const y = idx.yOf(50);
    expect(target(50, y - 1000)).toBe(y + BASE - 960);
    expect(target(50, y + 100)).toBe(y);
  });

  it("a tall row that does not fit is centred; the end clamps to the total height", () => {
    expect(target(100, 0, 60)).toBe(Math.round(idx.yOf(100) + idx.heightOf(100) / 2 - 30));
    expect(target(9999, 0)).toBe(idx.total - 960);
    expect(target(0, 5000)).toBe(0);
  });

  it("is the same at devicePixelRatio 2 (CSS px in, CSS px out)", () => {
    const at1 = target(779, 0);
    Object.defineProperty(window, "devicePixelRatio", { configurable: true, value: 2 });
    expect(target(779, 0)).toBe(at1);
  });
});
