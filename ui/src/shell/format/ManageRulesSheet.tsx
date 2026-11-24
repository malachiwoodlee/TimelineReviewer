// Conditional Formatting ▸ Manage Rules...: the tab's rules in evaluation order, each with an enable
// checkbox; New, Edit, Delete, and Up/Down change a draft that OK saves and Cancel drops. Edit opens a
// generic rule editor (name, column, criteria or Unique/Duplicate, colors, font, whole row).

import { useEffect, useState } from "react";
import { filterServices } from "../filter/api";
import type { FormatRule } from "../../ipc/types";
import type { RuleTarget } from "./target";
import { PREDEFINED } from "./appearances";
import { columnRef, nextRuleName } from "./criteria";
import { Modal, OkCancel } from "./HighlightRuleDialog";

const describe = (r: FormatRule): string =>
  r.kind === "duplicate" ? "Duplicate values" : r.kind === "unique" ? "Unique values" : (r.expression ?? "");

function Swatch({ r }: { r: FormatRule }) {
  const a = r.appearance;
  return (
    <span
      aria-hidden
      style={{ display: "inline-block", minWidth: 36, textAlign: "center", border: "1px solid var(--border)", borderRadius: 3, padding: "0 4px",
        background: a.background ?? "transparent", color: a.text ?? "inherit", fontWeight: a.bold ? 700 : 400,
        fontStyle: a.font?.italic ? "italic" : "normal", textDecoration: [a.font?.strikeout ? "line-through" : "", a.font?.underline ? "underline" : ""].join(" ").trim() || "none" }}
    >
      Aa
    </span>
  );
}

function RuleEditor({ rule, columns, onOk, onCancel }: { rule: FormatRule; columns: string[]; onOk: (r: FormatRule) => void; onCancel: () => void }) {
  const [r, setR] = useState(rule);
  const [error, setError] = useState<string | null>(null);
  const aggregate = r.kind === "duplicate" || r.kind === "unique";
  const set = (patch: Partial<FormatRule>) => setR((x) => ({ ...x, ...patch }));
  const setAp = (patch: Partial<FormatRule["appearance"]>) => setR((x) => ({ ...x, appearance: { ...x.appearance, ...patch } }));
  const submit = async () => {
    if (!aggregate) {
      const api = filterServices.api;
      const parsed = api ? await api.parse(r.expression ?? "") : null;
      if (parsed && parsed.kind === "error") { setError(parsed.message); return; }
    }
    onOk(r);
  };
  return (
    <Modal title="Edit Formatting Rule" testId="rule-editor" onCancel={onCancel} onSubmit={() => void submit()} width={420}>
      <label>Name <input data-testid="rule-name" value={r.name} onChange={(e) => set({ name: e.target.value })} /></label>
      <label>Column{" "}
        <select data-testid="rule-column" value={r.column} onChange={(e) => set({ column: e.target.value })}>
          {[...new Set([r.column, ...columns])].map((c) => <option key={c} value={c}>{c}</option>)}
        </select>
      </label>
      <label>Rule{" "}
        <select data-testid="rule-kind" value={aggregate ? r.kind : "expression"}
          onChange={(e) => set({ kind: e.target.value, expression: e.target.value === "expression" ? (r.expression ?? columnRef(r.column)) : null })}>
          <option value="expression">Custom condition</option>
          <option value="duplicate">Duplicate values</option>
          <option value="unique">Unique values</option>
        </select>
      </label>
      {aggregate ? null : (
        <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>Format cells where this condition is true:
          <textarea data-testid="rule-expression" rows={3} value={r.expression ?? ""} onChange={(e) => set({ expression: e.target.value })} />
        </label>
      )}
      <label>Appearance{" "}
        <select data-testid="rule-preset" value="" onChange={(e) => {
          const p = PREDEFINED.find((x) => x.name === e.target.value);
          if (p) set({ appearance: p.appearance });
        }}>
          <option value="">(custom)</option>
          {PREDEFINED.map((p) => <option key={p.name} value={p.name}>{p.name}</option>)}
        </select>
      </label>
      <label>Back color <input data-testid="rule-back" type="color" value={r.appearance.background ?? "#ffffff"} onChange={(e) => setAp({ background: e.target.value.toUpperCase() })} />
        <button type="button" onClick={() => setAp({ background: null })}>none</button></label>
      <label>Text color <input data-testid="rule-text" type="color" value={r.appearance.text ?? "#000000"} onChange={(e) => setAp({ text: e.target.value.toUpperCase() })} />
        <button type="button" onClick={() => setAp({ text: null })}>none</button></label>
      <label><input data-testid="rule-bold" type="checkbox" checked={r.appearance.bold} onChange={(e) => setAp({ bold: e.target.checked })} /> Bold</label>
      <label><input data-testid="rule-row" type="checkbox" checked={r.applyToRow} onChange={(e) => set({ applyToRow: e.target.checked })} /> Apply formatting to an entire row</label>
      {error ? <div role="alert" data-testid="rule-error" style={{ color: "#c00" }}>{error}</div> : null}
      <OkCancel id="rule" onCancel={onCancel} />
    </Modal>
  );
}

export function ManageRulesSheet({ target, onClose }: { target: RuleTarget; onClose: () => void }) {
  const [rules, setRules] = useState<FormatRule[] | null>(null);
  const [sel, setSel] = useState(-1);
  const [edit, setEdit] = useState<{ index: number; rule: FormatRule } | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => { void target.rules().then(setRules, (e) => setError(String(e))); }, [target]);
  const columns = target.columns();
  if (!rules) return <Modal title="Manage Rules" testId="manage-rules" onCancel={onClose}>{error ?? "Loading..."}</Modal>;
  const patch = (i: number, f: (r: FormatRule) => FormatRule) => setRules(rules.map((r, k) => (k === i ? f(r) : r)));
  const move = (d: number) => {
    const j = sel + d;
    if (sel < 0 || j < 0 || j >= rules.length) return;
    const next = [...rules];
    [next[sel], next[j]] = [next[j]!, next[sel]!];
    setRules(next);
    setSel(j);
  };
  const blank = (): FormatRule => ({
    name: nextRuleName(rules), column: columns[0] ?? "", columnApplyTo: null, applyToRow: false, enabled: true,
    kind: "expression", expression: "", appearance: PREDEFINED[0]!.appearance, globalCopy: false,
  });
  return (
    <>
      <Modal title="Manage Rules" testId="manage-rules" covered={edit !== null} onCancel={onClose} onSubmit={() => void target.save(rules).then(onClose, (e) => setError(String(e)))} width={620}>
        <div data-testid="manage-list" style={{ border: "1px solid var(--border)", minHeight: 140, maxHeight: 280, overflowY: "auto" }}>
          {rules.length === 0 ? <div style={{ padding: 8, opacity: 0.6 }}>No rules.</div> : null}
          {rules.map((r, i) => (
            <div key={`${r.name}:${i}`} data-testid={`manage-row-${i}`} onClick={() => setSel(i)}
              style={{ display: "flex", gap: 8, alignItems: "center", padding: "3px 6px", background: i === sel ? "var(--accent)" : "transparent", color: i === sel ? "#fff" : "inherit" }}>
              <input type="checkbox" data-testid={`manage-enable-${i}`} checked={r.enabled} onChange={(e) => patch(i, (x) => ({ ...x, enabled: e.target.checked }))} />
              <Swatch r={r} />
              <span style={{ minWidth: 70 }}>{r.name}</span>
              <span style={{ minWidth: 90 }}>{r.column}</span>
              <span style={{ flex: 1, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }} title={describe(r)}>{describe(r)}</span>
              {r.globalCopy ? <em>global</em> : null}
            </div>
          ))}
        </div>
        <div style={{ display: "flex", gap: 8 }}>
          <button type="button" data-testid="manage-new" onClick={() => setEdit({ index: -1, rule: blank() })}>New Rule...</button>
          <button type="button" data-testid="manage-edit" disabled={sel < 0} onClick={() => setEdit({ index: sel, rule: rules[sel]! })}>Edit Rule...</button>
          <button type="button" data-testid="manage-delete" disabled={sel < 0} onClick={() => { setRules(rules.filter((_, k) => k !== sel)); setSel(-1); }}>Delete Rule</button>
          <button type="button" data-testid="manage-up" disabled={sel <= 0} onClick={() => move(-1)} aria-label="Move up">▲</button>
          <button type="button" data-testid="manage-down" disabled={sel < 0 || sel >= rules.length - 1} onClick={() => move(1)} aria-label="Move down">▼</button>
        </div>
        {error ? <div role="alert" data-testid="manage-error" style={{ color: "#c00" }}>{error}</div> : null}
        <OkCancel id="manage" onCancel={onClose} />
      </Modal>
      {edit ? (
        <RuleEditor
          rule={edit.rule} columns={columns} onCancel={() => setEdit(null)}
          onOk={(r) => {
            setRules(edit.index < 0 ? [...rules.filter((x) => !x.globalCopy), r, ...rules.filter((x) => x.globalCopy)] : rules.map((x, k) => (k === edit.index ? r : x)));
            setEdit(null);
          }}
        />
      ) : null}
    </>
  );
}
