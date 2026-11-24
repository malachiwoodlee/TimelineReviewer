// M11 filtering and the M14 Tag filter against the real backend: the auto filter row (typing, the
// operator menu, the Tag checkbox), the column popup, the Filter Editor, the panel, Clear filters (⌘E),
// Apply value as filter (⇧⌘F), and the engine's time for a text filter on a generated MFT file (P7).
// Runs on a Mac with the real app (scripts/e2e.sh; E2E_SPEC=tests/e2e/filter.e2e.ts runs only this file).
//
// The auto filter row, the popup, the editor, and the panel are DOM, so these steps type and click the
// real elements. The funnel in the header is canvas-drawn, so the popup opens through `__tle.filter`,
// the call the funnel's click handler makes.
import { $, $$, browser, expect } from "@wdio/globals";
import fs from "node:fs";
import path from "node:path";

const TMP = process.env.TLE_E2E_TMP ?? "";
const MFT = process.env.TLE_E2E_MFT ?? "";
const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const wait = (f: () => Promise<boolean>, msg: string) => browser.waitUntil(f, { timeout: 30_000, timeoutMsg: msg });
const tabCount = () => ex<number>("return window.__tle.store.getSnapshot().tabs.length;");
const rows = () => ex<number>("return window.__tle.store.activeTab.rowCount;");
const activeId = () => ex<string>("return window.__tle.store.activeTab.id;");
const activeFileId = () => ex<number>("return window.__tle.store.activeTab.fileId;");
const rowsAre = (n: number, msg: string) => wait(async () => (await rows()) === n, `${msg}: expected ${n} rows`);
const byId = (id: string) => $(`[data-testid="${id}"]`);

function csv(name: string, lines: string[]): string {
  const p = path.join(TMP, name);
  fs.writeFileSync(p, lines.join("\r\n") + "\r\n");
  return p;
}

async function closeEverything(): Promise<void> {
  await call("window.__tle.setDialogs({confirm: true})");
  if ((await tabCount()) > 0) await call("window.__tle.controller.closeAll()");
  await wait(async () => (await tabCount()) === 0, "tabs did not close");
  await call("window.__tle.dialogs()");
}

async function openOne(p: string, expectRows: number): Promise<void> {
  await call(`window.__tle.open(${JSON.stringify([p])}, [])`);
  await wait(async () => (await tabCount()) === 1, "the file did not open");
  await rowsAre(expectRows, "after open");
}

/** Types into an auto filter cell and waits out the 750 ms delay by waiting for the row count. */
async function typeInto(column: string, value: string): Promise<void> {
  const input = await byId(`afr-input-${column}`);
  await input.setValue(value);
}

const selectCell = (id: string, col: number, row: number) =>
  call(`window.__tle.store.tab(${JSON.stringify(id)}).setSelection({focus: {col: ${col}, row: ${row}}, edge: {col: ${col}, row: ${row}}, ranges: [{col: ${col}, row: ${row}, width: 1, height: 1}]})`);

describe("real backend: filtering (M11) and the Tag filter (M14)", () => {
  before(async () => {
    if (!TMP) throw new Error("TLE_E2E_TMP must be set (see scripts/e2e.sh)");
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await wait(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.controller && window.__tle.menu && window.__tle.filter);")) === true, "app not ready");
    await closeEverything();
  });

  afterEach(async () => {
    await closeEverything();
  });

  const PATHS = ["Name,Note", "/applications/x,one", "/Applications/x,two", "beta,three", "Alpha,four", ",five"];

  it("F-01, F-04: the row is there, and typing filters after the delay (Contains, ignoring case)", async () => {
    await openOne(csv("f-a.csv", PATHS), 5);
    expect(await byId("auto-filter-row").isDisplayed()).toBe(true);
    expect(await byId("afr-tag").isExisting()).toBe(true);
    await typeInto("Name", "APPLIC");
    await rowsAre(2, "Contains APPLIC");
    expect(await byId("fp-text").getText()).toBe("[Name] Contains 'APPLIC'");
    const filter = await call<{ op: string; name: string }>("window.__tle.store.activeTab.view.filter");
    expect(filter.name).toBe("Contains");
  });

  it("F-02: the operator menu changes the filter, and Is Blank needs no text", async () => {
    await openOne(csv("f-b.csv", PATHS), 5);
    await typeInto("Name", "/app");
    await rowsAre(2, "Contains /app");
    await (await byId("afr-op-btn-Name")).click();
    await (await byId("afr-op-beginsWith")).click();
    await rowsAre(2, "Begins With /app");
    await typeInto("Name", "app");
    await rowsAre(0, "Begins With app");
    await (await byId("afr-op-btn-Name")).click();
    await (await byId("afr-op-isBlank")).click();
    await rowsAre(1, "Is Blank");
    await (await byId("afr-op-btn-Name")).click();
    await (await byId("afr-op-isNotBlank")).click();
    await rowsAre(4, "Is Not Blank");
  });

  it("F-10, F-14: Clear filters (⌘E) clears the column filters and leaves the sort", async () => {
    await openOne(csv("f-c.csv", PATHS), 5);
    const id = await activeId();
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).dispatchView({type: "sort.set", field: "Name", direction: "descending"})`);
    await typeInto("Name", "beta");
    await rowsAre(1, "Contains beta");
    await call("window.__tle.menu('tools.clear_filters')");
    await rowsAre(5, "after Clear filters");
    expect(await (await byId("afr-input-Name")).getValue()).toBe("");
    expect(await call<number>("window.__tle.store.activeTab.view.sort.length")).toBe(1);
    expect(await byId("filter-panel").isExisting()).toBe(false);
  });

  it("F-05, T-05: the Tag checkbox cycles all rows, tagged rows, untagged rows, all rows", async () => {
    await openOne(csv("f-d.csv", PATHS), 5);
    const fid = await activeFileId();
    await call(`window.__tle.tag(${fid}, [2, 5], true)`);
    const box = await byId("afr-tag");
    await box.click();
    await rowsAre(2, "tagged rows only");
    await box.click();
    await rowsAre(3, "untagged rows only");
    await box.click();
    await rowsAre(5, "all rows again");
    // Tagging while the tagged-only filter is on moves the row out (T-08: the view rebuilds).
    await box.click();
    await rowsAre(2, "tagged rows only, again");
    const id = await activeId();
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).tagRows([{first: 0, last: 0}])`);
    await rowsAre(1, "the untagged row left the tagged-only view");
  });

  it("F-06: the popup lists case-sensitive values, lowercase first, with (All) and (Blanks), and filters at once", async () => {
    await openOne(csv("f-e.csv", PATHS), 5);
    const id = await activeId();
    await call(`window.__tle.filter.openPopup(${JSON.stringify(id)}, "Name")`);
    await (await byId("column-filter-popup")).waitForDisplayed();
    const labels = await $$('[data-testid="pv-list"] label').map((l) => l.getText());
    expect(labels).toEqual(["(All)", "(Blanks)", "/applications/x", "/Applications/x", "Alpha", "beta"]);
    expect(await (await byId("pf-clear")).isEnabled()).toBe(false);
    expect(await (await byId("pv-search")).getAttribute("placeholder")).toBe("Enter text to search...");
    // Blanks off: the empty-name row goes.
    await (await byId("pv-blanks")).click();
    await rowsAre(4, "Blanks unchecked");
    // beta off too.
    await (await byId("pv-value-beta")).click();
    await rowsAre(3, "beta unchecked");
    expect(await (await byId("pf-clear")).isEnabled()).toBe(true);
    await (await byId("pf-clear")).click();
    await rowsAre(5, "Clear Filter");
    // Search narrows the list.
    await (await byId("pv-search")).setValue("alp");
    await wait(async () => (await $$('[data-testid="pv-list"] label').length) === 3, "the search did not narrow the list");
    await (await byId("pf-close")).click();
    expect(await byId("column-filter-popup").isExisting()).toBe(false);
  });

  it("F-06: (All) off shows nothing, then one value shows its rows, and case spellings are exact", async () => {
    await openOne(csv("f-f.csv", PATHS), 5);
    const id = await activeId();
    await call(`window.__tle.filter.openPopup(${JSON.stringify(id)}, "Name")`);
    await (await byId("column-filter-popup")).waitForDisplayed();
    await (await byId("pv-all")).click();
    await rowsAre(0, "(All) unchecked");
    await (await byId("pv-value-Alpha")).click();
    await rowsAre(1, "Alpha only");
    // The checkboxes are exact: ticking /applications/x does not bring /Applications/x with it.
    await (await byId("pv-value-/applications/x")).click();
    await rowsAre(2, "Alpha and /applications/x");
    await (await byId("pv-value-/applications/x")).click();
    await (await byId("pv-all")).click();
    await rowsAre(5, "(All) again");
    await (await byId("pv-value-/applications/x")).click();
    await rowsAre(4, "only the lowercase spelling unticked");
  });

  it("F-07, F-08, F-09: the Filter Editor's text tab applies, the panel shows it, and the recent list returns it", async () => {
    await openOne(csv("f-g.csv", PATHS), 5);
    const id = await activeId();
    await call(`window.__tle.filter.openEditor(${JSON.stringify(id)})`);
    await (await byId("filter-editor")).waitForDisplayed();
    await (await byId("fe-tab-text")).click();
    await (await byId("fe-text")).setValue("[Name] = 'beta' Or Contains([Note], 'one')");
    await (await byId("fe-ok")).click();
    await rowsAre(2, "the editor's filter");
    expect(await byId("filter-editor").isExisting()).toBe(false);
    expect(await byId("fp-text").getText()).toBe("[Name] Equals 'beta' Or [Note] Contains 'one'");
    // A parse error keeps the sheet open.
    await call(`window.__tle.filter.openEditor(${JSON.stringify(id)})`);
    await (await byId("filter-editor")).waitForDisplayed();
    await (await byId("fe-tab-text")).click();
    await (await byId("fe-text")).setValue("[Name] = ");
    await (await byId("fe-ok")).click();
    await (await byId("fe-error")).waitForDisplayed();
    await (await byId("fe-cancel")).click();
    // A second filter, then take the first back from the recent list.
    await call(`window.__tle.filter.openEditor(${JSON.stringify(id)})`);
    await (await byId("filter-editor")).waitForDisplayed();
    await (await byId("fe-tab-text")).click();
    await (await byId("fe-text")).setValue("[Name] = 'Alpha'");
    await (await byId("fe-ok")).click();
    await rowsAre(1, "the second filter");
    await (await byId("fp-mru")).click();
    await (await byId("fp-mru-1")).click();
    await rowsAre(2, "the recent filter");
    // The panel's checkbox switches it off and on.
    await (await byId("fp-enabled")).click();
    await rowsAre(5, "filter switched off");
    expect(await byId("fp-text").isDisplayed()).toBe(true);
    await (await byId("fp-enabled")).click();
    await rowsAre(2, "filter switched on");
  });

  it("F-07: the text tab completes column names", async () => {
    await openOne(csv("f-h.csv", PATHS), 5);
    const id = await activeId();
    await call(`window.__tle.filter.openEditor(${JSON.stringify(id)})`);
    await (await byId("filter-editor")).waitForDisplayed();
    await (await byId("fe-tab-text")).click();
    await (await byId("fe-text")).setValue("[No");
    await (await byId("fe-completion-Note")).waitForDisplayed();
    await (await byId("fe-cancel")).click();
  });

  it("F-11: Apply value as filter (⇧⌘F) writes the focused cell's text into its column's cell", async () => {
    await openOne(csv("f-i.csv", PATHS), 5);
    const id = await activeId();
    // Display columns: Line, Tag, Name, Note. Row 2 is "beta".
    await selectCell(id, 2, 2);
    await call("window.__tle.menu('tools.apply_value_filter')");
    await rowsAre(1, "beta");
    expect(await (await byId("afr-input-Name")).getValue()).toBe("beta");
  });

  it("P7: a text filter on a generated 10,000-row MFT file, dispatch to the view's row count", async () => {
    if (!MFT) return; // the script generates it; a direct run without it skips this step
    await openOne(MFT, 10_000);
    const id = await activeId();
    await browser.execute(
      `window.__p7 = null;
       const t = window.__tle.store.tab(${JSON.stringify(id)});
       const t0 = performance.now();
       t.dispatchView({type: "filter.set", filter: {op: "function", name: "Contains", args: [{op: "column", name: "FileName"}, {op: "literal", value: {t: "text", v: "a"}}]}})
         .then(() => { window.__p7 = performance.now() - t0; }, () => { window.__p7 = -1; });
       return true;`,
    );
    await wait(async () => (await call<number | null>("window.__p7")) !== null, "the filter did not finish");
    const ms = await call<number>("window.__p7");
    expect(ms).toBeGreaterThan(0);
    // The 300 ms target is for 2M rows (bench `p7_contains_on_2m_rows_through_the_udf`); 10,000 rows is far under.
    console.log(`P7 (10k MFT rows, Contains): ${ms.toFixed(0)} ms`);
    expect(ms).toBeLessThan(1500);
    expect(await rows()).toBeLessThan(10_000);
  });
});
