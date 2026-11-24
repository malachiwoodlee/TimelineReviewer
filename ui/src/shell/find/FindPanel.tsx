// The tab's find panel (S-01): always visible above the grid, with the text box ("×" clears, "▾" lists
// the session's earlier queries) and the Find button. Typing searches after a 1,250 ms pause; Return
// and the Find button search at once. In Search mode the panel adds previous and next buttons, and F3
// and Shift+F3 step through the matching rows (S-03).

import { useEffect, useState } from "react";
import { isStaleGeneration, type Backend } from "../../backend/backend";
import type { Cell } from "../../grid/selection";
import { keyTable } from "../../platform";
import type { TabApi, TabState } from "../store";
import { FIND_DELAY_MS, applySearch, clearSearch, searchModel, useTabSearch } from "./searchModel";

/** Selects the next (or previous) matching row of a Search-mode view. Returns the cell to scroll to,
 * or null when the view is not a Search-mode view, nothing matches, or the view changed meanwhile. */
export async function stepMatch(backend: Backend, tab: TabApi, backward: boolean): Promise<Cell | null> {
  const t = tab.state;
  if (!backend.nextMatch || t.view.find?.mode !== "highlight") return null;
  try {
    const row = await backend.nextMatch({
      fileId: t.fileId, generation: t.generation, fromRow: t.selection.focus?.row ?? null, backward,
    });
    if (row === null || tab.state.generation !== t.generation) return null;
    return tab.selectRow(row);
  } catch (e) {
    if (isStaleGeneration(e)) return null;
    throw e;
  }
}

export interface FindPanelProps {
  tab: TabApi;
  state: TabState;
  backend: Backend;
  scrollTo(cell: Cell): void;
}

export function FindPanel({ tab, state, backend, scrollTo }: FindPanelProps) {
  const search = useTabSearch(tab.id);
  const [menu, setMenu] = useState(false);
  const searchMode = state.view.find?.mode === "highlight";

  // S-02: the options start from the tab's layout.
  useEffect(() => {
    if (search.seeded) return;
    const read = backend.layoutFind?.(state.fileId) ?? Promise.resolve(null);
    read.then((q) => searchModel.seed(tab.id, q), () => searchModel.seed(tab.id, null));
  }, [backend, state.fileId, tab.id, search.seeded]);

  const cancel = () => searchModel.cancelPending(tab.id);
  // The pending search belongs to the tab's search model: leaving the tab within the delay does not
  // drop it, and the panel shown when the user returns can still cancel or replace it. A tab closed
  // meanwhile has nothing to search.
  const run = (text: string) => {
    cancel();
    setMenu(false);
    try {
      void applySearch(tab, text).catch(() => {});
    } catch { /* the tab is gone */ }
  };
  const type = (text: string) => {
    searchModel.setText(tab.id, text);
    searchModel.schedule(tab.id, () => run(text), FIND_DELAY_MS);
  };
  const step = async (backward: boolean) => {
    const cell = await stepMatch(backend, tab, backward);
    if (cell) scrollTo(cell);
  };

  // S-03: F3 and Shift+F3, wherever the focus is.
  useEffect(() => {
    if (!searchMode) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "F3" || e.metaKey || e.ctrlKey || e.altKey) return;
      e.preventDefault();
      void step(e.shiftKey);
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }); // eslint-disable-line react-hooks/exhaustive-deps

  const button = { padding: "1px 8px" } as const;
  return (
    <div
      data-testid="find-panel"
      role="search"
      style={{ display: "flex", alignItems: "center", gap: 6, padding: "3px 8px", borderBottom: "1px solid var(--border)", background: "var(--chrome)", flex: "none", position: "relative" }}
    >
      <div style={{ display: "flex", alignItems: "center", flex: "0 1 420px", minWidth: 160, border: "1px solid var(--border)", background: "var(--bg)", borderRadius: 3 }}>
        <input
          data-testid="find-input"
          aria-label="Find"
          value={search.text}
          spellCheck={false}
          autoCapitalize="off"
          autoCorrect="off"
          onChange={(e) => type(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") run(search.text);
            else if (e.key === "Escape") setMenu(false);
          }}
          style={{ flex: 1, minWidth: 0, border: "none", outline: "none", background: "transparent", color: "inherit", padding: "2px 6px", font: "inherit" }}
        />
        {search.text !== "" ? (
          <button
            data-testid="find-clear"
            aria-label="Clear find"
            title="Clear"
            onClick={() => { cancel(); void clearSearch(tab); }}
            style={{ border: "none", background: "transparent", color: "inherit", cursor: "pointer", padding: "0 4px" }}
          >
            ×
          </button>
        ) : null}
        <button
          data-testid="find-history-toggle"
          aria-label="Recent searches"
          aria-expanded={menu}
          title="Recent searches"
          onClick={() => setMenu((o) => !o)}
          style={{ border: "none", background: "transparent", color: "inherit", cursor: "pointer", padding: "0 4px" }}
        >
          ▾
        </button>
      </div>
      <button data-testid="find-button" style={button} onClick={() => run(search.text)}>Find</button>
      {searchMode ? (
        <>
          <button data-testid="find-prev" style={button} title={`Previous match (${keyTable().prevMatch})`} aria-label="Previous match" onClick={() => void step(true)}>◀</button>
          <button data-testid="find-next" style={button} title="Next match (F3)" aria-label="Next match" onClick={() => void step(false)}>▶</button>
        </>
      ) : null}
      {menu ? (
        <ul
          data-testid="find-history"
          role="listbox"
          aria-label="Recent searches"
          style={{ position: "absolute", top: "100%", left: 8, margin: 0, padding: 2, listStyle: "none", minWidth: 240, maxWidth: 480, background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 4, boxShadow: "0 6px 20px rgba(0,0,0,.25)", zIndex: 25 }}
        >
          {search.history.length === 0 ? <li style={{ padding: "2px 8px", opacity: 0.6 }}>No recent searches</li> : null}
          {search.history.map((h) => (
            <li
              key={h}
              role="option"
              aria-selected={false}
              data-testid="find-history-item"
              onClick={() => { searchModel.setText(tab.id, h); run(h); }}
              style={{ padding: "2px 8px", cursor: "pointer", whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis" }}
            >
              {h}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}
