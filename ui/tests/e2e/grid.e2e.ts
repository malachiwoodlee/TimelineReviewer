// M8 grid acceptance in the real Tauri window (WKWebView) through WebdriverIO. This stands in for
// the Playwright-WebKit tests while Q12 is open (SPEC section 5, M8 acceptance 1 and 2).
// The app runs the mock backend (no Rust page path yet); `window.__tle` is the mock-mode test hook.
import { execFileSync } from "node:child_process";
import { browser, expect } from "@wdio/globals";

type Tle = {
  open(p: string): Promise<string>;
  store: { activeTab: { rowCount: number; generation: number; view: { sort: { field: string; direction: string }[] }; selection: { focus: { col: number; row: number } | null } } };
  fling(seconds: number, px: number): Promise<{ frames: number; refreshMs: number; droppedPct: number; maxGapIntervals: number; pass: boolean; loadingPct?: number }>;
  jumpToEnd(): Promise<{ ms: number; line: number | null; rows: number }>;
  cspViolations(): string[];
};

const run = <T>(body: string): Promise<T> => browser.execute(body) as Promise<T>;
// Start a long async in-page call and poll for its result. A single execute that awaits it hits the
// WebDriver script timeout (30 s), which wdio then retries, so a 30 s fling never completes (and rAF
// can stall while an execute is pending).
const startAndPoll = async <T>(call: string, timeoutMs: number): Promise<T> => {
  const t0 = Date.now();
  await browser.execute(`window.__tleRes = undefined; (${call}).then((r) => { window.__tleRes = { r }; }, (e) => { window.__tleRes = { e: String(e) }; }); return true;`);
  await browser.waitUntil(async () => (await browser.execute("return window.__tleRes !== undefined;")) as boolean, { timeout: timeoutMs, interval: 500, timeoutMsg: `${call} did not finish` });
  console.log("PHASE", call, `${Date.now() - t0} ms`);
  const out = (await browser.execute("return JSON.stringify(window.__tleRes);")) as string;
  const o = JSON.parse(out) as { r?: T; e?: string };
  if (o.e) throw new Error(o.e);
  return o.r as T;
};
const openMock = async (rows: number) => {
  await browser.execute(`window.__tleOpen = window.__tle.open('mock:${rows}'); return true;`);
  await browser.waitUntil(async () => (await $('[data-testid="grid"] .dvn-scroller').isExisting()), { timeout: 30_000 });
};

// Column x offsets from the left edge of the grid (default widths in grid/columns.ts).
// The row-indicator column (18 px) comes first (G-25).
// Row geometry (grid/Grid.tsx): the header is 26 px, the auto-filter row under it is 26 px
// (FILTER_ROW_HEIGHT; it shows by default), a data row is 24 px (X7).
const HEADER_H = 26 + 26;
const ROW_H = 24;
const COL_X = { Line: 18, Tag: 98, EntryNumber: 142, FileName: 252, Extension: 432, FileSize: 612 };

async function pointerAt(x: number, y: number, shift = false) {
  const grid = await $('[data-testid="grid"]');
  const loc = await grid.getLocation();
  if (shift) {
    // The embedded WebDriver does not apply key-action modifiers to pointer events, so a shift-click
    // is dispatched as DOM pointer events on the element under the point (Glide listens for
    // pointerdown and pointerup, not mouse events).
    await browser.execute(
      `const x = ${Math.round(loc.x + x)}, y = ${Math.round(loc.y + y)};
       const el = document.elementFromPoint(x, y);
       const init = { bubbles: true, cancelable: true, clientX: x, clientY: y, shiftKey: true, button: 0, buttons: 1, pointerId: 1, pointerType: "mouse", isPrimary: true, view: window };
       el.dispatchEvent(new PointerEvent("pointerdown", init));
       el.dispatchEvent(new PointerEvent("pointerup", { ...init, buttons: 0 }));
       return true;`,
    );
    return;
  }
  await browser
    .action("pointer")
    .move({ x: Math.round(loc.x + x), y: Math.round(loc.y + y), origin: "viewport" })
    .down()
    .up()
    .perform();
}

// Glide listens for keydown on its canvas (tabIndex 0). The embedded WebDriver's pointer click does not
// move focus there and its key actions do not reach it, so, like the shift-click above, the key is
// dispatched as a real KeyboardEvent on the focused canvas.
async function press(key: string, meta = false) {
  await browser.execute(
    `const c = document.querySelector('[data-testid="data-grid-canvas"]');
     c.focus();
     c.dispatchEvent(new KeyboardEvent("keydown", { key: ${JSON.stringify(key)}, code: ${JSON.stringify(key)}, metaKey: ${meta}, bubbles: true, cancelable: true }));
     return true;`,
  );
}

describe("grid foundation (mock backend, real window)", () => {
  before(async () => {
    // The app defaults to the Rust backend (M10); the mock-grid flows reload it with ?backend=mock.
    await browser.execute("location.search = '?backend=mock'; return true;");
    await browser.waitUntil(async () => (await browser.execute("return !!window.__tle;")) as boolean, { timeout: 30_000, timeoutMsg: "mock hook not installed" });
  });

  after(async () => {
    // Leave the app as the smoke test expects it: no open tabs.
    await browser.execute("const s = window.__tle.store; return Promise.all(s.getSnapshot().tabs.map((t) => s.closeTab(t.id)));");
  });

  it("opens a mock file, shows the grid, tab, and status bar", async () => {
    await openMock(10_000);
    await expect($('[data-testid="tab-strip"]')).toBeDisplayed();
    await expect($('[data-testid="status-total"]')).toHaveText("Total lines 10,000");
    await expect($('[data-testid="status-files"]')).toHaveText("Open files: 1");
    // The mock builds its pages without arrow builders (they need `new Function`, which the CSP
    // refuses): the tab must hold no error and the page must have reported no violation.
    expect(await run<string | null>("return window.__tle.store.activeTab.error;")).toBeNull();
    expect(await run<string[]>("return window.__tle.cspViolations();")).toEqual([]);
  });

  it("header click sorts; shift-click adds a second sort column", async () => {
    await pointerAt(COL_X.FileSize + 30, 13);
    let sort = await run<string>("return JSON.stringify(window.__tle.store.activeTab.view.sort)");
    expect(sort).toBe('[{"field":"FileSize","direction":"ascending"}]');
    await pointerAt(COL_X.Extension + 30, 13, true);
    sort = await run<string>("return JSON.stringify(window.__tle.store.activeTab.view.sort.map(s => s.field))");
    expect(sort).toBe('["FileSize","Extension"]');
  });

  it("cell click selects and Home / End / cmd+arrows navigate", async () => {
    await pointerAt(COL_X.FileName + 30, HEADER_H + ROW_H * 3 + ROW_H / 2);
    const focus = () => run<string>("return JSON.stringify(window.__tle.store.activeTab.selection.focus)");
    expect(await focus()).toBe('{"col":3,"row":3}'); // FileName is data column 3 after Line, Tag, EntryNumber
    await press("End");
    expect(JSON.parse(await focus()).col).toBeGreaterThan(5);
    await press("Home");
    expect(JSON.parse(await focus()).col).toBe(0);
    await press("ArrowDown", true);
    expect(JSON.parse(await focus()).row).toBe(9_999);
    await press("ArrowUp", true);
    expect(JSON.parse(await focus()).row).toBe(0);
  });

  // X6: the Zone column is shown by default and the mock puts a multi-line value in about 1 row in 251,
  // so a mock file opens with sparse tall rows and a RowHeightIndex behind the grid.
  const tallRows = () =>
    run<number>("return window.__tle.store.activeTab.tall.ZoneIdContents ? window.__tle.store.activeTab.tall.ZoneIdContents.rows.length : -1;");

  it("P18: 25M-row mock with Zone heights on reaches the last row, Line 25,000,000, within 1 s", async () => {
    await openMock(25_000_000);
    const tall = await tallRows();
    console.log("P18 tall rows", tall);
    expect(tall).toBeGreaterThan(90_000); // ~25M / 251
    const r = await startAndPoll<{ ms: number; line: number | null; rows: number }>("window.__tle.jumpToEnd()", 30_000);
    console.log("P18", JSON.stringify(r));
    expect(r.rows).toBe(25_000_000);
    expect(r.line).toBe(25_000_000);
    expect(r.ms).toBeLessThanOrEqual(1000);
  });

  // P12 (SPEC 3.13 gate 3): 3 runs at each of 2 fling speeds, every run reported. The refresh interval
  // is an idle-baseline rAF median measured inside runFling before the fling, not a statistic of the run.
  // The real scroll-wheel path is M20 work; this scripted fling is the regression check.
  const loadavg = () => execFileSync("sysctl", ["-n", "vm.loadavg"], { encoding: "utf8" }).trim();
  for (const [speed, px] of [["realistic", 400], ["max", 1200]] as const) {
    for (const n of [1, 2, 3]) {
      it(`P12 ${speed} run ${n}/3: a 30 s scripted fling over 2M mock rows with Zone heights drops <= 0.5% of frames, no gap over 4 intervals`, async () => {
        await openMock(2_000_000);
        expect(await tallRows()).toBeGreaterThan(7_000); // ~2M / 251: heights are on during the fling
        await browser.pause(3000); // let the new grid finish mounting; the frame timer starts on a settled grid
        const load = loadavg();
        const r = await startAndPoll<Awaited<ReturnType<Tle["fling"]>>>(`window.__tle.fling(30, ${px})`, 90_000);
        console.log("P12", JSON.stringify({ speed, px, run: n, loadavg: load, ...r }));
        expect(r.frames).toBeGreaterThan(500);
        expect(r.droppedPct).toBeLessThanOrEqual(0.5);
        expect(r.maxGapIntervals).toBeLessThanOrEqual(4);
      });
    }
  }
});

// Close the app when this spec is done, so no timeline-reviewer process outlives the run.
after(async () => {
  try {
    await browser.deleteSession();
  } catch {
    // The session may already be gone; scripts/e2e.sh also stops any leftover app process.
  }
});
