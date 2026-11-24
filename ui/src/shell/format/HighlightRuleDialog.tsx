// Conditional Formatting ▸ Highlight Cell Rules ▸ Greater Than... / Less Than... / Between... / Equal To... /
// Text that Contains... / Custom Condition... and Unique/Duplicate Rules. Each dialog asks for the value,
// then "with" a predefined appearance, and "Apply formatting to an entire row" (checked by default).
// OK adds one rule behind the tab's own rules.

import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { filterServices } from "../filter/api";
import type { FormatRule } from "../../ipc/types";
import { addRule } from "./actions";
import { DEFAULT_APPEARANCE, PREDEFINED, appearanceOf } from "./appearances";
import { VARIANT_TEXT, highlightExpression, nextRuleName } from "./criteria";
import type { HighlightVariant } from "./state";
import { isFixedColumn, ruleColumn, type RuleTarget } from "./target";

/** A modal that keeps keyboard focus inside itself and closes on Escape. `covered`: another modal is
 * on top of this one, so it stops pulling focus back. */
export function Modal({ title, testId, onCancel, onSubmit, children, width = 340, covered = false }: {
  title: string; testId: string; onCancel: () => void; onSubmit?: (e: FormEvent) => void; children: ReactNode; width?: number;
  covered?: boolean;
}) {
  const form = useRef<HTMLFormElement | null>(null);
  useEffect(() => {
    if (covered) return;
    const back = (e: FocusEvent) => {
      if (e.target instanceof Node && !form.current?.contains(e.target)) (form.current?.querySelector("input,select,button") as HTMLElement | null)?.focus();
    };
    document.addEventListener("focusin", back);
    return () => document.removeEventListener("focusin", back);
  }, [covered]);
  return (
    <div
      style={{ position: "fixed", inset: 0, display: "flex", alignItems: "center", justifyContent: "center", background: covered ? "transparent" : "rgba(0,0,0,0.25)", zIndex: 50 }}
      onKeyDown={(e) => { if (e.key === "Escape" && !covered) onCancel(); }}
    >
      <form
        ref={form} role="dialog" aria-modal="true" aria-label={title} data-testid={testId}
        onSubmit={(e) => { e.preventDefault(); onSubmit?.(e); }}
        style={{ background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6, padding: 16, width, maxWidth: "90vw", display: "flex", flexDirection: "column", gap: 8 }}
      >
        <strong>{title}</strong>
        {children}
      </form>
    </div>
  );
}

export function OkCancel({ onCancel, id, disabled }: { onCancel: () => void; id: string; disabled?: boolean }) {
  return (
    <div style={{ display: "flex", gap: 8, justifyContent: "flex-end", marginTop: 4 }}>
      <button type="submit" data-testid={`${id}-ok`} disabled={disabled}>OK</button>
      <button type="button" data-testid={`${id}-cancel`} onClick={onCancel}>Cancel</button>
    </div>
  );
}

/** The "with [appearance]" dropdown and the entire-row checkbox shared by every rule dialog. */
export function AppearanceFields({ id, appearance, setAppearance, row, setRow, rowLocked }: {
  id: string; appearance: string; setAppearance: (v: string) => void; row: boolean; setRow: (v: boolean) => void;
  /** Tag and Line rules always color the entire row. */
  rowLocked?: boolean;
}) {
  return (
    <>
      <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
        with
        <select data-testid={`${id}-appearance`} value={appearance} onChange={(e) => setAppearance(e.target.value)} style={{ flex: 1 }}>
          {PREDEFINED.map((p) => <option key={p.name} value={p.name}>{p.name}</option>)}
        </select>
      </label>
      <label style={{ display: "flex", alignItems: "center", gap: 6 }}>
        <input data-testid={`${id}-row`} type="checkbox" checked={row} disabled={rowLocked} onChange={(e) => setRow(e.target.checked)} />
        Apply formatting to an entire row
      </label>
    </>
  );
}

export function HighlightRuleDialog({ target, variant, column, seed, onClose }: {
  target: RuleTarget; variant: HighlightVariant; column: string; seed: string; onClose: () => void;
}) {
  const text = VARIANT_TEXT[variant];
  const [first, setFirst] = useState(seed);
  const [second, setSecond] = useState("");
  const [appearance, setAppearance] = useState(DEFAULT_APPEARANCE);
  const [row, setRow] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const ty = target.typeOf(column);
  const fixed = isFixedColumn(column);
  const ok = first.trim() !== "" && (variant !== "between" || second.trim() !== "");
  const submit = async () => {
    const expression = highlightExpression(variant, ruleColumn(column), ty, first, second);
    const api = filterServices.api;
    if (api) {
      const parsed = await api.parse(expression);
      if (parsed.kind === "error") { setError(parsed.message); return; }
    }
    const rule: FormatRule = {
      name: nextRuleName(await target.rules()), column: ruleColumn(column), columnApplyTo: null, applyToRow: row || fixed, enabled: true,
      kind: "expression", expression, appearance: appearanceOf(appearance), globalCopy: false,
    };
    await addRule(target, rule);
    onClose();
  };
  return (
    <Modal title={text.title} testId="format-dialog" onCancel={onClose} onSubmit={() => void submit()}>
      <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <strong>{text.label}</strong>
        <input data-testid="format-value" autoFocus value={first} onChange={(e) => setFirst(e.target.value)} />
      </label>
      {variant === "between" ? (
        <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          and
          <input data-testid="format-value2" value={second} onChange={(e) => setSecond(e.target.value)} />
        </label>
      ) : null}
      <AppearanceFields id="format" appearance={appearance} setAppearance={setAppearance} row={row || fixed} setRow={setRow} rowLocked={fixed} />
      {error ? <div role="alert" data-testid="format-error" style={{ color: "#c00" }}>{error}</div> : null}
      <OkCancel id="format" onCancel={onClose} disabled={!ok} />
    </Modal>
  );
}

/** Unique/Duplicate Rules: format the values that occur once, or more than once, in the column. */
export function UniqueDuplicateDialog({ target, column, which, onClose }: {
  target: RuleTarget; column: string; which: "duplicate" | "unique"; onClose: () => void;
}) {
  const [kind, setKind] = useState<"duplicate" | "unique">(which);
  const [appearance, setAppearance] = useState(DEFAULT_APPEARANCE);
  const [row, setRow] = useState(true);
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    setBusy(true);
    try {
      const rule: FormatRule = {
        name: nextRuleName(await target.rules()), column, columnApplyTo: null, applyToRow: row, enabled: true,
        kind, expression: null, appearance: appearanceOf(appearance), globalCopy: false,
      };
      await addRule(target, rule);
      onClose();
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal title="Unique/Duplicate Rules" testId="format-dialog" onCancel={onClose} onSubmit={() => void submit()}>
      <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        <strong>Format:</strong>
        <select data-testid="format-kind" value={kind} onChange={(e) => setKind(e.target.value as "duplicate" | "unique")}>
          <option value="duplicate">duplicate values</option>
          <option value="unique">unique values</option>
        </select>
      </label>
      <AppearanceFields id="format" appearance={appearance} setAppearance={setAppearance} row={row} setRow={setRow} />
      <OkCancel id="format" onCancel={onClose} disabled={busy} />
    </Modal>
  );
}
