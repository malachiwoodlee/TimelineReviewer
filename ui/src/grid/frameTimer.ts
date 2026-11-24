// In-app frame timer for P12 and the P18 jump (SPEC section 4.6, 3.13). `analyzeFrames` is pure so
// the pass criterion is unit-tested; `runFling` drives the grid's scroller from requestAnimationFrame.

import { cellStats } from "./cells";

export interface FrameReport {
  frames: number;
  /** The display's refresh interval: the idle-baseline rAF median measured before the fling, never a statistic of the judged run. */
  refreshMs: number;
  dropped: number;
  droppedPct: number;
  maxGapMs: number;
  maxGapIntervals: number;
  /** P12: dropped <= 0.5% and no gap over 4 refresh intervals. */
  pass: boolean;
  /** Share of grid cells painted as loading placeholders during the fling (SPEC 3.13 step 7); runFling only. */
  loadingPct?: number;
}

export const P12_MAX_DROPPED_PCT = 0.5;
export const P12_MAX_GAP_INTERVALS = 4;
export const DROP_FACTOR = 1.5;

/** `stamps` are frame timestamps in ms (rAF time). A frame is dropped when its delta exceeds 1.5x `refreshMs`,
 * which is required: it must come from an independent idle baseline (see `measureRefresh`). */
export function analyzeFrames(stamps: number[], refreshMs: number): FrameReport {
  const deltas: number[] = [];
  for (let i = 1; i < stamps.length; i++) deltas.push(stamps[i]! - stamps[i - 1]!);
  if (deltas.length === 0) return { frames: 0, refreshMs: 0, dropped: 0, droppedPct: 0, maxGapMs: 0, maxGapIntervals: 0, pass: false };
  const refresh = refreshMs;
  const dropped = deltas.filter((d) => d > DROP_FACTOR * refresh).length;
  const maxGap = Math.max(...deltas);
  const droppedPct = (dropped / deltas.length) * 100;
  const maxGapIntervals = maxGap / refresh;
  return {
    frames: deltas.length, refreshMs: refresh, dropped, droppedPct, maxGapMs: maxGap, maxGapIntervals,
    pass: droppedPct <= P12_MAX_DROPPED_PCT && maxGapIntervals <= P12_MAX_GAP_INTERVALS,
  };
}

export function median(xs: number[]): number {
  const sorted = [...xs].sort((a, b) => a - b);
  return sorted[Math.floor(sorted.length / 2)]!;
}

/** Idle-baseline refresh interval: the median rAF delta over `frames` frames with nothing scrolling. */
export function measureRefresh(frames = 90): Promise<number> {
  return new Promise((resolve) => {
    const stamps: number[] = [];
    const tick = (t: number) => {
      stamps.push(t);
      if (stamps.length > frames) {
        const d: number[] = [];
        for (let i = 1; i < stamps.length; i++) d.push(stamps[i]! - stamps[i - 1]!);
        resolve(median(d));
      } else requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });
}

/** Scroll `scroller` up and down its full range for `seconds`, recording each frame. Scripted scrolling, not wheel events. */
export async function runFling(scroller: HTMLElement, seconds: number, pxPerFrame: number, refreshMs?: number): Promise<FrameReport> {
  const refresh = refreshMs ?? (await measureRefresh());
  scroller.scrollTop = 0;
  const c0 = { ...cellStats };
  return new Promise((resolve) => {
    const stamps: number[] = [];
    let dir = 1;
    let end = 0;
    const step = (t: number) => {
      if (stamps.length === 0) end = t + seconds * 1000;
      stamps.push(t);
      const max = scroller.scrollHeight - scroller.clientHeight;
      let top = scroller.scrollTop + dir * pxPerFrame;
      if (top >= max) { top = max; dir = -1; }
      if (top <= 0) { top = 0; dir = 1; }
      scroller.scrollTop = top;
      if (t < end) requestAnimationFrame(step);
      else {
        const cells = cellStats.cells - c0.cells;
        resolve({ ...analyzeFrames(stamps, refresh), loadingPct: cells > 0 ? ((cellStats.loading - c0.loading) / cells) * 100 : 0 });
      }
    };
    requestAnimationFrame(step);
  });
}
