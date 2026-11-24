// M14 tagging against the real backend: tag by the checkbox path and by Tools > Tag, save the
// session, close everything, reopen the session, and find the tags intact. Runs on a Mac with the real app (scripts/e2e.sh).
//
// The checkbox step calls the same `TabApi.tagRows` the grid's click handler calls (`Grid.tsx`
// `onCellClick` on the Tag cell); it does not synthesize a canvas click, whose pixel position depends on
// the window size. The unit test "the grid wiring (T-01)" covers the click-to-tagRows step.
import { browser, expect } from "@wdio/globals";
import fs from "node:fs";
import path from "node:path";

const TMP = process.env.TLE_E2E_TMP ?? "";
const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const wait = (f: () => Promise<boolean>, msg: string) => browser.waitUntil(f, { timeout: 30_000, timeoutMsg: msg });
const tabCount = () => ex<number>("return window.__tle.store.getSnapshot().tabs.length;");
const activeFileId = () => ex<number>("return window.__tle.store.activeTab.fileId;");
const activeId = () => ex<string>("return window.__tle.store.activeTab.id;");
const tagged = (fid: number) => call<number[]>(`window.__tle.taggedLines(${fid})`);

function csv(name: string, rows: string[][]): string {
  const p = path.join(TMP, name);
  fs.writeFileSync(p, rows.map((r) => r.join(",")).join("\r\n") + "\r\n");
  return p;
}

async function closeEverything(): Promise<void> {
  await call("window.__tle.setDialogs({confirm: true})");
  if ((await tabCount()) > 0) await call("window.__tle.controller.closeAll()");
  await wait(async () => (await tabCount()) === 0, "tabs did not close");
  await call("window.__tle.dialogs()");
}

const select = (id: string, first: number, last: number) =>
  call(
    `window.__tle.store.tab(${JSON.stringify(id)}).setSelection({focus: {col: 0, row: ${first}}, edge: {col: 0, row: ${last}}, ranges: [{col: 0, row: ${first}, width: 1, height: ${last - first + 1}}]})`,
  );

describe("real backend: tagging (M14)", () => {
  before(async () => {
    if (!TMP) throw new Error("TLE_E2E_TMP must be set (see scripts/e2e.sh)");
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await wait(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.controller && window.__tle.menu);")) === true, "app not ready");
    await closeEverything();
  });

  after(async () => {
    await closeEverything();
  });

  it("the checkbox, Tools > Tag (each row flips on its own), and next tagged, then the session round trip keeps the tags", async () => {
    const a = csv("tag-a.csv", [["K"], ["a"], ["b"], ["c"], ["d"], ["e"], ["f"]]);
    const b = csv("tag-b.csv", [["K"], ["x"], ["y"], ["z"]]);
    await call(`window.__tle.open(${JSON.stringify([a, b])}, [])`);
    await wait(async () => (await tabCount()) === 2, "files did not open");
    const tabs = await ex<{ id: string; fileId: number }[]>("return window.__tle.store.getSnapshot().tabs.map(t => ({id: t.id, fileId: t.fileId}));");

    // File A, the Tag checkbox: row 1 (Line 2).
    await call(`window.__tle.store.activate(${JSON.stringify(tabs[0]!.id)})`);
    await call(`window.__tle.store.tab(${JSON.stringify(tabs[0]!.id)}).tagRows([{first: 1, last: 1}])`);
    await wait(async () => JSON.stringify(await tagged(tabs[0]!.fileId)) === "[2]", "the checkbox did not tag Line 2");

    // Tools > Tag on rows 0 to 2 (Lines 1 to 3): Line 2 was tagged, so it untags and Lines 1 and 3 tag (X3).
    await select(tabs[0]!.id, 0, 2);
    await call("window.__tle.menu('tools.tag')");
    await wait(async () => JSON.stringify(await tagged(tabs[0]!.fileId)) === "[1,3]", "Tools > Tag did not flip each row on its own");

    // Next tagged from row 1 (Line 2) is Line 3 (row 2); from row 2 it wraps to Line 1 (row 0).
    await select(tabs[0]!.id, 1, 1);
    await call("window.__tle.menu('tools.next_tagged')");
    await wait(async () => (await ex<number>("return window.__tle.store.activeTab.selection.focus.row;")) === 2, "next tagged did not move to row 2");
    await call("window.__tle.menu('tools.next_tagged')");
    await wait(async () => (await ex<number>("return window.__tle.store.activeTab.selection.focus.row;")) === 0, "next tagged did not wrap to row 0");

    // File B, Tools > Tag on one row.
    await call(`window.__tle.store.activate(${JSON.stringify(tabs[1]!.id)})`);
    await select(tabs[1]!.id, 2, 2);
    await call("window.__tle.menu('tools.tag')");
    await wait(async () => JSON.stringify(await tagged(tabs[1]!.fileId)) === "[3]", "Tools > Tag did not tag Line 3 of file B");

    // The grid shows the tags: the page cache holds Tag true for exactly those rows.
    const shown = await ex<boolean[]>(`
      const t = window.__tle.store.tab(${JSON.stringify(tabs[0]!.id)});
      return [0, 1, 2, 3].map(r => { const h = t.cache.locate(r); return h ? h.page.tag(h.i) : null; });`);
    expect(shown).toEqual([true, false, true, false]);

    // Session > Save, close, Session > Open.
    const sess = path.join(TMP, "tagging.tle_sess");
    await call(`window.__tle.setDialogs({saveFile: ${JSON.stringify(sess)}})`);
    await call("window.__tle.menu('file.session_save')");
    await wait(async () => fs.existsSync(sess), "the session file was not written");
    const doc = JSON.parse(fs.readFileSync(sess, "utf8")) as { SessionFiles: Record<string, number[]> };
    expect(doc.SessionFiles).toEqual({ [a]: [1, 3], [b]: [3] });

    await closeEverything();
    await call(`window.__tle.setDialogs({pickFile: ${JSON.stringify(sess)}})`);
    await call("window.__tle.menu('file.session_open')");
    await wait(async () => (await tabCount()) === 2, "the session did not reopen its files");
    const fids = await ex<number[]>("return window.__tle.store.getSnapshot().tabs.map(t => t.fileId);");
    await wait(async () => JSON.stringify(await tagged(fids[0]!)) === "[1,3]", "file A's tags not restored");
    expect(await tagged(fids[1]!)).toEqual([3]);

    // Untag through the checkbox path after the reopen (the active tab is file B, the last opened).
    const idB = await activeId();
    const fidB = await activeFileId();
    expect(fidB).toBe(fids[1]);
    await call(`window.__tle.store.tab(${JSON.stringify(idB)}).tagRows([{first: 2, last: 2}])`);
    await wait(async () => (await tagged(fidB)).length === 0, "the checkbox did not untag Line 3 of file B");
  });
});
