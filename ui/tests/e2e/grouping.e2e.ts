// M13 grouping against the real backend (R-01 to R-09): group rows and their labels, the R-08 order,
// expand and collapse through the Tools menu, nested levels, grouped columns leaving the grid and coming
// back in place, Clear groups, and the grouped XLSX export (group header rows and outline levels).
// Runs on a Mac with the real app (scripts/e2e.sh). Writes only under TLE_E2E_TMP.
import { browser, expect } from "@wdio/globals";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const TMP = process.env.TLE_E2E_TMP ?? "";
const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const wait = (f: () => Promise<boolean>, msg: string) => browser.waitUntil(f, { timeout: 30_000, timeoutMsg: msg });
const tab = () => "window.__tle.store.activeTab";
const rowCount = () => call<number>(`${tab()}.rowCount`);
const generation = () => call<number>(`${tab()}.generation`);
const api = () => `window.__tle.store.tab(${tab()}.id)`;

function csv(name: string, header: string[], rows: string[][]): string {
  const p = path.join(TMP, name);
  fs.writeFileSync(p, [header, ...rows].map((r) => r.join(",")).join("\r\n") + "\r\n");
  return p;
}

async function closeEverything(): Promise<void> {
  await call("window.__tle.setDialogs({confirm: true})");
  if ((await call<number>("window.__tle.store.getSnapshot().tabs.length")) > 0) await call("window.__tle.controller.closeAll()");
  await wait(async () => (await call<number>("window.__tle.store.getSnapshot().tabs.length")) === 0, "tabs did not close");
  await call("window.__tle.dialogs()");
}

/** Kinds, depths, and labels of the first `n` rows of the view, once their pages have landed. */
async function rows(n: number): Promise<{ kind: number; depth: number; label: string }[]> {
  // The driver has no async execute: the script leaves its answer on the window and the spec polls for it.
  await ex<boolean>(
    `window.__groupRows = null;
     const t = ${api()};
     (async () => {
       await t.cache.ensure(0);
       const out = [];
       for (let r = 0; r < ${n}; r++) {
         const hit = t.cache.locate(r);
         if (!hit) break;
         out.push({ kind: hit.page.kind(hit.i), depth: hit.page.depth(hit.i), label: hit.page.groupLabel(hit.i) });
       }
       window.__groupRows = out;
     })();
     return true;`,
  );
  await wait(async () => (await call<unknown>("window.__groupRows")) !== null, "rows did not load");
  return call<{ kind: number; depth: number; label: string }[]>("window.__groupRows");
}

describe("real backend: grouping (M13)", () => {
  before(async () => {
    if (!TMP) throw new Error("TLE_E2E_TMP must be set (see scripts/e2e.sh)");
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await wait(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.controller && window.__tle.menu);")) === true, "app not ready");
    await closeEverything();
  });
  after(async () => {
    await closeEverything();
  });

  const hosts = ["", " lead", "'q", "-h", "9", "Alpha.exe", "beta.exe", "x-m", "x-M"];

  it("groups by a column in the R-08 order, collapsed, with the R-03 label", async () => {
    const p = csv("group.csv", ["Host", "Value"], hosts.flatMap((h, i) => [[h, String(i)], [h, String(i + 100)]]));
    await call(`window.__tle.open(${JSON.stringify([p])}, [])`);
    await wait(async () => (await call<number>("window.__tle.store.getSnapshot().tabs.length")) === 1, "tab did not open");
    await wait(async () => (await rowCount()) === 18, "rows did not load");
    await call(`${api()}.dispatchView({type: "group.add", field: "Host"})`);
    await wait(async () => (await rowCount()) === hosts.length, "groups did not build");
    const r = await rows(hosts.length);
    expect(r.every((x) => x.kind === 1 && x.depth === 0)).toBe(true);
    // The empty value first, then a leading space, hyphen and apostrophe (the collation's order), digits, letters without regard to case; x-m before x-M.
    expect(r.map((x) => x.label)).toEqual([
      "Host:   (Count: 2)",
      "Host:  lead  (Count: 2)",
      "Host: -h  (Count: 2)",
      "Host: 'q  (Count: 2)",
      "Host: 9  (Count: 2)",
      "Host: Alpha.exe  (Count: 2)",
      "Host: beta.exe  (Count: 2)",
      "Host: x-m  (Count: 2)",
      "Host: x-M  (Count: 2)",
    ]);
  });

  it("the Host column leaves the grid while grouped and returns in place on UnGroup (R-01)", async () => {
    // The columns the grid shows (R-01 is about what is displayed; `columns.order` never changes with grouping).
    const shown = () =>
      call<string[]>("(() => { const c = window.__tle.store.activeTab.columns; return c.order.filter((n) => !c.hidden.includes(n) && !(c.grouped || []).includes(n)); })()");
    const grouped = await shown();
    expect(grouped).not.toContain("Host");
    expect(await call<string[]>("window.__tle.store.activeTab.columns.grouped")).toEqual(["Host"]);
    await call(`${api()}.dispatchView({type: "group.remove", field: "Host"})`);
    await wait(async () => (await rowCount()) === 18, "ungroup did not rebuild");
    expect(await call<string[]>("window.__tle.store.activeTab.columns.grouped")).toEqual([]);
    // Host is back between Tag and Value, not at the end.
    expect(await shown()).toEqual(["__line", "__tag", "Host", "Value"]);
    await call(`${api()}.dispatchView({type: "group.add", field: "Host"})`);
    await wait(async () => (await rowCount()) === hosts.length, "regroup did not build");
  });

  it("Expand all groups and Collapse all groups run from the Tools menu (R-05)", async () => {
    const g0 = await generation();
    await call('window.__tle.menu("tools.expand_groups")');
    await wait(async () => (await rowCount()) === hosts.length + 18, "expand did not land");
    expect(await generation()).toBeGreaterThan(g0);
    const open = await rows(3);
    expect(open.map((x) => x.kind)).toEqual([1, 0, 0]);
    expect(open[1]!.depth).toBe(1); // data rows sit at the group depth
    await call('window.__tle.menu("tools.collapse_groups")');
    await wait(async () => (await rowCount()) === hosts.length, "collapse did not land");
  });

  it("a group row opens and closes by its row, and the view keeps its open groups", async () => {
    await call(`${api()}.setGroupExpandedAt(0, true)`);
    await wait(async () => (await rowCount()) === hosts.length + 2, "group 0 did not open");
    await call(`${api()}.setGroupExpandedAt(0, false)`);
    await wait(async () => (await rowCount()) === hosts.length, "group 0 did not close");
  });

  it("two levels nest, each level's rows under its parent; Clear groups removes both (R-02, R-06)", async () => {
    await call(`${api()}.dispatchView({type: "group.add", field: "Value"})`);
    await wait(async () => (await rowCount()) === hosts.length, "two-level view did not build"); // top level still collapsed
    await call('window.__tle.menu("tools.expand_groups")');
    await wait(async () => (await rowCount()) === hosts.length + 18 + 18, "expand did not land"); // 9 + 18 value groups + 18 rows
    const r = await rows(4);
    expect(r.map((x) => x.depth)).toEqual([0, 1, 2, 1]);
    expect(r.map((x) => x.kind)).toEqual([1, 1, 0, 1]);
    expect(r[1]!.label).toMatch(/^Value: \d+  \(Count: 1\)$/);
    await call('window.__tle.menu("tools.clear_groups")');
    await wait(async () => (await rowCount()) === 18, "Clear groups did not rebuild");
    expect(await call<string[]>("window.__tle.store.activeTab.view.groups")).toEqual([]);
  });

  it("the grouped XLSX export writes a header row per group, in outline levels (E-05)", async () => {
    await call(`${api()}.dispatchView({type: "group.add", field: "Host"})`);
    await wait(async () => (await rowCount()) === hosts.length, "grouping did not build");
    const target = path.join(TMP, "grouped.xlsx");
    await call("window.__tle.dialogs()");
    await call(`window.__tle.setDialogs({saveFile: ${JSON.stringify(target)}})`);
    await call('window.__tle.menu("file.export_excel")');
    await browser.waitUntil(async () => fs.existsSync(target), { timeout: 60_000, timeoutMsg: "no export file" });
    const xml = execFileSync("unzip", ["-p", target, "xl/worksheets/sheet1.xml"], { maxBuffer: 64 * 1024 * 1024 }).toString("utf8");
    for (const label of ["Host: Alpha.exe  (Count: 2)", "Host: x-m  (Count: 2)", "Host: x-M  (Count: 2)"]) expect(xml).toContain(label);
    // 9 group rows at level 0 and 18 data rows at level 1.
    expect(xml.match(/outlineLevel="1"/g)?.length).toBe(18);
    expect(xml.indexOf("Host: Alpha.exe  (Count: 2)")).toBeLessThan(xml.indexOf("Host: beta.exe  (Count: 2)"));
  });

  it("the CSV export of a grouped view keeps the grouped column and its values, in the column's own place", async () => {
    expect(await call<string[]>("window.__tle.store.activeTab.view.groups")).toEqual(["Host"]);
    const target = path.join(TMP, "grouped.csv");
    await call("window.__tle.dialogs()");
    await call(`window.__tle.setDialogs({saveFile: ${JSON.stringify(target)}})`);
    await call('window.__tle.menu("file.export_csv")');
    await browser.waitUntil(async () => fs.existsSync(target), { timeout: 60_000, timeoutMsg: "no export file" });
    const lines = fs.readFileSync(target, "utf8").replace(/^﻿/, "").trim().split(/\r?\n/);
    expect(lines[0]).toBe("Line,Tag,Host,Value");
    expect(lines).toHaveLength(19); // the header and every data row, groups collapsed or not
    const at = (host: string) => lines.findIndex((l, i) => i > 0 && l.split(",")[2] === host);
    for (const h of hosts.filter((x) => x !== "")) expect(`${h}: ${at(h) > 0}`).toBe(`${h}: true`);
    expect(at("Alpha.exe")).toBeLessThan(at("beta.exe")); // rows follow the group order
  });
});
