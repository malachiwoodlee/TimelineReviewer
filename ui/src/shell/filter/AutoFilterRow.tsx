// The auto filter row (F-01, F-02, F-04, F-05): one cell per column under the headers, aligned to the
// canvas columns. A text cell holds an operator button and a text box; typing filters the column
// after 1,250 ms (Enter filters at once), and a newer edit replaces the older one (the store drops a
// view that a newer one superseded). The Tag cell is a three-state checkbox: any, tagged, untagged.
// The strip is DOM drawn over the lower part of the grid's header, so it scrolls with the columns
// but never draws below the header.

import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { TAG } from "../../grid/columns";
import type { TabApi } from "../store";
import { autoCellOf, criteriaOf, cycleTagFilter, setAutoText } from "./actions";
import { AUTO_OPS, autoNode, columnConjunct, opNeedsValue, readTag, withColumnFilter, type AutoOp } from "./model";
import { filterUi } from "./state";

/** F-04: a text filter applies this long after the last keystroke (TLE's string editors buffer 1,250 ms). */
export const AUTO_FILTER_DELAY_MS = 1250;
export const FILTER_ROW_HEIGHT = 26;

export interface RowColumn { id: string; width: number }

export interface AutoFilterRowProps {
  tab: TabApi;
  /** The grid's columns in display order, the row-indicator column first. */
  columns: RowColumn[];
  /** Leading columns that do not scroll (the indicator column counts). */
  pinnedCount: number;
  /** The element whose scrollLeft moves the columns; null until the grid mounts. */
  scroller: () => HTMLElement | null;
  top: number;
  width: number;
  indicatorId: string;
}

const CELL_PAD = 2;

function OperatorMenu({ current, anchor, onPick, onClose }: { current: AutoOp; anchor: DOMRect; onPick: (op: AutoOp) => void; onClose: () => void }) {
  useEffect(() => {
    const close = () => onClose();
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", key);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", key);
    };
  }, [onClose]);
  return (
    <ul
      role="menu"
      data-testid="afr-op-menu"
      onPointerDown={(e) => e.stopPropagation()}
      style={{
        position: "fixed", left: anchor.left, top: anchor.bottom, margin: 0, padding: 4, listStyle: "none", zIndex: 20,
        background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6, boxShadow: "0 6px 20px rgba(0,0,0,.25)", minWidth: 170,
      }}
    >
      {AUTO_OPS.map((o) => (
        <li key={o.op} role="none">
          <button
            role="menuitemradio"
            aria-checked={o.op === current}
            data-testid={`afr-op-${o.op}`}
            onClick={() => { onPick(o.op); onClose(); }}
            style={{ all: "unset", display: "block", width: "100%", boxSizing: "border-box", padding: "3px 10px 3px 24px", cursor: "pointer", position: "relative" }}
          >
            {o.op === current ? <span aria-hidden style={{ position: "absolute", left: 8 }}>✓</span> : null}
            {o.label}
          </button>
        </li>
      ))}
    </ul>
  );
}

function TextCell({ tab, column, width }: { tab: TabApi; column: string; width: number }) {
  useSyncExternalStore(filterUi.subscribe, filterUi.get);
  const derived = autoCellOf(tab, column);
  const conj = JSON.stringify(columnConjunct(criteriaOf(tab), column));
  const [draft, setDraft] = useState<string | null>(null);
  const [menu, setMenu] = useState<DOMRect | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const committed = useRef<string>("");
  // A change nobody typed here (Clear filters, the popup, the editor) replaces what the cell shows.
  useEffect(() => {
    if (draft !== null && timer.current === null && conj !== committed.current) setDraft(null);
  }, [conj, draft]);
  useEffect(() => () => { if (timer.current) clearTimeout(timer.current); }, []);
  // The filter was replaced from outside (Clear filters, the editor): an edit still inside its delay is
  // dropped, never applied on top of the new filter, and the cell shows the new state.
  const epoch = filterUi.tab(tab.id).epoch;
  const seen = useRef(epoch);
  useEffect(() => {
    if (seen.current === epoch) return;
    seen.current = epoch;
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    setDraft(null);
  }, [epoch]);

  const op = derived.op;
  const shown = draft ?? derived.text;
  const commit = (o: AutoOp, text: string) => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    void setAutoText(tab, column, o, text);
    // What the filter will hold, so the effect above can tell this change from a foreign one.
    committed.current = JSON.stringify(columnConjunctAfter(tab, column, o, text));
  };
  const symbol = AUTO_OPS.find((x) => x.op === op)?.symbol ?? "ab";
  const label = AUTO_OPS.find((x) => x.op === op)?.label ?? "Contains";
  return (
    <div style={{ display: "flex", alignItems: "center", gap: 2, width, height: "100%", boxSizing: "border-box", padding: `0 ${CELL_PAD}px` }}>
      <button
        data-testid={`afr-op-btn-${column}`}
        title={label}
        aria-label={`${label} (change operator)`}
        onClick={(e) => setMenu(e.currentTarget.getBoundingClientRect())}
        style={{ flex: "none", width: 22, height: 20, padding: 0, font: "11px system-ui", border: "1px solid var(--border)", borderRadius: 3, background: "var(--chrome)", color: "var(--fg)", cursor: "pointer" }}
      >
        {symbol}
      </button>
      <input
        data-testid={`afr-input-${column}`}
        value={opNeedsValue(op) ? shown : ""}
        disabled={!opNeedsValue(op)}
        aria-label={`Filter ${column}`}
        spellCheck={false}
        onChange={(e) => {
          const v = e.target.value;
          setDraft(v);
          if (timer.current) clearTimeout(timer.current);
          timer.current = setTimeout(() => commit(op, v), AUTO_FILTER_DELAY_MS);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit(op, e.currentTarget.value);
          e.stopPropagation(); // the grid's keys are not for this box
        }}
        style={{ flex: 1, minWidth: 0, height: 20, boxSizing: "border-box", font: "inherit", border: "1px solid var(--border)", borderRadius: 3, background: "var(--bg)", color: "var(--fg)", padding: "0 4px" }}
      />
      {menu ? (
        <OperatorMenu
          current={op}
          anchor={menu}
          onClose={() => setMenu(null)}
          onPick={(o) => {
            filterUi.setOp(tab.id, column, o);
            if (!opNeedsValue(o)) commit(o, "");
            else if (shown !== "") commit(o, shown);
          }}
        />
      ) : null}
    </div>
  );
}

/** The conjunct the filter will hold after `setAutoText`, for the foreign-change check. */
function columnConjunctAfter(tab: TabApi, column: string, op: AutoOp, text: string) {
  const ty = tab.state.columns.types[column] ?? "text";
  const node = autoNode(op, column, ty, opNeedsValue(op) ? text : "");
  return columnConjunct(withColumnFilter(criteriaOf(tab), column, node), column);
}

function TagCell({ tab, width }: { tab: TabApi; width: number }) {
  useSyncExternalStore(filterUi.subscribe, filterUi.get);
  const state = readTag(criteriaOf(tab));
  const ref = useRef<HTMLInputElement | null>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = state === "any";
  }, [state]);
  const title = state === "any" ? "All rows" : state === "tagged" ? "Tagged rows" : "Untagged rows";
  return (
    <div style={{ display: "flex", alignItems: "center", justifyContent: "center", width, height: "100%" }}>
      <input
        ref={ref}
        type="checkbox"
        data-testid="afr-tag"
        data-state={state}
        title={title}
        aria-label={`Tag filter: ${title}`}
        checked={state === "tagged"}
        // The click cycles any, tagged, untagged; React's checked state is driven by the filter.
        onChange={() => void cycleTagFilter(tab)}
      />
    </div>
  );
}

export function AutoFilterRow({ tab, columns, pinnedCount, scroller, top, width, indicatorId }: AutoFilterRowProps) {
  const [scrollLeft, setScrollLeft] = useState(0);
  useEffect(() => {
    let el: HTMLElement | null = null;
    let frame = 0;
    let tries = 0;
    const onScroll = () => setScrollLeft(el?.scrollLeft ?? 0);
    const attach = () => {
      el = scroller();
      if (!el) {
        if (tries++ < 30) frame = requestAnimationFrame(attach);
        return;
      }
      onScroll();
      el.addEventListener("scroll", onScroll, { passive: true });
    };
    attach();
    return () => {
      cancelAnimationFrame(frame);
      el?.removeEventListener("scroll", onScroll);
    };
  }, [scroller, columns.length]);

  const xs = useMemo(() => {
    let x = 0;
    return columns.map((c) => {
      const at = x;
      x += c.width;
      return at;
    });
  }, [columns]);
  const pinnedW = columns.slice(0, pinnedCount).reduce((s, c) => s + c.width, 0);

  const cell = (c: RowColumn, left: number) => (
    <div key={c.id} role="gridcell" data-testid={`afr-cell-${c.id}`} style={{ position: "absolute", left, top: 0, width: c.width, height: "100%", borderRight: "1px solid var(--border)", boxSizing: "border-box" }}>
      {c.id === indicatorId ? null : c.id === TAG ? <TagCell tab={tab} width={c.width} /> : <TextCell tab={tab} column={c.id} width={c.width} />}
    </div>
  );
  return (
    <div
      data-testid="auto-filter-row"
      role="row"
      style={{ position: "absolute", left: 0, top, width, height: FILTER_ROW_HEIGHT, overflow: "hidden", background: "var(--bg)", borderBottom: "1px solid var(--border)", boxSizing: "border-box" }}
    >
      <div style={{ position: "absolute", left: pinnedW, right: 0, top: 0, bottom: 0, overflow: "hidden" }}>
        <div style={{ position: "absolute", left: 0, top: 0, bottom: 0, transform: `translateX(${-scrollLeft}px)` }}>
          {columns.map((c, i) => (i >= pinnedCount ? cell(c, xs[i]! - pinnedW) : null))}
        </div>
      </div>
      <div style={{ position: "absolute", left: 0, top: 0, bottom: 0, width: pinnedW, background: "var(--bg)", zIndex: 1 }}>
        {columns.map((c, i) => (i < pinnedCount ? cell(c, xs[i]!) : null))}
      </div>
    </div>
  );
}
