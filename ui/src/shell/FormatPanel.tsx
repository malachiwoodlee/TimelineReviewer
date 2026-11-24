// Tools > Datetime format, Font, Font size: TLE shows a text box, a combo, and a spinner inline in
// its menu; here the three menu items open this one small panel. New tabs take the date format (Z-01);
// the grid takes the font and size at once (G-24).

import { useEffect, useState } from "react";
import type { FormatSettings, Native } from "../backend/tauri";
import { setGridFont } from "../grid/font";

export function FormatPanel({ native, onClose }: { native: Native; onClose: () => void }) {
  const [f, setF] = useState<FormatSettings | null>(null);
  useEffect(() => { void native.getFormat().then(setF).catch(() => {}); }, [native]);
  if (!f) return null;
  const commit = (next: FormatSettings) => {
    setF(next);
    void native.setFormat(next);
    setGridFont(next.fontName, Number.parseFloat(next.fontSize)); // G-24: the grid takes the font at once
  };
  const row = { display: "flex", gap: 8, alignItems: "center", margin: "6px 0" } as const;
  return (
    <section
      role="dialog" aria-label="Format" data-testid="format-panel"
      style={{ position: "absolute", top: 40, right: 24, padding: 10, minWidth: 300, background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6, boxShadow: "0 6px 20px rgba(0,0,0,.25)", zIndex: 20 }}
    >
      <label style={row}>Datetime format
        <input data-testid="fmt-datetime" value={f.dateTimeFormat} onChange={(e) => setF({ ...f, dateTimeFormat: e.target.value })} onBlur={() => commit(f)} />
      </label>
      <label style={row}>Font
        <input data-testid="fmt-font" value={f.fontName} onChange={(e) => setF({ ...f, fontName: e.target.value })} onBlur={() => commit(f)} />
      </label>
      <label style={row}>Font size
        <input data-testid="fmt-size" type="number" min={6} max={72} value={f.fontSize} onChange={(e) => commit({ ...f, fontSize: e.target.value })} />
      </label>
      <button onClick={onClose}>Close</button>
    </section>
  );
}
