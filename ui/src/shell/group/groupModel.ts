// The group panel's model, pure: the group levels as an array of column names (order is the nesting),
// each level's direction (the sort on that column), the staircase geometry of the chips, and the
// view edits the panel and the menus make. Removing a level closes the gap by construction.

import type { SortDirection, SortSpec } from "../../ipc/types";

/** The empty panel's text (R-01). */
export const EMPTY_PANEL_TEXT = "Drag a column header here to group by that column";

// ---- group levels ---------------------------------------------------------------------------

/** `field` becomes a level at `index` (the end by default); a level that already exists moves. */
export function addGroup<T extends string>(groups: readonly T[], field: T, index?: number): T[] {
  const rest = groups.filter((g) => g !== field);
  const at = index === undefined ? rest.length : Math.max(0, Math.min(index, rest.length));
  return [...rest.slice(0, at), field, ...rest.slice(at)];
}

/** Moves a level to `index` among the other levels (levels 4 and 5 swap by moving 4 to index 4). */
export const moveGroup = addGroup;

export const removeGroup = <T extends string>(groups: readonly T[], field: T): T[] => groups.filter((g) => g !== field);

// ---- direction ------------------------------------------------------------------------------

/** A level's direction: its sort entry, ascending when it has none. */
export function groupDirection(sort: readonly SortSpec[], field: string): SortDirection {
  return sort.find((s) => s.field === field)?.direction ?? "ascending";
}

/** The sort with `field` set to `direction`; other sort columns stay. */
export function withDirection(sort: readonly SortSpec[], field: string, direction: SortDirection): SortSpec[] {
  return sort.some((s) => s.field === field)
    ? sort.map((s) => (s.field === field ? { field, direction } : s))
    : [...sort, { field, direction }];
}

export function toggledDirection(sort: readonly SortSpec[], field: string): SortDirection {
  return groupDirection(sort, field) === "ascending" ? "descending" : "ascending";
}

/** The summary sorts with `field` set to `direction`, or dropped when `direction` is null. */
export function withSummarySort(list: readonly SortSpec[] | undefined, field: string, direction: SortDirection | null): SortSpec[] {
  const rest = (list ?? []).filter((s) => s.field !== field);
  return direction === null ? rest : [...rest, { field, direction }];
}

// ---- geometry -------------------------------------------------------------------------------

export const CHIP_HEIGHT = 22;
/** Each deeper level sits this far right and down of its parent. */
export const STEP_X = 22;
export const STEP_Y = 26;
export const PANEL_PAD = 6;
/** A chip's text is cut off with "…" at this width. */
export const MAX_CHIP_WIDTH = 160;
export const CHIP_PADDING = 10;

export interface ChipBox { x: number; y: number }

/** The top-left of each level's chip: the staircase. */
export function chipBoxes(count: number): ChipBox[] {
  return Array.from({ length: count }, (_, i) => ({ x: PANEL_PAD + i * STEP_X, y: PANEL_PAD + i * STEP_Y }));
}

/** The panel grows one step per level: with no scrolling, five levels take five steps. */
export function panelHeight(count: number): number {
  return PANEL_PAD * 2 + CHIP_HEIGHT + Math.max(0, count - 1) * STEP_Y;
}

/** The elbow joining level `i - 1` to level `i`: down from the parent chip, then right into the child. */
export function connectorPath(i: number): string {
  const boxes = chipBoxes(i + 1);
  const parent = boxes[i - 1]!;
  const child = boxes[i]!;
  const x = parent.x + 10;
  const y = child.y + CHIP_HEIGHT / 2;
  return `M ${x} ${parent.y + CHIP_HEIGHT} V ${y} H ${child.x}`;
}

/** `text` cut to `maxWidth` with a trailing "…" when it does not fit. `measure` gives the text's width. */
export function truncateToWidth(text: string, maxWidth: number, measure: (s: string) => number): string {
  if (measure(text) <= maxWidth) return text;
  let lo = 0;
  let hi = text.length;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (measure(text.slice(0, mid) + "…") <= maxWidth) lo = mid;
    else hi = mid - 1;
  }
  return text.slice(0, lo) + "…";
}

/** The level a drop at panel-relative `y` takes: after every chip whose center is above the pointer. */
export function dropIndex(y: number, count: number): number {
  let n = 0;
  for (const b of chipBoxes(count)) if (b.y + CHIP_HEIGHT / 2 < y) n++;
  return n;
}
