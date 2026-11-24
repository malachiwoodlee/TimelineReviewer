// M12 search against the real backend: the find panel (Filter by default, case-insensitive, the
// matched spans reach the page), Search mode with F3 and Shift+F3, and Tools ▸ Find (the Find across
// files window, its results, and the double click that opens a tab on the term). The grid is a canvas,
// so the gold highlight is checked as the spans the engine sent with the page, which is what the
// canvas draws from (the drawing itself has unit tests).
import { browser, expect } from "@wdio/globals";
import fs from "node:fs";
import path from "node:path";

const TMP = process.env.TLE_E2E_TMP ?? "";
const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const wait = (f: () => Promise<boolean>, msg: string) => browser.waitUntil(f, { timeout: 30_000, timeoutMsg: msg });
const tab = <T>(expr: string): Promise<T> => call<T>(`(() => { const t = window.__tle.store.activeTab; return ${expr}; })()`);

const NAMES = ["Chrome.exe", "chrome.EXE", "notepad.exe", "Firefox.exe", "CHROME helper", "calc.exe", "edge.exe", "Chromium"];
const ROWS = 200;
// Rows whose Name holds "chrome" without regard to case: rows 0, 1, and 4 of every 8 ("Chromium" has no "chrome" run).
const isMatch = (n: string) => n.toLowerCase().includes("chrome");
const nameOf = (i: number) => NAMES[i % NAMES.length]!;
const MATCHES = Array.from({ length: ROWS }, (_, i) => i).filter((i) => isMatch(nameOf(i)));

async function setRowCount(n: number, msg: string): Promise<void> {
  await wait(async () => (await tab<number>("t.rowCount")) === n, msg);
}

describe("real backend: tab search", () => {
  before(async () => {
    if (!TMP) throw new Error("TLE_E2E_TMP must be set (see scripts/e2e.sh)");
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await wait(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.controller && window.__tle.menu);")) === true, "app not ready");
    const f = path.join(TMP, "search.csv");
    const lines = ["Name,Path,N"];
    for (let i = 0; i < ROWS; i++) lines.push(`${nameOf(i)},C:\\Users\\x\\${i},${i}`);
    fs.writeFileSync(f, lines.join("\r\n") + "\r\n");
    await call(`window.__tle.open(${JSON.stringify([f])}, [])`);
    await wait(async () => (await ex<number>("return window.__tle.store.getSnapshot().tabs.length;")) === 1, "file did not open");
    await setRowCount(ROWS, "file rows");
  });

  it("shows the box with × and ▾ inside and the Find button", async () => {
    const input = await $('[data-testid="find-input"]');
    await input.waitForDisplayed();
    await input.setValue("chrome");
    await expect($('[data-testid="find-clear"]')).toBeDisplayed();
    await expect($('[data-testid="find-history-toggle"]')).toBeDisplayed();
    await expect($('[data-testid="find-button"]')).toBeDisplayed();
  });

  it("with default settings a lowercase term filters to the matching rows, whatever their case", async () => {
    await $('[data-testid="find-button"]').click();
    await setRowCount(MATCHES.length, "filtered rows");
    const mode = await tab<string>("t.view.find.mode");
    expect(mode).toBe("filter");
    // The first matched row's page carries the span of the matched text only.
    await wait(async () => (await tab<boolean>("!!t && !!window.__tle.store.tab(t.id).cache.locate(0)")) === true, "page");
    const spans = await tab<Array<{ start: number; length: number }> | undefined>("(() => { const h = window.__tle.store.tab(t.id).cache.locate(0); return h.page.highlights('Name', h.i); })()");
    expect(spans).toEqual([{ start: 0, length: 6 }]);
  });

  it("× clears the box and the search", async () => {
    await $('[data-testid="find-clear"]').click();
    await setRowCount(ROWS, "rows after clear");
    expect(await $('[data-testid="find-input"]').getValue()).toBe("");
  });

  it("Search mode keeps every row; F3 and Shift+F3 step through the matches and wrap", async () => {
    await $('[data-testid="search-options"]').click();
    await $('[data-testid="search-mode-highlight"]').click();
    await browser.keys("Escape");
    await $('[data-testid="find-input"]').setValue("chrome");
    await browser.keys("Enter");
    await wait(async () => (await tab<string | null>("t.view.find && t.view.find.mode")) === "highlight", "search mode applied");
    await setRowCount(ROWS, "all rows stay in Search mode");
    const focus = () => tab<number | null>("t.selection.focus ? t.selection.focus.row : null");
    await call("window.__tle.focusGrid()");
    await browser.keys("F3");
    await wait(async () => (await focus()) === MATCHES[0], "first F3");
    await browser.keys("F3");
    await wait(async () => (await focus()) === MATCHES[1], "second F3");
    await browser.keys(["Shift", "F3"]);
    await wait(async () => (await focus()) === MATCHES[0], "Shift+F3");
    await browser.keys(["Shift", "F3"]);
    await wait(async () => (await focus()) === MATCHES[MATCHES.length - 1], "Shift+F3 wraps to the last match");
  });
});

describe("real backend: Find across files", () => {
  const handles = async () => browser.getWindowHandles();
  // The new window's URL is empty until its page starts to load, so a slow machine can show two
  // handles and no `window=find` URL yet: poll for it.
  const findHandle = async (): Promise<string> => {
    let found = "";
    await browser.waitUntil(async () => {
      for (const h of await handles()) {
        await browser.switchToWindow(h);
        if ((await browser.getUrl()).includes("window=find")) { found = h; return true; }
      }
      return false;
    }, { timeout: 30_000, interval: 250, timeoutMsg: "the Find window is not open" });
    return found;
  };

  it("Tools ▸ Find opens the window; Find lists a row per file and term; a double click opens the tab on the term", async () => {
    const main = (await handles())[0]!;
    const fid = await tab<number>("t.fileId");
    await call("window.__tle.menu('tools.find')");
    await wait(async () => (await handles()).length === 2, "the Find window did not open");
    await findHandle();
    const run = await $('[data-testid="find-run"]');
    await run.waitForDisplayed();
    expect(await run.isEnabled()).toBe(false); // disabled until the Terms box holds text
    await $('[data-testid="find-terms"]').setValue("chrome\nFIREFOX\nno-such-term");
    await run.click();
    await browser.waitUntil(async () => (await $$('[data-testid="find-result-row"]').length) === 2, { timeout: 30_000, timeoutMsg: "result rows" });
    const rows = await $$('[data-testid="find-result-row"]');
    expect(await rows[0]!.getText()).toContain("search.csv");
    expect(await $('[data-testid="find-status"]').getText()).toMatch(/^Found [\d,]+ results? in \d+\.\d{5} seconds$/);
    expect(await $('[data-testid="find-grid-caption"]').getText()).toBe("Search results (double click to view)");
    await rows[0]!.doubleClick();
    await browser.switchToWindow(main);
    await wait(async () => (await tab<string | null>("t.view.find && t.view.find.text")) === "chrome", "the tab did not open on the term");
    expect(await tab<number>("t.fileId")).toBe(fid);
    expect(await tab<unknown>("t.view.filter")).toBeNull();
  });
});
