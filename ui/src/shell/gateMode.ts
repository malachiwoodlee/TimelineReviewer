// P12 gate mode (M20, tle-kbu.65.1). Only a build made with VITE_GATE_MODE=1 (and the Rust
// `gate-mode` feature, which registers the gate_* commands) carries this: App.tsx guards the
// import with the compile-time constant, so a normal build drops it.
//
// The flow (SPEC 3.13 step 4): open the fixture through the real page path, publish the grid's
// rectangle in screen points to the gate folder, then poll the folder's `ctl` file. The external
// gate-helper writes a run label there and posts real scroll-wheel events; this module records
// every requestAnimationFrame timestamp for the run and writes `app_<label>.json`.
//
// Judgement stays outside the judged run: the refresh interval is an idle rAF median measured
// before the run (at start and again after each run), and the report covers only the window
// between the run's first and last scroll event, so idle frames around the fling do not dilute it.

import { invoke } from "@tauri-apps/api/core";
import { tableFromIPC } from "apache-arrow";
import { TauriBackend } from "../backend/tauri";
import { cellStats } from "../grid/cells";
import { analyzeFrames, measureRefresh, type FrameReport } from "../grid/frameTimer";
import { GRID_ATTR, type Controller } from "./controller";
import type { AppStore } from "./store";

export const GATE_MODE = import.meta.env.VITE_GATE_MODE === "1";

interface GateConfig {
  dir: string;
  fixture: string;
}

export interface GateRunReport extends FrameReport {
  label: string;
  /** First and last scroll event of the run, ms on the rAF clock; the report covers this window. */
  scrollStartMs: number;
  scrollEndMs: number;
  scrollEvents: number;
  /** Scroll events whose scrollTop moved over 2,000 px (Glide's own re-sync threshold; tle-kbu.45.3). */
  bigJumps: number;
  maxDeltaPx: number;
  /** Per-frame share of grid cells painted as loading placeholders (SPEC 3.13 step 7), percent. */
  loading: { p50: number; p95: number; max: number };
  /** Frame timestamps inside the window, ms, one decimal. */
  stamps: number[];
}

function pct(xs: number[], p: number): number {
  if (xs.length === 0) return 0;
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.min(s.length - 1, Math.max(0, Math.ceil(p * s.length) - 1))]!;
}

const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

/** One run's recorder: frames from `start()` until `stop()`. */
class Recorder {
  private stamps: number[] = [];
  private loading: number[] = [];
  private scrolls: { t: number; top: number }[] = [];
  private raf = 0;
  private last = { ...cellStats };
  private onScroll = (e: Event) => {
    const el = e.target as HTMLElement | null;
    if (el && typeof el.scrollTop === "number") this.scrolls.push({ t: performance.now(), top: el.scrollTop });
  };

  start() {
    document.addEventListener("scroll", this.onScroll, { capture: true, passive: true });
    const tick = (t: number) => {
      const cells = cellStats.cells - this.last.cells;
      this.loading.push(cells > 0 ? ((cellStats.loading - this.last.loading) / cells) * 100 : 0);
      this.last = { ...cellStats };
      this.stamps.push(t);
      this.raf = requestAnimationFrame(tick);
    };
    this.raf = requestAnimationFrame(tick);
  }

  stop(label: string, refreshMs: number): GateRunReport {
    cancelAnimationFrame(this.raf);
    document.removeEventListener("scroll", this.onScroll, { capture: true });
    const s0 = this.scrolls[0]?.t ?? 0;
    const s1 = this.scrolls[this.scrolls.length - 1]?.t ?? 0;
    const idx: number[] = [];
    this.stamps.forEach((t, i) => {
      if (t >= s0 && t <= s1) idx.push(i);
    });
    const stamps = idx.map((i) => this.stamps[i]!);
    let bigJumps = 0;
    let maxDelta = 0;
    for (let i = 1; i < this.scrolls.length; i++) {
      const d = Math.abs(this.scrolls[i]!.top - this.scrolls[i - 1]!.top);
      if (d > 2000) bigJumps++;
      maxDelta = Math.max(maxDelta, d);
    }
    const loading = idx.map((i) => this.loading[i]!);
    return {
      ...analyzeFrames(stamps, refreshMs),
      label,
      scrollStartMs: s0,
      scrollEndMs: s1,
      scrollEvents: this.scrolls.length,
      bigJumps,
      maxDeltaPx: maxDelta,
      loading: { p50: pct(loading, 0.5), p95: pct(loading, 0.95), max: Math.max(0, ...loading) },
      stamps: stamps.map((t) => Math.round(t * 10) / 10),
    };
  }
}

/** Two animation frames: the cells patched before this call are on screen after it. */
const painted = () => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r())));

/**
 * In-app timings on the real app and the real 2M-row file (M20): P17 (page fetch end to end: Rust
 * build, IPC, Arrow decode), P13 (tag 10,000 selected rows: time to repaint, and to finish), the
 * select-all tag and untag, and P10 (group by a column, collapse and expand all, to repaint).
 * Leaves the tab as it found it: no tags, no groups.
 */
async function runBench(store: AppStore, controller: Controller): Promise<Record<string, unknown>> {
  const tab = store.activeTab;
  if (!tab) throw new Error("bench: no tab");
  const api = store.tab(tab.id);
  const be = new TauriBackend();
  const out: Record<string, unknown> = { rows: tab.rowCount };
  // P17: 256 rows x every column, 40 fetches spread over the file.
  const cols = tab.schema.columns.map((c) => c.name);
  const total: number[] = [];
  const decode: number[] = [];
  for (let k = 0; k < 40; k++) {
    const t0 = performance.now();
    const buf = await be.fetchPage({ fileId: tab.fileId, generation: tab.generation, start: (k * 49_999) % (tab.rowCount - 256), count: 256, columns: cols });
    const t1 = performance.now();
    tableFromIPC(new Uint8Array(buf));
    const t2 = performance.now();
    total.push(t2 - t0);
    decode.push(t2 - t1);
  }
  out.p17 = { columns: cols.length, fetches: total.length, endToEndP50: pct(total, 0.5), endToEndP95: pct(total, 0.95), decodeP95: pct(decode, 0.95) };
  // P13: tag 10,000 selected rows. The cells patch at once; the grid repaints on the next frames.
  const tagRun = async (first: number, last: number) => {
    const t0 = performance.now();
    const job = controller.tagRows(tab.id, [{ first, last }]);
    await painted();
    const repaintMs = performance.now() - t0;
    await job;
    return { repaintMs, finishedMs: performance.now() - t0 };
  };
  out.p13 = await tagRun(0, 9_999);
  out.p13Untag = await tagRun(0, 9_999);
  // Select-all and untag-all (the 2M-row toggle_tags path).
  out.selectAllTag = await tagRun(0, tab.rowCount - 1);
  out.selectAllUntag = await tagRun(0, tab.rowCount - 1);
  // P10: group by the first low-cardinality text column; collapse all and expand all, to repaint.
  const col = tab.schema.columns.find((c) => c.name === "Extension")?.name ?? tab.schema.columns[0]!.name;
  const g0 = performance.now();
  await api.dispatchView({ type: "group.add", field: col });
  await painted();
  const group: Record<string, number> = { groupMs: performance.now() - g0 };
  const c0 = performance.now();
  await api.setAllGroupsExpanded(false);
  await painted();
  group.collapseAllMs = performance.now() - c0;
  const e0 = performance.now();
  await api.setAllGroupsExpanded(true);
  await painted();
  group.expandAllMs = performance.now() - e0;
  out.p10 = { column: col, ...group };
  await api.dispatchView({ type: "group.clear" });
  await painted();
  return out;
}

/** Runs until the window closes. Returns at once when `gate_config` says there is no gate folder. */
export async function startGateMode(store: AppStore, controller: Controller): Promise<void> {
  const cfg = await invoke<GateConfig | null>("gate_config");
  if (!cfg) return;
  // P1: the wrapper script records the epoch before it starts the process; this is the epoch when
  // the empty state is up (App has mounted and the controller has started).
  await invoke("gate_write", {
    name: "startup.json",
    text: JSON.stringify({ epochMs: Date.now(), sinceTimeOriginMs: performance.now() }),
  });
  await sleep(1000);
  // P2: the wait sheet showing the file's name, from the open command. P3 (UI side): open resolves.
  const name = cfg.fixture.split("/").pop() ?? "";
  const t0 = performance.now();
  let sheetMs = -1;
  const watch = () => {
    if (sheetMs >= 0) return;
    if (document.querySelector('[data-testid="wait-sheet-text"]')?.textContent?.includes(name)) sheetMs = performance.now() - t0;
    else requestAnimationFrame(watch);
  };
  requestAnimationFrame(watch);
  await controller.open([cfg.fixture]);
  const openMs = performance.now() - t0;
  await invoke("gate_write", { name: "open.json", text: JSON.stringify({ file: name, waitSheetMs: sheetMs, openResolvedMs: openMs }) });
  const tab = store.activeTab;
  if (!tab) throw new Error(`gate mode: ${cfg.fixture} did not open`);
  await sleep(3000); // the new grid finishes mounting; the first page fetches land
  const grid = document.querySelector<HTMLElement>(`[${GRID_ATTR}]`);
  if (!grid) throw new Error("gate mode: no grid element");
  const r = grid.getBoundingClientRect();
  const [ox, oy] = await invoke<[number, number]>("gate_window_origin");
  let refresh = await measureRefresh(90);
  await invoke("gate_write", {
    name: "geom.json",
    text: JSON.stringify({
      x: ox + r.left, y: oy + r.top, w: r.width, h: r.height,
      rows: tab.rowCount, refreshMs: refresh, dpr: window.devicePixelRatio,
      fixture: cfg.fixture,
    }),
  });
  let rec: Recorder | null = null;
  let running = "";
  let benchDone = false;
  for (;;) {
    const ctl = await invoke<string>("gate_read_ctl");
    if (ctl === "DONE") return;
    if (ctl === "BENCH") {
      // The in-app timings of M20 (P13, select-all, P17, P10): once, on the helper's say-so.
      if (!benchDone) {
        benchDone = true;
        let text: string;
        try {
          text = JSON.stringify(await runBench(store, controller));
        } catch (e) {
          text = JSON.stringify({ error: e instanceof Error ? e.message : String(e) });
        }
        await invoke("gate_write", { name: "bench.json", text });
      }
      await sleep(200);
      continue;
    }
    if (ctl !== "idle" && ctl !== running && rec === null) {
      running = ctl;
      rec = new Recorder();
      rec.start();
    } else if (ctl === "idle" && rec !== null) {
      const report = rec.stop(running, refresh);
      rec = null;
      await invoke("gate_write", { name: `app_${running}.json`, text: JSON.stringify(report) });
      running = "";
      refresh = await measureRefresh(60); // the baseline for the next run, measured while idle
    }
    await sleep(rec === null ? 100 : 500);
  }
}
