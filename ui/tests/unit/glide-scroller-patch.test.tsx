// tle-kbu.45.3: Glide's InfiniteScroller re-syncs the virtual Y from the scroll percentage whenever one
// scroll event moves more than 2,000 px. During a fast wheel fling a late frame makes the next event
// carry two frames of delta, and the view jumped by thousands of rows. The patch (patches/README.md)
// keeps 1:1 delta tracking while wheel events are arriving and keeps the percentage re-sync for
// scrollbar drags, keys, and programmatic scrolls.

import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createElement, type ComponentType } from "react";
// The package ships no declarations for its internal modules.
// @ts-expect-error TS7016: no declaration file for the deep import
import { InfiniteScroller as Scroller } from "../../node_modules/@glideapps/glide-data-grid/dist/esm/internal/scrolling-data-grid/infinite-scroller.js";

const InfiniteScroller = Scroller as ComponentType<Record<string, unknown>>;

const W = 900;
const H = 600;
const DOM_HEIGHT = 33_554_400; // the browser's cap
const VIRTUAL_HEIGHT = 44_000_000; // 2M rows at 22 px

afterEach(cleanup);

beforeAll(() => {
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
});

/** Renders the scroller with a stand-in DOM scroll range, and returns a way to scroll it. */
function setup() {
  const update = vi.fn();
  const view = render(
    createElement(InfiniteScroller, {
      scrollHeight: VIRTUAL_HEIGHT, clientHeight: H, scrollWidth: W, update,
    }),
  );
  const scroller = view.container.querySelector<HTMLElement>(".dvn-scroller")!;
  let top = 0;
  Object.defineProperty(scroller, "scrollHeight", { configurable: true, get: () => DOM_HEIGHT });
  Object.defineProperty(scroller, "scrollTop", { configurable: true, get: () => top, set: (v: number) => { top = v; } });
  const region = scroller.parentElement!;
  const lastY = () => (update.mock.calls[update.mock.calls.length - 1]![0] as { y: number }).y;
  const scrollTo = (v: number) => {
    top = v;
    act(() => { fireEvent.scroll(scroller); });
  };
  return { scrollTo, region, scroller, lastY };
}

describe("InfiniteScroller wheel patch", () => {
  it("is in the installed dist/esm file (a pnpm install that drops the patch fails here)", () => {
    const dir = fileURLToPath(import.meta.resolve("@glideapps/glide-data-grid")).replace(/index\.js$/, "");
    expect(readFileSync(dir + "internal/scrolling-data-grid/infinite-scroller.js", "utf8")).toContain("PATCH(timeline-reviewer)");
  });

  it("a large delta right after a wheel event moves the view by exactly that delta", () => {
    const { scrollTo, region, lastY } = setup();
    scrollTo(1_000_000); // first move: no wheel yet, so it is the percentage re-sync
    const base = lastY();
    fireEvent.wheel(region);
    scrollTo(1_002_145); // two frames' worth of fling delta in one event
    expect(lastY() - base).toBeCloseTo(2_145, 6);
  });

  it("the same delta with no wheel event re-syncs from the scroll percentage (scrollbar, keys, scrollTo)", () => {
    const { scrollTo, lastY } = setup();
    scrollTo(1_000_000);
    const base = lastY();
    scrollTo(1_002_145);
    const expected = (2_145 / (DOM_HEIGHT - H)) * (VIRTUAL_HEIGHT - H);
    expect(lastY() - base).toBeCloseTo(expected, 3);
    expect(lastY() - base).toBeGreaterThan(2_145 * 1.2); // the 1.31x ratio, not 1:1
  });

  it("a wheel event older than 150 ms no longer shields a large jump", () => {
    vi.useFakeTimers({ toFake: ["performance"] });
    try {
      const { scrollTo, region, lastY } = setup();
      scrollTo(1_000_000);
      const base = lastY();
      fireEvent.wheel(region);
      vi.advanceTimersByTime(400);
      scrollTo(1_050_000);
      expect(lastY() - base).toBeGreaterThan(50_000 * 1.2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("a programmatic jump within 150 ms of a wheel event still lands on the percentage target (tle-kbu.65.4)", () => {
    const { scrollTo, region, scroller, lastY } = setup();
    scrollTo(1_000_000);
    fireEvent.wheel(region); // trackpad momentum is still delivering wheel events
    // The app marks its own write (GlideGrid.scrollRowIntoView) before it writes scrollTop.
    (scroller as unknown as { __tleProgrammaticAt?: number }).__tleProgrammaticAt = performance.now();
    scrollTo(20_000_000);
    const target = (20_000_000 / (DOM_HEIGHT - H)) * (VIRTUAL_HEIGHT - H);
    expect(lastY()).toBeCloseTo(target, 3);
    // Unmarked, the same jump is applied 1:1 (the wheel shield): the view would be millions of px short.
    expect(target - (1_000_000 / (DOM_HEIGHT - H)) * (VIRTUAL_HEIGHT - H) - 19_000_000).toBeGreaterThan(5_000_000);
  });

  it("the mark expires: a wheel delta 300 ms after the app's write is tracked 1:1 again", () => {
    vi.useFakeTimers({ toFake: ["performance"] });
    try {
      const { scrollTo, region, scroller, lastY } = setup();
      scrollTo(1_000_000);
      (scroller as unknown as { __tleProgrammaticAt?: number }).__tleProgrammaticAt = performance.now();
      vi.advanceTimersByTime(300);
      fireEvent.wheel(region);
      const base = lastY();
      scrollTo(1_002_145);
      expect(lastY() - base).toBeCloseTo(2_145, 6);
    } finally {
      vi.useRealTimers();
    }
  });

  it("the edges still map from the percentage while wheeling", () => {
    const { scrollTo, region, lastY } = setup();
    scrollTo(1_000_000);
    fireEvent.wheel(region);
    scrollTo(DOM_HEIGHT - H); // the DOM end is the virtual end
    expect(lastY()).toBeCloseTo(VIRTUAL_HEIGHT - H, 3);
  });
});
