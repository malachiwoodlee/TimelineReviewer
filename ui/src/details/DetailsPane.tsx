// View ▸ Details pane (SPEC D-01, D-02, D-06): the focused row's fields and values, one per line, to
// the right of the grid. Field column 150 wide; Value column 300 wide, each value a read-only box that
// wraps and scrolls. Updates 75 ms after the selection, filter, sort, or data changes.

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import type { Backend } from "../backend/backend";
import { isAdditive } from "../platform";
import { isStaleGeneration } from "../backend/backend";
import type { TabApi, TabState } from "../shell/store";
import {
  FIELD_WIDTH, NO_SELECTION, UPDATE_DELAY_MS, VALUE_HEIGHT_MARGIN, VALUE_WIDTH, applyRowAsFilter, clickRow, copyText,
  fetchDetailsRow, paneWidth, registerPane, selectAllRows, type DetailsRow, type PaneSelection,
} from "./paneModel";

export interface DetailsPaneProps {
  tab: TabApi;
  state: TabState;
  backend: Backend;
}

const cell = { padding: "2px 4px", borderBottom: "1px solid var(--border)", borderRight: "1px solid var(--border)" } as const;

export function DetailsPane({ tab, state, backend }: DetailsPaneProps) {
  const root = useRef<HTMLElement | null>(null);
  const [width, setWidth] = useState(300);
  const [height, setHeight] = useState(400);
  const [rows, setRows] = useState<DetailsRow[]>([]);
  const [sel, setSel] = useState<PaneSelection>(NO_SELECTION);
  const [data, setData] = useState(0);

  // The pane is half the tab area wide, between 100 and 450 px.
  useLayoutEffect(() => {
    const el = root.current?.parentElement;
    if (!el) return;
    const measure = () => {
      setWidth(paneWidth(el.clientWidth));
      setHeight(root.current?.clientHeight ?? 400);
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Cache events (a page landed, a tag flipped) are data changes.
  useEffect(() => tab.listen((e) => { if (e === "page") setData((n) => n + 1); }), [tab]);

  const focus = state.selection.focus;
  const row = focus ? focus.row : null;
  const colsKey = state.columns.order.join("\u0001") + "|" + state.columns.hidden.join("\u0001") + "|" + state.columns.pinned.join("\u0001");
  // A throttle: the first change starts the timer, changes while it runs do not restart it, and it
  // reads whatever is current when it fires. So the pane follows a held arrow key every 75 ms.
  const latest = useRef({ backend, state, row });
  latest.current = { backend, state, row };
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const alive = useRef(true);
  const fetchSeq = useRef(0);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      if (timer.current !== null) clearTimeout(timer.current);
      timer.current = null;
    };
  }, []);
  useEffect(() => {
    if (timer.current !== null) return;
    timer.current = setTimeout(() => {
      timer.current = null;
      const cur = latest.current;
      const seq = ++fetchSeq.current;
      if (cur.row === null || cur.row >= cur.state.rowCount) {
        setRows([]);
        return;
      }
      fetchDetailsRow(cur.backend, cur.state, cur.row).then(
        (r) => { if (alive.current && seq === fetchSeq.current) setRows(r); },
        (e) => { if (alive.current && seq === fetchSeq.current && !isStaleGeneration(e)) setRows([]); },
      );
    }, UPDATE_DELAY_MS);
    // `state` itself changes on every selection move; the fields below are what the rows depend on.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [backend, row, state.fileId, state.generation, state.rowCount, colsKey, data]);

  // Rows the selection no longer covers drop out.
  useEffect(() => setSel(NO_SELECTION), [state.fileId, row]);

  const rowsRef = useRef(rows);
  rowsRef.current = rows;
  const selRef = useRef(sel);
  selRef.current = sel;
  const copy = useCallback(() => copyText(rowsRef.current, selRef.current), []);
  const apply = useCallback(async () => {
    const i = selRef.current.focus;
    const r = i === null ? undefined : rowsRef.current[i];
    if (r) await applyRowAsFilter(tab, r);
  }, [tab]);
  useEffect(() => {
    const el = root.current;
    if (!el) return;
    registerPane({ root: el, copy, apply });
    return () => registerPane(null);
  }, [copy, apply]);

  // Click selects a cell, ⇧ extends, ⌘ toggles, and ⌥ takes the whole row (Field and Value together).
  const pick = (i: number, cols: "field" | "value") => (e: { shiftKey: boolean; metaKey: boolean; ctrlKey: boolean; altKey: boolean }) => {
    setSel((s) => clickRow(s, i, e.altKey ? "both" : cols, { shift: e.shiftKey, meta: e.metaKey, ctrl: e.ctrlKey }));
    root.current?.focus();
  };
  // ⌘A (focus on the pane itself, not in a value box) selects every row.
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.target === root.current && isAdditive({ meta: e.metaKey, ctrl: e.ctrlKey }) && e.key.toLowerCase() === "a") {
      e.preventDefault();
      setSel(selectAllRows(rowsRef.current.length));
    }
  };

  return (
    <aside
      ref={root}
      data-testid="details-pane"
      data-tle-details=""
      tabIndex={-1}
      aria-label="Details"
      onKeyDown={onKeyDown}
      style={{ width, flex: "none", height: "100%", overflow: "auto", borderLeft: "1px solid var(--border)", outline: "none", boxSizing: "border-box" }}
    >
      <div style={{ display: "grid", gridTemplateColumns: `${FIELD_WIDTH}px ${VALUE_WIDTH}px`, width: FIELD_WIDTH + VALUE_WIDTH, fontFamily: "inherit" }}>
        <div style={{ ...cell, fontWeight: 600, background: "var(--chrome)", position: "sticky", top: 0 }}>Field</div>
        <div style={{ ...cell, fontWeight: 600, background: "var(--chrome)", position: "sticky", top: 0 }}>Value</div>
        {rows.map((r, i) => {
          const picked = sel.rows.has(i);
          const bg = (cols: "field" | "value") => (picked && (sel.cols === cols || sel.cols === "both") ? "color-mix(in srgb, var(--accent) 25%, transparent)" : undefined);
          return (
            <FieldRow
              key={r.column}
              row={r}
              fieldBg={bg("field")}
              valueBg={bg("value")}
              maxHeight={Math.max(24, height - VALUE_HEIGHT_MARGIN)}
              onField={pick(i, "field")}
              onValueDown={pick(i, "value")}
              onValueFocus={() => { setSel((s) => (s.rows.has(i) ? s : { rows: new Set(), cols: "value", focus: i })); }}
            />
          );
        })}
      </div>
    </aside>
  );
}

function FieldRow(p: {
  row: DetailsRow;
  fieldBg: string | undefined;
  valueBg: string | undefined;
  maxHeight: number;
  onField: (e: { shiftKey: boolean; metaKey: boolean; ctrlKey: boolean; altKey: boolean }) => void;
  onValueDown: (e: { shiftKey: boolean; metaKey: boolean; ctrlKey: boolean; altKey: boolean }) => void;
  onValueFocus: () => void;
}) {
  const box = useRef<HTMLTextAreaElement | null>(null);
  // The box is as tall as its text, up to the cap, and scrolls past it.
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, p.maxHeight)}px`;
  }, [p.row.value, p.maxHeight]);
  return (
    <>
      <div data-testid="details-field" onClick={p.onField} style={{ ...cell, background: p.fieldBg, userSelect: "none", cursor: "default", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
        {p.row.field}
      </div>
      <div style={{ ...cell, padding: 0, background: p.valueBg }}>
        <textarea
          ref={box}
          data-testid="details-value"
          readOnly
          spellCheck={false}
          rows={1}
          value={p.row.value}
          onFocus={p.onValueFocus}
          onMouseDown={(e) => {
            p.onValueDown(e);
            // A modified click selects cells, not text, so the box neither takes focus nor starts a text selection.
            if (e.shiftKey || isAdditive({ meta: e.metaKey, ctrl: e.ctrlKey }) || e.altKey) e.preventDefault();
          }}
          style={{ display: "block", width: "100%", boxSizing: "border-box", border: 0, outline: "none", resize: "none", background: "transparent", color: "inherit", font: "inherit", padding: "2px 4px", overflowY: "auto", whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}
        />
      </div>
    </>
  );
}
