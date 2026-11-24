// Tabs ▸ Open files (N)...: a lookup list of the full paths, sorted alphabetically; choosing one
// activates its tab (B-10).

import { useEffect, useState } from "react";
import type { AppStore, AppState } from "./store";
import { openFilesList } from "./controller";

interface Props {
  store: AppStore;
  state: AppState;
  /** Rust's culture compare (`sort_paths`); without it the list falls back to ordinal order. */
  sortPaths?: (paths: string[]) => Promise<string[]>;
  onClose: () => void;
}

export function OpenFilesList({ store, state, sortPaths, onClose }: Props) {
  const key = state.tabs.map((t) => t.path).join("\n");
  const [order, setOrder] = useState<string[] | null>(null);
  useEffect(() => {
    let live = true;
    setOrder(null);
    void sortPaths?.(state.tabs.map((t) => t.path)).then((o) => { if (live) setOrder(o); }).catch(() => {});
    return () => { live = false; };
  }, [key]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <div
      role="listbox"
      aria-label="Open files"
      data-testid="open-files-list"
      style={{ position: "absolute", top: 32, right: 24, minWidth: 360, maxHeight: "50%", overflow: "auto", background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6, boxShadow: "0 6px 20px rgba(0,0,0,.25)", zIndex: 20 }}
    >
      {openFilesList(state.tabs, order).map((t) => (
        <div
          key={t.id}
          role="option"
          aria-selected={t.id === state.activeId}
          data-testid={`open-file-${t.id}`}
          onClick={() => { store.activate(t.id); onClose(); }}
          style={{ padding: "4px 10px", cursor: "default", fontWeight: t.id === state.activeId ? 700 : 400 }}
        >
          {t.path}
        </div>
      ))}
    </div>
  );
}
