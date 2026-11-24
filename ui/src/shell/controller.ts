// M10 integration: connects the store to Rust. Opens (panel, drops, Finder, command line), sessions,
// menu commands, the clipboard, menu enablement, and the Messages window text. It uses the store's
// public API only; closing a tab goes through `closeTab`, which this wraps to save the layout (L-02).

import type { Backend } from "../backend/backend";
import type { LayoutSnapshot, Native, SessionOpen, StyleEntry } from "../backend/tauri";
import { setGridFont } from "../grid/font";
import { searchModel } from "./find/searchModel";
import { buildLayoutSnapshot } from "./layoutSnapshot";
import { displayColumns, hasLineTag, titleOf } from "../grid/columns";
import type { Cell, KeyInfo } from "../grid/selection";
import type { StreamEvent } from "../ipc/types";
import { registerViewReducer } from "./extensions";
import { subscribeNativeMenu } from "./nativeMenu";
import { subscribeAppClosing, subscribeFilesOpened } from "./nativeEvents";
import { isStaleGeneration } from "../backend/backend";
import type { AppStore, RowRange, TabState } from "./store";
import { ExportRunner, FORMAT_OF_MENU, type ExportProgress } from "./export/ExportRunner";
import { applyValueAsFilter, clearFilters } from "./filter/actions";
import { formatServices, formatUi, loadStyles } from "./format";
import { dropStyleTable } from "../grid/formatStyles";
import { helpUi } from "./help";
import { modifierKeys } from "../platform";
import { applyDetailsPaneValue, detailsCopyText } from "../details/paneModel";

/** SuperTimeline files get the Details window and the Show Details item (D-04, D-19). */
export const SUPER_TIMELINE = "TLEFileTimelines.SuperTimeline";
/** Ends both stop texts the engine writes (crates/engine model.rs `changed_text`, `lost_text`; R-C, R-D). */
const SOURCE_STOP_MARK = "Its rows can't be shown.";

/** B-10: the Open files list sorts by full path in the culture compare. Rust owns that collation
 * (`sort_paths`); `order` is its answer for these paths. Without one (the mock, tests) the sort is
 * ordinal, which is only a stand-in. */
export const openFilesList = (tabs: TabState[], order?: readonly string[] | null): TabState[] => {
  if (order) {
    const at = new Map<string, number>();
    order.forEach((p, i) => { if (!at.has(p)) at.set(p, i); });
    return [...tabs].sort((a, b) => (at.get(a.path) ?? Infinity) - (at.get(b.path) ?? Infinity));
  }
  return [...tabs].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
};

/** Where ⌘C looks for the grid: only focus inside it copies cells. */
export const GRID_ATTR = "data-tle-grid";
const inGrid = (n: Node | null): boolean => {
  const el = n instanceof Element ? n : n?.parentElement ?? null;
  return !!el?.closest(`[${GRID_ATTR}]`);
};

/** Menu state changes are batched: one push per burst of store updates. */
const MENU_DEBOUNCE_MS = 40;
/** Selections over this many rows tag through Rust's `toggle_tags` (view row ranges) instead of a page scan. */
export const BULK_TAG_ROWS = 4096;

registerViewReducer("view.refresh", (v) => ({ ...v }));

export interface ControllerHooks {
  /** Show or toggle the Messages window; `text` is the latest window text. */
  onMessages(text: string): void;
  /** A warning or an error arrived: Messages opens by itself (A-12). */
  openMessages(): void;
  onToggleMessages(): void;
  onOpenFilesList(): void;
  /** Tools > Datetime format, Font, Font size: one small panel. */
  onFormatPanel(): void;
  scrollTo(cell: Cell): void;
  onError(message: string): void;
  /** A long export's progress sheet: its state, or null when it should go away (M17). */
  onExport?(progress: ExportProgress | null): void;
}

interface Closed { path: string; tagged: number[] }

export class Controller {
  private closed: Closed | null = null;
  private debug = false;
  private toggles = { copyColumnHeaders: true, copyRightClick: false, multilineTabs: false, detailsPane: false };
  private stops: Array<() => void> = [];
  /** Opens that arrived during `start`, before the queued ones were handed to `open`. */
  private held: Array<[string[], string[]]> | null = null;
  /** Style tables per file, refreshed after a layout save (rule order changes). */
  readonly styles = new Map<number, StyleEntry[]>();
  private chain: Promise<void> = Promise.resolve();
  private menuTimer: ReturnType<typeof setTimeout> | null = null;
  private lastMenu = "";
  /** Tag changes run one at a time: each reads the tags the last one wrote. */
  private tagChain: Promise<void> = Promise.resolve();
  /** File ▸ Export (M17). */
  readonly exporter: ExportRunner;

  constructor(
    private readonly store: AppStore,
    private readonly native: Native,
    private readonly backend: Backend,
    private readonly hooks: ControllerHooks,
  ) {
    const orig = store.closeTab.bind(store);
    store.closeTab = async (id: string) => {
      const t = store.getSnapshot().tabs.find((x) => x.id === id);
      if (t) {
        let tagged: number[] = [];
        try { tagged = await this.native.taggedLines(t.fileId); } catch { /* the file is going away */ }
        this.closed = { path: t.path, tagged };
        try { await this.native.saveLayout(t.fileId, await this.snapshotOf(t)); } catch { /* L-02: a failed save never blocks the close */ }
        this.styles.delete(t.fileId);
        dropStyleTable(t.fileId);
      }
      await orig(id);
    };
    formatServices.native = native;
    store.onFileOpened = (fileId) => loadStyles(fileId);
    this.exporter = new ExportRunner(store, native, (p) => hooks.onExport?.(p), (m) => hooks.onError(m));
    store.onCopy = (id, o) => void this.copy(id, o.headers);
    store.onTag = (id, ranges) => this.tagRows(id, ranges);
  }

  async start(): Promise<void> {
    // : the listeners register BEFORE `ui_ready`. Rust queues every open until that call
    // flips it ready, so nothing emitted in between is lost, and nothing emitted after it can
    // find the webview without a listener. Awaiting `registered` closes the dynamic-import and
    // async `listen` gap.
    // An open that arrives before the queued ones are handed to `open` waits in `held`: Rust
    // delivers the queue through `ui_ready` and later opens by event, and arrival order is the order
    // the opens run in.
    this.held = [];
    const subs = [
      subscribeNativeMenu((id) => void this.onMenu(id)),
      subscribeFilesOpened((p, sessions) => {
        if (this.held) this.held.push([p, sessions]);
        else void this.open(p, sessions);
      }),
      subscribeAppClosing(() => void this.saveAllAndQuit()),
    ];
    this.stops.push(...subs);
    await Promise.all(subs.map((x) => x.registered));
    let pending: Promise<void> = Promise.resolve();
    let ready: Awaited<ReturnType<Native["uiReady"]>>;
    try {
      ready = await this.native.uiReady((e) => this.onStream(e), (t) => this.hooks.onMessages(t));
      if (ready.pendingOpens.length || ready.pendingSessions.length) pending = this.open(ready.pendingOpens, ready.pendingSessions);
    } finally {
      const held = this.held;
      this.held = null;
      for (const [p, sessions] of held) void this.open(p, sessions);
    }
    this.toggles = {
      copyColumnHeaders: ready.copyColumnHeaders, copyRightClick: ready.copyRightClick,
      multilineTabs: ready.multilineTabs, detailsPane: ready.detailsPane,
    };
    this.store.setCopyOnRightClick(ready.copyRightClick);
    this.store.setMultilineTabs(ready.multilineTabs);
    this.store.setDetailsPane(ready.detailsPane);
    // G-24: the saved font and size apply before the first tab draws.
    try {
      const f = await this.native.getFormat?.();
      if (f) setGridFont(f.fontName, Number.parseFloat(f.fontSize));
    } catch { /* the default font stays */ }
    this.stops.push(this.store.subscribe(() => this.syncMenu()));
    this.syncMenu();
    await pending;
  }

  stop(): void {
    for (const s of this.stops.splice(0)) s();
    if (this.menuTimer) clearTimeout(this.menuTimer);
    this.menuTimer = null;
  }

  private onStream(e: StreamEvent): void {
    if (e.event === "log" && e.message.level !== "info") this.hooks.openMessages();
    // The engine throttles IngestProgress (SPEC 3.x, <= 10 Hz); the wait sheet shows the latest.
    if (e.event === "ingestProgress") this.store.setLoadProgress(e.bytesDone, e.bytesTotal);
    // A tab's source changed or failed to read (R-C, R-D): the engine's one Error says the rows
    // can't be shown, so the grid drops the pages it cached before the stop.
    if (e.event === "log" && e.message.level === "error" && e.message.file !== null && e.message.text.includes(SOURCE_STOP_MARK)) {
      const fileId = e.message.file;
      const tab = this.store.getSnapshot().tabs.find((t) => t.fileId === fileId);
      if (tab) this.store.tab(tab.id).dropPages();
    }
    // A Unique/Duplicate set finished building: the rows on screen are styled with it now.
    if (e.event === "styleChanged") {
      const tab = this.store.getSnapshot().tabs.find((t) => t.fileId === e.fileId);
      if (tab) void this.store.tab(tab.id).refreshStyles().catch(() => {});
    }
  }

  // ---- menu state (A-10, D-19) ----
  /** Schedules a push of the menu state. A burst of store updates (every selection change fires
   * one) becomes one computation, and `pushMenu` sends only when the state differs. */
  private syncMenu(): void {
    if (this.menuTimer) return;
    this.menuTimer = setTimeout(() => {
      this.menuTimer = null;
      this.pushMenu();
    }, MENU_DEBOUNCE_MS);
  }

  /** Sends the state now when it changed since the last send; Rust applies a state it already has
   * as a no-op too. */
  pushMenu(): void {
    const s = this.store.getSnapshot();
    const t = s.tabs.find((x) => x.id === s.activeId);
    const state = {
      openTabs: s.tabs.length,
      // Rust sorts these in the culture compare (B-10).
      openFiles: s.tabs.map((x) => ({ id: x.id, path: x.path })),
      superTimeline: t?.schema.fileType === SUPER_TIMELINE,
      canReopen: this.closed !== null,
      ...this.toggles,
      debugMessages: this.debug,
    };
    const key = JSON.stringify(state);
    if (key === this.lastMenu) return;
    this.lastMenu = key;
    void this.native.setMenuState(state).catch(() => { this.lastMenu = ""; });
  }

  // ---- opening ----
  /** Opens sessions first, then data files (D-18: a session closes every tab, so it must not run
   * after the files of the same event). A path in `paths` is always a data file, whatever its
   * extension: only the command line, Finder, and the Dock (and Session ▸ Open) send sessions. Each
   * open is queued behind the last. */
  open(paths: string[], sessions: string[] = []): Promise<void> {
    // : the wait sheet shows now, synchronously, before the chain reaches any ingest work.
    this.store.queueLoads([...sessions, ...paths]);
    const run = async () => {
      for (const p of sessions) {
        try {
          await this.openSession(p, true);
        } catch (e) {
          this.hooks.onError(`${p}: ${e instanceof Error ? e.message : String(e)}`);
        }
      }
      for (const p of paths) {
        try {
          await this.store.openFile(p, { queued: true });
        } catch (e) {
          this.hooks.onError(`${p}: ${e instanceof Error ? e.message : String(e)}`);
        }
      }
      this.syncMenu();
    };
    return (this.chain = this.chain.then(run, run));
  }

  /** `queued`: `open` already queued this path's wait sheet. */
  async openSession(path: string, queued = false): Promise<SessionOpen> {
    if (!queued) this.store.queueLoads([path]);
    let ended = false;
    const end = (next?: string[]) => {
      if (ended) return;
      ended = true;
      if (next) this.store.replaceLoad(path, next);
      else this.store.endLoad(path);
    };
    try {
      return await this.runSession(path, end);
    } finally {
      end();
    }
  }

  private async runSession(path: string, endSessionLoad: (next?: string[]) => void): Promise<SessionOpen> {
    const r = await this.native.openSession(path);
    if (r.kind === "caught") {
      this.hooks.openMessages(); // logged by the engine; nothing changed
    } else if (r.kind === "crashed") {
      // session open's order: active project, queue, generation, CloseAllTabs (layouts save, tabs
      // close), and only then the crash alert (D-21). The engine already dropped its files, so the
      // tab closes below tolerate an unknown file.
      await this.closeAllNow();
      await this.native.crashAlert(r.message);
    } else {
      // The session's files take the session entry's place in the queue, so the sheet never blinks
      // off and names the session's first file, not the event's own files waiting behind it.
      endSessionLoad(r.files.map((f) => f.path));
      await this.closeAllNow();
      // LoadProject clears the changed flag after CloseAllTabs; the files that load set it again.
      try { await this.native.setSessionDirty?.(false); } catch { /* the flag stays as it was */ }
      for (const f of r.files) {
        try {
          await this.store.openFile(f.path, { queued: true });
          const t = this.store.activeTab;
          if (t && f.taggedLines.length) await this.native.setTags(t.fileId, f.taggedLines, true);
        } catch (e) {
          this.hooks.onError(`${f.path}: ${e instanceof Error ? e.message : String(e)}`);
        }
      }
    }
    return r;
  }

  async saveSession(): Promise<string | null> {
    const tabs = this.store.getSnapshot().tabs;
    return this.native.saveSession(tabs.map((t) => t.fileId), tabs.map((t) => t.path));
  }

  // ---- closing ----
  private async closeAllNow(): Promise<void> {
    for (const t of [...this.store.getSnapshot().tabs]) {
      // One tab failing to close never leaves the rest open.
      try { await this.store.closeTab(t.id); } catch (e) { this.hooks.onError(`${t.path}: ${e instanceof Error ? e.message : String(e)}`); }
    }
    this.closed = null; // closing for a session open is not a "last closed tab"
    this.syncMenu();
  }

  /** Tabs ▸ Close all tabs: B-07 asks first. */
  async closeAll(): Promise<void> {
    const n = this.store.getSnapshot().tabs.length;
    if (n === 0 || !(await this.native.confirmCloseAll(n))) return;
    await this.closeAllNow();
  }

  /** File ▸ Reopen last closed: one level, brings the tags back (B-08). */
  async reopenLast(): Promise<void> {
    const c = this.closed;
    if (!c) return;
    this.closed = null;
    this.syncMenu();
    await this.store.openFile(c.path);
    const t = this.store.activeTab;
    if (t && c.tagged.length) await this.native.setTags(t.fileId, c.tagged, true);
  }

  // ---- layouts ----
  private quitting = false;

  /** A-09: asks "Are you sure you want to exit?" and, with a changed open session, "Save session
   * before exiting?" (saving it on Yes). False when the user said No to leaving. */
  async confirmExit(): Promise<boolean> {
    const c = await this.native.exitPrompt?.();
    if (!c) return true;
    if (!c.proceed) return false;
    if (c.saveSession) {
      try { await this.saveSession(); } catch { /* a failed session save never blocks the quit */ }
    }
    return true;
  }

  /** The app is quitting. After the exit questions, every open tab's layout saves (L-02; changed
   * or not), then Rust writes the settings and exits. No to the first question keeps the app open. */
  async saveAllAndQuit(): Promise<void> {
    if (this.quitting) return; // a second ⌘Q while the questions are up
    this.quitting = true;
    try {
      if (!(await this.confirmExit())) return;
      await this.native.beginExit?.();
      for (const t of this.store.getSnapshot().tabs) {
        try { await this.native.saveLayout(t.fileId, await this.snapshotOf(t)); } catch { /* a failed save never blocks the quit */ }
      }
      await this.native.quitApp();
    } finally {
      this.quitting = false;
    }
  }

  /** What the grid alone knows when the tab's layout saves: columns as shown and the Search options. */
  private async snapshotOf(t: TabState): Promise<LayoutSnapshot> {
    if (!searchModel.get(t.id).seeded) {
      // The tab never showed its find panel: read the layout's options so the save keeps them.
      try { searchModel.seed(t.id, (await this.backend.layoutFind?.(t.fileId)) ?? null); } catch { searchModel.seed(t.id, null); }
    }
    const s = searchModel.get(t.id);
    return buildLayoutSnapshot(t.columns, s.options, s.layoutBehavior);
  }

  /** Saves the tab's layout, then re-fetches the style table and drops the cached pages: the save
   * moves global rules behind the tab's own, so row and cell style indexes change (SPEC C-07). */
  async saveLayout(tabId: string): Promise<void> {
    const t = this.store.getSnapshot().tabs.find((x) => x.id === tabId);
    if (!t) return;
    await this.native.saveLayout(t.fileId, await this.snapshotOf(t));
    this.styles.set(t.fileId, await this.native.styleTable(t.fileId));
    await loadStyles(t.fileId);
    await this.store.tab(tabId).dispatchView({ type: "view.refresh" });
  }

  // ---- clipboard (X4, G-19) ----
  /** ⌘C and the two Copy menu items. A focused text field copies its selected text; any other text
   * selection outside the grid (Messages, the font panel) copies that text; only focus in the grid
   * copies cells. `tabId` is the grid itself asking (right-click copy), which needs no focus check. */
  async copy(tabId?: string, headers?: boolean): Promise<void> {
    if (typeof document !== "undefined" && !tabId) {
      // Focus in the Details pane with no text selected in a value box: the pane's own selection copies (D-03).
      const pane = detailsCopyText(document.activeElement);
      if (pane !== null) {
        await this.native.writeClipboard(pane);
        return;
      }
      // A modal dialog is open: ⌘C is its text's, never the grid's, wherever the DOM focus sits.
      const dialog = document.querySelector('[aria-modal="true"]');
      const field = dialog?.querySelector<HTMLInputElement | HTMLTextAreaElement>("input, textarea") ?? null;
      const active = document.activeElement;
      const el = dialog && !(active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement) && field ? field : active;
      if (dialog && !(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement)) return;
      if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
        const sel = el.value.slice(el.selectionStart ?? 0, el.selectionEnd ?? 0);
        if (sel) await this.native.writeClipboard(sel);
        return;
      }
      const sel = window.getSelection();
      const text = sel && !sel.isCollapsed && !inGrid(sel.anchorNode) ? sel.toString() : "";
      if (text) {
        await this.native.writeClipboard(text);
        return;
      }
      if (!inGrid(el)) return;
    }
    const t = tabId ? this.store.getSnapshot().tabs.find((x) => x.id === tabId) : this.store.activeTab;
    if (!t || t.selection.ranges.length === 0) return;
    await this.native.copySelection({
      fileId: t.fileId,
      generation: t.generation,
      ranges: t.selection.ranges.map((r) => ({ row: r.row, height: r.height, col: r.col, width: r.width })),
      // Rust knows the Line and Tag columns by their titles, which are also the header text.
      columns: displayColumns(t.columns).map(titleOf),
      headers: headers ?? this.toggles.copyColumnHeaders,
    });
  }

  // ---- tagging (M14, T-01 to T-08) ----
  /** Flips the tag of every row in `ranges` on its own (T-02, X3: TLE's tag toggle sets
   * `Tag = !Tag` per row, so a mixed selection swaps; it does not tag all or untag all). A click on
   * a Tag checkbox is one row. Excel tabs refuse with TLE's text (T-07). */
  tagRows(tabId: string, ranges: RowRange[], click = true): Promise<void> {
    // The rows are indexes into the view the user is looking at now. The job may run after a
    // rebuild (the previous click's tag change), so it scans that generation, and a newer view
    // makes the scan reject as stale: a selection is dropped, never applied to another Line.
    const gen = this.store.getSnapshot().tabs.find((x) => x.id === tabId)?.generation;
    // Optimistic: the cached cells flip and repaint now; set_tags follows. Every way out of the job
    // that does not end in a confirmed change undoes the patch.
    const snap = this.store.getSnapshot().tabs.find((x) => x.id === tabId);
    // A click on one cached data row names its Line now, so a rebuild that lands before the job runs
    // does not lose the click: the job flips that Line's current tag.
    let clicked: number | null = null;
    if (click && snap && ranges.length === 1 && ranges[0]!.first === ranges[0]!.last && hasLineTag(snap.schema.fileType)) {
      const hit = this.store.tab(tabId).cache.locate(ranges[0]!.first);
      if (hit && hit.page.kind(hit.i) === 0) clicked = hit.page.line(hit.i);
    }
    const undo = snap && ranges.length && hasLineTag(snap.schema.fileType) ? this.store.tab(tabId).cache.patchTags(mergeRanges(ranges)) : () => {};
    let applied = false; // a set_tags call confirmed: the engine holds a change, so the patch never reverts
    const run = async () => {
      const t = this.store.getSnapshot().tabs.find((x) => x.id === tabId);
      if (!t || gen === undefined || ranges.length === 0) return undo();
      if (!hasLineTag(t.schema.fileType)) {
        undo();
        await this.native.showMessage("Tag rows", "Rows can't be tagged in Excel files.");
        return;
      }
      const api = this.store.tab(tabId);
      const flipClicked = async (line: number): Promise<void> => {
        const tagged = (await this.native.taggedLines(t.fileId)).includes(line);
        await this.native.setTags(t.fileId, [line], !tagged);
        applied = true;
        await api.afterTagChange();
      };
      if (t.generation !== gen) {
        // A newer view: a selection is dropped; a click still flips its Line.
        if (clicked === null) return undo();
        try {
          await flipClicked(clicked);
        } catch (e) {
          await this.tagFailed(t, api, e, applied, undo);
        }
        return;
      }
      try {
        const merged = mergeRanges(ranges);
        // M20: a big selection (select-all on 2M rows) is flipped in Rust from the view's row ranges. Scanning
        // it here would fetch every page and send every Line back; below the limit the scan stays.
        if (merged.reduce((n, r) => n + r.last - r.first + 1, 0) > BULK_TAG_ROWS) {
          const changed = await this.native.toggleTags(t.fileId, gen, merged);
          applied = changed > 0;
          if (applied) await api.afterTagChange();
          else undo();
          return;
        }
        const rows = new Map<number, { line: number; tag: boolean }>();
        for (const r of merged) {
          for (const x of await api.cache.scanTags(r.first, r.last, gen)) if (x.data) rows.set(x.line, x);
        }
        const on = [...rows.values()].filter((x) => !x.tag).map((x) => x.line);
        const off = [...rows.values()].filter((x) => x.tag).map((x) => x.line);
        if (on.length) { await this.native.setTags(t.fileId, on, true); applied = true; }
        if (off.length) { await this.native.setTags(t.fileId, off, false); applied = true; }
        if (on.length || off.length) await api.afterTagChange();
        else undo();
      } catch (e) {
        // The scan found the view moved on: a click still flips its Line.
        if (!applied && clicked !== null && isStaleGeneration(e)) {
          try {
            await flipClicked(clicked);
          } catch (e2) {
            await this.tagFailed(t, api, e2, applied, undo);
          }
          return;
        }
        await this.tagFailed(t, api, e, applied, undo);
      }
    };
    return (this.tagChain = this.tagChain.then(run, run));
  }

  /** A tag job threw. With no confirmed set_tags the optimistic patch reverts. After one the engine
   * holds a change, so reverting would show the old tag next to the new one: the view rebuilds from the
   * engine instead (a failed rebuild leaves the patch, which matches what the engine confirmed). */
  private async tagFailed(t: TabState, api: ReturnType<AppStore["tab"]>, e: unknown, applied: boolean, undo: () => void): Promise<void> {
    if (applied) {
      try { await api.dispatchView({ type: "view.refresh" }); } catch { /* the patched pages stay */ }
    } else {
      undo();
    }
    if (isStaleGeneration(e)) return; // the view changed under the click: nothing was tagged
    this.hooks.onError(`${t.path}: ${e instanceof Error ? e.message : String(e)}`);
  }

  /** Tools ▸ Tag/untag selected rows (⌘T). */
  tagSelected(): Promise<void> {
    const t = this.store.activeTab;
    if (!t) return Promise.resolve();
    return this.tagRows(t.id, t.selection.ranges.map((r) => ({ first: r.row, last: r.row + r.height - 1 })), false);
  }

  /** Tools ▸ Select next tagged row (⌘N, D-9): from the focused row + 1, wrapping to row 0. */
  async selectNextTagged(): Promise<void> {
    const t = this.store.activeTab;
    if (!t) return;
    try {
      const api = this.store.tab(t.id);
      const row = await api.findTagged(t.selection.focus?.row ?? null);
      // The answer is for the generation asked about: a view that rebuilt since (a tag change, a sort)
      // puts another Line at that row index, so a stale answer is dropped .
      const now = this.store.getSnapshot().tabs.find((x) => x.id === t.id);
      if (!now || now.generation !== t.generation) return;
      const cell = row === null ? null : api.selectRow(row);
      if (cell) this.hooks.scrollTo(cell);
    } catch (e) {
      if (!isStaleGeneration(e)) this.hooks.onError(`${t.path}: ${e instanceof Error ? e.message : String(e)}`);
    }
  }

  // ---- menu commands ----
  private pushToggles(): void {
    void this.native.setToggles(this.toggles).catch(() => {});
    this.syncMenu();
  }

  private key(k: Partial<KeyInfo> & { key: string }): void {
    const t = this.store.activeTab;
    if (!t) return;
    const cols = displayColumns(t.columns).length;
    const to = this.store.tab(t.id).key({ shift: false, meta: false, ctrl: false, alt: false, ...k }, { cols, rows: t.rowCount, pageRows: 20 });
    if (to) this.hooks.scrollTo(to);
  }

  async onMenu(id: string): Promise<void> {
    // The export's save panel and its writing are modal: a menu command that changes the view or
    // closes the tab would make the export fail on a view that moved on, so none runs meanwhile.
    if (this.exporter.running) return;
    const t = this.store.activeTab;
    if (id.startsWith("tabs.open_file:")) {
      this.store.activate(id.slice("tabs.open_file:".length));
      return;
    }
    switch (id) {
      case "file.reopen": return this.reopenLast();
      case "file.session_save": await this.saveSession(); return;
      case "file.export_excel":
      case "file.export_csv": await this.exporter.run(FORMAT_OF_MENU[id]!); return;
      case "edit.copy": return this.copy();
      case "tools.copy_on_right_click":
        this.toggles.copyRightClick = !this.toggles.copyRightClick;
        this.store.setCopyOnRightClick(this.toggles.copyRightClick);
        return this.pushToggles();
      case "tools.copy_column_headers":
        this.toggles.copyColumnHeaders = !this.toggles.copyColumnHeaders;
        return this.pushToggles();
      case "tools.multiline_tabs":
        this.toggles.multilineTabs = !this.toggles.multilineTabs;
        this.store.setMultilineTabs(this.toggles.multilineTabs);
        return this.pushToggles();
      case "view.details_pane":
        this.toggles.detailsPane = !this.toggles.detailsPane;
        this.store.setDetailsPane(this.toggles.detailsPane);
        return this.pushToggles();
      case "view.debug_messages":
        this.debug = !this.debug;
        await this.native.setDebug(this.debug);
        this.syncMenu();
        return;
      case "tools.tag": return this.tagSelected();
      case "tools.next_tagged": return this.selectNextTagged();
      case "tools.reset_columns": if (t) this.store.tab(t.id).resetWidths(); return;
      case "tools.select_column_values": return this.key({ key: "a", shift: true, ...modifierKeys() });
      case "tools.select_first_row": return this.key({ key: "ArrowUp", ...modifierKeys() });
      case "tools.select_last_row": return this.key({ key: "ArrowDown", ...modifierKeys() });
      case "tools.select_first_column": return this.key({ key: "ArrowLeft", ...modifierKeys() });
      case "tools.select_last_column": return this.key({ key: "ArrowRight", ...modifierKeys() });
      case "tabs.close_tab": if (t) await this.store.closeTab(t.id); return;
      case "tabs.close_all": return this.closeAll();
      case "tools.datetime_format":
      case "tools.font":
      case "tools.font_size": this.hooks.onFormatPanel(); return;
      case "tools.clear_groups": if (t) await this.store.tab(t.id).dispatchView({ type: "group.clear" }); return;
      case "tools.collapse_groups": if (t) await this.store.tab(t.id).setAllGroupsExpanded(false); return;
      case "tools.expand_groups": if (t) await this.store.tab(t.id).setAllGroupsExpanded(true); return;
      case "tools.clear_filters": if (t) await clearFilters(this.store.tab(t.id)); return;
      case "tools.apply_value_filter":
        // With focus in the Details pane the focused field's value applies (F-15); otherwise the focused cell's.
        if (t && !(await applyDetailsPaneValue())) await applyValueAsFilter(this.store.tab(t.id));
        return;
      case "view.messages": this.hooks.onToggleMessages(); return;
      case "tools.global_format_rules": formatUi.open({ kind: "global" }); return;
      case "help.legend": formatUi.open({ kind: "legend" }); return;
      case "help.about":
      case "app.about": helpUi.open("about"); return;
      case "view.plugins": helpUi.open("plugins"); return;
      default: return; // ids this shell does not handle (grid and window commands go elsewhere)
    }
  }
}

/** Sorted, with overlapping and touching ranges joined, so a row is read once. */
export function mergeRanges(ranges: RowRange[]): RowRange[] {
  const out: RowRange[] = [];
  for (const r of [...ranges].sort((a, b) => a.first - b.first)) {
    const last = out[out.length - 1];
    if (last && r.first <= last.last + 1) last.last = Math.max(last.last, r.last);
    else out.push({ ...r });
  }
  return out;
}
