// Tools ▸ Go to line # (G-16). TLE shows an input box titled "Go to line #" that asks "Enter line
// number" with an empty field (matches TLE). Anything that is not an integer
// does nothing, and so does a line the view does not show (X10): the dialog just closes.

import { useEffect, useRef, useState, type FormEvent } from "react";

export const GOTO_TITLE = "Go to line #";
export const GOTO_PROMPT = "Enter line number";

/** The line number typed, or null when the text is not an integer. */
export function parseLineInput(text: string): number | null {
  const t = text.trim();
  return /^[+-]?\d+$/.test(t) ? Number(t) : null;
}

export function GoToLineDialog({ onSubmit, onCancel }: { onSubmit: (line: number | null) => void; onCancel: () => void }) {
  const [text, setText] = useState("");
  const input = useRef<HTMLInputElement | null>(null);
  const form = useRef<HTMLFormElement | null>(null);
  useEffect(() => {
    input.current?.focus();
    // A modal keeps keyboard focus inside itself. Focus that lands on the grid (or anywhere outside)
    // while the dialog is open returns to the box, so ⌘X ⌘C ⌘V ⌘A reach the text, not the grid
    // .
    const back = (e: FocusEvent) => {
      if (e.target instanceof Node && !form.current?.contains(e.target)) input.current?.focus();
    };
    document.addEventListener("focusin", back);
    return () => document.removeEventListener("focusin", back);
  }, []);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    onSubmit(parseLineInput(text));
  };
  return (
    <div
      style={{ position: "fixed", inset: 0, display: "flex", alignItems: "center", justifyContent: "center", background: "rgba(0,0,0,0.25)", zIndex: 50 }}
      onKeyDown={(e) => {
        if (e.key === "Escape") onCancel();
      }}
    >
      <form
        ref={form}
        role="dialog"
        aria-modal="true"
        aria-label={GOTO_TITLE}
        data-testid="goto-dialog"
        onSubmit={submit}
        style={{ background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6, padding: 16, minWidth: 280, display: "flex", flexDirection: "column", gap: 8 }}
      >
        <strong>{GOTO_TITLE}</strong>
        <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          {GOTO_PROMPT}
          <input ref={input} data-testid="goto-input" value={text} onChange={(e) => setText(e.target.value)} />
        </label>
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <button type="submit" data-testid="goto-ok">OK</button>
          <button type="button" data-testid="goto-cancel" onClick={onCancel}>Cancel</button>
        </div>
      </form>
    </div>
  );
}
