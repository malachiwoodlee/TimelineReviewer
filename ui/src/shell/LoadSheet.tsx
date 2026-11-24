// The wait sheet (SPEC O-09): captioned "Working...", "Loading file <name>..." plus " (N more waiting)"
// while more files queue. It shows from the moment an open is requested, before ingest starts, and
// carries the engine's IngestProgress as a bar (indeterminate until the first event).

import type { LoadingState } from "./store";

/** The sheet's line: the file loading now, and how many wait behind it (thousands-separated). */
export function loadText(l: LoadingState): string {
  const more = l.waiting > 0 ? ` (${l.waiting.toLocaleString("en-US")} more waiting)` : "";
  return `Loading file ${l.name}...${more}`;
}

export function LoadSheet({ loading }: { loading: LoadingState }) {
  const pct = loading.bytesTotal > 0 ? Math.min(100, Math.round((loading.bytesDone / loading.bytesTotal) * 100)) : null;
  return (
    <div
      data-testid="wait-sheet-backdrop"
      style={{ position: "absolute", inset: 0, zIndex: 40, display: "flex", alignItems: "flex-start", justifyContent: "center", paddingTop: 80, cursor: "wait", background: "rgba(0,0,0,0.12)" }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Working..."
        data-testid="wait-sheet"
        style={{ minWidth: 320, maxWidth: 520, padding: 14, background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6, boxShadow: "0 6px 24px rgba(0,0,0,0.25)" }}
      >
        <div style={{ fontWeight: 600, marginBottom: 6 }}>Working...</div>
        <div data-testid="wait-sheet-text" style={{ overflowWrap: "anywhere", marginBottom: 8 }}>{loadText(loading)}</div>
        <progress
          data-testid="wait-sheet-progress"
          style={{ width: "100%" }}
          {...(pct === null ? {} : { value: pct, max: 100 })}
        />
      </div>
    </div>
  );
}
