// Where a rule dialog reads and writes rules: a tab's layout (the engine restyles and the grid
// redraws on save) or the Global format rules window's draft (nothing is written until its Save).

import { LINE, TAG } from "../../grid/columns";
import type { ColumnType, FormatRule } from "../../ipc/types";
import type { TabApi } from "../store";
import { formatServices, loadStyles } from "./actions";
import { GLOBAL_TAB } from "./state";

export interface RuleTarget {
  rules(): Promise<FormatRule[]>;
  save(rules: FormatRule[]): Promise<void>;
  /** The type of a column as the grid shows it. */
  typeOf(column: string): ColumnType;
  /** Real columns a rule can name (not Tag or Line). */
  columns(): string[];
}

/** A rule names Tag and Line by field name; the grid's fixed columns carry the `__` ids. */
export const ruleColumn = (column: string): string => (column === TAG ? "Tag" : column === LINE ? "Line" : column);
/** Tag and Line are not columns of the file: a rule on either colors the entire row. */
export const isFixedColumn = (column: string): boolean => column === TAG || column === LINE;
const FIXED_TYPES: Record<string, ColumnType> = { [TAG]: "bool", [LINE]: "uInt64" };

export function tabTarget(tab: TabApi): RuleTarget {
  const types = () => tab.state.columns.types;
  return {
    rules: () => {
      const n = formatServices.native;
      if (!n) throw new Error("format rules are not available");
      return n.formatRules(tab.state.fileId);
    },
    async save(rules) {
      const n = formatServices.native;
      if (!n) throw new Error("format rules are not available");
      await n.setFormatRules(tab.state.fileId, rules);
      await loadStyles(tab.state.fileId);
      await tab.dispatchView({ type: "view.refresh" });
    },
    typeOf: (c) => FIXED_TYPES[c] ?? types()[c] ?? "text",
    columns: () => Object.keys(types()).filter((c) => !c.startsWith("__")),
  };
}

// ---- the Global format rules window's draft ----

type Listener = () => void;
const listeners = new Set<Listener>();
let draft: FormatRule[] = [];
let draftTypes: Record<string, ColumnType> = {};

/** The window's rules, being edited. */
export const globalDraft = {
  get: (): readonly FormatRule[] => draft,
  subscribe(fn: Listener): () => void {
    listeners.add(fn);
    return () => listeners.delete(fn);
  },
  set(rules: FormatRule[], types?: Record<string, ColumnType>): void {
    draft = rules;
    if (types) draftTypes = types;
    for (const l of [...listeners]) l();
  },
  types: (): Readonly<Record<string, ColumnType>> => draftTypes,
};

export const globalTarget: RuleTarget = {
  rules: async () => [...draft],
  save: async (rules) => globalDraft.set(rules),
  typeOf: (c) => FIXED_TYPES[c] ?? draftTypes[c] ?? "text",
  columns: () => Object.keys(draftTypes).filter((c) => !c.startsWith("__")),
};

export const targetFor = (tabId: string, tab: () => TabApi): RuleTarget => (tabId === GLOBAL_TAB ? globalTarget : tabTarget(tab()));
