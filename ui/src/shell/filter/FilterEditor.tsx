// The Filter Editor (F-07): a modal sheet with a Visual tab (a tree of And, Or, Not And, and Not Or
// groups holding column, operator, value rows) and a Text tab (the criteria language, with syntax
// colors, parse errors, and completion from the engine). OK applies and closes; Apply keeps the
// sheet open; Cancel closes. Applied filters go to the recent list (F-09).

import { useEffect, useMemo, useRef, useState } from "react";
import { LINE, dataColumns, hiddenColumns } from "../../grid/columns";
import { GRID_FONT_FAMILY } from "../../grid/font";
import type { ColumnType, FilterNode } from "../../ipc/types";
import type { TabApi } from "../store";
import { applyCriteria, criteriaOf, recordRecent } from "./actions";
import { filterServices, type Completion, type Completions } from "./api";
import {
  ED_OPS, add, edArity, emptyGroup, fromFilter, newCond, remove, toFilter, update,
  type EdCond, type EdGroup, type EdNode, type EdOp, type Path,
} from "./editorModel";
import { columnId, criteriaName, parseLiteral } from "./model";
import { visualText } from "./visual";

// ---- syntax colors ------------------------------------------------------------------------------

export type TokenClass = "column" | "string" | "number" | "date" | "keyword" | "function" | "plain";
export interface Token { text: string; cls: TokenClass }

const TOKEN =
  /(\[(?:\\.|[^\]\\])*\]?)|('(?:''|[^'])*'?)|(#[^#]*#?)|(\b\d+(?:\.\d+)?\b)|(\b(?:and|or|not|in|between|like|is|null|true|false)\b)|(\b[A-Za-z_]\w*(?=\s*\())/gi;

/** Splits criteria text into colored pieces; the pieces joined are the text. */
export function tokenize(src: string): Token[] {
  const out: Token[] = [];
  let at = 0;
  for (const m of src.matchAll(TOKEN)) {
    const i = m.index ?? 0;
    if (i > at) out.push({ text: src.slice(at, i), cls: "plain" });
    const cls: TokenClass = m[1] ? "column" : m[2] ? "string" : m[3] ? "date" : m[4] ? "number" : m[5] ? "keyword" : "function";
    out.push({ text: m[0], cls });
    at = i + m[0].length;
  }
  if (at < src.length) out.push({ text: src.slice(at), cls: "plain" });
  return out;
}

const COLORS: Record<TokenClass, string> = {
  column: "#1a6fd1", string: "#c0392b", number: "#8e44ad", date: "#8e44ad", keyword: "#16803c", function: "#b9770e", plain: "inherit",
};

// ---- the text tab -------------------------------------------------------------------------------

const MONO = `13px ${GRID_FONT_FAMILY}`;

function TextView({ tab, text, setText, error }: { tab: TabApi; text: string; setText: (t: string) => void; error: { message: string; pos: number } | null }) {
  const area = useRef<HTMLTextAreaElement | null>(null);
  const pre = useRef<HTMLPreElement | null>(null);
  const [comp, setComp] = useState<Completions | null>(null);
  const [pick, setPick] = useState(0);
  const seq = useRef(0);

  const ask = (value: string, caret: number, force: boolean) => {
    const api = filterServices.api;
    if (!api) return;
    const mine = ++seq.current;
    api.complete(tab.state.fileId, value, caret, force).then(
      (c) => {
        if (mine !== seq.current) return;
        setComp(c.items.length ? c : null);
        setPick(0);
      },
      () => { if (mine === seq.current) setComp(null); },
    );
  };
  const accept = (item: Completion) => {
    if (!comp) return;
    const next = text.slice(0, comp.from) + item.insert + text.slice(comp.to);
    setText(next);
    setComp(null);
    const caret = comp.from + item.insert.length;
    requestAnimationFrame(() => {
      area.current?.focus();
      area.current?.setSelectionRange(caret, caret);
    });
  };
  const tokens = useMemo(() => tokenize(text), [text]);
  const shared: React.CSSProperties = { font: MONO, lineHeight: "18px", padding: 6, margin: 0, whiteSpace: "pre-wrap", wordBreak: "break-word", boxSizing: "border-box", border: "1px solid var(--border)", borderRadius: 3 };
  return (
    <div style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0, gap: 4 }}>
      <div style={{ position: "relative", flex: 1, minHeight: 120 }}>
        <pre ref={pre} aria-hidden data-testid="fe-highlight" style={{ ...shared, position: "absolute", inset: 0, overflow: "auto", pointerEvents: "none", color: "var(--fg)" }}>
          {tokens.map((t, i) => <span key={i} style={{ color: COLORS[t.cls] }}>{t.text}</span>)}
          {"\n"}
        </pre>
        <textarea
          ref={area}
          data-testid="fe-text"
          aria-label="Criteria"
          value={text}
          spellCheck={false}
          onChange={(e) => {
            setText(e.target.value);
            ask(e.target.value, e.target.selectionStart, false);
          }}
          onScroll={(e) => { if (pre.current) { pre.current.scrollTop = e.currentTarget.scrollTop; pre.current.scrollLeft = e.currentTarget.scrollLeft; } }}
          onKeyDown={(e) => {
            e.stopPropagation(); // not the grid's keys
            if (e.key === " " && e.ctrlKey) {
              e.preventDefault();
              ask(text, e.currentTarget.selectionStart, true);
              return;
            }
            if (!comp) return;
            if (e.key === "ArrowDown") { e.preventDefault(); setPick((p) => Math.min(p + 1, comp.items.length - 1)); }
            else if (e.key === "ArrowUp") { e.preventDefault(); setPick((p) => Math.max(p - 1, 0)); }
            else if (e.key === "Enter" || e.key === "Tab") { e.preventDefault(); accept(comp.items[pick]!); }
            else if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); setComp(null); }
          }}
          style={{ ...shared, position: "absolute", inset: 0, width: "100%", height: "100%", resize: "none", background: "transparent", color: "transparent", caretColor: "var(--fg)" }}
        />
        {comp ? (
          <ul role="listbox" data-testid="fe-completions" style={{ position: "absolute", left: 8, bottom: 8, maxHeight: 160, overflowY: "auto", margin: 0, padding: 2, listStyle: "none", background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 4, boxShadow: "0 4px 10px rgba(0,0,0,.25)", zIndex: 3, minWidth: 200 }}>
            {comp.items.map((it, i) => (
              <li
                key={`${it.kind}:${it.label}`}
                role="option"
                aria-selected={i === pick}
                data-testid={`fe-completion-${it.label}`}
                onMouseDown={(e) => { e.preventDefault(); accept(it); }}
                style={{ padding: "1px 8px", cursor: "pointer", background: i === pick ? "var(--accent)" : "transparent", color: i === pick ? "#fff" : "var(--fg)", font: MONO }}
              >
                <span style={{ opacity: 0.6, marginRight: 6 }}>{it.kind === "column" ? "▤" : it.kind === "function" ? "ƒ" : "◆"}</span>
                {it.label}
              </li>
            ))}
          </ul>
        ) : null}
      </div>
      {error ? (
        <div role="alert" data-testid="fe-error" style={{ color: "#c33", fontSize: 12 }}>
          {error.message} (at character {error.pos + 1})
        </div>
      ) : null}
    </div>
  );
}

// ---- the visual tab -----------------------------------------------------------------------------

interface VisualProps {
  root: EdGroup;
  set: (g: EdGroup) => void;
  columns: string[];
  typeOf: (column: string) => ColumnType;
}

function CondRow({ c, path, p }: { c: EdCond; path: Path; p: VisualProps }) {
  const id = path.join("-");
  const arity = edArity(c.op);
  const setCond = (patch: Partial<EdCond>) => p.set(update(p.root, path, (n) => ({ ...(n as EdCond), ...patch })));
  const ty = p.typeOf(columnId(c.column));
  const typed = ty !== "text" && c.op !== "contains" && c.op !== "doesNotContain" && c.op !== "beginsWith" && c.op !== "endsWith" && c.op !== "like" && c.op !== "notLike";
  const bad = (v: string) => typed && v !== "" && arity !== 0 && arity !== "list" && parseLiteral(v, columnId(c.column) === LINE ? "uInt64" : ty) === null;
  const input = (k: number) => (
    <input
      key={k}
      data-testid={`fe-val-${id}${k ? `-${k}` : ""}`}
      aria-label={k ? "Upper value" : "Value"}
      aria-invalid={bad(c.values[k] ?? "")}
      value={c.values[k] ?? ""}
      spellCheck={false}
      onChange={(e) => {
        const vals = [...c.values];
        while (vals.length <= k) vals.push("");
        vals[k] = e.target.value;
        setCond({ values: vals });
      }}
      onKeyDown={(e) => e.stopPropagation()}
      style={{ flex: 1, minWidth: 80, border: bad(c.values[k] ?? "") ? "1px solid #c33" : "1px solid var(--border)", borderRadius: 3, background: "var(--bg)", color: "var(--fg)", padding: "2px 4px" }}
    />
  );
  return (
    <div role="group" aria-label="Condition" data-testid={`fe-cond-${id}`} style={{ display: "flex", gap: 6, alignItems: "center", margin: "3px 0" }}>
      <select data-testid={`fe-col-${id}`} aria-label="Column" value={c.column} onChange={(e) => setCond({ column: e.target.value })}>
        {!p.columns.includes(c.column) ? <option value={c.column}>{c.column}</option> : null}
        {p.columns.map((n) => <option key={n} value={n}>{n}</option>)}
      </select>
      <select
        data-testid={`fe-op-${id}`}
        aria-label="Operator"
        value={c.op}
        onChange={(e) => {
          const op = e.target.value as EdOp;
          const a = edArity(op);
          setCond({ op, values: a === 0 ? [] : a === 2 ? [c.values[0] ?? "", c.values[1] ?? ""] : [c.values[0] ?? ""] });
        }}
      >
        {ED_OPS.map((o) => <option key={o.op} value={o.op}>{o.label}</option>)}
      </select>
      {arity === 0 ? <span style={{ flex: 1 }} /> : arity === 2 ? <>{input(0)}<span>and</span>{input(1)}</> : input(0)}
      {arity === "list" ? <span style={{ opacity: 0.6, fontSize: 11 }}>comma separated</span> : null}
      <button data-testid={`fe-remove-${id}`} aria-label="Remove condition" onClick={() => p.set(remove(p.root, path))}>×</button>
    </div>
  );
}

function GroupView({ g, path, p }: { g: EdGroup; path: Path; p: VisualProps }) {
  const id = path.join("-") || "root";
  const setG = (patch: Partial<EdGroup>) => p.set(update(p.root, path, (n) => ({ ...(n as EdGroup), ...patch })));
  const first = p.columns.find((c) => c !== "Tag" && c !== "Line") ?? p.columns[0] ?? "Line";
  return (
    <div data-testid={`fe-group-${id}`} style={{ border: "1px solid var(--border)", borderRadius: 4, padding: 6, margin: path.length ? "4px 0 4px 14px" : 0 }}>
      <div style={{ display: "flex", gap: 8, alignItems: "center", marginBottom: 4 }}>
        <select
          data-testid={`fe-join-${id}`}
          aria-label="Group operator"
          value={`${g.not ? "not" : ""}${g.join}`}
          onChange={(e) => {
            const v = e.target.value;
            setG({ not: v.startsWith("not"), join: v.endsWith("or") ? "or" : "and" });
          }}
        >
          <option value="and">And</option>
          <option value="or">Or</option>
          <option value="notand">Not And</option>
          <option value="notor">Not Or</option>
        </select>
        <button data-testid={`fe-add-cond-${id}`} onClick={() => p.set(add(p.root, path, newCond(first)))}>Add condition</button>
        <button data-testid={`fe-add-group-${id}`} onClick={() => p.set(add(p.root, path, emptyGroup()))}>Add group</button>
        {path.length ? <button data-testid={`fe-remove-${id}`} aria-label="Remove group" onClick={() => p.set(remove(p.root, path))}>×</button> : null}
      </div>
      {g.items.length === 0 ? <div style={{ opacity: 0.6, padding: "2px 4px" }}>No conditions</div> : null}
      {g.items.map((it: EdNode, i) => {
        const next = [...path, i];
        if (it.kind === "group") return <GroupView key={i} g={it} path={next} p={p} />;
        if (it.kind === "cond") return <CondRow key={i} c={it} path={next} p={p} />;
        return (
          <div key={i} data-testid={`fe-raw-${next.join("-")}`} style={{ display: "flex", gap: 6, alignItems: "center", margin: "3px 0", color: it.node.op === "unsupported" ? "#c33" : undefined }}>
            <code style={{ flex: 1 }} title="Edit this one in the Text tab">{visualText(it.node)}</code>
            <button aria-label="Remove expression" onClick={() => p.set(remove(p.root, next))}>×</button>
          </div>
        );
      })}
    </div>
  );
}

// ---- the sheet ----------------------------------------------------------------------------------

export function FilterEditor({ tab, onClose }: { tab: TabApi; onClose: () => void }) {
  const api = filterServices.api;
  const cols = tab.state.columns;
  const typeOf = (id: string): ColumnType => cols.types[id] ?? "text";
  const names = useMemo(
    () => [...dataColumns(cols), ...hiddenColumns(cols)].map(criteriaName), // a grouped column is still filterable
    [cols],
  );
  const [view, setView] = useState<"visual" | "text">("visual");
  const [root, setRoot] = useState<EdGroup>(() => fromFilter(criteriaOf(tab)));
  const [text, setText] = useState("");
  const [error, setError] = useState<{ message: string; pos: number } | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [onClose]);

  // The text a filter prints to.
  const printOf = async (n: FilterNode | null): Promise<string> => (n && api ? api.print(n) : "");

  /** The filter the sheet holds now; undefined when the Text tab holds text that does not parse. */
  const current = async (): Promise<FilterNode | null | undefined> => {
    if (view === "visual") return toFilter(root, typeOf);
    if (text.trim() === "") return null;
    const r = await api!.parse(text);
    if (r.kind === "ok") return r.node;
    setError({ message: r.message, pos: r.pos });
    return undefined;
  };

  const show = async (next: "visual" | "text") => {
    if (next === view) return;
    setBusy(true);
    try {
      if (next === "text") {
        setText(await printOf(toFilter(root, typeOf)));
        setError(null);
      } else {
        const n = await current();
        if (n === undefined) return; // stay on the text, with its error
        setRoot(fromFilter(n));
        setError(null);
      }
      setView(next);
    } finally {
      setBusy(false);
    }
  };

  const apply = async (close: boolean) => {
    setBusy(true);
    try {
      const n = await current();
      if (n === undefined) return;
      await applyCriteria(tab, n);
      if (n) await recordRecent(tab, n);
      if (close) onClose();
    } finally {
      setBusy(false);
    }
  };

  const tabBtn = (id: "visual" | "text", label: string, disabled = false) => (
    <button
      role="tab"
      aria-selected={view === id}
      data-testid={`fe-tab-${id}`}
      disabled={disabled || busy}
      onClick={() => void show(id)}
      style={{ all: "unset", padding: "4px 14px", cursor: disabled ? "default" : "pointer", opacity: disabled ? 0.4 : 1, borderBottom: view === id ? "2px solid var(--accent)" : "2px solid transparent", fontWeight: view === id ? 600 : 400 }}
    >
      {label}
    </button>
  );
  return (
    <div style={{ position: "fixed", inset: 0, zIndex: 40, display: "flex", alignItems: "center", justifyContent: "center", background: "rgba(0,0,0,.25)" }} onPointerDown={(e) => e.stopPropagation()}>
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Filter Editor"
        data-testid="filter-editor"
        style={{ width: "min(760px, 94vw)", height: "min(520px, 90vh)", display: "flex", flexDirection: "column", gap: 8, padding: 12, boxSizing: "border-box", background: "var(--menu-bg)", color: "var(--fg)", border: "1px solid var(--border)", borderRadius: 8, boxShadow: "0 10px 40px rgba(0,0,0,.35)" }}
      >
        <strong>Filter Editor</strong>
        <div role="tablist" style={{ display: "flex", borderBottom: "1px solid var(--border)" }}>
          {tabBtn("visual", "Visual")}
          {tabBtn("text", "Text", !api)}
        </div>
        <div style={{ flex: 1, minHeight: 0, overflow: "auto", display: "flex", flexDirection: "column" }}>
          {view === "visual" ? (
            <GroupView g={root} path={[]} p={{ root, set: setRoot, columns: names, typeOf }} />
          ) : (
            <TextView tab={tab} text={text} setText={(t) => { setText(t); setError(null); }} error={error} />
          )}
        </div>
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
          <button data-testid="fe-cancel" onClick={onClose}>Cancel</button>
          <button data-testid="fe-apply" disabled={busy} onClick={() => void apply(false)}>Apply</button>
          <button data-testid="fe-ok" disabled={busy} onClick={() => void apply(true)}>OK</button>
        </div>
      </div>
    </div>
  );
}
