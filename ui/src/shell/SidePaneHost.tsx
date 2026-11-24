// Side-pane host: panes register an id, a title, and a component; the host shows the open ones
// beside the grid. Wave D registers the details pane, the filter editor, and so on from its own files.

import type { ComponentType } from "react";
import type { TabApi } from "./store";

export interface SidePane {
  id: string;
  title: string;
  order: number;
  Component: ComponentType<{ tab: TabApi }>;
}

const panes: SidePane[] = [];

export function registerSidePane(p: SidePane): () => void {
  const at = panes.findIndex((x) => x.id === p.id);
  if (at >= 0) panes.splice(at, 1);
  panes.push(p);
  panes.sort((a, b) => a.order - b.order);
  return () => {
    const i = panes.findIndex((x) => x.id === p.id);
    if (i >= 0) panes.splice(i, 1);
  };
}

export const registeredPanes = (): SidePane[] => [...panes];

export function SidePaneHost({ tab, open, onClose }: { tab: TabApi; open: string[]; onClose: (id: string) => void }) {
  const shown = panes.filter((p) => open.includes(p.id));
  if (shown.length === 0) return null;
  return (
    <aside data-testid="side-pane-host" style={{ width: 260, borderLeft: "1px solid var(--border)", overflow: "auto", flex: "none" }}>
      {shown.map(({ id, title, Component }) => (
        <section key={id} data-testid={`pane-${id}`} aria-label={title}>
          <header style={{ display: "flex", justifyContent: "space-between", padding: "6px 10px", fontWeight: 600, borderBottom: "1px solid var(--border)" }}>
            {title}
            <button aria-label={`Close ${title}`} onClick={() => onClose(id)}>×</button>
          </header>
          <Component tab={tab} />
        </section>
      ))}
    </aside>
  );
}
