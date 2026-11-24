// : above ~1.4M rows Glide's InfiniteScroller caps the DOM height and keeps a separate
// virtual Y (a DOM move over 2,000 px, or onto either end, maps by percentage; a smaller one moves the
// virtual Y 1:1). This replays that onScroll formula (infinite-scroller.tsx) around the scroll
// target GlideGrid computes (scrollTopForRow, then domScrollSteps) and checks the target row is drawn.
import { describe, expect, it } from "vitest";
import { BROWSER_MAX_DIV_HEIGHT, domScrollSteps, scrollTopForRow } from "../../src/grid/rowHeightIndex";

const RH = 24;
const HDR = 26;
const CLIENT = 826;

class GlideScroller {
  readonly virtHeight: number;
  readonly domHeight: number;
  domTop = 0;
  virtualY = 0;
  private lastY = 0;
  constructor(readonly rows: number) {
    this.virtHeight = rows * RH + HDR;
    this.domHeight = Math.min(this.virtHeight, BROWSER_MAX_DIV_HEIGHT);
  }
  get domRange() { return this.domHeight - CLIENT; }
  /** The browser clamps the write, then fires a scroll event; this is Glide's onScroll. */
  write(top: number) {
    const newY = Math.min(Math.max(0, top), this.domRange);
    this.domTop = newY;
    const delta = this.lastY - newY;
    this.lastY = newY;
    if (this.domRange > 0 && this.virtHeight > this.domHeight + 5) {
      if (Math.abs(delta) > 2000 || newY === 0 || newY === this.domRange) {
        this.virtualY = Math.max(0, Math.min(1, newY / this.domRange)) * (this.virtHeight - CLIENT);
      } else this.virtualY -= delta;
    } else this.virtualY = newY;
    this.virtualY = Math.max(0, Math.min(this.virtualY, this.virtHeight - CLIENT));
  }
  /** What GlideGrid.scrollRowIntoView does for `row`. */
  jumpTo(row: number) {
    const hybrid = this.virtHeight > this.domHeight + 5;
    const current = hybrid ? Math.floor(this.virtualY / RH) * RH : this.domTop; // yOf(region.y)
    const target = scrollTopForRow(row, row * RH, RH, current, CLIENT - HDR, this.rows * RH, hybrid ? 2 * RH : 0);
    // Each write is its own scroll event (GlideGrid waits frames between them).
    for (const top of domScrollSteps(target, current, this.domTop, this.domHeight, this.virtHeight, CLIENT)) this.write(top);
  }
  /** Gets to `row` the way a scrollbar drag does, so the DOM and virtual positions agree with Glide. */
  dragTo(row: number) { this.write(Math.min(this.domRange, (row * RH / (this.virtHeight - CLIENT)) * this.domRange)); }
  drawn() { return [Math.floor(this.virtualY / RH), Math.floor((this.virtualY + CLIENT - HDR) / RH) - 1] as const; }
}

function expectDrawn(g: GlideScroller, row: number, label: string) {
  const [first, last] = g.drawn();
  expect(first <= row && row <= last, `${label}: row ${row} not in ${first}..${last}`).toBe(true);
}

describe("scroll target in Glide's hybrid scroller", () => {
  for (const rows of [5_000, 1_000_000, 2_000_000, 25_000_000]) {
    it(`${rows} rows: jumps from the top land on the target`, () => {
      for (const t of [0, 3, 779, Math.floor(rows / 4), Math.floor(rows / 2), rows - 20, rows - 1]) {
        const g = new GlideScroller(rows);
        g.jumpTo(t);
        expectDrawn(g, t, `from top to ${t}`);
      }
    });

    it(`${rows} rows: jumps from mid-file land on the target, near and far`, () => {
      const mid = Math.floor(rows / 2);
      for (const t of [mid + 5, mid + 182, mid + 300, mid - 40, 10, rows - 1, Math.floor(rows * 0.8)]) {
        if (t >= rows || t < 0) continue;
        const g = new GlideScroller(rows);
        g.dragTo(mid);
        g.jumpTo(t);
        expectDrawn(g, t, `from ${mid} to ${t}`);
      }
    });

    it(`${rows} rows: a chain of jumps keeps landing (state carries between them)`, () => {
      const g = new GlideScroller(rows);
      let at = 0;
      for (const f of [0.5, 0.5003, 0.9, 0.1, 0.1001, 0.99999, 0, 0.5]) {
        const t = Math.min(rows - 1, Math.floor(rows * f));
        g.jumpTo(t);
        expectDrawn(g, t, `chain ${at} -> ${t}`);
        at = t;
      }
    });
  }

  it("random starts and targets, 1.5M to 25M rows, near and far, always land", () => {
    let seed = 12345;
    const rnd = () => (seed = (seed * 1664525 + 1013904223) >>> 0) / 2 ** 32;
    for (let k = 0; k < 600; k++) {
      const rows = Math.floor(1_500_000 + rnd() * 23_500_000);
      const g = new GlideScroller(rows);
      const start = Math.floor(rnd() * rows);
      g.dragTo(start);
      const near = rnd() < 0.5;
      const t = Math.min(rows - 1, Math.max(0, near ? start + Math.floor((rnd() - 0.5) * 8000) : Math.floor(rnd() * rows)));
      g.jumpTo(t);
      expectDrawn(g, t, `rows=${rows} ${start} -> ${t}`);
    }
  });

  it("the user's case: 2M rows, Line 1,050,218 to the tagged row 182 lines below", () => {
    const g = new GlideScroller(2_000_000);
    g.dragTo(1_050_217);
    g.jumpTo(1_050_399);
    expectDrawn(g, 1_050_399, "1,050,399-row case");
  });

  it("the old CSS-px write misses at 2M rows (the bug this guards)", () => {
    const g = new GlideScroller(2_000_000);
    g.dragTo(1_050_217);
    const cur = g.domTop;
    g.write(scrollTopForRow(1_050_399, 1_050_399 * RH, RH, cur, CLIENT - HDR, 2_000_000 * RH));
    const [first, last] = g.drawn();
    expect(first <= 1_050_399 && 1_050_399 <= last).toBe(false);
  });
});
