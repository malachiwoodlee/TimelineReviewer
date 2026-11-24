// Extension points Wave D adds files to instead of editing shared ones (SPEC section 5, M8):
// the header-menu registry and the view-state reducer registry. (The cell-decorator chain is in
// grid/cells.ts; the side-pane host is in shell/SidePaneHost.tsx.)

import type { SortSpec, ViewState } from "../ipc/types";
import type { TabApi } from "./store";
import { addGroup, removeGroup, toggledDirection, withDirection, withSummarySort } from "./group/groupModel";

// ---- header menu ---------------------------------------------------------------------------

export interface HeaderMenuContext {
  column: string;
  tab: TabApi;
}
export interface HeaderMenuItem {
  id: string;
  /** Lower first. Built-ins use 100, 200, ...; Wave D slots between or after. */
  order: number;
  label: (ctx: HeaderMenuContext) => string;
  enabled?: (ctx: HeaderMenuContext) => boolean;
  /** Shown only when true (default true). */
  visible?: (ctx: HeaderMenuContext) => boolean;
  run: (ctx: HeaderMenuContext) => void;
  /** Draw a divider above this item. */
  separatorBefore?: boolean;
  /** A SF-Symbols-style glyph shown before the label (TLE shows icons on some items). */
  icon?: string;
  /** A short text glyph shown before the label of a submenu item (`>`, `<`, `[ ]`, `=`, `ab`, `⋯`). */
  glyph?: string;
  /** The item opens a submenu (shown with a ▸). */
  submenu?: boolean;
  /** The submenu's items, when the item has any yet; the menu opens them beside the item on a click. */
  children?: (ctx: HeaderMenuContext) => HeaderMenuItem[];
}

const items: HeaderMenuItem[] = [];

export function registerHeaderMenuItem(item: HeaderMenuItem): () => void {
  const at = items.findIndex((i) => i.id === item.id);
  if (at >= 0) items.splice(at, 1);
  items.push(item);
  items.sort((a, b) => a.order - b.order);
  return () => {
    const i = items.findIndex((x) => x.id === item.id);
    if (i >= 0) items.splice(i, 1);
  };
}

export function headerMenuFor(ctx: HeaderMenuContext): HeaderMenuItem[] {
  return items.filter((i) => i.visible?.(ctx) ?? true);
}

/** The visible items in separator groups (G-28). `separatorBefore` marks where a group starts, on any
 * item, shown or not: a group whose first item is hidden (Line and Tag hide "Group By This Column") keeps
 * its divider, and a group with nothing visible adds none. */
export function groupMenuItems(all: HeaderMenuItem[], ctx: HeaderMenuContext): HeaderMenuItem[][] {
  const groups: HeaderMenuItem[][] = [];
  all.forEach((item, n) => {
    if (n === 0 || item.separatorBefore) groups.push([]);
    if (item.visible?.(ctx) ?? true) groups[groups.length - 1]!.push(item);
  });
  return groups.filter((g) => g.length > 0);
}

/** The header menu as separator groups, in order. */
export function headerMenuGroups(ctx: HeaderMenuContext): HeaderMenuItem[][] {
  return groupMenuItems(items, ctx);
}

// ---- view-state reducers -------------------------------------------------------------------

export interface ViewAction { type: string; [key: string]: unknown }
export type ViewReducer = (view: ViewState, action: ViewAction) => ViewState;

const reducers = new Map<string, ViewReducer>();

/** Register the reducer for one action type. Wave D registers `filter.set`, `find.set`, and so on. */
export function registerViewReducer(type: string, fn: ViewReducer): () => void {
  reducers.set(type, fn);
  return () => reducers.delete(type);
}

export function reduceView(view: ViewState, action: ViewAction): ViewState {
  const fn = reducers.get(action.type);
  if (!fn) throw new Error(`no view reducer registered for "${action.type}"`);
  return fn(view, action);
}

export const EMPTY_VIEW: ViewState = { filter: null, sort: [], groups: [], find: null, taggedOnly: false };

/** G-03/G-04: click cycles ascending, descending, off. ⇧ keeps the other sort columns. */
export function toggleSort(sort: SortSpec[], field: string, additive: boolean): SortSpec[] {
  const cur = sort.find((s) => s.field === field);
  const next: SortSpec | null =
    !cur ? { field, direction: "ascending" } : cur.direction === "ascending" ? { field, direction: "descending" } : null;
  if (!additive) return next ? [next] : [];
  if (!cur) return [...sort, next!];
  return next ? sort.map((s) => (s.field === field ? next : s)) : sort.filter((s) => s.field !== field);
}

// A group level's direction is its sort entry, and grouping owns it: a header click on another column,
// Sort Ascending or Descending, and Clear All Sorting leave the entries of the group columns alone.
const groupSorts = (v: ViewState): SortSpec[] => v.sort.filter((s) => v.groups.includes(s.field));
const otherSorts = (v: ViewState): SortSpec[] => v.sort.filter((s) => !v.groups.includes(s.field));
registerViewReducer("sort.toggle", (v, a) => ({ ...v, sort: [...groupSorts(v), ...toggleSort(otherSorts(v), String(a.field), a.additive === true)] }));
registerViewReducer("sort.set", (v, a) => ({
  ...v,
  sort: [...groupSorts(v), { field: String(a.field), direction: a.direction === "descending" ? "descending" : "ascending" }],
}));
registerViewReducer("sort.clear", (v) => ({ ...v, sort: groupSorts(v) }));
registerViewReducer("sort.clearColumn", (v, a) => ({ ...v, sort: v.sort.filter((s) => s.field !== String(a.field)) }));
// Group levels (R-01, R-02): the array order is the nesting. `group.add` and `group.move` take an optional
// `index`; a level that exists moves. Direction edits keep the other sort columns.
const groupIndex = (a: ViewAction): number | undefined => (typeof a.index === "number" ? a.index : undefined);
registerViewReducer("group.add", (v, a) => ({ ...v, groups: addGroup(v.groups, String(a.field), v.groups.includes(String(a.field)) ? undefined : groupIndex(a)) }));
registerViewReducer("group.move", (v, a) => ({ ...v, groups: addGroup(v.groups, String(a.field), groupIndex(a)) }));
registerViewReducer("group.remove", (v, a) => ({
  ...v,
  groups: removeGroup(v.groups, String(a.field)),
  groupSummarySort: withSummarySort(v.groupSummarySort, String(a.field), null),
}));
registerViewReducer("group.clear", (v) => ({ ...v, groups: [], groupSummarySort: [] }));
registerViewReducer("group.sortToggle", (v, a) => ({ ...v, sort: withDirection(v.sort, String(a.field), toggledDirection(v.sort, String(a.field))) }));
registerViewReducer("group.sortSet", (v, a) => ({ ...v, sort: withDirection(v.sort, String(a.field), a.direction === "descending" ? "descending" : "ascending") }));
registerViewReducer("group.summarySort", (v, a) => ({
  ...v,
  groupSummarySort: withSummarySort(v.groupSummarySort, String(a.field), a.direction === "descending" ? "descending" : a.direction === "ascending" ? "ascending" : null),
}));
