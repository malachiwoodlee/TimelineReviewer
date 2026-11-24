// The super timeline Details window (SPEC D-04): the focused entry's fixed fields, with Show raw and
// Show formatted for the Long description, Always on top, and Previous and Next record. Esc sends the
// window behind the others; closing hides it (Rust).

import { useEffect, useState } from "react";
import { AUX_STYLE, selectedText, type AuxHost, type DetailsEntry } from "./auxHost";
import { SUPER_FIELDS, detailsTitle, formatExtra, formatLongDesc } from "./superDetails";

const box = {
  width: "100%", boxSizing: "border-box", background: "var(--bg)", color: "var(--fg)", border: "1px solid var(--border)",
  font: "inherit", padding: "2px 4px",
} as const;

export function DetailsWindow({ host, entry: initial }: { host: AuxHost; entry?: DetailsEntry | null }) {
  const [entry, setEntry] = useState<DetailsEntry | null>(initial ?? null);
  const [onTop, setOnTop] = useState(false);
  // The Long description box. A new entry always reads formatted; the two buttons keep their state
  // until one is pressed, as in TLE.
  const [long, setLong] = useState("");
  const [rawEnabled, setRawEnabled] = useState(true);

  useEffect(() => {
    if (initial !== undefined) return;
    void host.detailsState().then((s) => { setEntry(s.entry); setOnTop(s.onTop); }, () => {});
    return host.onDetailsUpdate(setEntry);
  }, [host, initial]);
  useEffect(() => host.onCopy(() => { const t = selectedText(); if (t) void host.writeClipboard(t); }), [host]);

  const v = entry?.values ?? {};
  useEffect(() => {
    setLong(formatLongDesc(v.LongDescription, v.Extra));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [entry]);
  useEffect(() => {
    document.title = entry ? detailsTitle(v) : "Details";
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [entry]);

  // The keys work wherever focus is (the window itself, not one box), act on key down, and repeat
  // while held.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") void host.back();
      else if (e.altKey && e.key === "ArrowUp") { e.preventDefault(); void host.nav(false); }
      else if (e.altKey && e.key === "ArrowDown") { e.preventDefault(); void host.nav(true); }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [host]);

  const field = (label: string, value: string) => (
    <label key={label} style={{ display: "grid", gridTemplateColumns: "110px 1fr", alignItems: "center", gap: 8, margin: "3px 0" }}>
      {label}
      <input readOnly data-testid={`details-${label}`} value={value} style={box} />
    </label>
  );
  const left = SUPER_FIELDS.filter((f) => ["Line #", "Timestamp", "Time zone", "macb", "Source name", "Source description", "Type", "User name", "Host name", "Short description"].includes(f.label));
  const right = SUPER_FIELDS.filter((f) => ["Version", "File name", "Inode", "Notes", "Format"].includes(f.label));

  return (
    <div style={{ height: "100%", display: "flex", flexDirection: "column", font: "10pt Tahoma, system-ui, sans-serif" }}>
      <style>{AUX_STYLE}</style>
      <header style={{ display: "flex", alignItems: "center", gap: 10, padding: "4px 8px", borderBottom: "1px solid var(--border)", background: "var(--chrome)" }}>
        <button data-testid="details-show-raw" disabled={!rawEnabled} onClick={() => { setLong(v.LongDescription ?? ""); setRawEnabled(false); }}>Show raw</button>
        <button data-testid="details-show-formatted" disabled={rawEnabled} onClick={() => { setLong(formatLongDesc(v.LongDescription, v.Extra)); setRawEnabled(true); }}>Show formatted</button>
        <label style={{ display: "flex", alignItems: "center", gap: 4 }}>
          <input
            type="checkbox"
            data-testid="details-on-top"
            checked={onTop}
            onChange={(e) => { setOnTop(e.target.checked); void host.setOnTop(e.target.checked); }}
          />
          Always on top
        </label>
        <button data-testid="details-previous" onClick={() => void host.nav(false)}>Previous record</button>
        <button data-testid="details-next" onClick={() => void host.nav(true)}>Next record</button>
      </header>
      <main style={{ flex: 1, minHeight: 0, display: "grid", gridTemplateColumns: "1fr 1fr", gap: 16, padding: 12, overflow: "auto" }}>
        <section style={{ display: "flex", flexDirection: "column", minHeight: 0 }}>
          {left.map((f) => field(f.label, v[f.column] ?? ""))}
          <label style={{ display: "flex", flexDirection: "column", gap: 3, flex: 1, minHeight: 120, marginTop: 6 }}>
            Long description
            <textarea readOnly data-testid="details-Long description" value={long} style={{ ...box, flex: 1, resize: "none", whiteSpace: "pre-wrap" }} />
          </label>
        </section>
        <section style={{ display: "flex", flexDirection: "column", minHeight: 0 }}>
          {right.map((f) => field(f.label, v[f.column] ?? ""))}
          <label style={{ display: "flex", flexDirection: "column", gap: 3, flex: 1, minHeight: 120, marginTop: 6 }}>
            Extra
            <textarea readOnly data-testid="details-Extra" value={formatExtra(v.Extra)} style={{ ...box, flex: 1, resize: "none", whiteSpace: "pre" }} />
          </label>
        </section>
      </main>
    </div>
  );
}
