// Match highlighting (S-14) as a cell decorator. The engine sends the matched spans with each page
// (offsets into the cell's display text); this attaches them to the text cell, and the grid's
// uncached text drawing paints them (grid/textDraw.ts). Only the matched span is marked.

import { isMultilineColumn, registerCellDecorator, type CellContext, type CellModel, type Highlight } from "../../grid/cells";

/** Spans in `raw` shifted to the display text, where each CRLF shows as one space. */
export function shiftForLineBreaks(raw: string, spans: Highlight[]): Highlight[] {
  if (!raw.includes("\r\n")) return spans;
  const breaks: number[] = [];
  for (let i = raw.indexOf("\r\n"); i >= 0; i = raw.indexOf("\r\n", i + 2)) breaks.push(i);
  // CRLFs that end at or before `at` each removed one unit.
  const before = (at: number): number => breaks.filter((b) => b + 2 <= at).length;
  return spans.map((s) => {
    const start = s.start - before(s.start);
    return { start, length: Math.max(0, s.start + s.length - before(s.start + s.length) - start) };
  });
}

export function highlightDecorator(cell: CellModel, ctx: CellContext): CellModel {
  // The Line and Tag columns and wrapped (Zone) columns never highlight.
  if (cell.kind !== "text" || !ctx.page || ctx.column.startsWith("__") || isMultilineColumn(ctx.column)) return cell;
  const spans = ctx.page.highlights(ctx.column, ctx.i);
  if (!spans) return cell;
  const raw = ctx.page.text(ctx.column, ctx.i) ?? "";
  return { ...cell, highlights: shiftForLineBreaks(raw, spans) };
}

/** Runs after the format-rule decorators: it adds spans and leaves the colors alone. */
export const HIGHLIGHT_ORDER = 900;

export function registerHighlightDecorator(): () => void {
  return registerCellDecorator("find.highlight", HIGHLIGHT_ORDER, highlightDecorator);
}
