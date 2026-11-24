// Row-height index for variable row heights (SPEC section 3.13 "Row heights", G-13, X6).
//
// Rows are `base` px tall unless a Zone column has line breaks, which makes a row `base * lines` px.
// Tall rows are sparse (a sorted list of view row indices and line counts, 6 bytes each on the
// wire), so the index stores only that list plus a block prefix sum of the extra height. Every
// query is a binary search plus at most BLOCK - 1 additions, never a walk over the rows, which is
// what Glide's own height loops do (patches/README.md).

import type { TallRows } from "../ipc/types";

export interface RowHeightIndex {
  /** Sum of every row's height, in px. */
  readonly total: number;
  /** Top of row `r` in px; `yOf(rowCount)` is `total`. Rows past the end extend at `base`. */
  yOf(r: number): number;
  /** The row that contains `y`: the largest r with `yOf(r) <= y`, clamped to [0, rowCount - 1]. */
  rowAtY(y: number): number;
  heightOf(r: number): number;
}

/** Tall rows of one view: strictly increasing row indices and their line counts. */
export type TallRowList = TallRows;

/** Tall rows per prefix-sum block. A power of two; the cap on additions per `yOf`. */
const BLOCK = 64;
const SHIFT = 6;

/** What Glide's `rowHeight` function carries for the patched loops (patches/README.md). */
export type RowHeightFn = ((row: number) => number) & { index: RowHeightIndex };

/** Index of the first element of `a` that is `>= x` (a.length when none). */
function lowerBound(a: Uint32Array, x: number): number {
  let lo = 0;
  let hi = a.length;
  while (lo < hi) {
    const m = (lo + hi) >>> 1;
    if (a[m]! < x) lo = m + 1;
    else hi = m;
  }
  return lo;
}

/**
 * Builds the index. `tall` rows at or past `rowCount` are ignored. The list must be strictly
 * increasing with line counts of 1 or more; the strict wire decoder guarantees that, and this
 * throws on a list that is not, since a bad list would corrupt every y lookup.
 */
export function buildRowHeightIndex(rowCount: number, base: number, tall: TallRowList): RowHeightIndex {
  const { rows, lines } = tall;
  if (rows.length !== lines.length) throw new Error("tall rows and lines differ in length");
  let n = rows.length;
  for (let i = 1; i < n; i++) if (rows[i]! <= rows[i - 1]!) throw new Error("tall rows are not strictly increasing");
  while (n > 0 && rows[n - 1]! >= rowCount) n--;
  const tallRows = n === rows.length ? rows : rows.subarray(0, n);
  const tallLines = n === lines.length ? lines : lines.subarray(0, n);

  // extraBefore(k) = sum of base * (lines - 1) over tall rows [0, k) = blockPre[k >> SHIFT] plus
  // the partial block. `blockPre[b]` covers rows [0, b * BLOCK).
  const blocks = (n >> SHIFT) + 1;
  const blockPre = new Float64Array(blocks);
  let acc = 0;
  for (let i = 0; i < n; i++) {
    if ((i & (BLOCK - 1)) === 0) blockPre[i >> SHIFT] = acc;
    acc += base * (tallLines[i]! - 1);
  }
  if ((n & (BLOCK - 1)) === 0) blockPre[n >> SHIFT] = acc;
  const totalExtra = acc;

  const extraBefore = (k: number): number => {
    let e = blockPre[k >> SHIFT]!;
    for (let i = k & ~(BLOCK - 1); i < k; i++) e += base * (tallLines[i]! - 1);
    return e;
  };
  const yOf = (r: number): number => {
    if (r <= 0) return 0;
    const k = lowerBound(tallRows, r); // tall rows strictly above r
    return r * base + extraBefore(k);
  };
  const heightOf = (r: number): number => {
    const k = lowerBound(tallRows, r);
    return k < n && tallRows[k] === r ? base * tallLines[k]! : base;
  };
  const rowAtY = (y: number): number => {
    if (rowCount <= 0 || y <= 0) return 0;
    // Count the tall rows whose top is at or above y's row start: the first one past y ends the search.
    let lo = 0;
    let hi = n; // answer in [0, n]: how many tall rows have top <= y
    while (lo < hi) {
      const m = (lo + hi) >>> 1;
      const top = tallRows[m]! * base + extraBefore(m);
      if (top <= y) lo = m + 1;
      else hi = m;
    }
    let r: number;
    if (lo === 0) {
      r = Math.floor(y / base);
    } else {
      const i = lo - 1;
      const top = tallRows[i]! * base + extraBefore(i);
      const h = base * tallLines[i]!;
      r = y < top + h ? tallRows[i]! : tallRows[i]! + 1 + Math.floor((y - top - h) / base);
    }
    return Math.min(r, rowCount - 1);
  };
  return { total: rowCount * base + totalExtra, yOf, rowAtY, heightOf };
}

/** The row heights as Glide's `rowHeight` function, carrying the index for the patched loops. */
export function rowHeightFn(index: RowHeightIndex): RowHeightFn {
  const f = ((r: number) => index.heightOf(r)) as RowHeightFn;
  f.index = index;
  return f;
}

/** The largest line count per row across several columns' tall-row lists (a k-way max-merge). */
export function mergeTallRows(lists: readonly TallRowList[]): TallRowList {
  const nonEmpty = lists.filter((l) => l.rows.length > 0);
  if (nonEmpty.length === 0) return { rows: new Uint32Array(0), lines: new Uint16Array(0) };
  if (nonEmpty.length === 1) return nonEmpty[0]!;
  let cap = 0;
  for (const l of nonEmpty) cap += l.rows.length;
  const rows = new Uint32Array(cap);
  const lines = new Uint16Array(cap);
  const at = new Array<number>(nonEmpty.length).fill(0);
  let n = 0;
  for (;;) {
    let min = Infinity;
    for (let j = 0; j < nonEmpty.length; j++) {
      const l = nonEmpty[j]!;
      if (at[j]! < l.rows.length) min = Math.min(min, l.rows[at[j]!]!);
    }
    if (min === Infinity) break;
    let ln = 1;
    for (let j = 0; j < nonEmpty.length; j++) {
      const l = nonEmpty[j]!;
      if (at[j]! < l.rows.length && l.rows[at[j]!] === min) {
        ln = Math.max(ln, l.lines[at[j]!]!);
        at[j] = at[j]! + 1;
      }
    }
    rows[n] = min;
    lines[n] = ln;
    n++;
  }
  return { rows: rows.slice(0, n), lines: lines.slice(0, n) };
}

/**
 * The scrollTop (CSS px) that makes row `row` fully visible. A row already inside the window keeps
 * the current `scrollTop`; one just outside scrolls the least distance (its edge meets the window's
 * edge); one more than a window away lands in the middle. `viewport` is the height of the window
 * the rows show in (the scroller's client height minus the header). `top` and `height` come from the
 * row-height index (or `row * base`), so tall Zone rows are measured as drawn. Pure: every input and
 * the result are CSS px, so the device pixel ratio never enters.
 */
export function scrollTopForRow(row: number, top: number, height: number, scrollTop: number, viewport: number, total: number, margin = 0): number {
  const maxTop = Math.max(0, total - viewport);
  const clamp = (v: number) => Math.min(maxTop, Math.max(0, Math.round(v)));
  // `margin` is the slack an estimated `scrollTop` needs (above the DOM cap the first drawn row's top
  // stands in for it, up to one row early): a row within `margin` of either edge counts as outside,
  // and an outside row centres rather than meeting an edge, so the estimate cannot hide it.
  if (margin > 0) {
    if (top >= scrollTop + margin && top + height <= scrollTop + viewport - margin) return scrollTop;
    return clamp(top + height / 2 - viewport / 2);
  }
  if (top >= scrollTop && top + height <= scrollTop + viewport) return scrollTop;
  const far = top + height < scrollTop - viewport || top > scrollTop + 2 * viewport;
  if (far || height >= viewport) return clamp(top + height / 2 - viewport / 2);
  return clamp(top < scrollTop ? top : top + height - viewport);
}

/** Glide's InfiniteScroller: content taller than this many px is capped in the DOM. */
export const BROWSER_MAX_DIV_HEIGHT = 33_554_400;
/** A scroll event that moves the DOM offset by more than this many px is read as a percentage. */
export const HYBRID_JUMP_PX = 2000;

/**
 * The DOM `scrollTop` writes, in order, that make Glide's scroller show virtual offset `target`.
 * Below the DOM cap (`virtHeight` at most `domHeight`) the offsets are the same number: one write.
 * Above it Glide keeps a virtual Y apart from the DOM offset: a scroll event that moves the DOM offset
 * by more than 2,000 px, or lands on either end, maps by percentage (virtual = dom / domRange *
 * virtRange); a smaller one moves the virtual Y by the same pixels. So a jump under 2,000 px is one
 * write of `domTop + (target - current)`; a bigger one is a percentage write when that moves the DOM
 * by more than 2,000 px (the result is within one DOM pixel's worth of virtual px of `target`), and
 * otherwise steps of under 2,000 px, one write per scroll event. Each write must reach Glide as its
 * own event: the caller waits a frame between them. `current` is the virtual Y now.
 */
export function domScrollSteps(
  target: number,
  current: number,
  domTop: number,
  domHeight: number,
  virtHeight: number,
  client: number,
): number[] {
  const domRange = Math.max(0, domHeight - client);
  const virtRange = Math.max(1, virtHeight - client);
  const clamp = (v: number) => Math.min(domRange, Math.max(0, Math.round(v)));
  if (!(domRange > 0 && virtHeight > domHeight + 5)) return [clamp(target)];
  const t = Math.min(Math.max(0, target), virtRange);
  const percent = clamp((t / virtRange) * domRange);
  const steps: number[] = [];
  let cur = current;
  let dom = domTop;
  for (let n = 0; n < 8; n++) {
    const d = t - cur;
    if (Math.abs(d) < 1) break;
    const step = Math.abs(d) < HYBRID_JUMP_PX - 1 ? d : Math.sign(d) * (HYBRID_JUMP_PX - 2);
    const next = dom + step;
    if (Math.abs(d) < HYBRID_JUMP_PX - 1 && next > 0 && next < domRange) {
      steps.push(Math.round(next));
      return steps;
    }
    if (Math.abs(percent - dom) > HYBRID_JUMP_PX || percent === 0 || percent === domRange) {
      steps.push(percent);
      return steps;
    }
    if (!(next > 0 && next < domRange)) {
      steps.push(percent);
      return steps;
    }
    steps.push(Math.round(next));
    cur += Math.round(next) - dom;
    dom = Math.round(next);
  }
  return steps;
}
