// Status bar (G-22, G-21, G-11): Active file (path), Total lines, Visible lines,
// Open files, and the "Search options" flyout. Visible lines turns bold when it differs from Total.

import { useState, type ComponentType } from "react";
import { displayColumns, titleOf } from "../grid/columns";
import { SearchHelpButton } from "./find/SearchHelp";
import type { AppState, TabApi } from "./store";

const fmt = (n: number) => n.toLocaleString("en-US");

// ---- Search options flyout: Wave D adds Behavior, Condition, and Match criteria sections ----
export interface SearchOptionsSection { id: string; order: number; Component: ComponentType<{ tab: TabApi }> }
const sections: SearchOptionsSection[] = [];
export function registerSearchOptionsSection(s: SearchOptionsSection): () => void {
  const at = sections.findIndex((x) => x.id === s.id);
  if (at >= 0) sections.splice(at, 1);
  sections.push(s);
  sections.sort((a, b) => a.order - b.order);
  return () => {
    const i = sections.findIndex((x) => x.id === s.id);
    if (i >= 0) sections.splice(i, 1);
  };
}

/** X16: "First scrollable column" pins that column and every column to its left. */
export function PinSection({ tab }: { tab: TabApi }) {
  const cols = displayColumns(tab.state.columns);
  const pinned = tab.state.columns.pinned.filter((n) => cols.includes(n));
  const last = cols.filter((n) => pinned.includes(n)).at(-1) ?? "";
  return (
    <div>
      <label title={'Selecting a column from the list will "pin" that column and every column above it to the left side of the interface'}>
        First scrollable column{" "}
        <select data-testid="first-scrollable" value={last} onChange={(e) => tab.setFirstPinned(e.target.value || null)}>
          <option value="" />
          {cols.map((n) => <option key={n} value={n}>{titleOf(n)}</option>)}
        </select>
      </label>{" "}
      <button data-testid="unpin-all" title="Remove all columns from being pinned to left side" onClick={() => tab.setFirstPinned(null)}>
        Unpin all columns
      </button>
    </div>
  );
}
registerSearchOptionsSection({ id: "pin", order: 900, Component: PinSection });

export function StatusBar({ state, tab }: { state: AppState; tab?: TabApi | null }) {
  const t = state.tabs.find((x) => x.id === state.activeId);
  const [open, setOpen] = useState(false);
  const differs = !!t && t.rowCount !== t.totalRows;
  return (
    <footer
      data-testid="status-bar"
      style={{ display: "flex", gap: 16, padding: "2px 10px", borderTop: "1px solid var(--border)", background: "var(--chrome)", flex: "none", position: "relative" }}
    >
      <span
        data-testid="status-file"
        title={"Active file: The full path to the file loaded in the selected tab. Double click to copy the full path to the clipboard"}
        onDoubleClick={() => t && void navigator.clipboard?.writeText(t.path)}
      >
        {t?.path ?? ""}
      </span>
      <span data-testid="status-total">{t ? `Total lines ${fmt(t.totalRows)}` : "Total lines: NA"}</span>
      <span data-testid="status-visible" style={{ fontWeight: differs ? 700 : 400 }}>
        {t ? `Visible lines ${fmt(t.rowCount)}` : "Visible lines: NA"}
      </span>
      <span data-testid="status-files">Open files: {state.tabs.length}</span>
      <button data-testid="search-options" style={{ marginLeft: "auto" }} onClick={() => setOpen((o) => !o)}>Search options</button>
      {open && tab ? (
        <div role="dialog" aria-label="Search options" data-testid="search-options-flyout"
          style={{ position: "absolute", right: 8, bottom: "100%", padding: 10, background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6, boxShadow: "0 6px 20px rgba(0,0,0,.25)", minWidth: 320 }}>
          <div style={{ display: "flex", alignItems: "center" }}><strong>Search options</strong><SearchHelpButton /></div>
          {sections.map(({ id, Component }) => <Component key={id} tab={tab} />)}
        </div>
      ) : null}
    </footer>
  );
}
