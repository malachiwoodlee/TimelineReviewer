// The one platform switch for UI text and click modifiers (linux-appimage spec C6, C7, D-19, A-13).
// macOS keeps its Command glyphs and Command-click; Linux shows Timeline Explorer's own key names
// and adds to a selection with Ctrl-click and Ctrl+A. The platform is read once from
// `navigator.platform` ("Linux x86_64" on WebKitGTK); anything else is macOS, today's behavior.

export type Platform = "mac" | "linux";

let current: Platform | null = null;

function detect(): Platform {
  const p = typeof navigator === "undefined" ? "" : navigator.platform ?? "";
  return /linux/i.test(p) ? "linux" : "mac";
}

export function platform(): Platform {
  return (current ??= detect());
}

/** Test seam: pins the platform, or re-detects with null. */
export function setPlatform(p: Platform | null): void {
  current = p;
}

/** The key names the UI text shows, one row per platform. */
export interface KeyTable {
  tag: string;
  nextTagged: string;
  details: string;
  copy: string;
  firstColumn: string;
  lastColumn: string;
  firstRow: string;
  lastRow: string;
  selectColumn: string;
  /** Find's previous match in Search mode (SPEC §3.11). */
  prevMatch: string;
}

export const KEY_TABLES: Record<Platform, KeyTable> = {
  mac: {
    tag: "⌘T", nextTagged: "⌘N", details: "⌘D", copy: "⌘C",
    firstColumn: "⌘←", lastColumn: "⌘→", firstRow: "⌘↑", lastRow: "⌘↓", selectColumn: "⇧⌘A", prevMatch: "⇧F3",
  },
  linux: {
    tag: "CTRL-T", nextTagged: "CTRL-N", details: "CTRL-D", copy: "CTRL-C",
    firstColumn: "CTRL-Left", lastColumn: "CTRL-Right", firstRow: "CTRL-Up", lastRow: "CTRL-Down", selectColumn: "CTRL-SHIFT-A", prevMatch: "Shift+F3",
  },
};

export const keyTable = (p: Platform = platform()): KeyTable => KEY_TABLES[p];

/** Does this click or key add to the selection? Command on macOS; Ctrl on Linux, where `meta` is
 * the Super key and does nothing. */
export function isAdditive(m: { meta: boolean; ctrl?: boolean }, p: Platform = platform()): boolean {
  return p === "mac" ? m.meta : !!m.ctrl;
}

/** The platform's command modifier as KeyInfo flags: Command on macOS, Ctrl on Linux. The menu
 * actions that stand for a keyboard shortcut (Select first row and the rest) send these. */
export function modifierKeys(p: Platform = platform()): { meta: boolean; ctrl: boolean } {
  return { meta: p === "mac", ctrl: p === "linux" };
}
