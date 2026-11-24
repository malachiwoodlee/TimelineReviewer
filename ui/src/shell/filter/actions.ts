// What the filter UI does to a tab: set a column's filter, replace the whole criteria, switch the
// filter off and on, clear it (⌘E, F-10), apply the focused cell's value (⇧⌘F, F-11), and keep the
// layout's copy of the filter and the recent list current. Importing this file registers the
// `filter.*` view actions.

import { displayColumns, LINE, TAG } from "../../grid/columns";
import { isStaleGeneration } from "../../backend/backend";
import type { FilterNode } from "../../ipc/types";
import { registerViewReducer } from "../extensions";
import { searchModel } from "../find/searchModel";
import type { TabApi } from "../store";
import { filterServices } from "./api";
import {
  autoNode, columnConjunct, nextTagFilter, opNeedsValue, readAuto, readTag, tagNode, withColumnFilter, type AutoOp,
} from "./model";
import { filterUi, pushMru } from "./state";

registerViewReducer("filter.set", (v, a) => ({ ...v, filter: (a.filter as FilterNode | null) ?? null }));
// ⌘E: the column filters and the find text, nothing else (F-10, F-14).
registerViewReducer("filter.clearAll", (v) => ({ ...v, filter: null, find: null }));

/** The criteria the filter UI edits: the applied filter, or the disabled one the panel keeps. */
export function criteriaOf(tab: TabApi): FilterNode | null {
  const ui = filterUi.tab(tab.id);
  return ui.enabled ? tab.state.view.filter : ui.stash;
}

/** Dispatches a view change from a UI event: a superseded view is not an error, anything else is shown on the tab. */
async function run(tab: TabApi, p: Promise<void>): Promise<void> {
  try {
    await p;
  } catch (e) {
    if (!isStaleGeneration(e)) console.error("filter change failed", e);
  }
}

async function applyNode(tab: TabApi, filter: FilterNode | null): Promise<void> {
  filterUi.setEnabled(tab.id, true, null);
  await run(tab, tab.dispatchView({ type: "filter.set", filter }));
  void syncLayout(tab);
}

/** Replaces the whole filter and switches it on (the Filter Editor, the recent list). Text still
 * waiting in an auto filter cell is dropped: it belongs to the filter this replaces. */
export function applyCriteria(tab: TabApi, filter: FilterNode | null): Promise<void> {
  filterUi.bumpEpoch(tab.id);
  return applyNode(tab, filter);
}

/** Sets or removes one column's own filter. */
export function setColumnFilter(tab: TabApi, column: string, node: FilterNode | null): Promise<void> {
  return applyNode(tab, withColumnFilter(criteriaOf(tab), column, node));
}

/** The filter UI's part of clearing the column filters from outside it (a Find result opening a tab, S-07): the
 * panel's switched-off filter goes too, and pending auto filter edits are dropped. The caller changes
 * the view itself. */
export function resetFilterUi(tabId: string): void {
  filterUi.setEnabled(tabId, true, null);
  filterUi.bumpEpoch(tabId);
}

/** The panel's checkbox: switches the filter off (keeping its criteria) or back on. */
export async function setFilterEnabled(tab: TabApi, enabled: boolean): Promise<void> {
  const ui = filterUi.tab(tab.id);
  if (enabled === ui.enabled) return;
  if (enabled) {
    const node = ui.stash;
    filterUi.setEnabled(tab.id, true, null);
    await run(tab, tab.dispatchView({ type: "filter.set", filter: node }));
  } else {
    filterUi.setEnabled(tab.id, false, tab.state.view.filter);
    await run(tab, tab.dispatchView({ type: "filter.set", filter: null }));
  }
  void syncLayout(tab);
}

/** Tools ▸ Clear filters (⌘E): the column filters, the disabled one included, and the find text. */
export async function clearFilters(tab: TabApi): Promise<void> {
  resetFilterUi(tab.id); // also cancels an auto filter edit still inside its delay
  searchModel.setText(tab.id, ""); // Clear filters empties the find box too (F-10)
  await run(tab, tab.dispatchView({ type: "filter.clearAll" }));
  void syncLayout(tab);
}

/** The Tag checkbox in the auto filter row (F-05, T-05): any, tagged, untagged. */
export function cycleTagFilter(tab: TabApi): Promise<void> {
  return setColumnFilter(tab, TAG, tagNode(nextTagFilter(readTag(criteriaOf(tab)))));
}

/** The text of a column's auto filter cell and the operator it shows. */
export function autoCellOf(tab: TabApi, column: string): { op: AutoOp; text: string } {
  const node = columnConjunct(criteriaOf(tab), column);
  const cell = node ? readAuto(node) : null;
  if (cell && cell.column === column) return { op: cell.op, text: cell.text };
  return { op: filterUi.opFor(tab.id, column), text: "" };
}

/** Writes `text` into a column's auto filter cell: the filter the row builds with the column's operator. */
export function setAutoText(tab: TabApi, column: string, op: AutoOp, text: string): Promise<void> {
  const ty = tab.state.columns.types[column] ?? "text";
  const node = autoNode(op, column, ty, opNeedsValue(op) ? text : "");
  return setColumnFilter(tab, column, node);
}

/** Tools ▸ Apply value as filter (⇧⌘F, F-11): the focused cell's display text goes into its column's
 * auto filter cell, so it filters with the column's operator (Contains unless the cell's operator was
 * changed to one that takes a value). The Tag column has no text, so it does nothing. */
export async function applyValueAsFilter(tab: TabApi): Promise<void> {
  const s = tab.state;
  const focus = s.selection.focus;
  if (!focus) return;
  const column = displayColumns(s.columns)[focus.col];
  if (column === undefined || column === TAG) return;
  const hit = tab.cache.locate(focus.row);
  if (!hit) return;
  const kind = hit.page.kind(hit.i);
  if (kind !== 0) return; // a group row has no cell value
  const value = column === LINE ? String(hit.page.line(hit.i)) : hit.page.text(column, hit.i);
  if (value === undefined) return;
  const current = filterUi.opFor(tab.id, column);
  const op = opNeedsValue(current) ? current : "contains";
  filterUi.setOp(tab.id, column, op);
  await setAutoText(tab, column, op, value);
}

/** Remembers a filter the Filter Editor or the recent list applied (F-09). */
export async function recordRecent(tab: TabApi, node: FilterNode): Promise<void> {
  const api = filterServices.api;
  if (!api) return;
  try {
    filterUi.setMru(tab.id, pushMru(filterUi.tab(tab.id).mru, await api.print(node)));
  } catch {
    /* an unprintable node is not remembered */
  }
}

/** Copies the filter and the recent list into the layout, so the save at close keeps them. */
export async function syncLayout(tab: TabApi): Promise<void> {
  const api = filterServices.api;
  if (!api) return;
  try {
    const ui = filterUi.tab(tab.id);
    const node = ui.enabled ? tab.state.view.filter : ui.stash;
    const criteria = node ? await api.print(node) : null;
    await api.setFilterState(tab.state.fileId, {
      filter: criteria ? { criteria, enabled: ui.enabled } : null,
      recentFilters: [...ui.mru],
    });
  } catch {
    /* the tab closed, or the layout is not kept for this file type: nothing to save */
  }
}

/** A newly opened tab takes its layout's filter and recent list. A disabled layout filter shows in the
 * panel, switched off. */
export async function seedFromLayout(tab: TabApi): Promise<void> {
  filterUi.setAutoRow(tab.id, true); // a layout load turns the auto filter row on (G-23)
  const api = filterServices.api;
  if (!api) return;
  try {
    const s = await api.layoutFilterState(tab.state.fileId);
    filterUi.setMru(tab.id, s.recentFilters);
    if (!s.filter || s.filter.criteria.trim() === "") return;
    const parsed = await api.parse(s.filter.criteria);
    if (parsed.kind !== "ok") return;
    if (s.filter.enabled) {
      await run(tab, tab.dispatchView({ type: "filter.set", filter: parsed.node }));
    } else {
      filterUi.setEnabled(tab.id, false, parsed.node);
    }
  } catch {
    /* no layout for this tab: it starts unfiltered */
  }
}
