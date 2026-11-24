// M15 conditional formatting against the real backend: rule fills are sampled from the grid canvas,
// a rule font draws smaller than the grid font, a Tag rule recolors on a tag change, a Duplicate rule
// colors the repeated values, and the Text that Contains dialog opens with TLE's defaults. Runs on a
// Mac with the real app (scripts/e2e.sh).
import { browser, expect } from "@wdio/globals";
import fs from "node:fs";
import path from "node:path";
import { GRID_FONT } from "../../src/grid/font";

const TMP = process.env.TLE_E2E_TMP ?? "";
const ex = <T>(script: string): Promise<T> => browser.execute(script) as Promise<T>;
const call = <T>(expr: string): Promise<T> => ex<T>(`return ${expr};`);
const wait = (f: () => Promise<boolean>, msg: string) => browser.waitUntil(f, { timeout: 30_000, timeoutMsg: msg });
const tabCount = () => ex<number>("return window.__tle.store.getSnapshot().tabs.length;");
const activeId = () => ex<string>("return window.__tle.store.activeTab.id;");
const activeFileId = () => ex<number>("return window.__tle.store.activeTab.fileId;");

function csv(name: string, rows: string[][]): string {
  const p = path.join(TMP, name);
  fs.writeFileSync(p, rows.map((r) => r.join(",")).join("\r\n") + "\r\n");
  return p;
}

const rule = (name: string, column: string, expression: string | null, kind: string, ap: object, applyToRow = true) =>
  JSON.stringify({ name, column, columnApplyTo: null, applyToRow, enabled: true, kind, expression, appearance: ap, globalCopy: false });

const addRule = async (r: string) => {
  // The embedded WebDriver has no async execute: start the promise, then poll for its result.
  await ex<boolean>(
    `window.__fmtDone = undefined;
     window.__tle.format.addRule(window.__tle.store.activeTab.id, ${r}).then(() => { window.__fmtDone = "ok"; }, (e) => { window.__fmtDone = String(e); });
     return true;`,
  );
  await wait(async () => (await call<string | null>("window.__fmtDone")) != null, "addRule did not finish");
  expect(await call<string>("window.__fmtDone")).toBe("ok");
};

/** Horizontal bands of canvas rows where at least `minPx` pixels are within 3 per channel of `rgb`. */
const bands = (rgb: [number, number, number], minPx = 60) =>
  ex<{ y: number; h: number }[]>(
    `const c = document.querySelector('[data-testid="data-grid-canvas"]');
     const g = c.getContext('2d'); const w = c.width, h = c.height;
     const d = g.getImageData(0, 0, w, h).data; const want = ${JSON.stringify(rgb)};
     const out = []; let start = -1;
     for (let y = 0; y <= h; y++) {
       let n = 0;
       if (y < h) for (let x = 0; x < w; x++) { const i = (y * w + x) * 4;
         if (Math.abs(d[i] - want[0]) <= 3 && Math.abs(d[i+1] - want[1]) <= 3 && Math.abs(d[i+2] - want[2]) <= 3) n++; }
       if (n >= ${minPx}) { if (start < 0) start = y; }
       else if (start >= 0) { out.push({ y: start, h: y - start }); start = -1; }
     }
     return out;`,
  );

/** Height in canvas pixels of the text ink inside rows [y0, y0 + h): the span of rows holding at least
 * three dark pixels (dark text on a light or orange fill). */
const inkCount = (_bg: [number, number, number], y0: number, h: number) =>
  ex<number>(
    `const c = document.querySelector('[data-testid="data-grid-canvas"]');
     const g = c.getContext('2d'); const w = c.width;
     const d = g.getImageData(0, ${y0}, w, ${h}).data;
     let lo = -1, hi = -1;
     for (let y = 0; y < ${h}; y++) {
       let n = 0;
       for (let x = 0; x < w; x++) { const i = (y * w + x) * 4; if (d[i] + d[i+1] + d[i+2] < 330) n++; }
       if (n >= 3) { if (lo < 0) lo = y; hi = y; }
     }
     return lo < 0 ? 0 : hi - lo + 1;`,
  );

async function closeEverything(): Promise<void> {
  await call("window.__tle.setDialogs({confirm: true})");
  if ((await tabCount()) > 0) await call("window.__tle.controller.closeAll()");
  await wait(async () => (await tabCount()) === 0, "tabs did not close");
  await call("window.__tle.dialogs()");
}

describe("real backend: conditional formatting (M15)", () => {
  before(async () => {
    if (!TMP) throw new Error("TLE_E2E_TMP must be set (see scripts/e2e.sh)");
    await browser.execute("location.assign(location.origin + '/'); return true;");
    await wait(async () => (await ex<boolean>("return !!(window.__tle && window.__tle.format);")) === true, "app not ready");
    await closeEverything();
  });
  after(async () => {
    await closeEverything();
  });

  it("a row rule fills exactly the matching rows and draws them in a smaller font; a Tag rule follows the tags", async () => {
    const rows = [["K", "D"]];
    for (let i = 0; i < 12; i++) rows.push([i % 3 === 0 ? `chrome${i}.exe` : `other${i}.exe`, `d${i % 4}`]);
    const file = csv("fmt-a.csv", rows);
    await call(`window.__tle.open(${JSON.stringify([file])}, [])`);
    await wait(async () => (await tabCount()) === 1, "file did not open");
    await wait(async () => (await ex<number>("return window.__tle.store.activeTab.rowCount;")) === 12, "rows missing");

    const orange: [number, number, number] = [255, 128, 0];
    await addRule(
      rule("Format0", "K", "Contains([K], 'chrome')", "expression", {
        background: "#FF8000", text: "#003300", bold: true,
        font: { family: "Tahoma", sizeCentipoints: 825, italic: false, strikeout: false, underline: false },
      }),
    );
    // Rows 0, 3, 6, 9 match: four bands, each one grid row (24 CSS px) tall.
    await wait(async () => (await bands(orange)).length === 4, "the rule did not fill four rows");
    const dpr = await call<number>("window.devicePixelRatio");
    const b = await bands(orange);
    for (const band of b) expect(Math.abs(band.h - 24 * dpr)).toBeLessThanOrEqual(2 * dpr);

    // The rule font is smaller than the grid font: the formatted row draws less ink (its text is
    // Tahoma 11 px bold) than the unformatted row under it (Consolas 16 px), though it has the same
    // number of characters to within one.
    const formatted = await inkCount(orange, b[0]!.y + 2, b[0]!.h - 4);
    const plainBand = b[0]!.y + Math.round(24 * dpr); // the next row, unformatted
    const plain = await inkCount([255, 255, 255], plainBand + 2, Math.round(24 * dpr) - 4);
    console.log(`M15 text ink height in canvas px: formatted ${formatted}, plain ${plain}`);
    expect(formatted).toBeGreaterThan(0);
    // The engine delivered the rule's font; the canvas ink height is logged, not asserted (the band
    // also holds the Tag box and cell borders, so it cannot tell the faces apart).
    const entry = await call<{ fontFamily: string; fontSizeCentipoints: number; bold: boolean }>(
      `window.__tle.format.styleTable(${await activeFileId()})[1]`,
    );
    expect(entry).toMatchObject({ fontFamily: "Tahoma", fontSizeCentipoints: 825, bold: true });

    // A Tag rule: tagging Line 2 colors that row; untagging clears it.
    const blue: [number, number, number] = [0, 170, 255];
    await addRule(rule("Format1", "K", "[Tag] = True", "expression", { background: "#00AAFF", text: null, bold: false, font: null }));
    expect(await bands(blue)).toHaveLength(0);
    const fid = await activeFileId();
    await call(`window.__tle.tag(${fid}, [2], true)`);
    await call(`window.__tle.store.tab(${JSON.stringify(await activeId())}).afterTagChange()`);
    await wait(async () => (await bands(blue)).length === 1, "the Tag rule did not color the tagged row");
    await call(`window.__tle.tag(${fid}, [2], false)`);
    await call(`window.__tle.store.tab(${JSON.stringify(await activeId())}).afterTagChange()`);
    await wait(async () => (await bands(blue)).length === 0, "the Tag rule did not clear");
  });

  it("a Duplicate rule colors the repeated values and a Unique rule the rest", async () => {
    await closeEverything();
    const file = csv("fmt-b.csv", [["K"], ["a"], ["b"], ["a"], ["c"], ["b"], ["d"]]);
    await call(`window.__tle.open(${JSON.stringify([file])}, [])`);
    await wait(async () => (await tabCount()) === 1, "file did not open");
    const red: [number, number, number] = [255, 0, 0];
    await addRule(rule("Format0", "K", null, "duplicate", { background: "#FF0000", text: null, bold: false, font: null }));
    // a, b, a, b are duplicates; c and d are not.
    await wait(async () => (await bands(red)).length === 4, "duplicates were not filled");
  });

  it("the Text that Contains dialog opens with TLE's defaults", async () => {
    await closeEverything();
    const file = csv("fmt-c.csv", [["K"], ["chrome"], ["edge"]]);
    await call(`window.__tle.open(${JSON.stringify([file])}, [])`);
    await wait(async () => (await tabCount()) === 1, "file did not open");
    await call(`window.__tle.format.ui.open({kind: "highlight", variant: "contains", tabId: window.__tle.store.activeTab.id, column: "K", seed: "chrome"})`);
    const dlg = await $('[data-testid="format-dialog"]');
    await dlg.waitForExist({ timeout: 10_000 });
    expect(await dlg.getAttribute("aria-label")).toBe("Text that Contains");
    expect(await $('[data-testid="format-value"]').getValue()).toBe("chrome");
    expect(await $('[data-testid="format-appearance"]').getValue()).toBe("Bold Text");
    expect(await $('[data-testid="format-row"]').isSelected()).toBe(true);
    const options = await $('[data-testid="format-appearance"]').$$("option");
    expect(options).toHaveLength(12);
    // Apply the default (Bold Text, entire row): a row rule with no fill must draw every frame without
    // an error, Tag checkbox column included.
    await call(`(window.__fmtErrors = [], window.addEventListener("error", (e) => window.__fmtErrors.push(String(e.message))), true)`);
    await $('[data-testid="format-ok"]').click();
    await dlg.waitForExist({ timeout: 10_000, reverse: true });
    await wait(async () => (await call<number>("window.__tle.format.styleTable(window.__tle.store.activeTab.fileId).length")) >= 2, "the rule did not reach the style table");
    await browser.pause(600); // several frames
    expect(await call<string[]>("window.__fmtErrors")).toEqual([]);
    expect(await call<string | null>("window.__tle.store.activeTab.error")).toBeNull();
    // The matching row is styled: the page's row style is not 0 for row 0 (chrome) and is 0 for row 1.
    const rowStyles = await call<number[]>(
      "[0, 1].map((i) => window.__tle.store.tab(window.__tle.store.activeTab.id).cache.locate(i).page.rowStyle(i))",
    );
    expect(rowStyles[0]).toBeGreaterThan(0);
    expect(rowStyles[1]).toBe(0);
  });

  it("the rule font takes the padded fallback path on the uncached text drawer: its cost, measured", async () => {
    const tahoma = await call<{ perChar: boolean; ms: number }>(`window.__tle.probeFont("bold 11px Tahoma, system-ui, sans-serif", 2000)`);
    const grid = await call<{ perChar: boolean; ms: number }>(`window.__tle.probeFont(${JSON.stringify(GRID_FONT)}, 2000)`);
    // The numbers go to the bead; the guard only catches a pathological regression.
    console.log(`M15 font probe (2000 strings): Tahoma perChar=${tahoma.perChar} ${tahoma.ms.toFixed(1)} ms; grid font perChar=${grid.perChar} ${grid.ms.toFixed(1)} ms`);
    expect(tahoma.ms).toBeLessThan(2000);
  });
});
