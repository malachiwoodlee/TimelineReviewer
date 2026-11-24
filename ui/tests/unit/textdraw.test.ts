// The uncached cell text drawing (bead ): alignment math, fallback selection, truncation,
// pixel fidelity against the whole-string width, and the bound on distinct fillText strings.
import { GridCellKind } from "@glideapps/glide-data-grid";
import { beforeEach, describe, expect, it } from "vitest";
import {
  SHAPED_TEXT_CACHE_MAX_KEY, anchorX, drawCellUncachedText, fillTextUncached, fontDrawsPerChar, padForCanvas, resetFontAdvances, textWidth, truncateCellText,
} from "../../src/grid/textDraw";

interface Call { s: string; x: number; y: number; align: string }

/** A recording canvas context. `width(s)` is the whole-string width; per-char advances are width of one char. */
function fakeCtx(width: (s: string) => number, font = "16px Test") {
  const calls: Call[] = [];
  const ctx = {
    font, textAlign: "start", direction: "ltr", textBaseline: "alphabetic",
    save() {}, restore() {},
    measureText: (s: string) => ({ width: width(s), actualBoundingBoxAscent: 8, actualBoundingBoxDescent: 2 }),
    fillText(s: string, x: number, y: number) { calls.push({ s, x, y, align: ctx.textAlign }); },
  };
  return { ctx: ctx as unknown as CanvasRenderingContext2D, calls };
}

const mono = (s: string) => 9.6 * [...s].length;
/** Proportional with kerning: "AV" and "To" pull in by 1.5 px. */
const kerned = (s: string) => [...s].reduce((w, ch) => w + (ch === "i" ? 4 : 8), 0) - 1.5 * ((s.match(/AV|To/g) ?? []).length);

beforeEach(resetFontAdvances);

describe("padForCanvas", () => {
  it("pads every alignment past the cache key limit and keeps the text at its anchor", () => {
    for (const a of ["left", "right", "center"] as const) {
      const p = padForCanvas("abc", a);
      expect(p.length).toBeGreaterThan(SHAPED_TEXT_CACHE_MAX_KEY);
      expect(p.trim()).toBe("abc");
    }
    expect(padForCanvas("abc", "left").startsWith("abc")).toBe(true);
    expect(padForCanvas("abc", "right").endsWith("abc")).toBe(true);
    const c = padForCanvas("abc", "center");
    expect(c.indexOf("abc")).toBe(c.length - 3 - c.indexOf("abc")); // equal pad both sides
  });
  it("leaves a string already past the limit alone", () => {
    const long = "x".repeat(200);
    expect(padForCanvas(long)).toBe(long);
  });
});

describe("truncateCellText (Glide's truncateString)", () => {
  it("takes the first line, and at most width / 4 characters", () => {
    expect(truncateCellText("a\r\nb", 400)).toBe("a");
    expect(truncateCellText("abcdefghij", 20)).toBe("abcde");
    expect(truncateCellText("abcdefghij", 22)).toBe("abcde"); // 5.5 slices to 5
    expect(truncateCellText("abc", 400)).toBe("abc");
  });
});

describe("anchorX", () => {
  it("matches Glide's drawSingleTextLine", () => {
    expect(anchorX("left", 100, 80, 8)).toBe(108.5);
    expect(anchorX("right", 100, 80, 8)).toBe(171.5);
    expect(anchorX("center", 100, 80, 8)).toBe(140);
  });
});

describe("fillTextUncached, per-character path", () => {
  it("left: draws each character at the running advance from the anchor", () => {
    const { ctx, calls } = fakeCtx(mono);
    fillTextUncached(ctx, "a bc", 10, 20, "left");
    expect(calls.map((c) => c.s)).toEqual(["a", "b", "c"]); // the space is not drawn
    expect(calls.map((c) => c.x)).toEqual([10, 10 + 2 * 9.6, 10 + 3 * 9.6].map((v) => expect.closeTo(v, 9)));
    expect(calls.every((c) => c.y === 20 && c.align === "left")).toBe(true);
  });
  it("right: the last advance ends at the anchor; the drawn extent equals the string width", () => {
    const { ctx, calls } = fakeCtx(mono);
    fillTextUncached(ctx, "12345", 200, 5, "right");
    expect(calls[0]!.x).toBeCloseTo(200 - 5 * 9.6, 9);
    expect(calls[4]!.x + 9.6).toBeCloseTo(200, 9);
  });
  it("center: the string is centered on the anchor", () => {
    const { ctx, calls } = fakeCtx(mono);
    fillTextUncached(ctx, "1234", 100, 5, "center");
    expect(calls[0]!.x).toBeCloseTo(100 - 2 * 9.6, 9);
    expect(calls[3]!.x + 9.6).toBeCloseTo(100 + 2 * 9.6, 9);
  });
  it("drawn x positions sum to the whole-string width (within 0.5 px)", () => {
    const { ctx, calls } = fakeCtx(mono);
    const s = "Mon, 12 Nov 2026 10:15:00.1234567";
    fillTextUncached(ctx, s, 0, 0, "left");
    const last = calls[calls.length - 1]!;
    const end = last.x + ctx.measureText(last.s).width;
    expect(Math.abs(end - ctx.measureText(s).width)).toBeLessThan(0.5);
  });
  it("restores the caller's textAlign", () => {
    const { ctx } = fakeCtx(mono);
    ctx.textAlign = "right";
    fillTextUncached(ctx, "abc", 10, 0, "right");
    expect(ctx.textAlign).toBe("right");
  });
});

describe("fillTextUncached, fallback selection", () => {
  const cases: [string, string][] = [
    ["emoji", "ok \u{1F600}"],
    ["combining mark", "é"],
    ["Arabic", "مرحبا"],
    ["Hebrew", "שלום"],
    ["Devanagari", "नमस्ते"],
    ["CJK", "日本語"],
    ["control character", "a\tb"],
    ["soft hyphen", "a­b"],
  ];
  for (const [name, s] of cases) {
    it(`${name}: one padded fillText, never the bare string`, () => {
      const { ctx, calls } = fakeCtx(mono);
      fillTextUncached(ctx, s, 10, 0, "left");
      expect(calls).toHaveLength(1);
      expect(calls[0]!.s.length).toBeGreaterThan(SHAPED_TEXT_CACHE_MAX_KEY);
      expect(calls[0]!.s.trim()).toBe(s.trim());
      expect(calls[0]!.align).toBe("left");
    });
  }
  it("accented Latin stays on the per-character path", () => {
    const { ctx, calls } = fakeCtx(mono);
    fillTextUncached(ctx, "café Ñ", 0, 0, "left");
    expect(calls.map((c) => c.s)).toEqual(["c", "a", "f", "é", "Ñ"]);
  });
  it("a kerning font takes the fallback for every string, because per-char advances would differ", () => {
    const { ctx, calls } = fakeCtx(kerned);
    expect(fontDrawsPerChar(ctx)).toBe(false);
    fillTextUncached(ctx, "Total", 0, 0, "left");
    expect(calls).toHaveLength(1);
    expect(calls[0]!.s.length).toBeGreaterThan(SHAPED_TEXT_CACHE_MAX_KEY);
  });
  it("a monospace font passes the probe", () => {
    expect(fontDrawsPerChar(fakeCtx(mono).ctx)).toBe(true);
  });
  it("probes per font: a second font is judged on its own", () => {
    const a = fakeCtx(mono, "16px Mono");
    const b = fakeCtx(kerned, "16px Prop");
    expect(fontDrawsPerChar(a.ctx)).toBe(true);
    expect(fontDrawsPerChar(b.ctx)).toBe(false);
    expect(fontDrawsPerChar(a.ctx)).toBe(true);
  });
});

describe("drawCellUncachedText", () => {
  const theme = { cellHorizontalPadding: 8, baseFontFull: "16px Test" };
  function run(cell: Record<string, unknown>, ctx: CanvasRenderingContext2D, drawContent: () => void = () => { throw new Error("Glide draw"); }, hoverAmount = 0) {
    const rect = { x: 100, y: 40, width: 80, height: 24 };
    drawCellUncachedText({ cell: { kind: GridCellKind.Text, ...cell }, ctx, rect, theme, hoverAmount } as never, drawContent);
  }
  it("right-aligned numeric text ends at Glide's right anchor", () => {
    const { ctx, calls } = fakeCtx(mono);
    run({ displayData: "12345", contentAlign: "right" }, ctx);
    const last = calls[calls.length - 1]!;
    expect(last.x + 9.6).toBeCloseTo(100 + 80 - 8.5, 9);
  });
  it("left text starts at padding + 0.5; blank text draws nothing", () => {
    const { ctx, calls } = fakeCtx(mono);
    run({ displayData: "abc" }, ctx);
    expect(calls[0]!.x).toBeCloseTo(108.5, 9);
    calls.length = 0;
    run({ displayData: "" }, ctx);
    expect(calls).toHaveLength(0);
  });
  it("draws the first line only, cut to the inner width and ended with an ellipsis (tle-kbu.95)", () => {
    const { ctx, calls } = fakeCtx(mono);
    run({ displayData: "abcdefghijklmnopqrstuvwxyz\nsecond" }, ctx);
    // 80 px cell, 8 px padding each side: 64 px inner, 6 glyphs of 9.6 px; five letters and the "…" fill it.
    expect(calls.map((c) => c.s).join("")).toBe("abcde…");
  });
  it("text that fits the inner width draws whole, without an ellipsis", () => {
    const { ctx, calls } = fakeCtx(mono);
    run({ displayData: "abcdef" }, ctx); // 6 glyphs = 57.6 px <= 64
    expect(calls.map((c) => c.s).join("")).toBe("abcdef");
  });
  it("right-aligned overflowing text keeps its left part and the ellipsis ends it", () => {
    const { ctx, calls } = fakeCtx(mono);
    run({ displayData: "0123456789", contentAlign: "right" }, ctx);
    expect(calls.map((c) => c.s).join("")).toBe("01234…");
  });
  it("highlight spans stop before the ellipsis", () => {
    const { ctx, calls } = fakeCtx(mono);
    const fills: string[] = [];
    (ctx as unknown as { fillRect: () => void }).fillRect = () => { fills.push("bar"); };
    run({ displayData: "abcdefghij", highlights: [{ start: 4, length: 6 }] }, ctx);
    // Only the "e" of "abcde…" is inside the span; the "…" draws in the normal color after it.
    expect(calls.map((c) => c.s).join("")).toBe("abcde…");
    expect(fills).toHaveLength(1);
  });
  it("hands RTL, hover-effect, and non-text cells to Glide", () => {
    for (const cell of [{ displayData: "مرحبا" }, { displayData: "x", hoverEffect: true }, { kind: GridCellKind.Boolean }]) {
      const { ctx, calls } = fakeCtx(mono);
      let glide = 0;
      run(cell, ctx, () => { glide++; }, 1);
      expect(glide).toBe(1);
      expect(calls).toHaveLength(0);
    }
  });
  it("a rule font's strikeout and underline are one-pixel bars over the measured text, clipped to the cell", () => {
    const { ctx } = fakeCtx(mono);
    const bars: number[][] = [];
    (ctx as unknown as { fillRect: (...a: number[]) => void }).fillRect = (...a) => { bars.push(a); };
    run({ displayData: "abc", lines: { strikeout: true, underline: true } }, ctx);
    expect(bars).toHaveLength(2);
    const [strike, under] = bars as [number[], number[]];
    // "abc" is 28.8 px wide from x = 108.5; both bars span it and are 1 px tall.
    for (const b of bars) {
      expect(b[0]).toBeCloseTo(108.5, 9);
      expect(b[2]).toBeCloseTo(28.8, 9);
      expect(b[3]).toBe(1);
    }
    expect(strike[1]!).toBeLessThan(under[1]!);
    bars.length = 0;
    run({ displayData: "abcdefghijklmnopqrst", lines: { strikeout: true, underline: false } }, ctx);
    expect(bars).toHaveLength(1);
    expect(bars[0]![0]! + bars[0]![2]!).toBeLessThanOrEqual(180); // the cell's right edge
  });
  it("strikeout and underline reach the group-indent and wrapped paths too", () => {
    const { ctx } = fakeCtx(mono);
    (ctx as unknown as { save: () => void; restore: () => void; beginPath: () => void; rect: () => void; clip: () => void }).beginPath = () => {};
    Object.assign(ctx, { rect() {}, clip() {} });
    const bars: number[][] = [];
    (ctx as unknown as { fillRect: (...a: number[]) => void }).fillRect = (...a) => { bars.push(a); };
    run({ displayData: "ab", indent: 16, lines: { strikeout: true, underline: true } }, ctx);
    expect(bars).toHaveLength(2);
    expect(bars[0]![0]).toBeGreaterThanOrEqual(116); // starts right of the indent
    bars.length = 0;
    run({ displayData: "x", allowWrapping: true, lines: { strikeout: true, underline: false } }, ctx, () => {
      ctx.textAlign = "left";
      ctx.fillText("one", 108.5, 50);
      ctx.fillText("two", 108.5, 62);
    });
    expect(bars).toHaveLength(2); // one bar per wrapped line
  });
  it("a string past the cache key limit is one fillText, not one per character", () => {
    const { ctx, calls } = fakeCtx(mono);
    const long = "x".repeat(SHAPED_TEXT_CACHE_MAX_KEY + 20);
    fillTextUncached(ctx, long, 0, 0, "left");
    expect(calls).toHaveLength(1);
    expect(calls[0]!.s).toBe(long);
  });
  it("the per-character loop stops at the right limit", () => {
    const { ctx, calls } = fakeCtx(mono);
    fillTextUncached(ctx, "abcdefghij", 0, 0, "left", undefined, 30);
    expect(calls.map((c) => c.s).join("")).toBe("abcd"); // the fourth starts at 28.8, the fifth at 38.4
  });
  it("curly quotes, dashes, the ellipsis, bullet, and euro sign stay on the per-character path", () => {
    const { ctx, calls } = fakeCtx(mono);
    fillTextUncached(ctx, "“a”–b—c…•€", 0, 0, "left");
    expect(calls.map((c) => c.s)).toEqual([..."“a”–b—c…•€"]);
    expect(fontDrawsPerChar(ctx)).toBe(true);
  });
  it("a font that kerns around that punctuation takes the fallback", () => {
    const kernPunct = (s: string) => 9.6 * [...s].length - (s.includes("“A") ? 2 : 0);
    expect(fontDrawsPerChar(fakeCtx(kernPunct).ctx)).toBe(false);
  });
  it("a hover-effect cell with no hover is drawn uncached", () => {
    const { ctx, calls } = fakeCtx(mono);
    run({ displayData: "x", hoverEffect: true }, ctx, undefined, 0);
    expect(calls).toHaveLength(1);
  });
  it("wrapped cells run Glide's layout with fillText rerouted, keep its textAlign, and restore fillText", () => {
    const { ctx, calls } = fakeCtx(mono);
    const before = ctx.fillText;
    run({ displayData: "x", allowWrapping: true }, ctx, () => {
      ctx.textAlign = "right"; // what Glide sets for a right-aligned cell
      ctx.fillText("line one", 170, 50);
      ctx.fillText("line 2", 170, 62);
      ctx.textAlign = "start";
    });
    expect(calls.map((c) => c.s).join("")).toBe("lineone" + "line2"); // spaces are skipped
    expect(calls[calls.length - 1]!.x + 9.6).toBeCloseTo(170, 9); // right-anchored
    expect(calls.every((c) => c.s.length === 1)).toBe(true);
    expect(ctx.fillText).toBe(before);
    expect(ctx.textAlign).toBe("start");
  });
  it("wrapped cells keep Glide's drawing for rtl direction and restore fillText when Glide throws", () => {
    const { ctx, calls } = fakeCtx(mono);
    (ctx as { direction: string }).direction = "rtl";
    run({ displayData: "x", allowWrapping: true }, ctx, () => { ctx.fillText("abc", 1, 1); });
    expect(calls.map((c) => c.s)).toEqual(["abc"]);
    expect(() => run({ displayData: "x", allowWrapping: true }, ctx, () => { throw new Error("boom"); })).toThrow("boom");
  });
});

describe("cache guard", () => {
  it("the distinct fillText strings across many frames of random cells stay within the alphabet", () => {
    const alphabet = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ .,:;-_/\\()[]{}<>=+*&%$#@!?'\"|~^`";
    let seed = 7;
    const rand = () => ((seed = (seed * 1664525 + 1013904223) >>> 0) / 4294967296);
    const { ctx, calls } = fakeCtx(mono);
    const theme = { cellHorizontalPadding: 8, baseFontFull: "16px Test" };
    const seen = new Set<string>();
    for (let frame = 0; frame < 50; frame++) {
      for (let cell = 0; cell < 400; cell++) {
        let s = "";
        const n = 1 + Math.floor(rand() * 30);
        for (let i = 0; i < n; i++) s += alphabet[Math.floor(rand() * alphabet.length)];
        const align = rand() < 0.3 ? "right" : "left";
        drawCellUncachedText({ cell: { kind: GridCellKind.Text, displayData: s, contentAlign: align }, ctx, rect: { x: 0, y: 0, width: 400, height: 24 }, theme, hoverAmount: 0 } as never, () => {});
      }
      for (const c of calls) seen.add(c.s);
      calls.length = 0;
    }
    expect(seen.size).toBeLessThanOrEqual(alphabet.length);
    for (const s of seen) expect(s.length).toBe(1);
  });
  it("on the fallback font path fitText measures padded strings, so the cache sees no per-cell string (tle-kbu.65.8)", () => {
    const measured = new Set<string>();
    const { ctx } = fakeCtx((s) => { measured.add(s); return kerned(s); });
    expect(fontDrawsPerChar(ctx)).toBe(false); // the kerning probe fails: the fallback path
    const probe = new Set(measured);
    measured.clear();
    const theme = { cellHorizontalPadding: 8, baseFontFull: "16px Test" };
    let seed = 5;
    const rand = () => ((seed = (seed * 1664525 + 1013904223) >>> 0) / 4294967296);
    const alphabet = "abcdefghijklmnopqrstuvwxyz0123456789 .\\:-";
    for (let cell = 0; cell < 500; cell++) {
      let s = "";
      const n = 5 + Math.floor(rand() * 60);
      for (let i = 0; i < n; i++) s += alphabet[Math.floor(rand() * alphabet.length)];
      drawCellUncachedText({ cell: { kind: GridCellKind.Text, displayData: s }, ctx, rect: { x: 0, y: 0, width: 200, height: 24 }, theme, hoverAmount: 0 } as never, () => {});
    }
    // Every string the cache could have seen is past the key limit, or only spaces (at most 129 of those).
    const short = [...measured].filter((m) => m.length <= SHAPED_TEXT_CACHE_MAX_KEY && !probe.has(m));
    expect(short.every((m) => m.trim() === "")).toBe(true);
    expect(short.length).toBeLessThanOrEqual(SHAPED_TEXT_CACHE_MAX_KEY + 1);
    expect([...measured].filter((m) => m.length > SHAPED_TEXT_CACHE_MAX_KEY).length).toBeGreaterThan(100);
  });
  it("padded measurement gives the same width as measuring the string itself", () => {
    const { ctx } = fakeCtx(kerned);
    expect(fontDrawsPerChar(ctx)).toBe(false);
    for (const s of ["Total", "abc def", "Wiii", "x".repeat(60)]) expect(textWidth(ctx, s)).toBeCloseTo(kerned(s), 9);
    // Past the key limit the string is measured as is.
    const long = "y".repeat(200);
    expect(textWidth(ctx, long)).toBeCloseTo(kerned(long), 9);
  });
  it("overflowing cells add only the ellipsis to the distinct strings (tle-kbu.95)", () => {
    const alphabet = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ .,:;-_/\\()[]{}<>=+*&%$#@!?'\"|~^`";
    let seed = 11;
    const rand = () => ((seed = (seed * 1664525 + 1013904223) >>> 0) / 4294967296);
    const { ctx, calls } = fakeCtx(mono);
    const theme = { cellHorizontalPadding: 8, baseFontFull: "16px Test" };
    const seen = new Set<string>();
    for (let cell = 0; cell < 3000; cell++) {
      let s = "";
      const n = 20 + Math.floor(rand() * 60); // 400 px inner 384 px = 40 glyphs: many overflow
      for (let i = 0; i < n; i++) s += alphabet[Math.floor(rand() * alphabet.length)];
      drawCellUncachedText({ cell: { kind: GridCellKind.Text, displayData: s }, ctx, rect: { x: 0, y: 0, width: 400, height: 24 }, theme, hoverAmount: 0 } as never, () => {});
      for (const c of calls) seen.add(c.s);
      calls.length = 0;
    }
    expect(seen.has("…")).toBe(true);
    expect(seen.size).toBeLessThanOrEqual(alphabet.length + 1);
    for (const s of seen) expect(s.length).toBe(1);
  });
});
