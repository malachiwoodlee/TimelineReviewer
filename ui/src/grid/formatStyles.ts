// Format-rule styles (C-04, C-05) as a cell decorator. The engine sends a style index per row and per
// cell with each page, and the page carries the style table it was built with (rules' styles, then the
// merged styles of rows several rules matched), which maps an index to colors and a font. A cell's own
// style wins attribute by attribute and the row's style fills the rest; a font is one attribute, so a
// cell font replaces the row font whole.

import type { StyleEntry } from "../backend/tauri";
import { registerCellDecorator, type CellContext, type CellModel, type CellStyle } from "./cells";
import { ruleFontCss } from "./ruleFont";

const tables = new Map<number, readonly StyleEntry[]>();

/** The style table of a file as last fetched from the engine (for callers that hold no page). */
export function setStyleTable(fileId: number, table: readonly StyleEntry[]): void {
  tables.set(fileId, table);
}
export function dropStyleTable(fileId: number): void {
  tables.delete(fileId);
}
export const styleTableOf = (fileId: number): readonly StyleEntry[] | undefined => tables.get(fileId);

const FONT_FLAGS = (s: StyleEntry) => s.fontFamily !== null;

/** Merges a row style and a cell style into the cell's draw style; undefined when neither sets anything. */
export function mergeStyles(row: StyleEntry | undefined, cell: StyleEntry | undefined): CellStyle | undefined {
  const fontSrc = cell && FONT_FLAGS(cell) ? cell : row && FONT_FLAGS(row) ? row : undefined;
  const background = cell?.background ?? row?.background ?? undefined;
  const color = cell?.text ?? row?.text ?? undefined;
  const bold = fontSrc ? fontSrc.bold : (cell?.bold ?? false) || (row?.bold ?? false);
  const font = fontSrc ? ruleFontCss(fontSrc) : undefined;
  if (background === undefined && color === undefined && !bold && font === undefined && !fontSrc?.italic) return undefined;
  const style: CellStyle = {};
  if (background !== undefined) style.background = background;
  if (color !== undefined) style.color = color;
  if (bold) style.bold = true;
  if (font !== undefined) style.font = font;
  if (fontSrc?.strikeout) style.strikeout = true;
  if (fontSrc?.underline) style.underline = true;
  return style;
}

export function formatDecorator(cell: CellModel, ctx: CellContext): CellModel {
  if ((cell.kind !== "text" && cell.kind !== "bool") || !ctx.page) return cell;
  // The page carries the table it was built with, so merged styles are always known to it.
  const table = ctx.page.styles();
  if (table.length < 2) return cell;
  const r = ctx.page.rowStyle(ctx.i);
  const c = ctx.column.startsWith("__") ? 0 : ctx.page.cellStyle(ctx.column, ctx.i);
  if (r === 0 && c === 0) return cell;
  const style = mergeStyles(r ? table[r] : undefined, c ? table[c] : undefined);
  return style ? { ...cell, style } : cell;
}

/** Runs before the find highlight (900), which only adds spans. */
export const FORMAT_ORDER = 100;

export function registerFormatDecorator(): () => void {
  return registerCellDecorator("format.rules", FORMAT_ORDER, formatDecorator);
}
