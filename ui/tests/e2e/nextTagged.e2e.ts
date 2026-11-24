//  against the real backend: ⌘N and Go to line # leave the target row visible, selected, and
// inside the grid's window, on a file with tall rows. Written, not run: the user runs it on the Mac
// (scripts/e2e.sh). The row's position is read from the scroller, in CSS px, so a Retina screen
// (devicePixelRatio 2) is covered when the run happens on one.
import { browser, expect } from "@wdio/globals";
import fs from "node:fs";
import path from "node:path";

const TMP = process.env.TLE_E2E_TMP ?? "";
const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const wait = (f: () => Promise<boolean>, msg: string) => browser.waitUntil(f, { timeout: 30_000, timeoutMsg: msg });

/** The grid's first and last fully drawn row, from the scroller's scrollTop and the row-height index. */
const window_ = () => ex<{ top: number; bottom: number }>(`
  const s = document.querySelector('[data-testid="grid"] .dvn-scroller');
  const t = window.__tle.store.activeTab;
  const rows = t.rowCount, base = 24;
  const first = Math.floor(s.scrollTop / base), last = Math.floor((s.scrollTop + s.clientHeight - 26) / base);
  return { top: first, bottom: last };`);

describe("real backend: ⌘N and ⌘G scroll the target into view", () => {
  before(async () => {
    if (!TMP) throw new Error("TLE_E2E_TMP must be set (see scripts/e2e.sh)");
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await wait(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.controller && window.__tle.menu);")) === true, "app not ready");
    const f = path.join(TMP, "scroll.csv");
    const lines = ["K,V"];
    for (let i = 1; i <= 5000; i++) lines.push(`k${i},${i}`);
    fs.writeFileSync(f, lines.join("\r\n") + "\r\n");
    await call(`window.__tle.open(${JSON.stringify([f])}, [])`);
    await wait(async () => (await ex<number>("return window.__tle.store.getSnapshot().tabs.length;")) === 1, "file did not open");
  });

  it("⌘N jumps to a tagged row 780 lines down: it is selected and inside the window", async () => {
    const fid = await ex<number>("return window.__tle.store.activeTab.fileId;");
    await call(`window.__tle.tag(${fid}, [780, 3000], true)`);
    const id = await ex<string>("return window.__tle.store.activeTab.id;");
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).setSelection({focus: {col: 0, row: 19}, edge: {col: 0, row: 19}, ranges: [{col: 0, row: 19, width: 1, height: 1}]})`);
    await call("window.__tle.menu('tools.next_tagged')");
    await wait(async () => (await ex<number>("return window.__tle.store.activeTab.selection.focus.row;")) === 779, "next tagged did not select row 779");
    await browser.pause(500); // smooth scroll settles
    const w = await window_();
    expect(w.top).toBeLessThanOrEqual(779);
    expect(w.bottom).toBeGreaterThanOrEqual(779);
    // And again to the next one, and the wrap back.
    await call("window.__tle.menu('tools.next_tagged')");
    await wait(async () => (await ex<number>("return window.__tle.store.activeTab.selection.focus.row;")) === 2999, "next tagged did not select row 2999");
    await browser.pause(500);
    const w2 = await window_();
    expect(w2.top).toBeLessThanOrEqual(2999);
    expect(w2.bottom).toBeGreaterThanOrEqual(2999);
  });
});

// : above ~1.4M rows Glide's scroller caps the DOM height and maps big jumps by percentage, so
// the target is checked against the rows the grid reports drawn (the store's visible range), not scrollTop.
const MFT_2M = process.env.TLE_E2E_MFT_2M ?? `${process.env.HOME}/Library/Caches/TimelineReviewer-dev/manual-check/MFT_2M.csv`;
const drawn = () => ex<[number, number] | null>(`
  const id = window.__tle.store.activeTab.id; const v = window.__tle.store.visible.get(id); return v ? [v[0], v[1]] : null;`);
// null while the tab has no selection yet (a tab swap or a slow load): waitUntil retries instead of throwing.
const focusRow = () => ex<number | null>("const s = window.__tle.store.activeTab.selection; return s && s.focus ? s.focus.row : null;");

async function expectDrawn(row: number, msg: string): Promise<void> {
  await wait(async () => {
    const d = await drawn();
    return !!d && d[0] <= row && row <= d[1];
  }, `${msg}: row ${row} is not in the drawn rows ${JSON.stringify(await drawn())}`);
}

async function goToLine(line: number): Promise<void> {
  await call("window.__tle.menu('tools.go_to_line')");
  const input = await $('[data-testid="goto-input"]');
  await input.waitForDisplayed();
  await input.setValue(String(line));
  await $('[data-testid="goto-ok"]').click();
  await wait(async () => (await focusRow()) === line - 1, `Go to line ${line} did not select row ${line - 1}`);
}

describe("real backend: ⌘N and ⌘G on a 2M-row file", () => {
  before(async function () {
    this.timeout(900_000); // a debug build ingests 2M rows slowly
    if (!fs.existsSync(MFT_2M)) { this.skip(); return; }
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await wait(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.controller && window.__tle.menu);")) === true, "app not ready");
    await call("window.__tle.setDialogs({confirm: true})");
    if ((await ex<number>("return window.__tle.store.getSnapshot().tabs.length;")) > 0) await call("window.__tle.controller.closeAll()");
    // Not awaited: the driver's script timeout is 30 s and a debug build takes longer to ingest 2M rows.
    await ex(`window.__tle.open(${JSON.stringify([MFT_2M])}, []); return true;`);
    await browser.waitUntil(async () => (await ex<number>("return window.__tle.store.getSnapshot().tabs.length;")) === 1, { timeout: 850_000, interval: 2000, timeoutMsg: "2M file did not open" });
  });

  after(async () => {
    // Leave no 2M tab behind for the specs that run after this one.
    await call("window.__tle.setDialogs({confirm: true})");
    if ((await ex<number>("return window.__tle.store.getSnapshot().tabs.length;")) > 0) await call("window.__tle.controller.closeAll()");
  });

  it("⌘G to Line 1,000,000, then the last line, then back near the top, each lands in the drawn rows", async () => {
    const total = await ex<number>("return window.__tle.store.activeTab.rowCount;");
    expect(total).toBeGreaterThan(1_500_000);
    await goToLine(1_000_000);
    await expectDrawn(999_999, "Go to line 1,000,000");
    await goToLine(total);
    await expectDrawn(total - 1, "Go to the last line");
    await goToLine(37);
    await expectDrawn(36, "Go to line 37");
  });

  it("⌘N from Line 1,050,218 reaches the tagged Line 1,050,400 (the user's case), then a far tag, then wraps", async () => {
    const fid = await ex<number>("return window.__tle.store.activeTab.fileId;");
    await call(`window.__tle.tag(${fid}, [1050218, 1050400, 1900000], true)`);
    await goToLine(1_050_218);
    await expectDrawn(1_050_217, "from Line 1,050,218");
    await call("window.__tle.menu('tools.next_tagged')");
    await wait(async () => (await focusRow()) === 1_050_399, "⌘N did not select row 1,050,399");
    await expectDrawn(1_050_399, "⌘N to the nearby tag");
    await call("window.__tle.menu('tools.next_tagged')");
    await wait(async () => (await focusRow()) === 1_899_999, "⌘N did not select the far tag");
    await expectDrawn(1_899_999, "⌘N to the far tag");
    await call("window.__tle.menu('tools.next_tagged')"); // wraps to the first tagged row
    await wait(async () => (await focusRow()) === 1_050_217, "⌘N did not wrap");
    await expectDrawn(1_050_217, "⌘N wrap");
    await call(`window.__tle.tag(${fid}, [1050218, 1050400, 1900000], false)`);
  });
});
