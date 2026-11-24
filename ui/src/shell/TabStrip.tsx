import type { AppStore, AppState } from "./store";
import { NO_SELECT_STYLE } from "./noSelect";

export function TabStrip({ store, state }: { store: AppStore; state: AppState }) {
  return (
    <div
      role="tablist"
      data-testid="tab-strip"
      data-multiline={state.multilineTabs}
      style={{
        display: "flex", flexWrap: state.multilineTabs ? "wrap" : "nowrap", overflowX: state.multilineTabs ? "visible" : "auto",
        borderBottom: "1px solid var(--border)", background: "var(--chrome)", flex: "none", ...NO_SELECT_STYLE,
      }}
    >
      {state.tabs.map((t) => (
        <div
          key={t.id}
          role="tab"
          aria-selected={t.id === state.activeId}
          data-testid={`tab-${t.id}`}
          onClick={() => store.activate(t.id)}
          style={{
            padding: "4px 10px", cursor: "default", whiteSpace: "nowrap", display: "flex", gap: 8,
            background: t.id === state.activeId ? "var(--bg)" : "transparent",
            borderBottom: t.id === state.activeId ? "2px solid var(--accent)" : "2px solid transparent",
          }}
        >
          <span>{t.title}</span>
          <button aria-label={`Close ${t.title}`} onClick={(e) => { e.stopPropagation(); void store.closeTab(t.id); }}>×</button>
        </div>
      ))}
      <label style={{ marginLeft: "auto", padding: "4px 10px", whiteSpace: "nowrap" }}>
        <input type="checkbox" checked={state.multilineTabs} onChange={(e) => store.setMultilineTabs(e.target.checked)} data-testid="multiline-tabs" /> Multiline tabs
      </label>
    </div>
  );
}
