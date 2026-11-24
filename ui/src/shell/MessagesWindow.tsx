// View ▸ Messages (A-12): the log text from Rust, refreshed every 250 ms. Opens by itself after a
// warning or an error; closing hides it.

import { useEffect, useRef } from "react";

export function MessagesWindow({ text, onClose }: { text: string; onClose: () => void }) {
  const box = useRef<HTMLPreElement | null>(null);
  useEffect(() => {
    const el = box.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [text]);
  return (
    <section
      role="dialog"
      aria-label="Messages"
      data-testid="messages-window"
      style={{
        position: "absolute", left: 24, right: 24, bottom: 36, height: "40%", display: "flex", flexDirection: "column",
        background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6, boxShadow: "0 6px 20px rgba(0,0,0,.25)", zIndex: 20,
      }}
    >
      <header style={{ display: "flex", padding: "4px 8px", borderBottom: "1px solid var(--border)" }}>
        <strong>Messages</strong>
        <button style={{ marginLeft: "auto" }} onClick={onClose} aria-label="Close Messages">×</button>
      </header>
      <pre ref={box} data-testid="messages-text" style={{ margin: 0, padding: 8, overflow: "auto", flex: 1, userSelect: "text" }}>
        {text}
      </pre>
    </section>
  );
}
