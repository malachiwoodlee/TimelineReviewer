// Conditional-formatting UI state: which dialog or window is open. The rules themselves live in the
// engine (the tab's layout); this holds only what the dialogs need to know to open.

export type HighlightVariant = "greaterThan" | "lessThan" | "between" | "equalTo" | "contains" | "custom";

/** The `tabId` of a dialog that edits the Global format rules window's rules instead of a tab's. */
export const GLOBAL_TAB = "__global";

export type FormatDialog =
  | { kind: "highlight"; variant: HighlightVariant; tabId: string; column: string; seed: string }
  | { kind: "uniqueDuplicate"; which: "duplicate" | "unique"; tabId: string; column: string }
  | { kind: "manage"; tabId: string }
  | { kind: "global" }
  | { kind: "legend" };

type Listener = () => void;
const listeners = new Set<Listener>();
let current: FormatDialog | null = null;
let beneath: FormatDialog | null = null;
const emit = () => {
  for (const l of [...listeners]) l();
};

export const formatUi = {
  /** The dialog on top. */
  get: (): FormatDialog | null => current,
  /** The Global format rules window while a dialog it opened is on top of it. */
  under: (): FormatDialog | null => beneath,
  subscribe(fn: Listener): () => void {
    listeners.add(fn);
    return () => listeners.delete(fn);
  },
  open(d: FormatDialog): void {
    beneath = current?.kind === "global" && d.kind !== "global" ? current : null;
    current = d;
    emit();
  },
  /** Closes the top dialog; the window beneath it, if any, comes back. */
  close(): void {
    current = beneath;
    beneath = null;
    emit();
  },
};
