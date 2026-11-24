// M10 acceptance 1 against the real backend: copy (Rust clipboard, with and without headers),
// tag and untag, session save and reopen with tags, Reopen last closed, the uncaught-session crash,
// and the shell rules around them (no modal ever shows, settings reach disk only at exit, the
// default skin is Light, the CSP blocks nothing the app uses).
//
// Every alert, confirmation, and file panel goes through src-tauri/src/dialogs.rs, which in this
// build records the call and answers it from `window.__tle.setDialogs`. Nothing is shown on screen.
// Needs TLE_E2E_MFT, TLE_E2E_TMP, and TLE_APP_DATA_DIR (see scripts/e2e.sh).
import { browser, expect } from "@wdio/globals";
import fs from "node:fs";
import path from "node:path";

const MFT = process.env.TLE_E2E_MFT ?? "";
const TMP = process.env.TLE_E2E_TMP ?? "";
const DATA = process.env.TLE_APP_DATA_DIR ?? "";
const NRE = "Object reference not set to an instance of an object.";

interface Dialog { kind: string; title: string; text: string }

const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const tabCount = () => ex<number>("return window.__tle.store.getSnapshot().tabs.length;");
const paths = () => ex<string[]>("return window.__tle.store.getSnapshot().tabs.map(t => t.path);");
const dialogs = () => ex<Dialog[]>("return window.__tle.dialogs();");
// An async hook call returns its result through a Promise the driver awaits.
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const wait = (f: () => Promise<boolean>, msg: string) => browser.waitUntil(f, { timeout: 30_000, timeoutMsg: msg });

/** Polls the clipboard until it holds `want`; on a timeout the error shows what it held. */
async function clipboardBecomes(want: string): Promise<void> {
  let last = "";
  await browser.waitUntil(async () => ((last = await call<string>("window.__tle.clipboard()")) === want), {
    timeout: 15_000,
    timeoutMsg: `the clipboard never held ${JSON.stringify(want)}`,
  }).catch(async (e: Error) => {
    const dbg = await ex<string>("const t = window.__tle.store.activeTab; return JSON.stringify({sel: t.selection, cols: t.columns, schema: t.schema.columns && t.schema.columns.map(c => c.name || c.id)});");
    throw new Error(`${e.message}; it held ${JSON.stringify(last)}; ${dbg}`);
  });
}

function csv(name: string, rows: string[][]): string {
  const p = path.join(TMP, name);
  fs.writeFileSync(p, rows.map((r) => r.join(",")).join("\r\n") + "\r\n");
  return p;
}

async function closeEverything(): Promise<void> {
  await call("window.__tle.setDialogs({confirm: true})");
  const n = await tabCount();
  if (n > 0) await call("window.__tle.controller.closeAll()");
  await wait(async () => (await tabCount()) === 0, "tabs did not close");
  await dialogs();
}

async function openAndWait(files: string[], sessions: string[] = []): Promise<void> {
  const before = await tabCount();
  await call(`window.__tle.open(${JSON.stringify(files)}, ${JSON.stringify(sessions)})`);
  await wait(async () => (await tabCount()) >= before + files.length, "files did not open");
}

const activeFileId = () => ex<number>("return window.__tle.store.activeTab.fileId;");
const activeId = () => ex<string>("return window.__tle.store.activeTab.id;");

describe("real backend: M10 flows", () => {
  before(async () => {
    if (!MFT || !TMP || !DATA) throw new Error("TLE_E2E_MFT, TLE_E2E_TMP, and TLE_APP_DATA_DIR must be set (see scripts/e2e.sh)");
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await wait(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.controller && window.__tle.menu);")) === true, "app not ready");
    await closeEverything();
  });

  after(async () => {
    await closeEverything();
  });

  it("starts Light, and the CSP blocks nothing the app uses", async () => {
    const bg = await ex<string>("return getComputedStyle(document.body).backgroundColor;");
    expect(bg).toBe("rgb(255, 255, 255)"); // the inline <style> applied under the CSP, and the skin is Light
    expect(await ex<string[]>("return window.__tle.cspViolations();")).toEqual([]);
  });

  it("copy: Rust writes the clipboard, with headers by default and without when the toggle is off", async () => {
    const a = csv("copy.csv", [["K", "V"], ["a", "1"], ["b", "2"], ["c", "3"]]);
    await openAndWait([a]);
    const id = await activeId();
    await call(
      `window.__tle.store.tab(${JSON.stringify(id)}).setSelection({focus: {col: 2, row: 0}, edge: {col: 3, row: 1}, ranges: [{col: 2, row: 0, width: 2, height: 2}]})`,
    );
    await call("window.__tle.focusGrid()");
    await call("window.__tle.menu('edit.copy')");
    await clipboardBecomes("K\tV\na\t1\nb\t2\n");
    // Tools > Copy column headers on ⌘C: off, then copy again.
    await call("window.__tle.menu('tools.copy_column_headers')");
    await call("window.__tle.focusGrid()");
    await call("window.__tle.menu('edit.copy')");
    await clipboardBecomes("a\t1\nb\t2\n");
    await call("window.__tle.menu('tools.copy_column_headers')"); // back on
    expect(await dialogs()).toEqual([]);
  });

  it("settings and the skin choice reach disk only at exit, not per toggle", async () => {
    await call("window.__tle.menu('tools.skin_dark')");
    await wait(async () => (await ex<string>("return getComputedStyle(document.body).backgroundColor;")) !== "rgb(255, 255, 255)", "dark skin did not apply");
    await call("window.__tle.menu('tools.skin_light')");
    await wait(async () => (await ex<string>("return getComputedStyle(document.body).backgroundColor;")) === "rgb(255, 255, 255)", "light skin did not apply");
    expect(fs.existsSync(path.join(DATA, "Settings", "TLE_settings.xml"))).toBe(false);
  });

  it("tag and untag keep the tagged Lines; Reopen last closed brings the tags back", async () => {
    await closeEverything();
    const a = csv("tags.csv", [["K"], ["a"], ["b"], ["c"], ["d"]]);
    await openAndWait([a]);
    const fid = await activeFileId();
    await call(`window.__tle.tag(${fid}, [1, 3, 4], true)`);
    expect(await call<number[]>(`window.__tle.taggedLines(${fid})`)).toEqual([1, 3, 4]);
    await call(`window.__tle.tag(${fid}, [3], false)`);
    expect(await call<number[]>(`window.__tle.taggedLines(${fid})`)).toEqual([1, 4]);
    // Close the tab (layout save, then close), then File > Reopen last closed.
    await call(`window.__tle.store.closeTab(${JSON.stringify(await activeId())})`);
    expect(await tabCount()).toBe(0);
    await call("window.__tle.menu('file.reopen')");
    await wait(async () => (await tabCount()) === 1, "Reopen last closed did not reopen");
    const fid2 = await activeFileId();
    await wait(async () => JSON.stringify(await call<number[]>(`window.__tle.taggedLines(${fid2})`)) === "[1,4]", "tags not restored");
    expect(await paths()).toEqual([a]);
  });

  it("session save writes TLE's shape; reopening the session restores the files and the tags", async () => {
    await closeEverything();
    const a = csv("s1.csv", [["K"], ["a"], ["b"], ["c"]]);
    const b = csv("s2.csv", [["K"], ["x"], ["y"]]);
    await openAndWait([a, b]);
    const tabs = await ex<{ fileId: number; path: string }[]>("return window.__tle.store.getSnapshot().tabs.map(t => ({fileId: t.fileId, path: t.path}));");
    await call(`window.__tle.tag(${tabs[0]!.fileId}, [2, 3], true)`);
    await call(`window.__tle.tag(${tabs[1]!.fileId}, [1], true)`);
    const sess = path.join(TMP, "saved.tle_sess");
    await call(`window.__tle.setDialogs({saveFile: ${JSON.stringify(sess)}})`);
    await call("window.__tle.menu('file.session_save')");
    await wait(async () => fs.existsSync(sess), "the session file was not written");
    const doc = JSON.parse(fs.readFileSync(sess, "utf8")) as { SessionFiles: Record<string, number[]> };
    expect(doc.SessionFiles).toEqual({ [a]: [2, 3], [b]: [1] });
    expect((await dialogs()).map((d) => d.kind)).toEqual(["save_file"]);

    await closeEverything();
    await call(`window.__tle.setDialogs({pickFile: ${JSON.stringify(sess)}})`);
    await call("window.__tle.menu('file.session_open')"); // Session > Open is session open
    await wait(async () => (await tabCount()) === 2, "the session did not reopen its files");
    expect(await paths()).toEqual([a, b]);
    const fids = await ex<number[]>("return window.__tle.store.getSnapshot().tabs.map(t => t.fileId);");
    await wait(async () => JSON.stringify(await call<number[]>(`window.__tle.taggedLines(${fids[0]})`)) === "[2,3]", "tags of the first file not restored");
    expect(await call<number[]>(`window.__tle.taggedLines(${fids[1]})`)).toEqual([1]);
    expect((await dialogs()).map((d) => d.kind)).toEqual(["pick_file"]);
  });

  it("File > Open treats a .tle_sess file as a data file, the command line as a session", async () => {
    await closeEverything();
    const a = csv("only.csv", [["K"], ["a"]]);
    const asData = csv("looks-like-a-session.tle_sess", [["K"], ["row"]]);
    await call(`window.__tle.setDialogs({pickFiles: ${JSON.stringify([asData])}})`);
    await call("window.__tle.menu('file.open')");
    await wait(async () => (await tabCount()) === 1, "File > Open did not open the file");
    expect(await paths()).toEqual([asData]);
    expect((await dialogs()).map((d) => [d.kind, d.title])).toEqual([["pick_files", "Select files to open"]]);
    // An open event with files and a session: the session first, then the files (D-18).
    const sess = path.join(TMP, "order.tle_sess");
    fs.writeFileSync(sess, JSON.stringify({ SessionFiles: { [a]: [] } }));
    await call(`window.__tle.open(${JSON.stringify([asData])}, ${JSON.stringify([sess])})`);
    await wait(async () => (await tabCount()) === 2, "session then file did not open");
    expect(await paths()).toEqual([a, asData]); // the session closed the old tab, opened its own, then the file
  });

  it("an uncaught session error closes every tab, saves their layouts, and shows one crash alert", async () => {
    await closeEverything();
    const g1 = csv("c1.csv", [["K"], ["a"]]);
    const g2 = csv("c2.csv", [["K"], ["b"]]);
    await openAndWait([MFT, g1, g2]);
    expect(await tabCount()).toBe(3);
    const type = await ex<string>("return window.__tle.store.getSnapshot().tabs[0].schema.fileType;");
    const local = path.join(DATA, "Layouts", `${type}.layout.local`);
    fs.rmSync(local, { force: true });
    const empty = path.join(TMP, "empty.tle_sess");
    fs.writeFileSync(empty, "");
    await dialogs(); // drop anything recorded so far
    await call(`window.__tle.open([], ${JSON.stringify([empty])})`);
    await wait(async () => (await tabCount()) === 0, "tabs stayed open after the crash");
    expect(fs.existsSync(local)).toBe(true); // CloseAllTabs saved the layout before the tabs closed
    // Exactly one alert, titled and worded as TLE's crash report, and no confirmation or panel.
    expect(await dialogs()).toEqual([{ kind: "alert", title: "Unhandled exception", text: NRE }]);
    // The app is still alive and usable.
    await openAndWait([g1]);
    expect(await tabCount()).toBe(1);
  });

  it("the page reported no CSP violation across all of it", async () => {
    expect(await ex<string[]>("return window.__tle.cspViolations();")).toEqual([]);
  });
});
