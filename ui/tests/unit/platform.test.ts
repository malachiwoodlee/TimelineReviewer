// Linux AppImage spec C6, C7, C13, C14 (AC-6.6, AC-6.7, AC-6.8 string parts): one platform key table,
// Ctrl-click on Linux, and generic font fallbacks.

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { GRID_FONT, GRID_FONT_FAMILY, gridFont } from "../../src/grid/font";
import { click, EMPTY_SELECTION, navigate, selectCell } from "../../src/grid/selection";
import { clickRow, NO_SELECTION } from "../../src/details/paneModel";
import { KEY_TABLES, isAdditive, keyTable, modifierKeys, platform, setPlatform } from "../../src/platform";
import { QUICK_HELP_TEXT, quickHelpText } from "../../src/shell/help/quickHelp";

afterEach(() => setPlatform(null));

describe("platform detection", () => {
  it("is macOS under jsdom's empty navigator.platform, and Linux for a Linux platform string", () => {
    expect(platform()).toBe("mac");
    const orig = Object.getOwnPropertyDescriptor(Navigator.prototype, "platform")!;
    Object.defineProperty(Navigator.prototype, "platform", { configurable: true, get: () => "Linux x86_64" });
    try {
      setPlatform(null);
      expect(platform()).toBe("linux");
    } finally {
      Object.defineProperty(Navigator.prototype, "platform", orig);
    }
  });
});

describe("key table (C6)", () => {
  it("macOS keeps the Command glyphs", () => {
    expect(KEY_TABLES.mac).toEqual({
      tag: "⌘T", nextTagged: "⌘N", details: "⌘D", copy: "⌘C",
      firstColumn: "⌘←", lastColumn: "⌘→", firstRow: "⌘↑", lastRow: "⌘↓", selectColumn: "⇧⌘A", prevMatch: "⇧F3",
    });
  });
  it("Linux uses TLE's own key names", () => {
    expect(keyTable("linux")).toEqual({
      tag: "CTRL-T", nextTagged: "CTRL-N", details: "CTRL-D", copy: "CTRL-C",
      firstColumn: "CTRL-Left", lastColumn: "CTRL-Right", firstRow: "CTRL-Up", lastRow: "CTRL-Down", selectColumn: "CTRL-SHIFT-A", prevMatch: "Shift+F3",
    });
  });
});

describe("Quick help (A-13, AC-6.7)", () => {
  it("macOS text is today's text", () => {
    const t = quickHelpText("mac");
    expect(t).toBe(QUICK_HELP_TEXT);
    expect(t).toContain("⌘T: Tag or untag selected rows\n⌘N: Select the next tagged row");
    expect(t).toContain("⇧⌘A: Select all values in current column");
    expect(t).not.toMatch(/CTRL/);
  });
  it("Linux text carries TLE's keys verbatim", () => {
    const t = quickHelpText("linux");
    expect(t).not.toContain("⌘");
    expect(t).not.toContain("⇧");
    for (const line of [
      "CTRL-T: Tag or untag selected rows",
      "CTRL-N: Select the next tagged row (loops around when at the last tagged row)",
      "CTRL-D: Bring up Details (for use with super timelines)",
      "CTRL-C: Copy selected cells (and headers) to clipboard",
      "CTRL-Left | Home: Select first column in current row ",
      "CTRL-Right | End: Select last column in current row",
      "CTRL-Up: Select first row",
      "CTRL-Down: Select last row",
      "CTRL-SHIFT-A: Select all values in current column",
    ]) expect(t.split("\n")).toContain(line);
  });
  it("only the key lines differ between platforms", () => {
    const m = quickHelpText("mac").split("\n");
    const l = quickHelpText("linux").split("\n");
    expect(l).toHaveLength(m.length);
    expect(m.filter((x, i) => x !== l[i])).toHaveLength(9);
  });
});

describe("additive selection (C7, AC-6.6)", () => {
  const base = selectCell({ col: 1, row: 1 });
  const target = { col: 2, row: 3 };
  it("Linux: Ctrl-click adds a range; Super-click does not", () => {
    setPlatform("linux");
    expect(click(base, target, { shift: false, meta: false, ctrl: true }).ranges).toHaveLength(2);
    expect(click(base, target, { shift: false, meta: true, ctrl: false }).ranges).toHaveLength(1);
    expect(isAdditive({ meta: true, ctrl: false })).toBe(false);
  });
  it("macOS: Command-click adds a range", () => {
    setPlatform("mac");
    expect(click(base, target, { shift: false, meta: true }).ranges).toHaveLength(2);
    expect(click(base, target, { shift: false, meta: false, ctrl: true }).ranges).toHaveLength(1);
  });
  it("Details pane rows toggle with the platform's key", () => {
    setPlatform("linux");
    expect(clickRow(NO_SELECTION, 2, "value", { shift: false, meta: false, ctrl: true }).rows.has(2)).toBe(true);
    const s = clickRow(selectRowsOf(0), 2, "value", { shift: false, meta: true, ctrl: false });
    expect([...s.rows]).toEqual([2]);
    setPlatform("mac");
    const t = clickRow(selectRowsOf(0), 2, "value", { shift: false, meta: true });
    expect([...t.rows].sort()).toEqual([0, 2]);
  });
  void EMPTY_SELECTION;
});

function selectRowsOf(i: number) {
  return clickRow(NO_SELECTION, i, "value", { shift: false, meta: false });
}

describe("font stacks (C13, C14, AC-6.8 strings)", () => {
  it("the grid stack ends in the generic monospace", () => {
    expect(GRID_FONT_FAMILY).toBe("Consolas, ui-monospace, Menlo, monospace");
    expect(GRID_FONT).toBe("16px Consolas, ui-monospace, Menlo, monospace");
    expect(gridFont()).toBe(GRID_FONT);
  });
  it("the Details window stack ends in sans-serif", () => {
    const src = readFileSync(join(__dirname, "../../src/details/DetailsWindow.tsx"), "utf8");
    expect(src).toContain('font: "10pt Tahoma, system-ui, sans-serif"');
  });
});

describe("menu-synthesized shortcut keys", () => {
  it("send Command on macOS and Ctrl on Linux, and are additive on their own platform", () => {
    expect(modifierKeys("mac")).toEqual({ meta: true, ctrl: false });
    expect(modifierKeys("linux")).toEqual({ meta: false, ctrl: true });
    expect(isAdditive(modifierKeys("mac"), "mac")).toBe(true);
    expect(isAdditive(modifierKeys("linux"), "linux")).toBe(true);
  });
  it("drive navigation to the same cells on both platforms", () => {
    const dims = { cols: 5, rows: 100, pageRows: 20 };
    for (const p of ["mac", "linux"] as const) {
      const m = modifierKeys(p);
      const key = (k: string, shift = false) => navigate(selectCell({ col: 2, row: 50 }), { key: k, shift, alt: false, ...m }, dims);
      expect(key("ArrowUp").selection.focus).toEqual({ col: 2, row: 0 });
      expect(key("ArrowDown").selection.focus).toEqual({ col: 2, row: 99 });
      expect(key("ArrowLeft").selection.focus).toEqual({ col: 0, row: 50 });
      expect(key("ArrowRight").selection.focus).toEqual({ col: 4, row: 50 });
      expect(key("a", true).selection.ranges).toEqual([{ col: 2, row: 0, width: 1, height: 100 }]);
    }
  });
});
