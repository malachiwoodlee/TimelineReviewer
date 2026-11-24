//  (SPEC O-09): every open path shows the wait sheet within 100 ms of the action, before
// ingest starts. A MutationObserver in the page stamps the moment `[data-testid="wait-sheet"]` is
// added, against a `performance.now` taken when the action began, so WebDriver latency is not
// counted. File panels are answered by src-tauri/src/dialogs.rs (no modal shows).
// Needs TLE_E2E_MFT, TLE_E2E_TMP (see scripts/e2e.sh). Run on demand.
import { browser, expect } from "@wdio/globals";
import fs from "node:fs";
import path from "node:path";

const MFT = process.env.TLE_E2E_MFT ?? "";
const TMP = process.env.TLE_E2E_TMP ?? "";
const BUDGET_MS = 100;

interface Seen { ms: number; text: string }

const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const tabCount = () => ex<number>("return window.__tle.store.getSnapshot().tabs.length;");
const wait = (f: () => Promise<boolean>, msg: string) => browser.waitUntil(f, { timeout: 60_000, timeoutMsg: msg });

/** Installs the observer once; `armSheet` starts a clock, `sheetSeen` reads the first sighting. */
async function install(): Promise<void> {
  await ex(`
    if (!window.__sheet) {
      const s = { t0: 0, seen: null };
      window.__sheet = s;
      const check = () => {
        const el = document.querySelector('[data-testid="wait-sheet"]');
        if (el && !s.seen && s.t0) s.seen = { ms: performance.now() - s.t0, text: document.querySelector('[data-testid="wait-sheet-text"]').textContent };
      };
      new MutationObserver(check).observe(document.body, { childList: true, subtree: true });
    }
    return true;`);
}
const arm = () => ex("window.__sheet.seen = null; window.__sheet.t0 = performance.now(); return true;");
const seen = () => ex<Seen | null>("return window.__sheet.seen;");

async function expectSheet(name: string): Promise<void> {
  await wait(async () => (await seen()) !== null, `no wait sheet ever showed for ${name}`);
  const s = (await seen())!;
  expect(s.text).toContain(`Loading file ${name}`);
  expect(s.ms).toBeLessThanOrEqual(BUDGET_MS);
  // The sheet goes away once the load finishes.
  await wait(async () => !(await $('[data-testid="wait-sheet"]').isExisting()), "the wait sheet never went away");
}

async function closeEverything(): Promise<void> {
  await call("window.__tle.setDialogs({confirm: true})");
  if ((await tabCount()) > 0) await call("window.__tle.controller.closeAll()");
  await wait(async () => (await tabCount()) === 0, "tabs did not close");
  await call("window.__tle.dialogs()");
}

describe("the wait sheet shows within 100 ms on every open path (O-09)", () => {
  const name = path.basename(MFT);

  before(async () => {
    if (!MFT || !TMP) throw new Error("TLE_E2E_MFT and TLE_E2E_TMP are required (see scripts/e2e.sh)");
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await browser.waitUntil(async () => (await browser.execute("return !!(window.__tle && window.__tle.controller);")) === true, { timeout: 30_000 });
    await install();
  });

  beforeEach(closeEverything);

  it("File > Open", async () => {
    await call(`window.__tle.setDialogs({pickFiles: ${JSON.stringify([MFT])}})`);
    await arm();
    await call("window.__tle.menu('file.open')");
    await expectSheet(name);
    await wait(async () => (await tabCount()) === 1, "File > Open did not open the file");
  });

  it("window drop, Dock drop, and Open With (one FilesOpened path)", async () => {
    await arm();
    await call(`window.__tle.open(${JSON.stringify([MFT])})`);
    await expectSheet(name);
    await wait(async () => (await tabCount()) === 1, "the drop did not open the file");
  });

  it("shows how many files wait behind the one loading", async () => {
    const b = path.join(TMP, "second.csv");
    fs.writeFileSync(b, "K\r\na\r\n");
    await arm();
    await call(`window.__tle.open(${JSON.stringify([MFT, b])})`);
    await wait(async () => (await seen()) !== null, "no wait sheet showed");
    expect((await seen())!.text).toContain("(1 more waiting)");
    await wait(async () => (await tabCount()) === 2, "both files did not open");
  });

  it("Session > Open", async () => {
    const sess = path.join(TMP, "sheet.tle_sess");
    fs.writeFileSync(sess, JSON.stringify({ SessionFiles: { [MFT]: [] } }));
    await call(`window.__tle.setDialogs({pickFile: ${JSON.stringify(sess)}})`);
    await arm();
    await call("window.__tle.menu('file.session_open')");
    await expectSheet("sheet.tle_sess");
    await wait(async () => (await tabCount()) === 1, "the session did not open its file");
  });

  it("File > Reopen last closed", async () => {
    await call(`window.__tle.open(${JSON.stringify([MFT])})`);
    await wait(async () => (await tabCount()) === 1, "setup open failed");
    await call(`window.__tle.store.closeTab(window.__tle.store.getSnapshot().activeId)`);
    await arm();
    await call("window.__tle.menu('file.reopen')");
    await expectSheet(name);
    await wait(async () => (await tabCount()) === 1, "Reopen last closed did not reopen");
  });
});
