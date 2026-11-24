// M17 export against the real backend (E-01 to E-05): File ▸ Export ▸ CSV and Excel on a generated
// MFTECmd CSV. The save panel is answered by the e2e build (a scratch path), so the spec checks the
// panel's title and default name, TLE's result messages, and the files themselves: the CSV's BOM,
// header, order, and date text; the XLSX's sheet name, typed cells, date number format, and outline
// groups. Needs TLE_E2E_MFT and TLE_E2E_TMP (scripts/e2e.sh). Writes only under TLE_E2E_TMP.
import { browser, expect } from "@wdio/globals";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const FIXTURE = process.env.TLE_E2E_MFT ?? "";
const TMP = process.env.TLE_E2E_TMP ?? "";
const ROWS = 10_000;

type Dialog = { kind: string; title: string; text: string };
const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const dialogs = () => call<Dialog[]>("window.__tle.dialogs()");
const tabId = () => ex<string>("return window.__tle.store.activeTab.id;");

async function exportTo(menuId: string, target: string): Promise<Dialog[]> {
  await dialogs();
  await call(`window.__tle.setDialogs({saveFile: ${JSON.stringify(target)}})`);
  await call(`window.__tle.menu(${JSON.stringify(menuId)})`);
  await browser.waitUntil(async () => fs.existsSync(target), { timeout: 60_000, timeoutMsg: `${target} was not written` });
  let seen: Dialog[] = [];
  await browser.waitUntil(async () => {
    seen = seen.concat(await dialogs());
    return seen.some((d) => d.kind === "alert");
  }, { timeout: 30_000, timeoutMsg: "no result message" });
  return seen;
}

const unzip = (file: string, entry: string) => execFileSync("unzip", ["-p", file, entry], { maxBuffer: 256 * 1024 * 1024 }).toString("utf8");

describe("real backend: export (M17)", () => {
  before(async () => {
    if (!FIXTURE || !TMP) throw new Error("TLE_E2E_MFT and TLE_E2E_TMP must be set (see scripts/e2e.sh)");
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await browser.waitUntil(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.controller && window.__tle.menu);")) === true, { timeout: 30_000 });
    await call("window.__tle.setDialogs({confirm: true})");
    if ((await ex<number>("return window.__tle.store.getSnapshot().tabs.length;")) > 0) await call("window.__tle.controller.closeAll()");
    await call(`window.__tle.open(${JSON.stringify([FIXTURE])}, [])`);
    await browser.waitUntil(async () => (await ex<number>("return window.__tle.store.getSnapshot().tabs.length;")) === 1, { timeout: 60_000 });
    await browser.waitUntil(async () => (await ex<number>("return window.__tle.store.activeTab.rowCount;")) === ROWS, { timeout: 60_000 });
  });

  it("CSV: panel title and default name, UTF-8 BOM, visible columns only in display order, view order, TLE's success message (E-01, E-03)", async () => {
    const id = await tabId();
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).hideColumn("ParentPath")`);
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).moveColumn(5, 2)`); // a column crosses three others
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).dispatchView({type: "sort.toggle", field: "FileSize"})`);
    await browser.waitUntil(async () => (await ex<number>("return window.__tle.store.activeTab.view.sort.length;")) === 1, { timeout: 30_000 });
    const target = path.join(TMP, "export-view.csv");
    const seen = await exportTo("file.export_csv", target);

    const panel = seen.find((d) => d.kind === "save_file")!;
    expect(panel.title).toBe("Select a file to export data");
    expect(panel.text).toMatch(/^\d{8}_\d{6}_TimelineExplorer_Export\.csv$/);
    const msg = seen.find((d) => d.kind === "alert")!;
    expect(msg.title).toBe("Export successful!");
    expect(msg.text).toBe(`Data exported to ${target}`);

    const bytes = fs.readFileSync(target);
    expect([...bytes.subarray(0, 3)]).toEqual([0xef, 0xbb, 0xbf]);
    const lines = bytes.subarray(3).toString("utf8").split("\r\n");
    expect(lines.pop()).toBe("");
    expect(lines).toHaveLength(ROWS + 1);
    const header = lines[0]!.split(",");
    // The header is exactly the grid's shown columns in display order (pinned first, hidden left out).
    const shown = await ex<string[]>(`const c = window.__tle.store.activeTab.columns;
      const vis = c.order.filter((n) => !c.hidden.includes(n));
      const all = [...vis.filter((n) => c.pinned.includes(n)), ...vis.filter((n) => !c.pinned.includes(n))];
      return all.map((n) => (n === "__line" ? "Line" : n === "__tag" ? "Tag" : n));`);
    expect(header).toEqual(shown);
    expect(header.slice(0, 2)).toEqual(["Line", "Tag"]);
    expect(header).toContain("FileSize");
    expect(header).not.toContain("ParentPath");
    // Sorted ascending by FileSize: the first data row has the smallest value.
    const at = header.indexOf("FileSize");
    const sizes = lines.slice(1, 200).map((l) => Number(l.split(",")[at]));
    expect(sizes).toEqual([...sizes].sort((a, b) => a - b));
    // A date column keeps the grid's display format.
    const created = header.indexOf("Created0x10");
    expect(lines[1]!.split(",")[created]).toMatch(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}/);
  });

  it("XLSX: sheet name, typed cells, date number format, grid lines (E-03)", async () => {
    const id = await tabId();
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).dispatchView({type: "sort.clear"})`);
    const target = path.join(TMP, "export-flat.xlsx");
    const seen = await exportTo("file.export_excel", target);
    expect(seen.find((d) => d.kind === "save_file")!.text).toMatch(/^\d{8}_\d{6}_TimelineExplorer_Export\.xlsx$/);
    expect(seen.find((d) => d.kind === "alert")!.title).toBe("Export successful!");

    expect(unzip(target, "xl/workbook.xml")).toContain('name="Timeline Explorer export"');
    const sheet = unzip(target, "xl/worksheets/sheet1.xml");
    expect(sheet).not.toContain('showGridLines="0"');
    expect(sheet).toContain('t="b"'); // InUse and the other booleans are booleans
    expect(sheet).not.toContain("outlineLevel");
    expect(unzip(target, "xl/styles.xml")).toMatch(/numFmt [^>]*formatCode="[^"]*yyyy/i);
  });

  it("XLSX: a grouped view becomes outline groups (E-05)", async () => {
    const id = await tabId();
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).dispatchView({type: "group.add", field: "Extension"})`);
    await browser.waitUntil(async () => (await ex<number>("return window.__tle.store.activeTab.view.groups.length;")) === 1, { timeout: 30_000 });
    const target = path.join(TMP, "export-grouped.xlsx");
    await exportTo("file.export_excel", target);
    expect(unzip(target, "xl/worksheets/sheet1.xml")).toContain('outlineLevel="1"');
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).dispatchView({type: "group.clear"})`);
  });

  it("Filter Tag, then export: only the tagged rows are written (E-02)", async () => {
    const id = await tabId();
    const fid = await ex<number>("return window.__tle.store.activeTab.fileId;");
    await call(`window.__tle.tag(${fid}, [3, 5, 7], true)`);
    const tagFilter = { op: "compare", cmp: "eq", left: { op: "column", name: "__tag" }, right: { op: "literal", value: { t: "bool", v: true } } };
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).dispatchView({type: "filter.set", filter: ${JSON.stringify(tagFilter)}})`);
    await browser.waitUntil(async () => (await ex<number>("return window.__tle.store.activeTab.rowCount;")) === 3, { timeout: 30_000, timeoutMsg: "the Tag filter did not show 3 rows" });
    const target = path.join(TMP, "export-tagged.csv");
    await exportTo("file.export_csv", target);
    const lines = fs.readFileSync(target).subarray(3).toString("utf8").split("\r\n").filter((l) => l !== "");
    expect(lines).toHaveLength(4);
    const header = lines[0]!.split(",");
    const rows = lines.slice(1).map((l) => l.split(","));
    expect(rows.map((r) => r[header.indexOf("Line")]).sort()).toEqual(["3", "5", "7"]);
    expect(rows.every((r) => r[header.indexOf("Tag")] === "True")).toBe(true);
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).dispatchView({type: "filter.set", filter: null})`);
    await call(`window.__tle.tag(${fid}, [3, 5, 7], false)`);
    await browser.waitUntil(async () => (await ex<number>("return window.__tle.store.activeTab.rowCount;")) === ROWS, { timeout: 30_000 });
  });

  it("an unwritable target shows 'Export failed' with TLE's wording and leaves no file (E-01)", async () => {
    const target = path.join(TMP, "no-such-folder", "x.csv");
    await dialogs();
    await call(`window.__tle.setDialogs({saveFile: ${JSON.stringify(target)}})`);
    await call("window.__tle.menu('file.export_csv')");
    let seen: Dialog[] = [];
    await browser.waitUntil(async () => { seen = seen.concat(await dialogs()); return seen.some((d) => d.kind === "alert"); }, { timeout: 30_000 });
    const msg = seen.find((d) => d.kind === "alert")!;
    expect(msg.title).toBe("Export failed");
    expect(msg.text.startsWith(`Could not export to ${target}: `)).toBe(true);
    expect(fs.existsSync(target)).toBe(false);
  });

  it("an empty view shows 'Export not possible' and writes nothing (E-01)", async () => {
    const id = await tabId();
    // A find in filter mode that no row matches.
    await call(`window.__tle.store.tab(${JSON.stringify(id)}).dispatchView({type: "find.set", query: {text: "zzz-no-such-text-zzz", mode: "filter", condition: "contains", parser: "mixed"}})`);
    await browser.waitUntil(async () => (await ex<number>("return window.__tle.store.activeTab.rowCount;")) === 0, { timeout: 30_000, timeoutMsg: "the find did not empty the view" });
    const target = path.join(TMP, "export-empty.csv");
    await dialogs();
    await call(`window.__tle.setDialogs({saveFile: ${JSON.stringify(target)}})`);
    await call("window.__tle.menu('file.export_csv')");
    let seen: Dialog[] = [];
    await browser.waitUntil(async () => { seen = seen.concat(await dialogs()); return seen.length > 0; }, { timeout: 15_000 });
    expect(seen.map((d) => d.kind)).toEqual(["alert"]);
    expect(seen[0]).toMatchObject({ title: "Export not possible", text: "No visible data to export" });
    expect(fs.existsSync(target)).toBe(false);
  });
});
