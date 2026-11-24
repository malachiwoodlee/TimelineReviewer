// The Cell contents window (SPEC D-05, G-26): the cell's display text in a read-only text box in the grid font, and
// a bottom bar with Format, the Replace choices, and a font size spinner.

import { useEffect, useState } from "react";
import { GRID_FONT_FAMILY } from "../grid/font";
import { REPLACE_CHOICES, formatContent, presetFor, type ReplaceChoice } from "./cellFormat";
import { AUX_STYLE, selectedText, type AuxHost, type CellPayload } from "./auxHost";

/** The saved font, then the grid's own fallbacks. A name with anything but letters, digits, spaces,
 * and hyphens is not used. */
export const fontFamilyFor = (name: string): string =>
  /^[\w\s-]+$/.test(name) ? `"${name}", ${GRID_FONT_FAMILY}` : GRID_FONT_FAMILY;

/** A size the spinner accepts: a whole number above zero. */
export const parseSize = (s: string): number | null => {
  const n = Number.parseInt(s, 10);
  return Number.isFinite(n) && n > 0 ? n : null;
};

export function CellViewer({ host, payload }: { host: AuxHost; payload?: CellPayload | null }) {
  const [p, setP] = useState<CellPayload | null | undefined>(payload);
  useEffect(() => {
    if (payload === undefined) void host.cellPayload().then(setP, () => setP(null));
  }, [host, payload]);
  if (!p) return null;
  return <Viewer host={host} p={p} />;
}

function Viewer({ host, p }: { host: AuxHost; p: CellPayload }) {
  const [text, setText] = useState(p.text);
  const [choice, setChoice] = useState<ReplaceChoice>(() => presetFor(p.text));
  const [size, setSize] = useState(() => parseSize(p.fontSize) ?? 12);
  const [sizeText, setSizeText] = useState(String(size));

  useEffect(() => {
    document.title = "Cell contents";
  }, []);
  // ⌘C is a menu command, so the page does not see the key: the menu click copies the selection.
  useEffect(
    () => host.onCopy(() => { const t = selectedText(); if (t) void host.writeClipboard(t); }),
    [host],
  );

  return (
    <div style={{ height: "100%", display: "flex", flexDirection: "column" }}>
      <style>{AUX_STYLE}</style>
      <textarea
        data-testid="cell-text"
        readOnly
        autoFocus
        spellCheck={false}
        value={text}
        style={{
          flex: 1, minHeight: 0, resize: "none", border: 0, outline: "none", padding: 6, background: "var(--bg)", color: "var(--fg)",
          fontFamily: fontFamilyFor(p.fontName), fontSize: `${size}pt`, overflowY: "scroll", whiteSpace: "pre-wrap", overflowWrap: "anywhere",
        }}
      />
      <footer
        style={{ display: "flex", alignItems: "center", gap: 12, padding: "4px 8px", borderTop: "1px solid var(--border)", background: "var(--chrome)" }}
      >
        <button data-testid="cell-format" onClick={() => setText((t) => formatContent(p.text, t, choice))} style={{ display: "flex", alignItems: "center", gap: 4 }}>
          <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
            <path d="M1 3h12M1 7h8M1 11h12" stroke="currentColor" strokeWidth="1.5" fill="none" />
          </svg>
          Format
        </button>
        <span aria-hidden="true" style={{ alignSelf: "stretch", borderLeft: "1px solid var(--border)" }} />
        <span id="cell-replace-label">Replace:</span>
        <div role="radiogroup" aria-labelledby="cell-replace-label" style={{ display: "flex", gap: 10 }}>
          {REPLACE_CHOICES.map((c) => (
            <label key={c.id} style={{ display: "flex", alignItems: "center", gap: 3 }}>
              <input type="radio" name="replace" data-testid={`cell-replace-${c.id}`} checked={choice === c.id} onChange={() => setChoice(c.id)} />
              {c.label}
            </label>
          ))}
        </div>
        <label style={{ display: "flex", alignItems: "center", gap: 6, marginLeft: "auto" }}>
          Font size
          <input
            data-testid="cell-font-size"
            type="number"
            min={1}
            value={sizeText}
            style={{ width: 56 }}
            onChange={(e) => {
              setSizeText(e.target.value);
              const n = parseSize(e.target.value);
              if (n !== null) setSize(n);
            }}
          />
        </label>
      </footer>
    </div>
  );
}
