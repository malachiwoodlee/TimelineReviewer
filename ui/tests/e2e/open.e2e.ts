// M10 smoke test of the real backend (SPEC section 5, M10 acceptance 1): a generated 10,000-row
// MFTECmd CSV opens through the same path Finder and the command line use (`window.__tle.open`,
// not the native panel), the grid shows rows, sort works, and the status bar counts are right.
//
// Needs TLE_E2E_MFT: the path of `cargo run -p timeline-reviewer-bench -- gen mft --rows 10000`
// output. The app runs with the real backend by default; the mock-grid specs select the mock with
// `?backend=mock`.
import { browser, expect } from "@wdio/globals";

const FIXTURE = process.env.TLE_E2E_MFT ?? "";
const ROWS = 10_000;

describe("real backend: open, grid, sort, counts", () => {
  before(async () => {
    // grid.e2e.ts leaves the page on the mock backend: reload into the real one.
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await browser.waitUntil(async () => (await browser.execute("return !!(window.__tle && window.__tle.controller);")) === true, { timeout: 30_000 });
    if (!FIXTURE) throw new Error("TLE_E2E_MFT is not set (see scripts/e2e.sh)");
    await browser.execute("return window.__tle.open(" + JSON.stringify([FIXTURE]) + ").then(() => true);");
    await browser.waitUntil(async () => (await $('[data-testid="grid"] .dvn-scroller').isExisting()), { timeout: 60_000 });
  });

  it("opens through the open path and shows the file", async () => {
    const tabs = (await browser.execute("return window.__tle.store.getSnapshot().tabs.map(t => ({path: t.path, rows: t.rowCount, total: t.totalRows, type: t.schema.fileType}));")) as {
      path: string; rows: number; total: number; type: string;
    }[];
    expect(tabs).toHaveLength(1);
    expect(tabs[0]!.path).toBe(FIXTURE);
    expect(tabs[0]!.total).toBe(ROWS);
    expect(tabs[0]!.type).toMatch(/MFT/i);
  });

  it("the status bar shows the right counts", async () => {
    await expect($('[data-testid="status-total"]')).toHaveText(`Total lines ${ROWS.toLocaleString("en-US")}`);
    await expect($('[data-testid="status-visible"]')).toHaveText(`Visible lines ${ROWS.toLocaleString("en-US")}`);
    await expect($('[data-testid="status-files"]')).toHaveText("Open files: 1");
    await expect($('[data-testid="status-file"]')).toHaveText(FIXTURE);
  });

  it("the grid has pages from Rust (rows and Line numbers)", async () => {
    await browser.waitUntil(
      async () => (await browser.execute("const t = window.__tle.store.activeTab; return !!window.__tle.store.tab(t.id).cache.locate(0);")) === true,
      { timeout: 30_000, timeoutMsg: "first page never arrived" },
    );
    const first = (await browser.execute(
      "const t = window.__tle.store.activeTab; const h = window.__tle.store.tab(t.id).cache.locate(0); return {line: h.page.line(h.i), entry: h.page.text('EntryNumber', h.i)};",
    )) as { line: number; entry: string };
    expect(first.line).toBe(1);
    expect(first.entry).toMatch(/^\d/);
  });

  it("sorting a column reorders the rows and keeps the counts", async () => {
    const readFirst = `const t = window.__tle.store.activeTab; const h = window.__tle.store.tab(t.id).cache.locate(0); return h ? Number(h.page.text('EntryNumber', h.i)) : null;`;
    const sortBy = (dir: "ascending" | "descending") =>
      browser.execute(
        `const t = window.__tle.store.activeTab; return window.__tle.store.tab(t.id).dispatchView({type: 'sort.set', field: 'EntryNumber', direction: '${dir}'}).then(() => window.__tle.store.activeTab.generation);`,
      ) as Promise<number>;
    const settled = async () => {
      await browser.waitUntil(async () => (await browser.execute(readFirst)) !== null, { timeout: 30_000 });
      return (await browser.execute(readFirst)) as number;
    };
    const g0 = (await browser.execute("return window.__tle.store.activeTab.generation;")) as number;
    const g1 = await sortBy("ascending");
    expect(g1).toBeGreaterThan(g0);
    const asc = await settled();
    await sortBy("descending");
    const desc = await settled();
    expect(desc).toBeGreaterThan(asc);
    const rows = (await browser.execute("return window.__tle.store.activeTab.rowCount;")) as number;
    expect(rows).toBe(ROWS);
    await expect($('[data-testid="status-visible"]')).toHaveText(`Visible lines ${ROWS.toLocaleString("en-US")}`);
  });

  it("sorting by the Line and Tag headers (fields __line and __tag) reorders and shows no error", async () => {
    const firstLine = `const t = window.__tle.store.activeTab; const h = window.__tle.store.tab(t.id).cache.locate(0); return h ? h.page.line(h.i) : null;`;
    const tagAt = (row: number) =>
      `const t = window.__tle.store.activeTab; const h = window.__tle.store.tab(t.id).cache.locate(${row}); return h ? h.page.tag(h.i) : null;`;
    const sortBy = async (field: string, dir: "ascending" | "descending") => {
      await browser.execute(
        `const t = window.__tle.store.activeTab; return window.__tle.store.tab(t.id).dispatchView({type: 'sort.set', field: '${field}', direction: '${dir}'}).then(() => true);`,
      );
    };
    const gen = () => browser.execute("return window.__tle.store.activeTab.generation;") as Promise<number>;
    // The header field is what the grid sends: the page-column name, not the word "Line".
    const lineField = (await browser.execute("return window.__tle.store.activeTab.columns.order[0];")) as string;
    expect(lineField).toBe("__line");
    const g0 = await gen();
    await sortBy(lineField, "descending");
    expect(await gen()).toBeGreaterThan(g0);
    await browser.waitUntil(async () => (await browser.execute(firstLine)) === ROWS, { timeout: 30_000, timeoutMsg: "Line descending did not put Line 10000 first" });
    await sortBy(lineField, "ascending");
    await browser.waitUntil(async () => (await browser.execute(firstLine)) === 1, { timeout: 30_000, timeoutMsg: "Line ascending did not put Line 1 first" });
    // Tag: tag Lines 7 and 9, sort by Tag descending: a tagged row leads.
    const fid = (await browser.execute("return window.__tle.store.activeTab.fileId;")) as number;
    await browser.execute(`return window.__tle.tag(${fid}, [7, 9], true).then(() => true);`);
    await sortBy("__tag", "descending");
    await browser.waitUntil(async () => (await browser.execute(tagAt(0))) === true, { timeout: 30_000, timeoutMsg: "Tag descending did not put a tagged row first" });
    expect((await browser.execute(firstLine)) as number).toBeLessThanOrEqual(9);
    expect(await browser.execute("return window.__tle.store.activeTab.error;")).toBeNull();
    await browser.execute(`return window.__tle.tag(${fid}, [7, 9], false).then(() => true);`);
    await sortBy("EntryNumber", "ascending");
  });

  it("right-clicking a data cell shows no web context menu", async () => {
    const prevented = await browser.execute(
      "const c = document.querySelector('[data-testid=\"data-grid-canvas\"]'); const e = new MouseEvent('contextmenu', {bubbles: true, cancelable: true}); c.dispatchEvent(e); return e.defaultPrevented;",
    );
    expect(prevented).toBe(true);
  });
});
