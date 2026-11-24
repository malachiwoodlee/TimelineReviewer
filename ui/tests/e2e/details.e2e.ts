// M16 Details views against the real backend: the Details pane (View menu), the Cell contents window
// opened from a double click (G-26, D-05), and the super timeline Details window (D-04). The extra
// windows are created hidden in this build and recorded as `window` dialogs (src-tauri/src/aux_windows.rs);
// the pages inside still load, so the spec switches to them and drives them. The double click calls the
// same `DetailsController.cellActivated` the grid's click handler calls: a canvas click depends on the
// window size. The unit test for the grid wiring covers the click-to-cellActivated step.
import { browser, expect } from "@wdio/globals";
import fs from "node:fs";
import path from "node:path";

const TMP = process.env.TLE_E2E_TMP ?? "";
const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const wait = (f: () => Promise<boolean>, msg: string) => browser.waitUntil(f, { timeout: 30_000, timeoutMsg: msg });
const tabCount = () => ex<number>("return window.__tle.store.getSnapshot().tabs.length;");

function write(name: string, text: string): string {
  const p = path.join(TMP, name);
  fs.writeFileSync(p, text);
  return p;
}

async function closeEverything(): Promise<void> {
  await call("window.__tle.setDialogs({confirm: true})");
  if ((await tabCount()) > 0) await call("window.__tle.controller.closeAll()");
  await wait(async () => (await tabCount()) === 0, "tabs did not close");
  await call("window.__tle.dialogs()");
}

const SUPER_HEADER = "date,time,timezone,macb,source,sourcetype,type,user,host,short,desc,version,filename,inode,notes,format,extra";
const SUPER_ROW = "01/02/2020,03:04:05,UTC,M...,FILE,NTFS $MFT,Content Modification Time,-,HOST1,x.lnk,a\\n\\nb,2,TSK:/Users/a/x.lnk,123,-,filestat,size: 10";

/** Switches to the window whose page was loaded with `?window=<kind>`. Cell contents windows stay open
 * after their test, so the window is found by its URL, not by being the other one. */
async function switchToKind(main: string, kind: string): Promise<void> {
  const url = (): Promise<string> => ex<string>("return location.search;");
  await browser.waitUntil(
    async () => {
      for (const h of await browser.getWindowHandles()) {
        if (h === main) continue;
        await browser.switchToWindow(h);
        if ((await url()).includes(`window=${kind}`)) return true;
      }
      await browser.switchToWindow(main);
      return false;
    },
    { timeout: 15_000, timeoutMsg: `no ${kind} window opened` },
  );
}

describe("real backend: Details views (M16)", () => {
  let main = "";
  before(async () => {
    if (!TMP) throw new Error("TLE_E2E_TMP must be set (see scripts/e2e.sh)");
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await wait(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.controller && window.__tle.menu && window.__tleDetails);")) === true, "app not ready");
    main = await browser.getWindowHandle();
    await closeEverything();
  });

  after(async () => {
    await browser.switchToWindow(main);
    await closeEverything();
  });

  it("View > Details pane lists the focused row's fields, hidden columns last, and toggles off", async () => {
    const f = write("pane.csv", 'Name,Notes\r\nalpha,"x,y"\r\nbeta,z\r\n');
    await call(`window.__tle.open(${JSON.stringify([f])}, [])`);
    await wait(async () => (await tabCount()) === 1, "file did not open");
    expect(await ex<boolean>("return document.querySelector('[data-testid=details-pane]') === null;")).toBe(true);
    await call("window.__tle.menu('view.details_pane')");
    await wait(async () => await ex<boolean>("return document.querySelector('[data-testid=details-pane]') !== null;"), "pane did not show");
    const id = await ex<string>("return window.__tle.store.activeTab.id;");
    await call(
      `window.__tle.store.tab(${JSON.stringify(id)}).setSelection({focus: {col: 2, row: 0}, edge: {col: 2, row: 0}, ranges: [{col: 2, row: 0, width: 1, height: 1}]})`,
    );
    await wait(
      async () => (await ex<string[]>("return [...document.querySelectorAll('[data-testid=details-value]')].map(e => e.value);")).includes("x,y"),
      "pane did not show the focused row",
    );
    const fields = await ex<string[]>("return [...document.querySelectorAll('[data-testid=details-field]')].map(e => e.textContent);");
    expect(fields).toEqual(["Line", "Tag", "Name", "Notes"]);
    await call("window.__tle.menu('view.details_pane')");
    await wait(async () => await ex<boolean>("return document.querySelector('[data-testid=details-pane]') === null;"), "pane did not hide");
    await closeEverything();
  });

  it("clicking a cell twice opens Cell contents in a separate window; Format splits on the chosen separator", async () => {
    const f = write("cell.csv", 'Name,Notes\r\nalpha,"x,y,z"\r\n');
    await call(`window.__tle.open(${JSON.stringify([f])}, [])`);
    await wait(async () => (await tabCount()) === 1, "file did not open");
    const id = await ex<string>("return window.__tle.store.activeTab.id;");
    await ex("return window.__tle.dialogs();"); // drop earlier records
    await call(`window.__tleDetails.cellActivated(${JSON.stringify(id)}, 4, 0)`); // grid column 4 is Notes
    await wait(async () => (await call<{ kind: string }[]>("window.__tle.dialogs()")).some((d) => d.kind === "window"), "no window was opened");
    await switchToKind(main, "cell");
    await wait(async () => await ex<boolean>("return !!document.querySelector('[data-testid=cell-text]');"), "the viewer did not load");
    expect(await ex<string>("return document.querySelector('[data-testid=cell-text]').value;")).toBe("x,y,z");
    expect(await ex<boolean>("return document.querySelector('[data-testid=cell-replace-comma]').checked;")).toBe(true);
    await ex("document.querySelector('[data-testid=cell-format]').click(); return true;");
    expect(await ex<string>("return document.querySelector('[data-testid=cell-text]').value;")).toBe("x\ny\nz");
    expect(await ex<string>("return document.querySelector('[data-testid=cell-font-size]').value;")).toBe("12");
    await browser.switchToWindow(main);
    await closeEverything();
  });

  it("a super timeline row opens the Details window with the fixed fields", async () => {
    const f = write("super.csv", `${SUPER_HEADER}\r\n${SUPER_ROW}\r\n`);
    await call(`window.__tle.open(${JSON.stringify([f])}, [])`);
    await wait(async () => (await tabCount()) === 1, "file did not open");
    const id = await ex<string>("return window.__tle.store.activeTab.id;");
    await ex("return window.__tle.dialogs();");
    await call(`window.__tleDetails.cellActivated(${JSON.stringify(id)}, 3, 0)`);
    let rec: { kind: string; title: string }[] = [];
    await wait(async () => {
      rec.push(...(await call<{ kind: string; title: string }[]>("window.__tle.dialogs()")));
      return rec.some((d) => d.kind === "window");
    }, "no Details window was opened");
    expect(rec.find((d) => d.kind === "window")!.title).toBe("Details for super timeline entry. Line # 1, Inode: 123");
    await switchToKind(main, "details");
    await wait(async () => await ex<boolean>("return !!document.querySelector('[data-testid=\"details-Line #\"]');"), "the Details page did not load");
    await wait(async () => (await ex<string>("return document.querySelector('[data-testid=\"details-Line #\"]').value;")) === "1", "no entry shown");
    expect(await ex<string>("return document.querySelector('[data-testid=\"details-Host name\"]').value;")).toBe("HOST1");
    expect(await ex<string>("return document.querySelector('[data-testid=\"details-Inode\"]').value;")).toBe("123");
    expect((await ex<string>("return document.querySelector('[data-testid=\"details-Long description\"]').value;")).replace(/\r\n/g, "\n")).toBe("a\nb");
    await browser.switchToWindow(main);
    await closeEverything();
  });
});
