// The filter UI's native services: the criteria parser and printer, completion, the popup's value
// lists, and the layout's filter state (src-tauri/src/filter_cmds.rs). The UI never parses the
// criteria language itself.

import { invoke } from "@tauri-apps/api/core";
import { IpcRejection } from "../../backend/backend";
import { decodeIpcError } from "../../ipc/decode";
import type { ColumnType, FilterNode, LayoutFilter, Value } from "../../ipc/types";

export type Parsed = { kind: "ok"; node: FilterNode } | { kind: "error"; message: string; pos: number };

export interface Completion { label: string; kind: "column" | "function" | "keyword"; insert: string }
export interface Completions { from: number; to: number; items: Completion[] }

export interface ValueItem { value: Value; text: string }
export interface ColumnValues {
  ty: ColumnType;
  items: ValueItem[];
  /** Distinct values matching the search, before the cap. */
  total: number;
  hasBlanks: boolean;
}

/** What the layout keeps of the filter UI (F-08, F-09). */
export interface FilterState { filter: LayoutFilter | null; recentFilters: string[] }

export interface FilterApi {
  /** Criteria text to a node, or the parser's message and offset. */
  parse(text: string): Promise<Parsed>;
  print(node: FilterNode): Promise<string>;
  complete(fileId: number, text: string, caret: number, force: boolean): Promise<Completions>;
  columnValues(fileId: number, column: string, search: string | null, limit: number): Promise<ColumnValues>;
  setFilterState(fileId: number, state: FilterState): Promise<void>;
  /** The layout's filter and recent filters, for a newly opened tab. */
  layoutFilterState(fileId: number): Promise<FilterState>;
}

async function call<T>(cmd: string, args: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    let error;
    try {
      error = decodeIpcError(e);
    } catch {
      error = { kind: "failed" as const, message: String(e) };
    }
    throw new IpcRejection(error);
  }
}

export const tauriFilterApi: FilterApi = {
  parse: (text) => call("criteria_parse", { text }),
  print: (node) => call("criteria_print", { node }),
  complete: (fileId, text, caret, force) => call("criteria_complete", { fileId, text, caret, force }),
  columnValues: (fileId, column, search, limit) => call("column_values", { fileId, column, search, limit }),
  setFilterState: (fileId, s) =>
    call("set_filter_state", { fileId, state: { filter: s.filter, recentFilters: s.recentFilters } }),
  async layoutFilterState(fileId) {
    const l = await call<{ filter: LayoutFilter | null; recentFilters: string[] }>("get_layout", { fileId });
    return { filter: l.filter, recentFilters: l.recentFilters };
  },
};

/** Where the UI finds the services: the app sets this once (null outside Tauri, so the filter UI
 * still builds the criteria the auto filter row and the Tag checkbox need). */
export const filterServices: { api: FilterApi | null } = { api: null };
