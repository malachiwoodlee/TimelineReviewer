// The one grid font (SPEC D-23, X7): TLE's default is Consolas 12 pt (16 px). Windows has
// Consolas; on macOS `ui-monospace` resolves to SF Mono, and Menlo is next. The generic `monospace` is
// the last stop on every platform: WebKitGTK does not resolve `ui-monospace`, so a Linux host without
// Consolas falls to fontconfig's monospace (C13). Glide draws with these strings and Best Fit measures
// with them, so a column fits exactly what the grid paints.
import { platform } from "../platform";

export const GRID_FONT_FAMILY = "Consolas, ui-monospace, Menlo, monospace";
export const GRID_FONT_SIZE_PX = 16;
export const GRID_FONT = `${GRID_FONT_SIZE_PX}px ${GRID_FONT_FAMILY}`;
export const GRID_HEADER_FONT = `600 ${GRID_FONT}`;

// The grid font the user chose (Tools ▸ Font, Font size; G-24). The constants above are the defaults;
// everything that draws or measures reads the current font through these functions.
let family = GRID_FONT_FAMILY;
let sizePx = GRID_FONT_SIZE_PX;
const listeners = new Set<() => void>();

// ---- the canvas family on Linux (tle-ry9.48, AC-6.8) ----
// The grid paints on a canvas. A canvas drops a `font` it cannot parse and keeps its default
// '10px sans-serif' (a small proportional face), which is what the Ubuntu 24.04 VM showed. The DOM
// accepts the same family list, so this shows on the canvas only. On Linux the family is checked on
// a canvas before the grid uses it: the font must be accepted, and a default-stack family must
// measure 'i' as wide as 'W' (monospace). macOS keeps the stack as is (Consolas, SF Mono, Menlo).

/** What the check needs from a canvas, so a test can stub measureText. */
export interface CanvasProbe {
  /** Assigns `font` and says whether the canvas kept it. */
  accepts(font: string): boolean;
  /** `measureText(text).width` in the font last accepted. */
  width(text: string): number;
}

/** Fixed-pitch stops for a Linux host: the faces Ubuntu and its neighbors ship, then fontconfig's own pick. */
export const LINUX_MONO_FAMILY = "Consolas, DejaVu Sans Mono, Liberation Mono, Ubuntu Mono, Noto Sans Mono, monospace";

/** The families to try, best first. The requested list, the list without `ui-monospace` (WebKitGTK may
 * not parse it), the named Linux faces, and the generic last. */
export function canvasCandidates(requested: string): string[] {
  const noUi = requested.split(",").map((s) => s.trim()).filter((s) => s !== "ui-monospace").join(", ");
  return [...new Set([requested, noUi, LINUX_MONO_FAMILY, "monospace"])];
}

/**
 * The first candidate the canvas accepts at `sizePx` and, when `requireMono`, draws fixed-pitch
 * ('i' and 'W' measure the same). When none passes, the generic `monospace`.
 */
export function pickCanvasFamily(probe: CanvasProbe, candidates: string[], sizePx: number, requireMono: boolean): string {
  for (const c of candidates) {
    if (!probe.accepts(`${sizePx}px ${c}`)) continue;
    if (!requireMono) return c;
    const i = probe.width("i");
    if (i > 0 && i === probe.width("W")) return c;
  }
  return "monospace";
}

function realProbe(): CanvasProbe | null {
  if (typeof document === "undefined") return null;
  const ctx = document.createElement("canvas").getContext("2d");
  if (!ctx) return null;
  return {
    accepts(font) {
      ctx.font = "11px serif"; // a rejected assignment leaves this in place
      ctx.font = font;
      return !ctx.font.startsWith("11px serif");
    },
    width: (text) => ctx.measureText(text).width,
  };
}

let canvasFamilyCache: string | null = null;
let canvasProbeOverride: CanvasProbe | null | undefined;

/** Test seam: a stub probe (or null for none); undefined restores the real canvas. Clears the cache. */
export function setCanvasProbe(p: CanvasProbe | null | undefined): void {
  canvasProbeOverride = p;
  canvasFamilyCache = null;
}

/** The family the canvas uses: `family` itself off Linux or with no canvas, else the checked pick. */
function canvasFamilyNow(): string {
  if (platform() !== "linux") return family;
  if (canvasFamilyCache !== null) return canvasFamilyCache;
  const probe = canvasProbeOverride === undefined ? realProbe() : canvasProbeOverride;
  if (probe === null) return family;
  // A user-chosen font may be proportional (TLE allows it); only the default stack must be monospace.
  const isDefault = family === GRID_FONT_FAMILY;
  return (canvasFamilyCache = pickCanvasFamily(probe, canvasCandidates(family), sizePx, isDefault));
}

export const gridFont = (): string => `${sizePx}px ${canvasFamilyNow()}`;
export const gridHeaderFont = (): string => `600 ${gridFont()}`;
/** The family for Glide's `fontFamily`. Glide draws `${baseFontStyle} ${fontFamily}`, so its
 * `baseFontStyle` is the size alone (`gridFontSize`): the font string is not doubled. */
export const gridFontFamily = (): string => canvasFamilyNow();
export const gridFontSize = (): string => `${sizePx}px`;
export const gridHeaderFontSize = (): string => `600 ${sizePx}px`;
/** One line of text in the grid font: 24 px at the default 16 px, growing with the size. */
export const gridRowHeight = (): number => Math.max(16, Math.round(sizePx * 1.5));

/** Points to CSS pixels (a 12 pt font is 16 px). */
export const ptToPx = (pt: number): number => Math.round((pt * 4) / 3);

/** The CSS family list for a font name from the settings: the name first, then the default stops. A
 * name with characters outside letters, digits, spaces, and hyphens is not used. */
export function familyFor(name: string): string {
  const n = name.trim();
  // TLE's default name keeps the default stops (Consolas where installed, else the monospace fallbacks).
  if (n.toLowerCase() === "consolas") return GRID_FONT_FAMILY;
  return /^[\w\s-]+$/.test(n) && n !== "" ?`"${n}", ui-monospace, Menlo, monospace` : GRID_FONT_FAMILY;
}

/** Applies the settings' font name and size (in points). Like TLE, a size that is not above zero is
 * ignored; an absurd one (over 200) is too, so a stray keystroke cannot make the grid unusable. */
export function setGridFont(name: string, sizePt: number): void {
  const nextFamily = familyFor(name);
  const nextPx = Number.isFinite(sizePt) && sizePt > 0 && sizePt <= 200 ? Math.max(1, ptToPx(sizePt)) : sizePx;
  if (nextFamily === family && nextPx === sizePx) return;
  family = nextFamily;
  sizePx = nextPx;
  canvasFamilyCache = null;
  for (const l of [...listeners]) l();
}

export function subscribeGridFont(fn: () => void): () => void {
  listeners.add(fn);
  return () => { listeners.delete(fn); };
}
