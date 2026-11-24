// M18 against the real backend: the layout a tab saves comes back with its widths and hidden
// columns, Session ▸ Save writes in place after the first save and the title shows the session,
// a 20-file session restores every file with its tags, and the Settings window opens.
//
// Dialogs and extra windows are recorded by src-tauri, never shown (see m10.e2e.ts).
// Needs TLE_E2E_MFT, TLE_E2E_TMP, and TLE_APP_DATA_DIR (see scripts/e2e.sh).
import { browser, expect } from "@wdio/globals";
import fs from "node:fs";
import path from "node:path";

const MFT = process.env.TLE_E2E_MFT ?? "";
const TMP = process.env.TLE_E2E_TMP ?? "";
const DATA = process.env.TLE_APP_DATA_DIR ?? "";

interface Dialog { kind: string; title: string; text: string }

const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const tabCount = () => ex<number>("return window.__tle.store.getSnapshot().tabs.length;");
const dialogs = () => ex<Dialog[]>("return window.__tle.dialogs();");
const wait = (f: () => Promise<boolean>, msg: string) => browser.waitUntil(f, { timeout: 30_000, timeoutMsg: msg });
const title = () => call<string>("window.__TAURI__.core.invoke('e2e_window_title')");

function csv(name: string, rows: string[][]): string {
  const p = path.join(TMP, name);
  fs.writeFileSync(p, rows.map((r) => r.join(",")).join("\r\n") + "\r\n");
  return p;
}

async function closeEverything(): Promise<void> {
  await call("window.__tle.setDialogs({confirm: true})");
  if ((await tabCount()) > 0) await call("window.__tle.controller.closeAll()");
  await wait(async () => (await tabCount()) === 0, "tabs did not close");
  await dialogs();
}

async function openAndWait(files: string[]): Promise<void> {
  const before = await tabCount();
  await call(`window.__tle.open(${JSON.stringify(files)}, [])`);
  await wait(async () => (await tabCount()) >= before + files.length, "files did not open");
}

describe("real backend: M18 layouts, sessions, settings", () => {
  before(async () => {
    if (!MFT || !TMP || !DATA) throw new Error("TLE_E2E_MFT, TLE_E2E_TMP, and TLE_APP_DATA_DIR must be set (see scripts/e2e.sh)");
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await wait(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.controller && window.__tle.menu);")) === true, "app not ready");
    await closeEverything();
  });

  after(async () => {
    await closeEverything();
  });

  it("a tab's layout keeps its column widths and hidden columns across close and reopen", async () => {
    await closeEverything();
    await openAndWait([MFT]);
    const tab = await ex<{ id: string; type: string; cols: string[] }>(
      "const t = window.__tle.store.activeTab; return {id: t.id, type: t.schema.fileType, cols: t.columns.order.filter(n => n !== '__line' && n !== '__tag')};",
    );
    const [wide, hidden] = [tab.cols[1]!, tab.cols[2]!];
    await call(`window.__tle.store.tab(${JSON.stringify(tab.id)}).resizeColumn(${JSON.stringify(wide)}, 333)`);
    await call(`window.__tle.store.tab(${JSON.stringify(tab.id)}).hideColumn(${JSON.stringify(hidden)})`);
    await call(`window.__tle.store.closeTab(${JSON.stringify(tab.id)})`);
    const local = path.join(DATA, "Layouts", `${tab.type}.layout.local`);
    expect(fs.existsSync(local)).toBe(true);
    await openAndWait([MFT]);
    const back = await ex<{ width: number; hidden: string[] }>(
      `const t = window.__tle.store.activeTab; return {width: t.columns.widths[${JSON.stringify(wide)}], hidden: t.columns.hidden};`,
    );
    expect(back.width).toBe(333);
    expect(back.hidden).toContain(hidden);
  });

  it("Session > Save asks once, then writes in place; the title shows the session path", async () => {
    await closeEverything();
    const a = csv("m18a.csv", [["K"], ["a"], ["b"], ["c"]]);
    await openAndWait([a]);
    const fid = await ex<number>("return window.__tle.store.activeTab.fileId;");
    await call(`window.__tle.tag(${fid}, [1], true)`);
    const sess = path.join(TMP, "m18.tle_sess");
    fs.rmSync(sess, { force: true });
    await call(`window.__tle.setDialogs({saveFile: ${JSON.stringify(sess)}})`);
    await call("window.__tle.menu('file.session_save')");
    await wait(async () => fs.existsSync(sess), "the session file was not written");
    expect((await dialogs()).map((d) => d.kind)).toEqual(["save_file"]);
    await wait(async () => (await title()).endsWith(`| Session: ${sess}`), "the title does not show the session");
    expect(await title()).toMatch(/^TimelineReviewer v\S+ \| Session: /);
    // The second Save asks for nothing and rewrites the same file.
    await call(`window.__tle.tag(${fid}, [2], true)`);
    await call("window.__tle.menu('file.session_save')");
    await wait(async () => (JSON.parse(fs.readFileSync(sess, "utf8")) as { SessionFiles: Record<string, number[]> }).SessionFiles[a]?.length === 2, "the second save did not write in place");
    expect(await dialogs()).toEqual([]);
  });

  it("a session with 20 files restores every file with its tags", async () => {
    await closeEverything();
    const files: string[] = [];
    for (let i = 0; i < 20; i++) files.push(csv(`m18_${i}.csv`, [["K"], ["a"], ["b"], ["c"], ["d"]]));
    // Opening a session makes it the open one, so Save below writes straight to it.
    const sess = path.join(TMP, "m18_twenty.tle_sess");
    fs.writeFileSync(sess, JSON.stringify({ SessionFiles: Object.fromEntries(files.map((f) => [f, []])) }));
    await call(`window.__tle.open([], ${JSON.stringify([sess])})`);
    await wait(async () => (await tabCount()) === 20, "the session did not open its 20 files");
    await wait(async () => (await title()).endsWith(`| Session: ${sess}`), "the title does not show the session");
    const tabs = await ex<{ fileId: number; path: string }[]>("return window.__tle.store.getSnapshot().tabs.map(t => ({fileId: t.fileId, path: t.path}));");
    const want: Record<string, number> = {};
    for (const [i, t] of tabs.entries()) {
      want[t.path] = (i % 4) + 1;
      await call(`window.__tle.tag(${t.fileId}, [${want[t.path]}], true)`);
    }
    await dialogs();
    await call("window.__tle.menu('file.session_save')");
    await wait(async () => {
      const doc = JSON.parse(fs.readFileSync(sess, "utf8")) as { SessionFiles: Record<string, number[]> };
      return Object.values(doc.SessionFiles).every((l) => l.length === 1);
    }, "Save did not write the tags into the open session");
    expect(await dialogs()).toEqual([]); // in place: no panel
    await closeEverything();
    await call(`window.__tle.open([], ${JSON.stringify([sess])})`);
    await wait(async () => (await tabCount()) === 20, "the session did not reopen its 20 files");
    const got = await ex<{ fileId: number; path: string }[]>("return window.__tle.store.getSnapshot().tabs.map(t => ({fileId: t.fileId, path: t.path}));");
    for (const t of got) {
      await wait(
        async () => JSON.stringify(await call<number[]>(`window.__tle.taggedLines(${t.fileId})`)) === JSON.stringify([want[t.path]]),
        `tags of ${t.path} not restored`,
      );
    }
  });

  it("a session listing a missing file skips it and opens the rest with their tags", async () => {
    await closeEverything();
    const here = csv("m18_here.csv", [["K"], ["a"], ["b"]]);
    const gone = path.join(TMP, "m18_gone.csv");
    fs.rmSync(gone, { force: true });
    const sess = path.join(TMP, "m18_missing.tle_sess");
    fs.writeFileSync(sess, JSON.stringify({ SessionFiles: { [gone]: [1], [here]: [2] } }));
    await dialogs();
    await call(`window.__tle.open([], ${JSON.stringify([sess])})`);
    await wait(async () => (await tabCount()) === 1, "the session did not open its one file");
    const t = await ex<{ fileId: number; path: string }>("const t = window.__tle.store.activeTab; return {fileId: t.fileId, path: t.path};");
    expect(t.path).toBe(here);
    await wait(async () => JSON.stringify(await call<number[]>(`window.__tle.taggedLines(${t.fileId})`)) === "[2]", "the tag was not applied");
    expect(await dialogs()).toEqual([]); // a warning in Messages, no modal
  });

  it("Settings opens its window, and the store memory limit keeps its floor", async () => {
    await dialogs();
    await call("window.__tle.menu('app.settings')");
    await wait(async () => (await dialogs()).some((d) => d.kind === "window" && d.title === "Settings"), "the Settings window did not open");
    const kept = await call<{ storeMemoryLimitMib: number; minimum: number }>(
      "window.__TAURI__.core.invoke('set_app_settings', {settings: {storeMemoryLimitMib: 10, minimum: 512}})",
    );
    expect(kept).toEqual({ storeMemoryLimitMib: 512, minimum: 512 });
    expect((await call<{ storeMemoryLimitMib: number }>("window.__TAURI__.core.invoke('get_app_settings')")).storeMemoryLimitMib).toBe(512);
  });
});
