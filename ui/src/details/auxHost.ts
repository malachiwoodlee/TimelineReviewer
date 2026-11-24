// What the Cell contents and Details windows ask of Rust, and the one place they reach Tauri from.
// Tests pass their own host.

import { invoke } from "@tauri-apps/api/core";
import { NATIVE_EVENT_NAME, type NativeEvent } from "../ipc/types";
import { listenOwn } from "../shell/ownListen";

/** The cell's text and the grid font a Cell contents window opens with. */
export interface CellPayload { text: string; fontName: string; fontSize: string }

/** The entry the Details window shows: its window title, and the display text of each column of the focused row. */
export interface DetailsEntry { title: string; values: Record<string, string> }
export interface DetailsState { entry: DetailsEntry | null; onTop: boolean }

export interface AuxHost {
  cellPayload(): Promise<CellPayload | null>;
  detailsState(): Promise<DetailsState>;
  /** A new entry for the Details window; the returned function stops listening. */
  onDetailsUpdate(fn: (e: DetailsEntry) => void): () => void;
  /** ⌘C reaches the window as a menu click; the returned function stops listening. */
  onCopy(fn: () => void): () => void;
  writeClipboard(text: string): Promise<void>;
  setOnTop(on: boolean): Promise<void>;
  /** Previous record (false) or Next record (true). */
  nav(forward: boolean): Promise<void>;
  /** Esc: the window goes behind the others. */
  back(): Promise<void>;
}

export const tauriAuxHost: AuxHost = {
  cellPayload: () => invoke<CellPayload | null>("cell_viewer_payload"),
  detailsState: () => invoke<DetailsState>("details_window_state"),
  onDetailsUpdate(fn) {
    let off: (() => void) | null = null;
    let gone = false;
    void listenOwn<DetailsEntry>("details-update", (e) => fn(e.payload)).then((u) => { if (gone) u(); else off = u; });
    return () => { gone = true; off?.(); };
  },
  onCopy(fn) {
    let off: (() => void) | null = null;
    let gone = false;
    void listenOwn<NativeEvent>(NATIVE_EVENT_NAME, (e) => { if (e.payload.event === "menu" && e.payload.id === "edit.copy") fn(); })
      .then((u) => { if (gone) u(); else off = u; });
    return () => { gone = true; off?.(); };
  },
  writeClipboard: (text) => invoke<void>("write_clipboard", { text }),
  setOnTop: (on) => invoke<void>("set_details_on_top", { on }),
  nav: (forward) => invoke<void>("details_window_nav", { forward }),
  back: () => invoke<void>("details_window_back"),
};

/** The text a Copy should take from a window: the selection in the focused text box, or else the
 * page's own selection. Empty when nothing is selected. */
export function selectedText(doc: Document = document): string {
  const a = doc.activeElement;
  if (a instanceof HTMLTextAreaElement || a instanceof HTMLInputElement) {
    const s = a.selectionStart ?? 0;
    const e = a.selectionEnd ?? 0;
    if (e > s) return a.value.slice(s, e);
  }
  return doc.defaultView?.getSelection()?.toString() ?? "";
}

/** Chrome colors shared by the extra windows, matching the main window's. */
export const AUX_STYLE = `
:root{--bg:#fff;--chrome:#f3f3f5;--border:#d8d8dc;--accent:#0a64ff;--fg:#1d1d1f}
@media (prefers-color-scheme:dark){:root{--bg:#1e1e20;--chrome:#2a2a2d;--border:#3a3a3e;--accent:#4c8dff;--fg:#f2f2f4}}
html,body,#root{height:100%;margin:0}body{background:var(--bg);color:var(--fg);font:13px system-ui}
`;

/** Which extra window this page is: the Rust side loads the page with `?window=cell`,
 * `?window=details`, `?window=quickhelp`, or `?window=settings`. Null for the main window. */
export function auxWindowKind(search: string = typeof location === "undefined" ? "" : location.search): "cell" | "details" | "quickhelp" | "settings" | null {
  const w = new URLSearchParams(search).get("window");
  return w === "cell" || w === "details" || w === "quickhelp" || w === "settings" ? w : null;
}
