// A format rule's font as a canvas font string. A rule font replaces the grid font on the cells it
// formats: Tahoma where installed, else the macOS system UI face, at the rule's size in CSS pixels.

import type { StyleEntry } from "../backend/tauri";

/** A point at 96 dpi: 8.25 pt is 11 px. `centipoints` are hundredths of a point. */
export const pxOfCentipoints = (centipoints: number): number => Math.round((centipoints * 100) / 75) / 100;

/** The canvas font of a rule style, or undefined when the rule keeps the grid font. */
export function ruleFontCss(s: Pick<StyleEntry, "bold" | "italic" | "fontFamily" | "fontSizeCentipoints">): string | undefined {
  if (s.fontFamily === null) return undefined;
  const px = pxOfCentipoints(s.fontSizeCentipoints ?? 825);
  const family = /[\s,]/.test(s.fontFamily) && !s.fontFamily.startsWith('"') ? `"${s.fontFamily}"` : s.fontFamily;
  return `${s.italic ? "italic " : ""}${s.bold ? "bold " : ""}${px}px ${family}, system-ui, sans-serif`;
}
