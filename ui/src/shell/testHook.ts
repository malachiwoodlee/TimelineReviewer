// `window.__tle`: the hook the WebdriverIO e2e suite drives (tests/e2e/grid.e2e.ts). Installed only
// with the mock backend. Nothing here ships in a build that talks to Rust.

import { MockBackend } from "../backend/mock";
import { runFling, type FrameReport } from "../grid/frameTimer";
import type { GridHandle } from "../grid/adapter";
import { invoke } from "@tauri-apps/api/core";
import { GRID_ATTR, type Controller } from "./controller";
import type { AppStore } from "./store";
import { filterUi } from "./filter/state";
import { fillTextUncached, fontDrawsPerChar } from "../grid/textDraw";
import type { StyleEntry } from "../backend/tauri";
import { styleTableOf } from "../grid/formatStyles";
import type { FormatRule } from "../ipc/types";
import { addRule } from "./format/actions";
import { formatUi } from "./format/state";
import { tabTarget } from "./format/target";

/** A setTimeout deadline for a rAF-driven wait. rAF stops in a hidden window, so the deadline
 * cannot live inside the frame loop: this timer still fires and says why nothing finished. */
export function deadline(ms: number, what: string): { promise: Promise<never>; cancel(): void } {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const promise = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      const hidden = typeof document !== "undefined" && document.visibilityState === "hidden";
      reject(new Error(hidden ? `${what}: app window hidden; bring it to front or close the VM window` : `${what}: timed out after ${ms} ms`));
    }, ms);
  });
  return { promise, cancel: () => clearTimeout(timer) };
}

export interface TleHook {
  store: AppStore;
  backend: MockBackend;
  open(path: string): Promise<string>;
  /** Scripted fling for P12; see runFling. */
  fling(seconds: number, pxPerFrame: number): Promise<FrameReport>;
  /** P18: scroll to the last row; resolves with elapsed ms and the Line shown there. */
  jumpToEnd(): Promise<{ ms: number; line: number | null; rows: number }>;
  handle(): GridHandle | null;
  /** Content-Security-Policy violations the page reported since it loaded. */
  cspViolations(): string[];
}

export function installTestHook(store: AppStore, backend: MockBackend, getHandle: () => GridHandle | null): TleHook {
  const hook: TleHook = {
    store,
    backend,
    open: (p) => store.openFile(p),
    handle: getHandle,
    cspViolations: () => [...violations],
    async fling(seconds, px) {
      const sc = getHandle()?.scroller();
      if (!sc) throw new Error("grid not mounted");
      const d = deadline(seconds * 1000 + 10_000, "fling");
      try {
        return await Promise.race([runFling(sc, seconds, px), d.promise]);
      } finally {
        d.cancel();
      }
    },
    async jumpToEnd() {
      const h = getHandle();
      const tab = store.activeTab;
      if (!h || !tab) throw new Error("grid not mounted");
      const api = store.tab(tab.id);
      const last = tab.rowCount - 1;
      const t0 = performance.now();
      h.scrollToRow(last);
      let expired = false;
      const d = deadline(10_000, "jumpToEnd");
      // The deadline is a timer, outside the rAF loop; a hidden window stops frames, not timers.
      d.promise.catch(() => { expired = true; });
      try {
        for (;;) {
          const hit = api.cache.locate(last);
          if (hit) return { ms: performance.now() - t0, line: hit.page.line(hit.i), rows: tab.rowCount };
          if (expired) await d.promise;
          await Promise.race([new Promise((r) => requestAnimationFrame(r)), d.promise]);
        }
      } finally {
        d.cancel();
      }
    },
  };
  (window as unknown as { __tle: TleHook }).__tle = hook;
  return hook;
}

/** One dialog or panel the e2e build recorded instead of showing (src-tauri/src/dialogs.rs). */
export interface RecordedDialog { kind: string; title: string; text: string }

/** The answers the e2e build gives to confirmations and panels. Unset: Yes, and cancel. */
export interface CannedDialogs { confirm?: boolean; exitSave?: boolean; pickFiles?: string[]; pickFile?: string; saveFile?: string }

/** `window.__tle` for the real backend. Installed only when `window.__TAURI__` exists, which only
 * the e2e build turns on (`app.withGlobalTauri` in src-tauri/tauri.e2e.conf.json). Every alert,
 * confirmation, and file panel is recorded in Rust and answered there, so a test never shows a modal. */
export interface RealHook {
  store: AppStore;
  controller: Controller;
  /** The path an open from Finder or the command line would take; the native panel is not used. */
  open(paths: string[], sessions?: string[]): Promise<void>;
  /** Takes the dialogs Rust would have shown since the last call, oldest first. */
  dialogs(): Promise<RecordedDialog[]>;
  setDialogs(canned: CannedDialogs): Promise<void>;
  /** What the system clipboard holds, read from Rust. */
  clipboard(): Promise<string>;
  /** Runs a native menu click (`file.open`, `file.session_open`, `edit.copy`, ...). */
  menu(id: string): Promise<void>;
  /** Tags or untags Lines through the real `set_tags` command (Tools ▸ Tag arrives with M14). */
  tag(fileId: number, lines: number[], tagged: boolean): Promise<void>;
  taggedLines(fileId: number): Promise<number[]>;
  /** Puts focus in the grid, as a click on it would (⌘C copies cells only from there). */
  focusGrid(): void;
  /** Opens a column's filter popup or the Filter Editor, as the funnel and the header menu do (the funnel is canvas-drawn). */
  filter: { openPopup(tabId: string, column: string): void; openEditor(tabId: string): void };
  /** Content-Security-Policy violations the page reported since it loaded. */
  cspViolations(): string[];
  /** Conditional formatting: the dialog store, and a rule added as the Highlight Cell Rules dialogs add one. */
  format: { ui: typeof formatUi; addRule(tabId: string, rule: FormatRule): Promise<void>; styleTable(fileId: number): readonly StyleEntry[] | undefined };
  /** Whether `font` draws per character on the uncached text path, and the milliseconds `n` distinct strings take there. */
  probeFont(font: string, n: number): { perChar: boolean; ms: number };
}

export function installRealTestHook(store: AppStore, controller: Controller): RealHook {
  const hook: RealHook = {
    store,
    controller,
    open: (p, sessions) => controller.open(p, sessions),
    dialogs: () => invoke<RecordedDialog[]>("e2e_take_dialogs"),
    setDialogs: (canned) => invoke<void>("e2e_set_dialogs", { canned }),
    clipboard: () => invoke<string>("e2e_read_clipboard"),
    menu: (id) => invoke<void>("e2e_menu_click", { id }),
    tag: (fileId, lines, tagged) => invoke<void>("set_tags", { fileId, lines, tagged }),
    taggedLines: (fileId) => invoke<number[]>("tagged_lines", { fileId }),
    focusGrid: () => document.querySelector<HTMLElement>(`[${GRID_ATTR}]`)?.focus(),
    filter: {
      openPopup: (tabId, column) => filterUi.openPopup(tabId, column, { x: 200, y: 40, width: 120, height: 26 }),
      openEditor: (tabId) => filterUi.openEditor(tabId),
    },
    cspViolations: () => [...violations],
    format: { ui: formatUi, addRule: (tabId, rule) => addRule(tabTarget(store.tab(tabId)), rule), styleTable: styleTableOf },
    probeFont(font, n) {
      const ctx = document.createElement("canvas").getContext("2d")!;
      ctx.font = font;
      const perChar = fontDrawsPerChar(ctx);
      const t0 = performance.now();
      for (let i = 0; i < n; i++) fillTextUncached(ctx, `C:\\Users\\Name${i}\\AppData\\Local\\Google\\Chrome ${i * 7919}`, 0, 12, "left");
      return { perChar, ms: performance.now() - t0 };
    },
  };
  (window as unknown as { __tle: RealHook }).__tle = hook;
  return hook;
}

const violations: string[] = [];
if (typeof document !== "undefined") {
  document.addEventListener("securitypolicyviolation", (e) => {
    violations.push(`${e.violatedDirective}: ${e.blockedURI || e.sourceFile || "inline"}`);
  });
}
