// View ▸ Plugins: "Plugins loaded: N", a list of each plugin's description, and the chosen plugin's
// name, author, internal GUID, and description.

import { useEffect, useState } from "react";
import { Modal } from "../format/HighlightRuleDialog";
import { helpServices, type HelpServices, type PluginRow } from "./api";

export function PluginsDialog({ onClose, services = helpServices }: { onClose: () => void; services?: HelpServices }) {
  const [rows, setRows] = useState<PluginRow[]>([]);
  const [sel, setSel] = useState(0);
  useEffect(() => {
    let gone = false;
    void services.plugins().then((r) => { if (!gone) setRows(r); }, () => {});
    return () => { gone = true; };
  }, [services]);
  const p = rows[sel];
  const field = (label: string, id: string, value: string) => (
    <label style={{ display: "flex", flexDirection: "column", gap: 2 }}>
      {label}
      <input data-testid={`plugin-${id}`} readOnly value={value} />
    </label>
  );
  return (
    <Modal title="Plugins" testId="plugins" onCancel={onClose} onSubmit={onClose} width={720}>
      <div data-testid="plugins-header">Plugins loaded: {rows.length}</div>
      <div style={{ display: "flex", gap: 8, height: 340 }}>
        <ul data-testid="plugins-list" style={{ listStyle: "none", margin: 0, padding: 0, flex: 1, overflowY: "auto", border: "1px solid var(--border)" }}>
          {rows.map((r, i) => (
            <li key={r.guid + i}>
              <button
                type="button" data-testid={`plugin-row-${i}`} aria-pressed={sel === i} onClick={() => setSel(i)}
                style={{ display: "block", width: "100%", textAlign: "left", border: 0, padding: "3px 6px", font: "inherit", background: sel === i ? "var(--accent)" : "transparent", color: sel === i ? "#fff" : "inherit" }}
              >
                {r.description}
              </button>
            </li>
          ))}
        </ul>
        <div style={{ width: 260, display: "flex", flexDirection: "column", gap: 6 }}>
          {field("Plugin name", "name", p?.name ?? "")}
          {field("Author", "author", p?.author ?? "")}
          {field("Internal GUID", "guid", p?.guid ?? "")}
          <label style={{ display: "flex", flexDirection: "column", gap: 2, flex: 1 }}>
            Description
            <textarea data-testid="plugin-description" readOnly value={p?.description ?? ""} style={{ flex: 1, resize: "none" }} />
          </label>
        </div>
      </div>
      <div style={{ display: "flex", justifyContent: "flex-end" }}>
        <button type="submit" data-testid="plugins-ok">OK</button>
      </div>
    </Modal>
  );
}
