// Column Chooser (G-07): hidden columns come back from this pane.

import { hiddenColumns, titleOf } from "../grid/columns";
import type { TabApi } from "./store";

export function ColumnChooser({ tab }: { tab: TabApi }) {
  const hidden = hiddenColumns(tab.state.columns);
  if (hidden.length === 0) return <p style={{ padding: 10, opacity: 0.7 }}>No hidden columns.</p>;
  return (
    <ul data-testid="column-chooser-list" style={{ listStyle: "none", margin: 0, padding: 8 }}>
      {hidden.map((n) => (
        <li key={n}>
          <label>
            <input type="checkbox" checked={false} onChange={() => tab.showColumn(n)} data-testid={`chooser-${n}`} /> {titleOf(n)}
          </label>
        </li>
      ))}
    </ul>
  );
}
