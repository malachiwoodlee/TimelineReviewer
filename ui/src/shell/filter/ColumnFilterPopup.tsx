// The Excel-style column filter popup (F-06), laid out as observed in TLE: two tabs, "Values" and
// "Text Filters"; a search box ("Enter text to search..." with a magnifier); "(All)", "(Blanks)", then the
// distinct values (case-sensitive, lowercase first, no counts, long ones ellipsized) in a vertically
// scrolling list; Clear Filter (disabled while the column has no filter) and Close, and a resize grip
// at the bottom right. Checkbox clicks filter at once. A timestamp column's values are a year, month,
// day tree, and its second tab is "Date Filters".

import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { Bounds } from "../../grid/adapter";
import type { ColumnType, Value } from "../../ipc/types";
import type { TabApi } from "../store";
import { autoCellOf, criteriaOf, setAutoText, setColumnFilter } from "./actions";
import { filterServices, type ColumnValues } from "./api";
import {
  ALL_VALUES, AUTO_OPS, collectLiterals, columnConjunct, dateTree, opNeedsValue, readSelection, selectionNode, valueKey,
  type AutoOp, type ValueSelection,
} from "./model";
import { AUTO_FILTER_DELAY_MS } from "./AutoFilterRow";
import { filterUi } from "./state";

/** Values the list asks for: more than this and the list says to search. */
export const POPUP_VALUE_LIMIT = 2000;
const SEARCH_DELAY_MS = 250;
const MIN_W = 240;
const MIN_H = 260;

const TEXT_OPS: AutoOp[] = ["contains", "doesNotContain", "beginsWith", "endsWith", "equals", "notEquals", "like", "notLike", "isBlank", "isNotBlank"];
const COMPARE_OPS: AutoOp[] = ["equals", "notEquals", "less", "lessOrEqual", "greater", "greaterOrEqual", "isBlank", "isNotBlank"];

const secondTab = (ty: ColumnType): string => (ty === "ticks" ? "Date Filters" : ty === "text" || ty === "bool" ? "Text Filters" : "Number Filters");

function tri(ref: HTMLInputElement | null, on: boolean) {
  if (ref) ref.indeterminate = on;
}

function Check({ checked, indeterminate, label, onChange, testid, title }: { checked: boolean; indeterminate?: boolean; label: string; onChange: () => void; testid: string; title?: string }) {
  return (
    <label title={title ?? label} style={{ display: "flex", alignItems: "center", gap: 6, padding: "1px 4px", whiteSpace: "nowrap", cursor: "pointer" }}>
      <input type="checkbox" data-testid={testid} checked={checked} ref={(r) => tri(r, !!indeterminate)} onChange={onChange} />
      <span style={{ overflow: "hidden", textOverflow: "ellipsis", minWidth: 0 }}>{label}</span>
    </label>
  );
}

function ValuesTab({ tab, column, ty }: { tab: TabApi; column: string; ty: ColumnType }) {
  useSyncExternalStore(filterUi.subscribe, filterUi.get);
  const [search, setSearch] = useState("");
  const [data, setData] = useState<ColumnValues | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Every value seen, so a selection keeps values the current search does not list.
  const known = useRef(new Map<string, Value>());
  const node = columnConjunct(criteriaOf(tab), column);
  for (const v of collectLiterals(node)) known.current.set(valueKey(v), v);
  const sel: ValueSelection = readSelection(node, column) ?? ALL_VALUES;

  useEffect(() => {
    const api = filterServices.api;
    if (!api) { setError("Values need the app's engine."); return; }
    let live = true;
    const t = setTimeout(() => {
      api.columnValues(tab.state.fileId, column, search === "" ? null : search, POPUP_VALUE_LIMIT).then(
        (d) => {
          if (!live) return;
          for (const i of d.items) known.current.set(valueKey(i.value), i.value);
          setData(d);
          setError(null);
        },
        (e) => { if (live) setError(e instanceof Error ? e.message : String(e)); },
      );
    }, search === "" ? 0 : SEARCH_DELAY_MS);
    return () => { live = false; clearTimeout(t); };
  }, [tab, column, search]);

  const apply = (next: ValueSelection) => void setColumnFilter(tab, column, selectionNode(column, ty, next, known.current));
  const isChecked = (k: string) => (sel.mode === "exclude" ? !sel.keys.includes(k) : sel.keys.includes(k));
  /** Sets every key in `keys` checked or not. */
  const setKeys = (keys: string[], on: boolean) => {
    const has = new Set(sel.keys);
    // Exclude mode lists what is unchecked; include mode lists what is checked.
    const add = sel.mode === "exclude" ? !on : on;
    for (const k of keys) (add ? has.add(k) : has.delete(k));
    apply({ ...sel, keys: [...has] });
  };
  const items = data?.items ?? [];
  const allChecked = sel.mode === "exclude" && sel.keys.length === 0 && !sel.blanks;
  const noneChecked = sel.mode === "include" && sel.keys.length === 0 && !sel.blanks;
  const blanksChecked = sel.mode === "exclude" ? !sel.blanks : sel.blanks;

  const rows = () => {
    if (ty === "ticks") {
      const tree = dateTree(items.flatMap((i) => (i.value.t === "ticks" ? [{ key: valueKey(i.value), ticks: BigInt(i.value.v) }] : [])));
      return tree.map((y) => {
        const yKeys = y.months.flatMap((m) => m.days.map((d) => d.key));
        return (
          <div key={y.year}>
            <Check testid={`pv-year-${y.year}`} label={String(y.year)} checked={yKeys.every(isChecked)} indeterminate={yKeys.some(isChecked) && !yKeys.every(isChecked)} onChange={() => setKeys(yKeys, !yKeys.every(isChecked))} />
            {y.months.map((m) => {
              const mKeys = m.days.map((d) => d.key);
              const mName = `${y.year}-${String(m.month).padStart(2, "0")}`;
              return (
                <div key={m.month} style={{ paddingLeft: 18 }}>
                  <Check testid={`pv-month-${mName}`} label={mName} checked={mKeys.every(isChecked)} indeterminate={mKeys.some(isChecked) && !mKeys.every(isChecked)} onChange={() => setKeys(mKeys, !mKeys.every(isChecked))} />
                  {m.days.map((d) => (
                    <div key={d.key} style={{ paddingLeft: 18 }}>
                      <Check testid={`pv-value-${d.day}`} label={d.day} checked={isChecked(d.key)} onChange={() => setKeys([d.key], !isChecked(d.key))} />
                    </div>
                  ))}
                </div>
              );
            })}
          </div>
        );
      });
    }
    return items.map((i) => {
      const k = valueKey(i.value);
      return <Check key={k} testid={`pv-value-${i.text}`} label={i.text} checked={isChecked(k)} onChange={() => setKeys([k], !isChecked(k))} />;
    });
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 6 }}>
      <div style={{ position: "relative" }}>
        <input
          data-testid="pv-search"
          value={search}
          placeholder="Enter text to search..."
          aria-label="Search values"
          spellCheck={false}
          onChange={(e) => setSearch(e.target.value)}
          onKeyDown={(e) => e.stopPropagation()}
          style={{ width: "100%", boxSizing: "border-box", padding: "3px 24px 3px 6px", font: "inherit", border: "1px solid var(--border)", borderRadius: 3, background: "var(--bg)", color: "var(--fg)" }}
        />
        <span aria-hidden style={{ position: "absolute", right: 7, top: 3, opacity: 0.6, pointerEvents: "none" }}>⌕</span>
      </div>
      <div data-testid="pv-list" style={{ flex: 1, minHeight: 0, overflowY: "auto", border: "1px solid var(--border)", borderRadius: 3, padding: 2 }}>
        <Check testid="pv-all" label="(All)" checked={allChecked} indeterminate={!allChecked && !noneChecked} onChange={() => apply(allChecked ? { mode: "include", keys: [], blanks: false } : ALL_VALUES)} />
        {data?.hasBlanks ? <Check testid="pv-blanks" label="(Blanks)" checked={blanksChecked} onChange={() => apply({ ...sel, blanks: !sel.blanks })} /> : null}
        {rows()}
        {data && data.total > items.length ? (
          <div data-testid="pv-more" style={{ padding: "4px 6px", opacity: 0.7 }}>
            Showing {items.length.toLocaleString("en-US")} of {data.total.toLocaleString("en-US")} values. Type to search.
          </div>
        ) : null}
        {error ? <div role="alert" style={{ padding: "4px 6px", color: "#c33" }}>{error}</div> : null}
      </div>
    </div>
  );
}

function FiltersTab({ tab, column, ty }: { tab: TabApi; column: string; ty: ColumnType }) {
  useSyncExternalStore(filterUi.subscribe, filterUi.get);
  const cell = autoCellOf(tab, column);
  const ops = ty === "text" || ty === "bool" ? TEXT_OPS : COMPARE_OPS;
  const [draft, setDraft] = useState<string | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => { if (timer.current) clearTimeout(timer.current); }, []);
  const op = ops.includes(cell.op) ? cell.op : ops[0]!;
  const go = (o: AutoOp, v: string) => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    filterUi.setOp(tab.id, column, o);
    void setAutoText(tab, column, o, v);
  };
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8, padding: "4px 2px" }}>
      <select
        data-testid="pf-op"
        aria-label="Condition"
        value={op}
        onChange={(e) => {
          const o = e.target.value as AutoOp;
          filterUi.setOp(tab.id, column, o);
          if (!opNeedsValue(o)) go(o, "");
          else if ((draft ?? cell.text) !== "") go(o, draft ?? cell.text);
        }}
      >
        {AUTO_OPS.filter((o) => ops.includes(o.op)).map((o) => <option key={o.op} value={o.op}>{o.label}</option>)}
      </select>
      <input
        data-testid="pf-value"
        aria-label="Value"
        value={opNeedsValue(op) ? draft ?? cell.text : ""}
        disabled={!opNeedsValue(op)}
        spellCheck={false}
        placeholder={ty === "ticks" ? "yyyy-MM-dd HH:mm:ss" : ""}
        onChange={(e) => {
          const v = e.target.value;
          setDraft(v);
          if (timer.current) clearTimeout(timer.current);
          timer.current = setTimeout(() => go(op, v), AUTO_FILTER_DELAY_MS);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") go(op, e.currentTarget.value);
          e.stopPropagation();
        }}
        style={{ font: "inherit", padding: "3px 6px", border: "1px solid var(--border)", borderRadius: 3, background: "var(--bg)", color: "var(--fg)" }}
      />
    </div>
  );
}

export interface ColumnFilterPopupProps { tab: TabApi; column: string; anchor: Bounds; onClose: () => void }

export function ColumnFilterPopup({ tab, column, anchor, onClose }: ColumnFilterPopupProps) {
  useSyncExternalStore(filterUi.subscribe, filterUi.get);
  const ty = tab.state.columns.types[column] ?? "text";
  const [which, setWhich] = useState<"values" | "filters">("values");
  const [size, setSize] = useState({ w: 280, h: 360 });
  const box = useRef<HTMLDivElement | null>(null);
  const hasFilter = columnConjunct(criteriaOf(tab), column) !== null;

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

  const vw = typeof window === "undefined" ? 1200 : window.innerWidth;
  const left = Math.max(4, Math.min(anchor.x + anchor.width - size.w, vw - size.w - 4));
  const top = anchor.y + anchor.height;

  const startResize = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const target = e.currentTarget;
    target.setPointerCapture?.(e.pointerId);
    const [x0, y0, w0, h0] = [e.clientX, e.clientY, size.w, size.h];
    const move = (m: PointerEvent) => setSize({ w: Math.max(MIN_W, w0 + m.clientX - x0), h: Math.max(MIN_H, h0 + m.clientY - y0) });
    const up = () => {
      target.removeEventListener("pointermove", move);
      target.removeEventListener("pointerup", up);
    };
    target.addEventListener("pointermove", move);
    target.addEventListener("pointerup", up);
  };

  const tabBtn = (id: "values" | "filters", label: string) => (
    <button
      role="tab"
      aria-selected={which === id}
      data-testid={`pf-tab-${id}`}
      onClick={() => setWhich(id)}
      style={{ all: "unset", padding: "4px 14px", cursor: "pointer", borderBottom: which === id ? "2px solid var(--accent)" : "2px solid transparent", fontWeight: which === id ? 600 : 400 }}
    >
      {label}
    </button>
  );
  return (
    <div
      ref={box}
      role="dialog"
      aria-label={`Filter ${column}`}
      data-testid="column-filter-popup"
      onPointerDown={(e) => e.stopPropagation()}
      style={{
        position: "fixed", left, top, width: size.w, height: size.h, zIndex: 25, display: "flex", flexDirection: "column", boxSizing: "border-box",
        padding: 8, gap: 6, background: "var(--menu-bg)", color: "var(--fg)", border: "1px solid var(--border)", borderRadius: 6, boxShadow: "0 6px 20px rgba(0,0,0,.25)",
      }}
    >
      <div role="tablist" style={{ display: "flex", borderBottom: "1px solid var(--border)" }}>
        {tabBtn("values", "Values")}
        {tabBtn("filters", secondTab(ty))}
      </div>
      {which === "values" ? <ValuesTab tab={tab} column={column} ty={ty} /> : <FiltersTab tab={tab} column={column} ty={ty} />}
      <div style={{ display: "flex", justifyContent: "flex-end", alignItems: "center", gap: 8, marginTop: "auto", paddingRight: 10 }}>
        <button data-testid="pf-clear" disabled={!hasFilter} onClick={() => void setColumnFilter(tab, column, null)}>Clear Filter</button>
        <button data-testid="pf-close" onClick={onClose}>Close</button>
      </div>
      <div
        data-testid="pf-grip"
        onPointerDown={startResize}
        aria-hidden
        style={{ position: "absolute", right: 1, bottom: 1, width: 12, height: 12, cursor: "nwse-resize", background: "linear-gradient(135deg, transparent 50%, var(--border) 50%, var(--border) 60%, transparent 60%, transparent 75%, var(--border) 75%, var(--border) 85%, transparent 85%)" }}
      />
    </div>
  );
}
