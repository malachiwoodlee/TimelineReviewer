// The Find across files window (S-07, S-12): a Terms box, Find and Clear terms (both disabled until
// the box holds text), the results grid (File Name, Term, Hits) under the caption "Search results
// (double click to view)", and a status line. A wait overlay shows during a search and while a result
// opens. This is its own webview window; closing it hides it, so the terms and results stay.

import { useEffect, useMemo, useState } from "react";
import { selectedText } from "../../details/auxHost";
import { subscribeNativeMenu } from "../nativeMenu";
import type { FindResponse } from "../../backend/tauri";
import { FIND_COLUMNS, groupFindRows, statusLine, termsOf, visibleRows, type FindColumn, type FindFilters, type FindSort } from "./findResults";
import { FIND_DRAG_TYPE, FindGroupPanel } from "./FindGroupPanel";
import { NO_SELECT_STYLE, clearSelection } from "../noSelect";
import { GROUP_INDENT } from "../../grid/cells";

export interface FindApi {
  findAcrossFiles(terms: string[]): Promise<FindResponse>;
  openFindResult(fileId: number, term: string): Promise<void>;
  /** Where ⌘C puts the text selected in this window (the menu's Copy is routed here while it has focus). */
  writeClipboard?(text: string): Promise<void>;
}

const STYLE = `
:root{--bg:#fff;--chrome:#f3f3f5;--border:#d8d8dc;--menu-bg:#fff;--accent:#0a64ff;--fg:#1d1d1f;--sel:rgba(10,100,255,.14)}
@media (prefers-color-scheme:dark){:root{--bg:#1e1e20;--chrome:#2a2a2d;--border:#3a3a3e;--menu-bg:#2a2a2d;--accent:#4c8dff;--fg:#f2f2f4;--sel:rgba(76,141,255,.25)}}
html,body,#root{height:100%;margin:0}body{background:var(--bg);color:var(--fg);font:13px system-ui}
`;

const cell = { padding: "2px 8px", textAlign: "left", whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis", maxWidth: 360 } as const;

export function FindWindow({ api }: { api: FindApi }) {
  const [text, setText] = useState("");
  const [result, setResult] = useState<FindResponse | null>(null);
  const [caption, setCaption] = useState("");
  const [busy, setBusy] = useState<"search" | "open" | null>(null);
  const [filters, setFilters] = useState<FindFilters>({});
  const [sort, setSort] = useState<FindSort | null>(null);
  const [picked, setPicked] = useState<number | null>(null);

  // ⌘C is a menu item, not WebKit's: it arrives here as an event while this window has focus.
  useEffect(
    () => subscribeNativeMenu((id) => {
      const t = id === "edit.copy" ? selectedText() : "";
      if (t) void api.writeClipboard?.(t);
    }),
    [api],
  );

  const has = text.trim() !== "";
  const filtered = useMemo(() => visibleRows(result?.rows ?? [], filters, sort), [result, filters, sort]);
  // R-01 and R-03 in this grid: grouped columns leave the table; groups start closed.
  const [groups, setGroups] = useState<FindColumn[]>([]);
  const [openGroups, setOpenGroups] = useState<ReadonlySet<string>>(new Set());
  const grouped = useMemo(() => groupFindRows(filtered, groups, openGroups), [filtered, groups, openGroups]);
  const rows = grouped.rows;
  const shownColumns = FIND_COLUMNS.filter((c) => !groups.includes(c.id));
  const toggle = (key: string) => setOpenGroups((s) => { const n = new Set(s); if (!n.delete(key)) n.add(key); return n; });

  const find = async () => {
    if (busy || !has) return;
    setText((t) => t.trim()); // the box shows the trimmed text, as the original does
    setBusy("search");
    try {
      const r = await api.findAcrossFiles(termsOf(text));
      setResult(r);
      setCaption(statusLine(r));
      setPicked(null);
    } catch (e) {
      setCaption(`Search failed: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(null);
    }
  };

  const open = async (i: number) => {
    const r = rows[i];
    if (!r || busy) return;
    setBusy("open");
    try {
      await api.openFindResult(r.fileId, r.term);
    } catch (e) {
      setCaption(`Could not open ${r.fileName}: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(null);
    }
  };

  const sortBy = (column: FindColumn) =>
    setSort((s) => (s?.column === column ? (s.descending ? null : { column, descending: true }) : { column, descending: false }));

  return (
    <div
      data-testid="find-window"
      style={{ height: "100%", display: "flex", flexDirection: "column", position: "relative", cursor: busy ? "wait" : undefined }}
      // No WebKit menu (Reload, Inspect Element) outside the text fields, as in the main window.
      onContextMenu={(e) => {
        if (!(e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement)) e.preventDefault();
      }}
    >
      <style>{STYLE}</style>
      <div style={{ display: "flex", gap: 8, padding: 8, borderBottom: "1px solid var(--border)", background: "var(--chrome)", flex: "none" }}>
        <label style={{ flex: 1, display: "flex", flexDirection: "column", gap: 2 }}>
          Terms (one per line)
          <textarea
            data-testid="find-terms"
            value={text}
            rows={5}
            spellCheck={false}
            onChange={(e) => setText(e.target.value)}
            style={{ resize: "vertical", font: "inherit", background: "var(--bg)", color: "inherit", border: "1px solid var(--border)" }}
          />
        </label>
        <div style={{ display: "flex", flexDirection: "column", gap: 6, alignSelf: "flex-end" }}>
          <button data-testid="find-run" disabled={!has || busy !== null} onClick={() => void find()}>Find</button>
          <button data-testid="find-clear-terms" disabled={!has} onClick={() => setText("")}>Clear terms</button>
        </div>
      </div>
      <div data-testid="find-grid-caption" style={{ padding: "3px 8px", fontWeight: 600, background: "var(--chrome)", borderBottom: "1px solid var(--border)", flex: "none" }}>
        Search results (double click to view)
      </div>
      <FindGroupPanel groups={groups} onChange={setGroups} />
      <div style={{ flex: 1, minHeight: 0, overflow: "auto" }}>
        <table data-testid="find-results" style={{ borderCollapse: "collapse", width: "100%" }}>
          <thead>
            <tr>
              {shownColumns.map(({ id, title }) => (
                <th key={id} style={{ ...cell, position: "sticky", top: 0, background: "var(--chrome)", borderBottom: "1px solid var(--border)", cursor: "pointer", textAlign: id === "hits" ? "right" : "left", ...NO_SELECT_STYLE }}
                  data-testid={`find-col-${id}`} onClick={() => sortBy(id)}
                  draggable
                  onDragStart={(e) => {
                    // No preventDefault: that would cancel the native drag.
                    clearSelection();
                    e.dataTransfer.setData(FIND_DRAG_TYPE, id);
                    e.dataTransfer.effectAllowed = "move";
                  }}
                  onDragEnd={clearSelection}>
                  {title}{sort?.column === id ? (sort.descending ? " ▼" : " ▲") : ""}
                </th>
              ))}
            </tr>
            <tr>
              {shownColumns.map(({ id, title }) => (
                <th key={id} style={{ position: "sticky", top: 24, background: "var(--chrome)", padding: "0 4px 2px" }}>
                  <input
                    data-testid={`find-filter-${id}`}
                    aria-label={`Filter ${title}`}
                    value={filters[id] ?? ""}
                    onChange={(e) => setFilters((f) => ({ ...f, [id]: e.target.value }))}
                    style={{ width: "100%", boxSizing: "border-box", font: "inherit", background: "var(--bg)", color: "inherit", border: "1px solid var(--border)" }}
                  />
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {grouped.entries.map((entry) => {
              if (entry.kind === "group") {
                // R-03: "›" closed, "˅" open, one indent step per level.
                return (
                  <tr
                    key={entry.key}
                    data-testid="find-group-row"
                    onClick={() => toggle(entry.key)}
                    style={{ background: "var(--chrome)", cursor: "default" }}
                  >
                    <td colSpan={Math.max(1, shownColumns.length)} style={{ ...cell, maxWidth: "none", paddingLeft: 8 + entry.level * GROUP_INDENT }}>
                      <span aria-hidden style={{ display: "inline-block", width: GROUP_INDENT }}>{entry.expanded ? "˅" : "›"}</span>
                      {entry.label}
                    </td>
                  </tr>
                );
              }
              const { row: r, index: i, depth } = entry;
              return (
                <tr
                  key={`${r.fileId}:${r.term}`}
                  data-testid="find-result-row"
                  aria-selected={picked === i}
                  style={{ background: picked === i ? "var(--sel)" : undefined, cursor: "default" }}
                  onClick={() => setPicked(i)}
                  onDoubleClick={() => void open(i)}
                  title={r.fullFileName}
                >
                  {shownColumns.map(({ id }, n) => (
                    <td key={id} style={{ ...cell, ...(id === "hits" ? { textAlign: "right" } : {}), ...(n === 0 && depth > 0 ? { paddingLeft: 8 + depth * GROUP_INDENT } : {}) }}>
                      {id === "hits" ? r.hits.toLocaleString("en-US") : r[id]}
                    </td>
                  ))}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <footer data-testid="find-status" style={{ padding: "2px 8px", borderTop: "1px solid var(--border)", background: "var(--chrome)", flex: "none", minHeight: 18 }}>
        {caption}
      </footer>
      {busy ? (
        <div role="alert" data-testid="find-wait" style={{ position: "absolute", inset: 0, display: "flex", alignItems: "center", justifyContent: "center", background: "rgba(0,0,0,.18)", zIndex: 10 }}>
          <div style={{ padding: "14px 22px", background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6 }}>Please wait...</div>
        </div>
      ) : null}
    </div>
  );
}
