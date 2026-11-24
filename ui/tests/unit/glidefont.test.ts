// tle-ry9.48 (verifier F2): the canvas font strings Glide builds are one valid CSS font. Glide draws
// `${baseFontStyle} ${fontFamily}` (glide-data-grid common/styles.js mergeAndRealizeTheme). A generic
// keyword followed by a name ("monospace Consolas", what a doubled stack produces) makes the whole
// string invalid, and a canvas then keeps its '10px sans-serif'.

import { afterEach, describe, expect, it } from "vitest";
import { setGridFont } from "../../src/grid/font";
import { themeFor, toGlideCell } from "../../src/grid/GlideGrid";
import { ruleFontCss } from "../../src/grid/ruleFont";
import { setPlatform } from "../../src/platform";
import type { CellModel } from "../../src/grid/cells";

const GENERIC = new Set(["serif", "sans-serif", "monospace", "cursive", "fantasy", "system-ui", "ui-monospace", "ui-serif", "ui-sans-serif", "ui-rounded", "math", "emoji", "fangsong"]);

/** Glide's realized font: the style, a space, the family (styles.js:118-131). */
const realize = (style: string | undefined, family: string | undefined) => `${style} ${family}`;

/** Parses `[italic] [bold|NNN] SIZEpx FAMILY-LIST` and returns the families, or throws on anything a
 * canvas would reject: a second size, an empty item, or an unquoted name that mixes a generic keyword with other words. */
function families(font: string): string[] {
  const m = /^((?:italic |bold |[1-9]00 )*)(\d+(?:\.\d+)?)px (.+)$/.exec(font.trim());
  if (!m) throw new Error(`no leading size: ${font}`);
  const list = m[3]!.split(",").map((s) => s.trim());
  for (const item of list) {
    if (item === "") throw new Error(`empty family in: ${font}`);
    if (/^"[^"]+"$/.test(item)) continue;
    const words = item.split(/\s+/);
    if (!words.every((w) => /^[A-Za-z_-][\w-]*$/.test(w))) throw new Error(`bad family "${item}" in: ${font}`);
    if (words.length > 1 && words.some((w) => GENERIC.has(w.toLowerCase()))) throw new Error(`generic keyword inside a name "${item}" in: ${font}`);
  }
  return list;
}

afterEach(() => {
  setPlatform(null);
  setGridFont("Consolas", 12);
});

describe("Glide's font strings", () => {
  for (const dark of [false, true]) {
    it(`themeFor(${dark}) gives one family list for baseFontFull and headerFontFull`, () => {
      const t = themeFor(dark);
      const base = families(realize(t.baseFontStyle, t.fontFamily));
      const header = families(realize(t.headerFontStyle, t.fontFamily));
      expect(base).toEqual(header);
      expect(base[0]).toBe("Consolas");
      expect(base.filter((f) => f === "Consolas")).toHaveLength(1);
      expect(base.at(-1)).toBe("monospace");
    });
  }

  it("a user-chosen font name keeps one list", () => {
    setGridFont("Courier New", 10);
    const t = themeFor(false);
    const list = families(realize(t.baseFontStyle, t.fontFamily));
    expect(list.filter((f) => f === '"Courier New"')).toHaveLength(1);
  });

  it("a rule font replaces the grid font: its own list, nothing appended", () => {
    const font = ruleFontCss({ bold: true, italic: false, fontFamily: "Tahoma", fontSizeCentipoints: 825 })!;
    const cell = toGlideCell({ kind: "text", text: "x", align: "left", style: { font } } as CellModel) as { themeOverride?: { baseFontStyle?: string; fontFamily?: string } };
    const t = { ...themeFor(false), ...cell.themeOverride };
    const list = families(realize(t.baseFontStyle, t.fontFamily));
    expect(list).toEqual(["Tahoma", "system-ui", "sans-serif"]);
  });

  it("a bold rule keeps the grid family once", () => {
    const cell = toGlideCell({ kind: "text", text: "x", align: "left", style: { bold: true } } as CellModel) as { themeOverride?: { baseFontStyle?: string } };
    const t = { ...themeFor(false), ...cell.themeOverride };
    const list = families(realize(t.baseFontStyle, t.fontFamily));
    expect(list.filter((f) => f === "Consolas")).toHaveLength(1);
  });

  it("the validator rejects the doubled stack", () => {
    expect(() => families("16px Consolas, ui-monospace, Menlo, monospace Consolas, ui-monospace, Menlo, monospace")).toThrow(/generic keyword/);
  });
});
