// Tab search state (S-01, S-02, S-06) kept per tab outside the store snapshot: the Search options
// (Behavior, Condition, Match criteria), the text in the find box, and the history of queries run in
// this session. The view state holds only the applied query; this holds what the controls show.

import { useSyncExternalStore } from "react";
import type { FindCondition, FindMode, FindParser, FindQuery } from "../../ipc/types";
import { registerViewReducer } from "../extensions";
import type { TabApi } from "../store";

export interface SearchOptions { mode: FindMode; condition: FindCondition; parser: FindParser }

/** S-02: Filter, Contains, Mixed until the layout says otherwise. */
export const DEFAULT_SEARCH_OPTIONS: SearchOptions = { mode: "filter", condition: "contains", parser: "mixed" };

/** S-01: typing searches after this pause. */
export const FIND_DELAY_MS = 1250;
/** S-06: queries the dropdown keeps per tab. */
export const HISTORY_MAX = 10;

export interface TabSearch {
  options: SearchOptions;
  /** The find box text, applied or not. */
  text: string;
  /** Most recent first, current session only. */
  history: readonly string[];
  /** True once the layout's options were read for this tab. */
  seeded: boolean;
  /** The Behavior the layout held; null when it had none (the default Filter shows). */
  layoutBehavior: FindMode | null;
}

const EMPTY: TabSearch = { options: DEFAULT_SEARCH_OPTIONS, text: "", history: [], seeded: false, layoutBehavior: null };

/** The query for `text` with `options`, or null when the text holds nothing to search for. */
export function queryOf(text: string, options: SearchOptions): FindQuery | null {
  return text.trim() === "" ? null : { text, ...options };
}

/** Most-recent-first list with `text` moved to the front, no repeats, at most `HISTORY_MAX` (S-06). */
export function pushHistory(history: readonly string[], text: string): string[] {
  const t = text.trim();
  if (t === "") return [...history];
  return [text, ...history.filter((h) => h !== text)].slice(0, HISTORY_MAX);
}

class SearchModel {
  private tabs = new Map<string, TabSearch>();
  private listeners = new Set<() => void>();
  /** The typing-pause timer of each tab. It lives here, not in the panel, so a panel remounted after
   * a tab round trip cancels or replaces the search its predecessor left pending. */
  private pending = new Map<string, ReturnType<typeof setTimeout>>();

  /** Runs `fn` after `ms` unless the tab searches, clears, or schedules again first. */
  schedule(id: string, fn: () => void, ms: number): void {
    this.cancelPending(id);
    this.pending.set(id, setTimeout(() => {
      this.pending.delete(id);
      fn();
    }, ms));
  }
  cancelPending(id: string): void {
    const t = this.pending.get(id);
    if (t !== undefined) clearTimeout(t);
    this.pending.delete(id);
  }

  get(id: string): TabSearch {
    return this.tabs.get(id) ?? EMPTY;
  }

  private put(id: string, f: (s: TabSearch) => TabSearch): void {
    this.tabs.set(id, f(this.get(id)));
    for (const l of this.listeners) l();
  }

  subscribe = (fn: () => void): (() => void) => {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  };

  setText(id: string, text: string): void {
    if (this.get(id).text !== text) this.put(id, (s) => ({ ...s, text }));
  }
  setOptions(id: string, patch: Partial<SearchOptions>): void {
    this.put(id, (s) => ({ ...s, options: { ...s.options, ...patch } }));
  }
  remember(id: string, text: string): void {
    this.put(id, (s) => ({ ...s, history: pushHistory(s.history, text) }));
  }
  /** Starts a tab's options from its layout once: the layout's condition and parser, and its
   * Behavior when it names one (an unset Behavior opens as Filter, S-02). A layout that cannot say
   * (`behavior` absent) leaves the mode alone. */
  seed(id: string, layout: (FindQuery & { behavior?: FindMode | null }) | null): void {
    if (this.get(id).seeded) return;
    const behavior = layout?.behavior ?? null;
    this.put(id, (s) => ({
      ...s,
      seeded: true,
      layoutBehavior: behavior,
      options: layout
        ? { mode: behavior ?? s.options.mode, condition: layout.condition, parser: layout.parser }
        : s.options,
    }));
  }
  /** Drops the state of tabs that are no longer open. */
  prune(open: readonly string[]): void {
    const keep = new Set(open);
    let dropped = false;
    for (const id of [...this.pending.keys()]) if (!keep.has(id)) this.cancelPending(id);
    for (const id of [...this.tabs.keys()]) if (!keep.has(id)) dropped = this.tabs.delete(id) || dropped;
    if (dropped) for (const l of this.listeners) l();
  }
}

export const searchModel = new SearchModel();

export function useTabSearch(id: string): TabSearch {
  return useSyncExternalStore(searchModel.subscribe, () => searchModel.get(id));
}

// ---- view reducers ---------------------------------------------------------------------------

/** `find.set`: the applied query (null clears it). */
registerViewReducer("find.set", (v, a) => ({ ...v, find: (a.query as FindQuery | null) ?? null }));
/** `find.openResult` (S-07): a Find result opens its tab with the column filters cleared and the
 * term in the find panel. */
registerViewReducer("find.openResult", (v, a) => ({ ...v, filter: null, find: (a.query as FindQuery | null) ?? null }));

/** `view.refresh`: rebuild the view as it is (the controller registers the same one). A column
 * shown or hidden under an applied search needs it, with or without a controller. */
registerViewReducer("view.refresh", (v) => ({ ...v }));

// ---- commands the panel, the options, and the window call -------------------------------------

/** Runs `text` in the tab with the tab's current options. */
export function applySearch(tab: TabApi, text: string, type: "find.set" | "find.openResult" = "find.set"): Promise<void> {
  searchModel.cancelPending(tab.id);
  searchModel.setText(tab.id, text);
  const query = queryOf(text, searchModel.get(tab.id).options);
  if (query) searchModel.remember(tab.id, text);
  return tab.dispatchView({ type, query });
}

export function clearSearch(tab: TabApi): Promise<void> {
  searchModel.cancelPending(tab.id);
  searchModel.setText(tab.id, "");
  return tab.dispatchView({ type: "find.set", query: null });
}

/** A change in the Search options: an applied search re-runs under the new options. */
export function setSearchOption(tab: TabApi, patch: Partial<SearchOptions>): Promise<void> {
  searchModel.setOptions(tab.id, patch);
  const applied = tab.state.view.find;
  if (!applied) return Promise.resolve();
  return tab.dispatchView({ type: "find.set", query: queryOf(applied.text, searchModel.get(tab.id).options) });
}
