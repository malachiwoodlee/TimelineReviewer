// Tools ▸ Global format rules... and Help ▸ Legend.
//
// The Global format rules window edits the rules every file with their columns copies after its own
// layout rules. A sample grid lists Tag, Line, and the open files' columns; right-clicking a header
// opens Conditional Formatting for that column, and the rules land in the window's list (Manage Rules
// there changes or removes them). "Copy rules from the selected tab" appends that tab's own rules
// (global copies stay out) and reports the count; "Remove all rules" asks first; Save writes the
// rules and the columns, and every open tab takes the new rules; a failed save says why.

import { useEffect, useState, useSyncExternalStore } from "react";
import { LINE, TAG } from "../../grid/columns";
import type { ColumnType, FormatRule } from "../../ipc/types";
import { HeaderMenu } from "../HeaderMenu";
import type { TabApi } from "../store";
import { formatServices, loadStyles } from "./actions";
import { Modal } from "./HighlightRuleDialog";
import { conditionalFormattingChildren } from "./menu";
import { GLOBAL_TAB } from "./state";
import { globalDraft, tabTarget } from "./target";

/** The window's explanation, as TLE words it (its bold and italic parts are marked in the JSX). */
export const GLOBAL_RULES_TEXT =
  "These rules are added to every file that has their columns, after its own layout. " +
  "Right-click a column header below, then Conditional Formatting to add a rule, or Manage Rules to change or remove one. " +
  "Example: Tag, Highlight Cell Rules, Equal To Checked, a yellow fill, applied to the entire row.";

export interface LegendEntry { name: string; background: string; text: string | null }
/** The timeline colors, as the layouts of the supported timeline formats use them, with TLE's labels. */
export const LEGEND: readonly LegendEntry[] = [
  { name: "FILE OPENING", background: "#92D050", text: null },
  { name: "WEB HISTORY", background: "#FFC000", text: null },
  { name: "DELETED DATA", background: "#000000", text: "#FFFFFF" },
  { name: "EXECUTION", background: "#C00000", text: "#FFFFFF" },
  { name: "DEVICE or USB USAGE", background: "#0070C0", text: null },
  { name: "FOLDER OPENING", background: "#00B050", text: null },
  { name: "LOG FILE", background: "#EEECE1", text: null },
];
export const LEGEND_TITLE = "Legend (for supported timeline formats)";

export function LegendWindow({ onClose }: { onClose: () => void }) {
  return (
    <Modal title={LEGEND_TITLE} testId="legend" onCancel={onClose} onSubmit={onClose} width={320}>
      <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
        {LEGEND.map((l) => (
          <div key={l.name} data-testid={`legend-${l.name}`} style={{ background: l.background, color: l.text ?? "inherit", padding: "3px 8px", border: "1px solid var(--border)" }}>
            {l.name}
          </div>
        ))}
      </div>
      <div style={{ display: "flex", justifyContent: "flex-end" }}>
        <button type="submit" data-testid="legend-close">Close</button>
      </div>
    </Modal>
  );
}

const describe = (r: FormatRule): string =>
  r.kind === "duplicate" ? "Duplicate values" : r.kind === "unique" ? "Unique values" : (r.expression ?? "");

/** The column types of every open tab, with Tag and Line first (the sample grid and the saved column list). */
function openColumns(tabs: readonly TabApi[]): Record<string, ColumnType> {
  const out: Record<string, ColumnType> = { [TAG]: "bool", [LINE]: "uInt64" };
  for (const t of tabs) for (const [name, ty] of Object.entries(t.state.columns.types)) if (!name.startsWith("__") && !(name in out)) out[name] = ty;
  return out;
}

export function GlobalRulesWindow({ tabs, active, covered, onClose }: {
  tabs: TabApi[]; active: TabApi | null; covered: boolean; onClose: () => void;
}) {
  const rules = useSyncExternalStore(globalDraft.subscribe, globalDraft.get);
  const [loaded, setLoaded] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirmClear, setConfirmClear] = useState(false);
  const [menu, setMenu] = useState<{ column: string; x: number; y: number } | null>(null);
  useEffect(() => {
    const types = openColumns(tabs);
    void formatServices.native?.globalFormatRules().then(
      (r) => { globalDraft.set(r, types); setLoaded(true); },
      (e) => { globalDraft.set([], types); setError(String(e)); setLoaded(true); },
    );
    // The draft loads once, when the window opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  if (!loaded) return <Modal title="Global format rules" testId="global-rules" onCancel={onClose}>Loading...</Modal>;
  const types = openColumns(tabs);
  const save = async () => {
    try {
      const columns = Object.entries(types).map(([id, ty]): [string, ColumnType] => [id === TAG ? "Tag" : id === LINE ? "Line" : id, ty]);
      await formatServices.native?.saveGlobalFormatRules(rules.map((r) => ({ ...r, globalCopy: false })), columns);
      // Every open tab took the new rules (TLE raises Changed): restyle and redraw each.
      for (const t of tabs) {
        await loadStyles(t.state.fileId);
        await t.dispatchView({ type: "view.refresh" });
      }
      onClose();
    } catch (e) {
      setError(`Could not save the global format rules: ${e instanceof Error ? e.message : String(e)}`);
    }
  };
  const copyFromTab = async () => {
    if (!active) { setNote("No file is open."); return; }
    const own = (await tabTarget(active).rules()).filter((r) => !r.globalCopy);
    globalDraft.set([...rules, ...own]);
    setNote(`Rules copied: ${own.length}`);
  };
  // The sample grid's header menu names this window's draft as the tab its dialogs edit.
  const pseudoTab = { id: GLOBAL_TAB, state: { columns: { types } } } as unknown as TabApi;
  return (
    <>
    <Modal title="Global format rules" testId="global-rules" covered={covered || menu !== null} onCancel={onClose} onSubmit={() => void save()} width={620}>
      <div data-testid="global-text">
        These rules are added to <b>every file</b> that has their columns, after its own layout. Right-click a column header below, then{" "}
        <b>Conditional Formatting</b> to add a rule, or <b>Manage Rules</b> to change or remove one.<br />
        Example: Tag, Highlight Cell Rules, Equal To <i>Checked</i>, a yellow fill, applied to the entire row.
      </div>
      <div data-testid="global-grid" style={{ display: "flex", overflowX: "auto", border: "1px solid var(--border)" }}>
        {Object.keys(types).map((id) => (
          <button
            key={id} type="button" data-testid={`global-col-${id === TAG ? "Tag" : id === LINE ? "Line" : id}`}
            onContextMenu={(e) => { e.preventDefault(); setMenu({ column: id, x: e.clientX, y: e.clientY }); }}
            onClick={(e) => setMenu({ column: id, x: e.clientX, y: e.clientY })}
            style={{ padding: "4px 10px", border: 0, borderRight: "1px solid var(--border)", background: "var(--chrome)", color: "var(--fg)", whiteSpace: "nowrap", cursor: "pointer" }}
          >
            {id === TAG ? "Tag" : id === LINE ? "Line" : id}
          </button>
        ))}
      </div>
      <div data-testid="global-list" style={{ border: "1px solid var(--border)", minHeight: 100, maxHeight: 220, overflowY: "auto" }}>
        {rules.length === 0 ? <div style={{ padding: 8, opacity: 0.6 }}>No global rules.</div> : null}
        {rules.map((r, i) => (
          <div key={`${r.name}:${i}`} style={{ display: "flex", gap: 8, padding: "3px 6px", alignItems: "center" }}>
            <span aria-hidden style={{ background: r.appearance.background ?? "transparent", color: r.appearance.text ?? "inherit", fontWeight: r.appearance.bold ? 700 : 400, border: "1px solid var(--border)", padding: "0 4px" }}>Aa</span>
            <span style={{ minWidth: 90 }}>{r.column}</span>
            <span style={{ flex: 1, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }} title={describe(r)}>{describe(r)}</span>
          </div>
        ))}
      </div>
      <div style={{ display: "flex", gap: 8 }}>
        <button type="button" data-testid="global-copy" onClick={() => void copyFromTab()}>Copy rules from the selected tab</button>
        <button type="button" data-testid="global-clear" disabled={rules.length === 0} onClick={() => setConfirmClear(true)}>Remove all rules</button>
      </div>
      {confirmClear ? (
        <div role="alertdialog" data-testid="global-confirm" style={{ display: "flex", gap: 8, alignItems: "center" }}>
          <span>{`Remove all ${rules.length} global rules?`}</span>
          <button type="button" data-testid="global-confirm-yes" onClick={() => { globalDraft.set([]); setConfirmClear(false); setNote(null); }}>Yes</button>
          <button type="button" data-testid="global-confirm-no" onClick={() => setConfirmClear(false)}>No</button>
        </div>
      ) : null}
      {note ? <div data-testid="global-note">{note}</div> : null}
      {error ? <div role="alert" data-testid="global-error" style={{ color: "#c00" }}>{error}</div> : null}
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <button type="submit" data-testid="global-save">Save</button>
        <button type="button" data-testid="global-cancel" onClick={onClose}>Cancel</button>
      </div>
    </Modal>
    {/* Outside the form: the menu's buttons must not submit it. */}
    {menu ? (
      <HeaderMenu
        menu={{
          column: menu.column, anchor: { x: menu.x, y: menu.y, width: 0, height: 0 },
          items: [{
            id: "format.conditional", order: 0, icon: "paintpalette", submenu: true, label: () => "Conditional Formatting",
            run: () => {}, children: () => conditionalFormattingChildren(),
          }],
        }}
        tab={pseudoTab}
        onClose={() => setMenu(null)}
      />
    ) : null}
    </>
  );
}
