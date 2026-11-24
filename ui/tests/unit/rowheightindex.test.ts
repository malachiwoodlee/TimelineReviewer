import { describe, expect, it } from "vitest";
import { buildRowHeightIndex, mergeTallRows, rowHeightFn, type TallRowList } from "../../src/grid/rowHeightIndex";

const BASE = 24;

// A small seeded generator (mulberry32): property tests without a new package.
function rng(seed: number) {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function randomTall(rand: () => number, rowCount: number, density: number): TallRowList {
  const rows: number[] = [];
  const lines: number[] = [];
  for (let r = 0; r < rowCount; r++) {
    if (rand() < density) {
      rows.push(r);
      lines.push(2 + Math.floor(rand() * rand() * 40));
    }
  }
  return { rows: Uint32Array.from(rows), lines: Uint16Array.from(lines) };
}

/** The obvious O(n) model every index answer is checked against. */
function naive(rowCount: number, t: TallRowList) {
  const h = new Array<number>(rowCount).fill(BASE);
  t.rows.forEach((r, i) => { if (r < rowCount) h[r] = BASE * t.lines[i]!; });
  const top = new Array<number>(rowCount + 1).fill(0);
  for (let r = 0; r < rowCount; r++) top[r + 1] = top[r]! + h[r]!;
  return { h, top, total: top[rowCount]! };
}

describe("RowHeightIndex", () => {
  it("is a plain grid when nothing is tall", () => {
    const ix = buildRowHeightIndex(1000, BASE, { rows: new Uint32Array(0), lines: new Uint16Array(0) });
    expect(ix.total).toBe(24_000);
    expect(ix.yOf(10)).toBe(240);
    expect(ix.rowAtY(241)).toBe(10);
    expect(ix.heightOf(999)).toBe(BASE);
  });

  it("matches the naive model on random lists: total, yOf, heightOf, rowAtY, and the round trip", () => {
    for (let seed = 1; seed <= 60; seed++) {
      const rand = rng(seed);
      const rowCount = 1 + Math.floor(rand() * 900);
      const density = [0.001, 0.02, 0.3, 1][seed % 4]!; // sparse through every row tall
      const tall = randomTall(rand, rowCount, density);
      const ix = buildRowHeightIndex(rowCount, BASE, tall);
      const m = naive(rowCount, tall);
      expect(ix.total, `seed ${seed} total`).toBe(m.total);
      for (let r = 0; r <= rowCount; r++) expect(ix.yOf(r), `seed ${seed} yOf(${r})`).toBe(m.top[r]);
      for (let r = 0; r < rowCount; r++) expect(ix.heightOf(r), `seed ${seed} heightOf(${r})`).toBe(m.h[r]);
      for (let r = 0; r < rowCount; r++) {
        const top = m.top[r]!;
        // First pixel, last pixel, and a random pixel of the row all land in it.
        for (const y of [top, top + m.h[r]! - 1, top + Math.floor(rand() * m.h[r]!)]) {
          expect(ix.rowAtY(y), `seed ${seed} rowAtY(${y})`).toBe(r);
        }
        expect(ix.rowAtY(ix.yOf(r))).toBe(r); // round trip
      }
      // Outside the content the answer clamps to the first and last row.
      expect(ix.rowAtY(-5)).toBe(0);
      expect(ix.rowAtY(m.total + 1000)).toBe(rowCount - 1);
    }
  });

  it("crosses prefix-sum block boundaries exactly (64 tall rows per block)", () => {
    const rowCount = 100_000;
    for (const n of [63, 64, 65, 127, 128, 129, 1000]) {
      const rows = Uint32Array.from({ length: n }, (_, i) => i * 97 + 5);
      const lines = Uint16Array.from({ length: n }, (_, i) => 2 + (i % 7));
      const tall = { rows, lines };
      const ix = buildRowHeightIndex(rowCount, BASE, tall);
      const m = naive(rowCount, tall);
      expect(ix.total).toBe(m.total);
      for (const r of [0, 4, 5, 6, 97 * 63 + 5, 97 * 64 + 5, 97 * 64 + 6, 97 * 128 + 5, rowCount - 1, rowCount]) {
        expect(ix.yOf(r), `n ${n} yOf(${r})`).toBe(m.top[r]);
      }
      for (let k = 0; k < 500; k++) {
        const y = (k * 7919 * 31) % m.total;
        const r = ix.rowAtY(y);
        expect(ix.yOf(r) <= y && y < ix.yOf(r) + ix.heightOf(r)).toBe(true);
      }
    }
  });

  it("clamps to the Uint16 line count and ignores tall rows at or past the row count", () => {
    const tall = { rows: Uint32Array.from([1, 5, 50]), lines: Uint16Array.from([65_535, 2, 3]) };
    const ix = buildRowHeightIndex(10, BASE, tall);
    expect(ix.heightOf(1)).toBe(BASE * 65_535);
    expect(ix.total).toBe(10 * BASE + BASE * 65_534 + BASE);
    expect(ix.heightOf(50)).toBe(BASE); // past the end: base
  });

  it("rejects a list that is not strictly increasing", () => {
    const bad = { rows: Uint32Array.from([3, 3]), lines: Uint16Array.from([2, 2]) };
    expect(() => buildRowHeightIndex(10, BASE, bad)).toThrow();
    expect(() => buildRowHeightIndex(10, BASE, { rows: Uint32Array.from([4, 2]), lines: Uint16Array.from([2, 2]) })).toThrow();
  });

  it("builds a 1.25M tall-row index within a few milliseconds and answers 25M-row queries", () => {
    const rowCount = 25_000_000;
    const n = 1_250_000; // 5% of the rows
    const rows = new Uint32Array(n);
    const lines = new Uint16Array(n);
    for (let i = 0; i < n; i++) { rows[i] = i * 20; lines[i] = 3 + (i % 2); }
    const t0 = performance.now();
    const ix = buildRowHeightIndex(rowCount, BASE, { rows, lines });
    const ms = performance.now() - t0;
    // eslint-disable-next-line no-console
    console.log(`X6 index build, ${n} tall rows of ${rowCount}: ${ms.toFixed(2)} ms`);
    expect(ms).toBeLessThan(50); // the design target is 3 ms; the margin absorbs a loaded machine
    const y = ix.yOf(12_345_678);
    expect(ix.rowAtY(y)).toBe(12_345_678);
    expect(ix.rowAtY(ix.total + 1)).toBe(rowCount - 1);
    const q0 = performance.now();
    for (let k = 0; k < 1000; k++) { ix.rowAtY(y + k * 7); ix.yOf(k * 25_000); }
    expect(performance.now() - q0).toBeLessThan(50);
  });

  it("rowHeightFn carries the index for Glide's patched loops", () => {
    const ix = buildRowHeightIndex(10, BASE, { rows: Uint32Array.from([2]), lines: Uint16Array.from([3]) });
    const f = rowHeightFn(ix);
    expect(f.index).toBe(ix);
    expect(f(2)).toBe(72);
    expect(f(3)).toBe(24);
  });
});

describe("mergeTallRows (the largest line count across Zone columns)", () => {
  const L = (rows: number[], lines: number[]): TallRowList => ({ rows: Uint32Array.from(rows), lines: Uint16Array.from(lines) });
  it("takes the max where columns share a row and the union elsewhere", () => {
    const m = mergeTallRows([L([1, 5, 9], [2, 4, 3]), L([5, 7], [6, 2]), L([], [])]);
    expect([...m.rows]).toEqual([1, 5, 7, 9]);
    expect([...m.lines]).toEqual([2, 6, 2, 3]);
  });
  it("passes a single list through and handles none", () => {
    const one = L([2], [3]);
    expect(mergeTallRows([one])).toBe(one);
    expect(mergeTallRows([]).rows.length).toBe(0);
  });
  it("matches a per-row max on random lists", () => {
    const rand = rng(99);
    for (let k = 0; k < 20; k++) {
      const lists = [0, 1, 2].map(() => randomTall(rand, 300, 0.1));
      const want = new Map<number, number>();
      for (const l of lists) l.rows.forEach((r, i) => want.set(r, Math.max(want.get(r) ?? 0, l.lines[i]!)));
      const m = mergeTallRows(lists);
      expect([...m.rows]).toEqual([...want.keys()].sort((a, b) => a - b));
      m.rows.forEach((r, i) => expect(m.lines[i]).toBe(want.get(r)));
    }
  });
});
