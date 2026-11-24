// The filter UI's own state, per tab: each column's auto-row operator, the disabled filter the panel's
// checkbox keeps, the recent filters (F-09), and which popup or editor is open. The applied filter
// itself lives in the view state; this holds only what the view state has no room for. A small store
// the React pieces read with useSyncExternalStore, so the grid, the panel, and the dialogs agree.

import type { Bounds } from "../../grid/adapter";
import { LINE } from "../../grid/columns";
import type { FilterNode } from "../../ipc/types";
import type { AutoOp } from "./model";

/** TLE keeps the last 20 filters (`MRUFilterListCount`). */
export const MRU_LIMIT = 20;

export interface TabFilterState {
  ops: Readonly<Record<string, AutoOp>>;
  /** False while the panel's checkbox has the filter switched off; `stash` then holds its criteria. */
  enabled: boolean;
  stash: FilterNode | null;
  /** Recent filters as criteria text, newest first. */
  mru: readonly string[];
  /** Bumped when the filter changes under the auto filter row (Clear filters, the editor, a Find result):
   * a cell's pending edit is dropped, not applied later. */
  epoch: number;
  /** Whether this tab shows the auto filter row. Every tab starts with it on, and a layout load turns it on (G-23). */
  autoRow: boolean;
}

export interface FilterUiSnapshot {
  popup: { tabId: string; column: string; anchor: Bounds } | null;
  editor: { tabId: string } | null;
  tabs: ReadonlyMap<string, TabFilterState>;
}

const FRESH: TabFilterState = { ops: {}, enabled: true, stash: null, mru: [], epoch: 0, autoRow: true };

type Listener = () => void;
const listeners = new Set<Listener>();
let snap: FilterUiSnapshot = { popup: null, editor: null, tabs: new Map() };

function set(next: Partial<FilterUiSnapshot>): void {
  snap = { ...snap, ...next };
  for (const l of [...listeners]) l();
}

function patchTab(tabId: string, f: (t: TabFilterState) => TabFilterState): void {
  const tabs = new Map(snap.tabs);
  tabs.set(tabId, f(tabs.get(tabId) ?? FRESH));
  set({ tabs });
}

export const filterUi = {
  get: (): FilterUiSnapshot => snap,
  subscribe(fn: Listener): () => void {
    listeners.add(fn);
    return () => listeners.delete(fn);
  },
  tab: (tabId: string): TabFilterState => snap.tabs.get(tabId) ?? FRESH,
  // TLE shows `=` for the Line column and Contains for the rest, so Line starts with Equals.
  opFor: (tabId: string, column: string): AutoOp => (snap.tabs.get(tabId) ?? FRESH).ops[column] ?? (column === LINE ? "equals" : "contains"),
  setOp: (tabId: string, column: string, op: AutoOp) => patchTab(tabId, (t) => ({ ...t, ops: { ...t.ops, [column]: op } })),
  setEnabled: (tabId: string, enabled: boolean, stash: FilterNode | null) => patchTab(tabId, (t) => ({ ...t, enabled, stash })),
  bumpEpoch: (tabId: string) => patchTab(tabId, (t) => ({ ...t, epoch: t.epoch + 1 })),
  setAutoRow: (tabId: string, autoRow: boolean) => patchTab(tabId, (t) => ({ ...t, autoRow })),
  setMru: (tabId: string, mru: readonly string[]) => patchTab(tabId, (t) => ({ ...t, mru: mru.slice(0, MRU_LIMIT) })),
  openPopup: (tabId: string, column: string, anchor: Bounds) => set({ popup: { tabId, column, anchor } }),
  closePopup: () => set({ popup: null }),
  openEditor: (tabId: string) => set({ editor: { tabId } }),
  closeEditor: () => set({ editor: null }),
  forget(tabId: string): void {
    const tabs = new Map(snap.tabs);
    tabs.delete(tabId);
    set({
      tabs,
      popup: snap.popup?.tabId === tabId ? null : snap.popup,
      editor: snap.editor?.tabId === tabId ? null : snap.editor,
    });
  },
  /** Tests start from nothing. */
  reset: () => set({ popup: null, editor: null, tabs: new Map() }),
};

/** `text` first in a recent-filter list, without a duplicate, cut to the limit. */
export function pushMru(list: readonly string[], text: string): string[] {
  return [text, ...list.filter((x) => x !== text)].slice(0, MRU_LIMIT);
}
