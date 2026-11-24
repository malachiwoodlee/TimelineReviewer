// Cell text drawing that keeps WebKit's canvas shaped-text cache small.
//
// WebKit (WKWebView) caches the shaped glyphs of every distinct fillText string of up to 128 UTF-16
// units (FontCascadeFonts' TextMeasurementCache<CachedShapedText>: cap 500k entries, about 36 KB
// each). A fling draws hundreds of new cell strings per frame, so WebContent grows past 1.5 GB and
// the memory-pressure handler frees the cache on the main thread: scroll freezes of 130 ms to 5.7 s.
//
// Fix: draw plain text one character per fillText call at advances measured once per font and
// character. The cache then holds one entry per distinct character, not one per cell string. Text
// that needs shaping (combining marks, scripts that shape, emoji) falls back to one fillText of the
// string padded past 128 units, which WebKit does not cache.
//
// Per-character advances drop kerning and ligatures. A font that has either would draw differently
// from the whole string, so each font is probed once (fontDrawsPerChar): a font that fails the probe
// takes the padded fallback for every string. The grid font (D-23, ./font.ts) has fixed-width glyphs and
// passes; a proportional font with a kern table, such as Tahoma, does not.
import { GridCellKind, getMiddleCenterBias, type DrawCellCallback } from "@glideapps/glide-data-grid";

export const SHAPED_TEXT_CACHE_MAX_KEY = 128;
const PAD = " ".repeat(SHAPED_TEXT_CACHE_MAX_KEY + 1);

export type TextAlign = "left" | "right" | "center";

/**
 * Pads `s` past the cache key limit with spaces that do not move the visible text: trailing for
 * left-aligned text, leading for right-aligned, both sides equally for centered.
 */
export function padForCanvas(s: string, align: TextAlign = "left"): string {
  if (s.length > SHAPED_TEXT_CACHE_MAX_KEY) return s;
  const n = SHAPED_TEXT_CACHE_MAX_KEY + 1 - s.length;
  if (align === "left") return s + PAD.slice(0, n);
  if (align === "right") return PAD.slice(0, n) + s;
  const half = PAD.slice(0, Math.ceil(n / 2));
  return half + s + half;
}

// Glide's own RTL test (common/utils.js `direction`): right-to-left text keeps Glide's drawing.
const rtlRange = "֑-߿יִ-﷽ﹰ-ﻼ";
const ltrRange = "A-Za-zÀ-ÖØ-öø-ʸ̀-֐ࠀ-῿‎Ⰰ-﬜︀-﹯﻽-￿";
const rtl = new RegExp("^[^" + ltrRange + "]*[" + rtlRange + "]");

/** Glide's truncateString: the first line, at most width / 4 characters (no need to shape what cannot fit). */
export function truncateCellText(data: string, width: number): string {
  if (data.includes("\n")) data = data.split(/\r?\n/, 1)[0]!;
  const max = width / 4;
  return data.length > max ? data.slice(0, max) : data;
}

/**
 * Glide `drawCell` callback. Single-line text cells draw the way Glide's text renderer does
 * (truncateString, cellHorizontalPadding, getMiddleCenterBias, contentAlign) but through
 * fillTextUncached. Wrapped cells run Glide's own layout with its fillText calls rerouted, so line
 * breaks, clipping, and line height stay Glide's. RTL and hover-effect cells keep Glide's drawing.
 */
export const drawCellUncachedText: DrawCellCallback = (args, drawContent) => {
  const { cell, ctx, rect, theme } = args;
  if (cell.kind !== GridCellKind.Text || (cell.hoverEffect === true && args.hoverAmount > 0)) {
    drawContent();
    return;
  }
  const group = (cell as { group?: GroupMark }).group;
  if (group) {
    drawGroupRow(ctx, rect, theme, cell.displayData, group);
    return;
  }
  const lines = (cell as { lines?: { strikeout: boolean; underline: boolean } }).lines;
  if (cell.allowWrapping === true) {
    drawWithUncachedFillText(ctx, drawContent, lines ? { rect, lines } : undefined);
    return;
  }
  const indent = (cell as { indent?: number }).indent ?? 0;
  const data = truncateCellText(cell.displayData, rect.width);
  if (data.length === 0) return;
  if (rtl.test(data)) {
    drawContent();
    return;
  }
  const y = rect.y + rect.height / 2 + getMiddleCenterBias(ctx, theme as Parameters<typeof getMiddleCenterBias>[1]); // the draw-time theme is the full theme
  const align: TextAlign = cell.contentAlign ?? "left";
  if (indent > 0) {
    // R-03: under groups the group depth comes out of the leftmost column; the text keeps what room is left and
    // ends in "…" when it does not fit.
    const box = { x: rect.x + indent, y: rect.y, width: Math.max(0, rect.width - indent), height: rect.height };
    const fit = fitText(ctx, data, box.width - 2 * theme.cellHorizontalPadding);
    ctx.save();
    ctx.beginPath();
    ctx.rect(rect.x, rect.y, rect.width, rect.height);
    ctx.clip();
    const ix = anchorX(align, box.x, box.width, theme.cellHorizontalPadding);
    fillTextUncached(ctx, fit, ix, y, align);
    if (lines) drawTextLines(ctx, fit, ix, y, align, box, lines);
    ctx.restore();
    return;
  }
  const x = anchorX(align, rect.x, rect.width, theme.cellHorizontalPadding);
  // tle-kbu.95: TLE ends a cell whose text overflows in "…". The width / 4 cut above bounds the work;
  // fitText measures against the cell's inner width and cuts at the last character that fits.
  const text = fitText(ctx, data, rect.width - 2 * theme.cellHorizontalPadding);
  // Highlight spans index the display text; the "…" is not part of it, so no span reaches it.
  const spans = clipSpans((cell as { highlights?: TextSpan[] }).highlights, text === data ? data.length : text.length - 1);
  if (spans.length > 0) drawHighlightedText(ctx, text, spans, x, y, align, rect);
  else fillTextUncached(ctx, text, x, y, align);
  if (lines) drawTextLines(ctx, text, x, y, align, rect, lines);
};

/** Strikeout and underline of a rule font: a one-pixel bar over the text's measured width, in the text color. */
function drawTextLines(
  ctx: CanvasRenderingContext2D, s: string, x: number, y: number, align: TextAlign,
  rect: { x: number; y: number; width: number; height: number }, lines: { strikeout: boolean; underline: boolean },
) {
  const w = textWidth(ctx, s);
  const left = Math.max(rect.x, align === "left" ? x : align === "right" ? x - w : x - w / 2);
  const right = Math.min(rect.x + rect.width, left + w);
  if (right <= left) return;
  const m = ctx.measureText("x");
  const half = (m.actualBoundingBoxAscent || 6) / 2;
  if (lines.strikeout) ctx.fillRect(left, Math.round(y - half), right - left, 1);
  if (lines.underline) ctx.fillRect(left, Math.round(y + 2), right - left, 1);
}

/** What a group row's cells carry for the draw callback: nesting, state, and focus. */
export interface GroupMark {
  level: number; expanded: boolean; focused: boolean;
  /** The pointer is over the row: it gets the blue hover outline. */ hovered?: boolean;
  /** The part of the band beside the frozen columns: the label is drawn once, in the frozen part. */ labelless?: boolean;
}

/** One indent step and the chevron box, in px (R-03: about one chevron wide). */
export const GROUP_STEP = 16;

/** `s` cut to `maxWidth` with a trailing "…" when it does not fit; just "…" when nothing fits. */
export function fitText(ctx: CanvasRenderingContext2D, s: string, maxWidth: number): string {
  if (textWidth(ctx, s) <= maxWidth) return s;
  let lo = 0;
  let hi = s.length;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (textWidth(ctx, s.slice(0, mid) + "…") <= maxWidth) lo = mid;
    else hi = mid - 1;
  }
  return s.slice(0, lo) + "…";
}

/** The band behind the whole group row: the cell's own fill; the focused row takes the theme's light accent. */
function drawGroupRow(
  ctx: CanvasRenderingContext2D, rect: { x: number; y: number; width: number; height: number },
  theme: Parameters<DrawCellCallback>[0]["theme"],
  label: string, g: GroupMark,
) {
  const y = rect.y + rect.height / 2 + getMiddleCenterBias(ctx, theme as Parameters<typeof getMiddleCenterBias>[1]);
  const x0 = rect.x + theme.cellHorizontalPadding + g.level * GROUP_STEP;
  const saved = ctx.fillStyle;
  ctx.fillStyle = theme.textDark;
  if (g.labelless !== true) {
    // "›" collapsed, "˅" expanded (R-03); both drawn one character at a time like all cell text.
    fillTextUncached(ctx, g.expanded ? "˅" : "›", x0 + 2, y, "left");
    fillTextUncached(ctx, label, x0 + GROUP_STEP, y, "left", undefined, rect.x + rect.width); // the rest is clipped anyway
  }
  ctx.fillStyle = saved;
  if (g.hovered === true) {
    // A thin blue outline around the whole band.
    const o = hoverOutlineRect(rect);
    const stroke = ctx.strokeStyle;
    ctx.strokeStyle = theme.accentColor;
    ctx.lineWidth = 1;
    ctx.strokeRect(o.x, o.y, o.width, o.height);
    ctx.strokeStyle = stroke;
  }
}

/**
 * The path of the hover outline (a 1 px stroke centered on it) for a band at `rect`. A repaint of
 * damaged cells clips each band to one pixel inside its top and left edges and wipes only that, so an
 * outline on the edge pixels would never be erased when the pointer leaves. The outline is drawn one
 * pixel further in, where every repaint covers it.
 */
export function hoverOutlineRect(rect: { x: number; y: number; width: number; height: number }) {
  return { x: rect.x + 1.5, y: rect.y + 1.5, width: rect.width - 3, height: rect.height - 3 };
}

/** S-14: the matched text draws black on this gold; the rest of the cell keeps its own look. */
export const HIGHLIGHT_BACKGROUND = "#FFD200";
export const HIGHLIGHT_TEXT = "#000000";

/** A matched run: `start` and `length` in UTF-16 units of the cell's display text. */
export interface TextSpan { start: number; length: number }

/** The spans cut to `len` units, in order, with overlapping or touching ones joined. */
export function clipSpans(spans: readonly TextSpan[] | undefined, len: number): TextSpan[] {
  if (!spans || spans.length === 0) return [];
  const sorted = spans.filter((s) => s.length > 0 && s.start < len && s.start >= 0).sort((a, b) => a.start - b.start);
  const out: TextSpan[] = [];
  for (const s of sorted) {
    const end = Math.min(s.start + s.length, len);
    const last = out[out.length - 1];
    if (last && s.start <= last.start + last.length) last.length = Math.max(last.length, end - last.start);
    else out.push({ start: s.start, length: end - s.start });
  }
  return out;
}

const padWidths = new Map<string, number>(); // `font|n` -> the width of n spaces

/**
 * `measureText` for a string that may be a per-cell value. WebKit caches the shaped text of every
 * distinct string of up to 128 units (see the header), measuring included, so a fling that measures
 * hundreds of new cell strings per frame would fill the cache again. The string is padded past 128
 * units with spaces, as fillTextUncached pads what it draws, and the pad's width is taken off. The
 * pads are `n` spaces for at most 129 values of `n`, so the strings the cache can see stay bounded.
 */
function measurePadded(ctx: CanvasRenderingContext2D, s: string): number {
  if (s.length > SHAPED_TEXT_CACHE_MAX_KEY) return ctx.measureText(s).width;
  const n = SHAPED_TEXT_CACHE_MAX_KEY + 1 - s.length;
  const key = ctx.font + "|" + n;
  let pad = padWidths.get(key);
  if (pad === undefined) {
    pad = ctx.measureText(" ".repeat(n)).width;
    padWidths.set(key, pad);
  }
  return ctx.measureText(s + " ".repeat(n)).width - pad;
}

/** The width `s` takes at `ctx.font`: summed advances on the per-character path, else measured. */
export function textWidth(ctx: CanvasRenderingContext2D, s: string): number {
  const f = SIMPLE.test(s) ? fontAdvances(ctx) : undefined;
  if (f === undefined || !f.perChar) return measurePadded(ctx, s);
  let w = 0;
  for (let i = 0; i < s.length; i++) w += advanceOf(ctx, f.adv, s[i]!);
  return w;
}

/**
 * Draws `s` with each (disjoint, in-range) span on the highlight background in black. Every run goes
 * through fillTextUncached, so the shaped-text cache sees no new strings. `x` is the left, right, or
 * center anchor, as in fillTextUncached.
 */
export function drawHighlightedText(
  ctx: CanvasRenderingContext2D, s: string, spans: readonly TextSpan[], x: number, y: number, align: TextAlign,
  rect: { x: number; y: number; width: number; height: number },
) {
  const runs: { text: string; hit: boolean }[] = [];
  let at = 0;
  for (const sp of spans) {
    if (sp.start > at) runs.push({ text: s.slice(at, sp.start), hit: false });
    runs.push({ text: s.slice(sp.start, sp.start + sp.length), hit: true });
    at = sp.start + sp.length;
  }
  if (at < s.length) runs.push({ text: s.slice(at), hit: false });
  const widths = runs.map((r) => textWidth(ctx, r.text));
  const total = widths.reduce((a, b) => a + b, 0);
  let cx = align === "left" ? x : align === "right" ? x - total : x - total / 2;
  const savedFill = ctx.fillStyle;
  const clipRight = rect.x + rect.width;
  runs.forEach((r, i) => {
    const w = widths[i]!;
    if (r.hit) {
      const left = Math.max(cx, rect.x);
      const right = Math.min(cx + w, clipRight);
      if (right > left) {
        ctx.fillStyle = HIGHLIGHT_BACKGROUND;
        ctx.fillRect(left, rect.y + 1, right - left, rect.height - 2);
      }
      ctx.fillStyle = HIGHLIGHT_TEXT;
    } else {
      ctx.fillStyle = savedFill;
    }
    fillTextUncached(ctx, r.text, cx, y, "left");
    cx += w;
  });
  ctx.fillStyle = savedFill;
}

/** The x anchor Glide's drawSingleTextLine uses for each alignment. */
export function anchorX(align: TextAlign, x: number, width: number, padding: number): number {
  return align === "left" ? x + padding + 0.5 : align === "right" ? x + width - (padding + 0.5) : x + width / 2;
}

/** Runs Glide's draw with ctx.fillText replaced by fillTextUncached; Glide has set ctx.textAlign by then. */
function drawWithUncachedFillText(
  ctx: CanvasRenderingContext2D, drawContent: () => void,
  strike?: { rect: { x: number; y: number; width: number; height: number }; lines: { strikeout: boolean; underline: boolean } },
) {
  const own = Object.getOwnPropertyDescriptor(ctx, "fillText");
  const original = ctx.fillText;
  ctx.fillText = function (this: CanvasRenderingContext2D, text: string, x: number, y: number, maxWidth?: number) {
    if (maxWidth !== undefined || ctx.direction === "rtl") return original.call(ctx, text, x, y, maxWidth as number);
    const a = ctx.textAlign;
    const align: TextAlign = a === "right" || a === "end" ? "right" : a === "center" ? "center" : "left";
    fillTextUncached(ctx, text, x, y, align, original);
    // Each wrapped line of a struck or underlined cell gets its own bar.
    if (strike) drawTextLines(ctx, text, x, y, align, strike.rect, strike.lines);
  } as CanvasRenderingContext2D["fillText"];
  try {
    drawContent();
  } finally {
    if (own) Object.defineProperty(ctx, "fillText", own);
    else delete (ctx as { fillText?: unknown }).fillText; // back to the prototype method
  }
}

const SIMPLE = /^[–-…€ -~ -¬®-˿…]*$/;
// Allowed: printable ASCII, Latin-1 and the Latin/IPA/modifier blocks up to U+02FF (no controls, soft
// hyphen, combining marks, shaping scripts, or surrogates), the common punctuation of U+2013 to U+2026
// (en and em dashes, curly quotes, daggers, bullet, ellipsis), and the euro sign. "…" is fitText's cut mark.

interface FontAdvances {
  perChar: boolean; // false: the font kerns or ligates, so every string takes the fallback
  adv: Map<string, number>;
}
const fonts = new Map<string, FontAdvances>(); // ctx.font -> advances

// Pairs and runs where kerning or a ligature shows first: capital pairs, capital-lowercase, punctuation
// after letters, digit runs, and the ASCII sequences that code fonts ligate.
const PROBE = [
  "AV", "AT", "AY", "AW", "LT", "LV", "LY", "PA", "P.", "P,", "TA", "To", "Ta", "Te", "Tr", "Ty", "VA", "Va", "Ve", "WA", "Wa",
  "YA", "Ya", "Yo", "r.", "r,", "y.", "y,", "f.", "ff", "fi", "fl", "ffi", "11", "71", "1.", "..", "...", "::", "->", "=>", "<=",
  ">=", "==", "!=", "===", "!==", "//", "/*", "*/", "++", "--", "&&", "||", "<>", "www", "0x", "\"A", "'T", "(V", "AV.", "Tj",
  // The punctuation SIMPLE admits past Latin: a font that kerns or ligates around it takes the fallback.
  "A–", "–A", "A—", "—A", "“A", "A”", "‘T", "’s", "T’", "A…", "1…", "•A", "A•", "€1", "1€", "–-", "—-",
];

function fontAdvances(ctx: CanvasRenderingContext2D): FontAdvances {
  const key = ctx.font;
  let f = fonts.get(key);
  if (f === undefined) {
    f = { perChar: true, adv: new Map() };
    fonts.set(key, f);
    for (const p of PROBE) {
      let sum = 0;
      for (const ch of p) sum += advanceOf(ctx, f.adv, ch);
      if (Math.abs(ctx.measureText(p).width - sum) > 0.05) {
        f.perChar = false;
        break;
      }
    }
  }
  return f;
}

/** True when drawing `ctx.font` one character at a time matches drawing the whole string (kerning-free, ligature-free). */
export function fontDrawsPerChar(ctx: CanvasRenderingContext2D): boolean {
  return fontAdvances(ctx).perChar;
}

/** Test hook: forget the per-font probe results. */
export function resetFontAdvances() {
  fonts.clear();
  padWidths.clear();
}

/** fillText that does not add `s` to WebKit's shaped-text cache. `x` is the left, right, or center anchor. */
export function fillTextUncached(
  ctx: CanvasRenderingContext2D, s: string, x: number, y: number, align: TextAlign,
  fill: CanvasRenderingContext2D["fillText"] = ctx.fillText, // the real fillText, when ctx.fillText is rerouted to this function
  maxRight?: number, // characters starting right of this x are not drawn
) {
  // A string past the cache key limit is never cached, so one fillText of it costs less than one per character.
  const f = s.length <= SHAPED_TEXT_CACHE_MAX_KEY && SIMPLE.test(s) ? fontAdvances(ctx) : undefined;
  if (f === undefined || !f.perChar) {
    const saved = ctx.textAlign;
    ctx.textAlign = align;
    fill.call(ctx, padForCanvas(s, align), x, y);
    ctx.textAlign = saved;
    return;
  }
  const saved = ctx.textAlign;
  ctx.textAlign = "left"; // per-character x positions are left edges
  let cx = x;
  if (align !== "left") {
    let width = 0;
    for (let i = 0; i < s.length; i++) width += advanceOf(ctx, f.adv, s[i]!);
    cx = align === "right" ? x - width : x - width / 2;
  }
  for (let i = 0; i < s.length; i++) {
    if (maxRight !== undefined && cx > maxRight) break;
    const ch = s[i]!;
    if (ch !== " ") fill.call(ctx, ch, cx, y);
    cx += advanceOf(ctx, f.adv, ch);
  }
  ctx.textAlign = saved;
}

function advanceOf(ctx: CanvasRenderingContext2D, adv: Map<string, number>, ch: string): number {
  let w = adv.get(ch);
  if (w === undefined) adv.set(ch, (w = ctx.measureText(ch).width));
  return w;
}
