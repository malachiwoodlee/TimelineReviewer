// tle-ry9.48, AC-6.8: on Linux the grid canvas gets a font it accepts and, for the default stack, a
// monospace one ('i' as wide as 'W'). The canvas is stubbed: jsdom has no measureText.

import { afterEach, describe, expect, it } from "vitest";
import {
  GRID_FONT_FAMILY, LINUX_MONO_FAMILY, canvasCandidates, gridFont, gridFontFamily, gridFontSize, pickCanvasFamily,
  setCanvasProbe, setGridFont, type CanvasProbe,
} from "../../src/grid/font";
import { setPlatform } from "../../src/platform";

/** A canvas stub: `accept` says which font strings it keeps; `widths` maps a kept family to its i/W widths. */
function stub(accept: (font: string) => boolean, widths: (font: string) => { i: number; W: number }): CanvasProbe & { tried: string[] } {
  let font = "";
  const tried: string[] = [];
  return {
    tried,
    accepts(f) {
      tried.push(f);
      if (!accept(f)) return false;
      font = f;
      return true;
    },
    width: (t) => widths(font)[t === "i" ? "i" : "W"],
  };
}
const MONO = () => ({ i: 9.6, W: 9.6 });
const PROP = () => ({ i: 4, W: 15 });

afterEach(() => {
  setCanvasProbe(undefined);
  setPlatform(null);
  setGridFont("Consolas", 12);
});

describe("pickCanvasFamily", () => {
  it("keeps the default stack when the canvas accepts it and it measures monospace", () => {
    const p = stub(() => true, MONO);
    expect(pickCanvasFamily(p, canvasCandidates(GRID_FONT_FAMILY), 16, true)).toBe(GRID_FONT_FAMILY);
    expect(p.tried).toEqual(["16px " + GRID_FONT_FAMILY]);
  });

  it("drops ui-monospace when the canvas rejects the stack that holds it (the WebKitGTK drop)", () => {
    const p = stub((f) => !f.includes("ui-monospace"), MONO);
    expect(pickCanvasFamily(p, canvasCandidates(GRID_FONT_FAMILY), 16, true)).toBe("Consolas, Menlo, monospace");
  });

  it("skips a candidate that measures proportional ('i' narrower than 'W') and takes the next monospace one", () => {
    const p = stub(() => true, (f) => (f === `16px ${GRID_FONT_FAMILY}` ? PROP() : MONO()));
    expect(pickCanvasFamily(p, canvasCandidates(GRID_FONT_FAMILY), 16, true)).toBe("Consolas, Menlo, monospace");
  });

  it("falls to the named Linux faces, then to the generic monospace, when nothing earlier passes", () => {
    const p = stub((f) => f === `16px ${LINUX_MONO_FAMILY}`, MONO);
    expect(pickCanvasFamily(p, canvasCandidates(GRID_FONT_FAMILY), 16, true)).toBe(LINUX_MONO_FAMILY);
    const none = stub(() => false, MONO);
    expect(pickCanvasFamily(none, canvasCandidates(GRID_FONT_FAMILY), 16, true)).toBe("monospace");
  });

  it("does not demand monospace of a user-chosen font", () => {
    const p = stub(() => true, PROP);
    const fam = '"Tahoma", ui-monospace, Menlo, monospace';
    expect(pickCanvasFamily(p, canvasCandidates(fam), 16, false)).toBe(fam);
  });

  it("rejects a zero-width measure", () => {
    const p = stub(() => true, () => ({ i: 0, W: 0 }));
    expect(pickCanvasFamily(p, ["a", "b"], 16, true)).toBe("monospace");
  });
});

describe("the grid font on each platform", () => {
  it("Linux: gridFont and Glide's family come from the checked pick", () => {
    setPlatform("linux");
    setCanvasProbe(stub((f) => !f.includes("ui-monospace"), MONO));
    expect(gridFontFamily()).toBe("Consolas, Menlo, monospace");
    expect(gridFont()).toBe("16px Consolas, Menlo, monospace");
    expect(gridFontSize()).toBe("16px");
  });

  it("Linux: a size change re-runs the check at the new size", () => {
    setPlatform("linux");
    const p = stub(() => true, MONO);
    setCanvasProbe(p);
    gridFont();
    setGridFont("Consolas", 10);
    expect(gridFont()).toBe(`13px ${GRID_FONT_FAMILY}`);
    expect(p.tried).toEqual([`16px ${GRID_FONT_FAMILY}`, `13px ${GRID_FONT_FAMILY}`]);
  });

  it("macOS keeps Consolas, ui-monospace, Menlo and never probes", () => {
    setPlatform("mac");
    const p = stub(() => false, PROP);
    setCanvasProbe(p);
    expect(gridFont()).toBe(`16px ${GRID_FONT_FAMILY}`);
    expect(p.tried).toEqual([]);
  });

  it("Linux with no canvas keeps the stack", () => {
    setPlatform("linux");
    setCanvasProbe(null);
    expect(gridFont()).toBe(`16px ${GRID_FONT_FAMILY}`);
  });
});
