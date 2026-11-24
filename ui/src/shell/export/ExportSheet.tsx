// The export wait sheet: the O-09 sheet's look with a row count. It blocks the window while an
// export runs past a moment (ExportRunner.SHEET_DELAY_MS). TLE's export has no Cancel, so none here.

import type { ExportProgress } from "./ExportRunner";

export function exportText(p: ExportProgress): string {
  const n = (v: number) => v.toLocaleString("en-US");
  return p.total > 0 ? `Exporting ${n(Math.min(p.rows, p.total))} of ${n(p.total)} rows...` : `Exporting ${n(p.rows)} rows...`;
}

export function ExportSheet({ progress }: { progress: ExportProgress }) {
  const pct = progress.total > 0 ? Math.min(100, Math.round((progress.rows / progress.total) * 100)) : null;
  return (
    <div
      data-testid="export-sheet-backdrop"
      style={{ position: "absolute", inset: 0, zIndex: 40, display: "flex", alignItems: "flex-start", justifyContent: "center", paddingTop: 80, cursor: "wait", background: "rgba(0,0,0,0.12)" }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Working..."
        data-testid="export-sheet"
        style={{ minWidth: 320, maxWidth: 520, padding: 14, background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6, boxShadow: "0 6px 24px rgba(0,0,0,0.25)" }}
      >
        <div style={{ fontWeight: 600, marginBottom: 6 }}>Working...</div>
        <div data-testid="export-sheet-text" style={{ marginBottom: 8 }}>{exportText(progress)}</div>
        <progress data-testid="export-sheet-progress" style={{ width: "100%" }} {...(pct === null ? {} : { value: pct, max: 100 })} />
      </div>
    </div>
  );
}
