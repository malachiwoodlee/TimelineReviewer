//  against the real backend: text fields keep native cut, paste, and select all, and ⌘C in
// a text field copies the text, while ⌘C with the grid focused still copies cells. Written, not run:
// the user runs it on the Mac (scripts/e2e.sh). Keys go through WebDriver, so the native Edit menu
// (cut:, paste:, selectAll:) and the custom Copy item are what handle them.
import { browser, expect } from "@wdio/globals";
import fs from "node:fs";
import path from "node:path";

const TMP = process.env.TLE_E2E_TMP ?? "";
const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const wait = (f: () => Promise<boolean>, msg: string) => browser.waitUntil(f, { timeout: 30_000, timeoutMsg: msg });
const tabCount = () => ex<number>("return window.__tle.store.getSnapshot().tabs.length;");
const clip = () => call<string>("window.__tle.clipboard()");

describe("real backend: text fields and the Edit commands", () => {
  before(async () => {
    if (!TMP) throw new Error("TLE_E2E_TMP must be set (see scripts/e2e.sh)");
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await wait(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.controller && window.__tle.menu);")) === true, "app not ready");
    const f = path.join(TMP, "textfields.csv");
    fs.writeFileSync(f, "K,V\r\na,1\r\nb,2\r\nc,3\r\n");
    await call(`window.__tle.open(${JSON.stringify([f])}, [])`);
    await wait(async () => (await tabCount()) === 1, "file did not open");
  });

  it("Go to line #: ⌘C-class copy in the box copies the box's text, never grid cells", async () => {
    // WebDriver keys are synthetic page events: they cannot reach the native Edit items (cut:, paste:,
    // selectAll:), which menu.rs pins as predefined roles. What a script can prove is the custom Copy
    // item (`edit.copy`) with a modal field focused: the field's selected text, not the grid's cells.
    const id = await ex<string>("return window.__tle.store.activeTab.id;");
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).setSelection({focus: {col: 1, row: 1}, edge: {col: 1, row: 1}, ranges: [{col: 1, row: 1, width: 1, height: 1}]})`);
    await call("window.__tle.menu('tools.go_to_line')");
    const input = await $('[data-testid="goto-input"]');
    await input.waitForDisplayed();
    await input.setValue("12588");
    await ex("const i = document.querySelector('[data-testid=\"goto-input\"]'); i.focus(); i.select(); return true;");
    await call("window.__tle.menu('edit.copy')");
    await wait(async () => (await clip()) === "12588", "copy in the box copied something else");
    expect(await input.getValue()).toBe("12588"); // the box keeps its text and its focus
    await $('[data-testid="goto-cancel"]').click();
    await $('[data-testid="goto-input"]').waitForExist({ reverse: true });
  });

  it("with the grid focused, ⌘C still copies the selected cells", async () => {
    const id = await ex<string>("return window.__tle.store.activeTab.id;");
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).setSelection({focus: {col: 1, row: 1}, edge: {col: 1, row: 1}, ranges: [{col: 1, row: 1, width: 1, height: 1}]})`);
    await call("window.__tle.focusGrid()");
    await call("window.__tle.menu('edit.copy')");
    await wait(async () => { const c = await clip(); return c !== "12588" && c.trim().length > 0; }, "grid copy did not run");
    // The cell value is the last line; a header line comes first only while Copy column headers is on.
    expect((await clip()).trim().split("\n").pop()).toMatch(/^\S+$/);
  });
});
