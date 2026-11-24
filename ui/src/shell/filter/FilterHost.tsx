// The filter panel (F-08, F-09) and the host that mounts the column popup and the Filter Editor for
// the active tab. The panel sits above the status bar: the enable checkbox, the filter as readable
// text (a fragment the engine cannot run in red), the recent-filters list, Edit Filter, and Clear.

import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { AppState, AppStore, TabApi } from "../store";
import { applyCriteria, criteriaOf, recordRecent, seedFromLayout, setFilterEnabled } from "./actions";
import { filterServices } from "./api";
import { ColumnFilterPopup } from "./ColumnFilterPopup";
import { FilterEditor } from "./FilterEditor";
import { filterUi } from "./state";
import { hasUnsupported } from "./model";
import { visualText } from "./visual";

function RecentList({ tab, onClose }: { tab: TabApi; onClose: () => void }) {
  const mru = filterUi.tab(tab.id).mru;
  useEffect(() => {
    const close = () => onClose();
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", key);
    };
  }, [onClose]);
  const choose = async (text: string) => {
    const api = filterServices.api;
    if (!api) return;
    const r = await api.parse(text);
    if (r.kind !== "ok") return;
    await applyCriteria(tab, r.node);
    await recordRecent(tab, r.node);
  };
  return (
    <ul
      role="menu"
      data-testid="fp-mru-list"
      onPointerDown={(e) => e.stopPropagation()}
      style={{ position: "absolute", right: 80, bottom: "100%", margin: 0, padding: 4, listStyle: "none", maxWidth: "70vw", maxHeight: 280, overflowY: "auto", background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6, boxShadow: "0 6px 20px rgba(0,0,0,.25)", zIndex: 20 }}
    >
      {mru.map((text, i) => (
        <li key={text} role="none">
          <button
            role="menuitem"
            data-testid={`fp-mru-${i}`}
            title={text}
            onClick={() => { onClose(); void choose(text); }}
            style={{ all: "unset", display: "block", width: "100%", boxSizing: "border-box", padding: "3px 10px", cursor: "pointer", whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis" }}
          >
            {text}
          </button>
        </li>
      ))}
    </ul>
  );
}

export function FilterPanel({ tab }: { tab: TabApi }) {
  useSyncExternalStore(filterUi.subscribe, filterUi.get);
  const [recent, setRecent] = useState(false);
  const ui = filterUi.tab(tab.id);
  const node = criteriaOf(tab);
  if (!node) return null;
  const bad = hasUnsupported(node);
  const text = visualText(node);
  return (
    <div
      data-testid="filter-panel"
      style={{ display: "flex", alignItems: "center", gap: 8, padding: "3px 10px", borderTop: "1px solid var(--border)", background: "var(--chrome)", flex: "none", position: "relative" }}
    >
      <input type="checkbox" data-testid="fp-enabled" aria-label="Filter enabled" checked={ui.enabled} onChange={(e) => void setFilterEnabled(tab, e.target.checked)} />
      <span
        data-testid="fp-text"
        data-unsupported={bad}
        title={text}
        style={{ flex: 1, minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", opacity: ui.enabled ? 1 : 0.55, color: bad ? "#c33" : undefined }}
      >
        {text}
      </span>
      <button data-testid="fp-mru" aria-label="Recent filters" disabled={ui.mru.length === 0} onClick={() => setRecent((o) => !o)}>▾</button>
      <button data-testid="fp-edit" onClick={() => filterUi.openEditor(tab.id)}>Edit Filter</button>
      <button data-testid="fp-clear" aria-label="Clear filter" onClick={() => void applyCriteria(tab, null)}>×</button>
      {recent ? <RecentList tab={tab} onClose={() => setRecent(false)} /> : null}
    </div>
  );
}

/** The panel for the active tab, its popup, and its Filter Editor; also takes each new tab's layout filter. */
export function FilterHost({ store, state }: { store: AppStore; state: AppState }) {
  const ui = useSyncExternalStore(filterUi.subscribe, filterUi.get);
  const seen = useRef(new Set<string>());
  useEffect(() => {
    const ids = new Set(state.tabs.map((t) => t.id));
    for (const id of ids) {
      if (!seen.current.has(id)) {
        seen.current.add(id);
        void seedFromLayout(store.tab(id));
      }
    }
    for (const id of [...seen.current]) {
      if (!ids.has(id)) {
        seen.current.delete(id);
        filterUi.forget(id);
      }
    }
  }, [store, state.tabs]);
  const tab = state.tabs.find((t) => t.id === state.activeId);
  // One TabApi per tab: the popup's effects key on it, so a new object per render would refetch forever.
  const api = useMemo(() => (tab ? store.tab(tab.id) : null), [store, tab?.id]); // eslint-disable-line react-hooks/exhaustive-deps
  if (!tab || !api) return null;
  return (
    <>
      <FilterPanel tab={api} />
      {ui.popup?.tabId === tab.id ? <ColumnFilterPopup key={ui.popup.column} tab={api} column={ui.popup.column} anchor={ui.popup.anchor} onClose={filterUi.closePopup} /> : null}
      {ui.editor?.tabId === tab.id ? <FilterEditor tab={api} onClose={filterUi.closeEditor} /> : null}
    </>
  );
}
