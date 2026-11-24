// App state: a small store read through useSyncExternalStore (SPEC section 3.13), no state library.
// `AppStore` holds the tabs; each tab has a `TabApi` that the grid, the header menu, and the side
// panes call. Page caches live outside the snapshot (they change at scroll rate, not render rate).

import type { Backend, LayoutOpen } from "../backend/backend";
import {
  BEST_FIT_MAX_ROWS, LINE, TAG, bestFitWidth, displayColumns, hideColumn, initColumns, moveColumn, pinColumn,
  requestColumns, resetWidths, resizeColumn, searchColumns, setFirstPinned, setGrouped, setWidths, showColumn, titleOf, unpinColumn,
  type ColumnState, type Measure,
} from "../grid/columns";
import { isMultilineColumn } from "../grid/cells";
import { gridFont } from "../grid/font";
import { PageCache, type PageData } from "../grid/pageCache";
import {
  EMPTY_SELECTION, click as selClick, navigate, selectCell, type Cell, type GridDims, type KeyInfo, type SelectionState,
} from "../grid/selection";
import { decodeTallRows } from "../ipc/decode";
import type { FileSchema, TallRows, ViewState } from "../ipc/types";
import { IpcRejection, isStaleGeneration } from "../backend/backend";
import { EMPTY_VIEW, reduceView, type ViewAction } from "./extensions";

export interface TabState {
  id: string;
  title: string;
  /** Full path, shown in the status bar (G-21). */
  path: string;
  fileId: number;
  schema: FileSchema;
  columns: ColumnState;
  view: ViewState;
  generation: number;
  /** Rows in the current view. */
  rowCount: number;
  /** Rows in the file, before any filter. */
  totalRows: number;
  /** X6: tall rows per `*Zone*` column for `generation` (SPEC 3.13 row heights). Lands in the same
   * patch as the generation and row count, so heights are known before the view's first draw. Never
   * derived from the page cache. A column shown later is fetched on demand and added here. */
  tall: Record<string, TallRows>;
  selection: SelectionState;
  error: string | null;
}

/** O-09: what the wait sheet shows while files load. `name` is the file loading now; `waiting` counts
 * the ones queued behind it; `bytesDone` and `bytesTotal` come from the engine's IngestProgress
 * (0 until the first event, so the sheet shows an indeterminate bar). */
export interface LoadingState {
  name: string;
  waiting: number;
  bytesDone: number;
  bytesTotal: number;
}

export interface AppState {
  tabs: TabState[];
  /** The wait sheet's state; null when nothing is loading . */
  loading: LoadingState | null;
  activeId: string | null;
  /** Wrap the tab strip onto several lines instead of scrolling it. */
  multilineTabs: boolean;
  /** Ids of the open side panes (SidePaneHost). */
  openPanes: string[];
  /** X4: default OFF. When on, a secondary click in the grid copies the selection with headers. */
  copyOnRightClick: boolean;
  /** View ▸ Details pane (D-01): default OFF; the controller keeps it with the settings file. */
  detailsPane: boolean;
}

export type TabEvent = "page" | "reset";

/** Inclusive view rows. */
export interface RowRange { first: number; last: number }

/** T-08: with Tag in the sort, a group, the find text, the filter, or tagged-only, a tag change moves
 * rows, so the view rebuilds. Otherwise only the cached cells change. Conservative: any filter that
 * names a tag column counts. */
export function viewDependsOnTags(v: ViewState): boolean {
  if (v.taggedOnly || v.find || v.groups.length) return true;
  if (v.sort.some((s) => s.field === TAG || s.field.toLowerCase() === "tag")) return true;
  return v.filter ? /"(__tag|tag)"/i.test(JSON.stringify(v.filter)) : false;
}

/** The commands a tab exposes to the grid, the header menu, and panes. */
export interface TabApi {
  readonly id: string;
  readonly cache: PageCache;
  readonly state: TabState;
  dispatchView(action: ViewAction): Promise<void>;
  /** Opens or closes the group row at view `row` (R-03). A no-op without engine support or on a stale view. */
  setGroupExpandedAt(row: number, expanded: boolean): Promise<void>;
  /** Tools ▸ Collapse all groups (⌘K) and Expand all groups (⇧⌘M) (R-05). */
  setAllGroupsExpanded(expanded: boolean): Promise<void>;
  resizeColumn(name: string, width: number): void;
  moveColumn(from: number, to: number): void;
  hideColumn(name: string): void;
  showColumn(name: string): void;
  pinColumn(name: string): void;
  unpinColumn(name: string): void;
  /** Search options popover, First Pinned Column (G-11, X16): pin from the left edge through `name`; null clears. */
  setFirstPinned(name: string | null): void;
  resetWidths(): void;
  /** Best Fit for one column, a list of columns, or all shown columns (G-09, L-04). */
  bestFit(name: string | string[] | null, auto?: boolean): Promise<void>;
  setSelection(sel: SelectionState): void;
  clickCell(c: Cell, mods: { shift: boolean; meta: boolean; ctrl?: boolean }): void;
  /** Grid keys; returns the cell to scroll to, or null when the key is not a grid key. */
  key(k: KeyInfo, dims: GridDims): Cell | null | undefined;
  /** The grid reports what rows it shows, for prefetch and Best Fit. */
  visibleRows(first: number, last: number): void;
  listen(fn: (e: TabEvent) => void): () => void;
  togglePane(id: string): void;
  /** G-16 / X10: select Line `line` if the current view shows it and return the cell to scroll to; null (and no change) if not. */
  goToLine(line: number): Promise<Cell | null>;
  /** Tag checkbox click or Tools ▸ Tag: flips the tag of each row in `ranges` (inclusive view rows). */
  tagRows(ranges: RowRange[]): Promise<void>;
  /** Tools ▸ Tag, Next tagged: the cached pages and, when the view depends on tags, the view itself
   * refresh after the engine's tags changed. */
  afterTagChange(): Promise<void>;
  /** The engine's format rules now style rows differently with the view unchanged (a Unique or
   * Duplicate set finished building): the cached pages are fetched again. */
  refreshStyles(): Promise<void>;
  /** The tab's source stopped (R-C, R-D): the cached pages are dropped, so the grid stops showing
   * rows the engine says can't be shown. */
  dropPages(): void;
  /** The first tagged row after `afterRow` (from the top when null), wrapping to row 0, or null. The engine finds it. */
  findTagged(afterRow: number | null): Promise<number | null>;
  /** Selects the cell of `row` in the focused column (or the first) and returns it. */
  selectRow(row: number): Cell | null;
  /** A secondary mouse-down on a data cell. Copies only when copy-on-right-click is on; shows no feedback (X4). */
  rightDown(): void;
}

let measureText: Measure | null = null;
let measureFont = "";
let measureInjected = false;
function defaultMeasure(font = gridFont()): Measure {
  // The measurer follows the grid font (G-24); a test's injected one stays.
  if (measureText && (measureInjected || measureFont === font)) return measureText;
  measureFont = font;
  let ctx: CanvasRenderingContext2D | null = null;
  try {
    ctx = typeof document !== "undefined" ? document.createElement("canvas").getContext("2d") : null;
  } catch {
    ctx = null;
  }
  if (ctx) ctx.font = font;
  const m: Measure = ctx && ctx.measureText("x").width > 0 ? (t) => ctx!.measureText(t).width : (t) => t.length * 7;
  return (measureText = m);
}
/** Tests inject a deterministic text measurer. */
export function setMeasure(m: Measure | null): void {
  measureText = m;
  measureInjected = m !== null;
}

type Listener = () => void;

export class AppStore {
  private snap: AppState = { tabs: [], activeId: null, loading: null, multilineTabs: false, openPanes: [], copyOnRightClick: false, detailsPane: false };
  private listeners = new Set<Listener>();
  private caches = new Map<string, PageCache>();
  private tabListeners = new Map<string, Set<(e: TabEvent) => void>>();
  private visible = new Map<string, [number, number]>();
  private seq = 0;
  /** `generation:column` fetches in flight, so a column shown twice asks once. */
  private tallInflight = new Set<string>();

  /** M10 wires this to the Rust copy builder (SPEC 3.14: copy never crosses IPC as cells). */
  onCopy: ((tabId: string, opts: { headers: boolean }) => void) | null = null;
  /** M14: the controller wires this to the engine's `set_tags` (the store has no native access). */
  onTag: ((tabId: string, ranges: RowRange[]) => Promise<void>) | null = null;
  /** M15: the controller fetches the file's format-rule style table here, so the first page draws styled. */
  onFileOpened: ((fileId: number) => Promise<void>) | null = null;

  constructor(readonly backend: Backend) {}

  setCopyOnRightClick(on: boolean): void {
    this.set({ copyOnRightClick: on });
  }

  setDetailsPane(on: boolean): void {
    if (on !== this.snap.detailsPane) this.set({ detailsPane: on });
  }

  // ---- useSyncExternalStore ----
  subscribe = (fn: Listener): (() => void) => {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  };
  getSnapshot = (): AppState => this.snap;

  private set(next: Partial<AppState>): void {
    this.snap = { ...this.snap, ...next };
    for (const l of this.listeners) l();
  }
  private patchTab(id: string, f: (t: TabState) => TabState): void {
    this.set({ tabs: this.snap.tabs.map((t) => (t.id === id ? f(t) : t)) });
  }
  private emit(id: string, e: TabEvent): void {
    for (const l of this.tabListeners.get(id) ?? []) l(e);
  }

  // ---- loading feedback (O-09, ) ----
  /** Paths awaiting or in a load, in open order; the head is the one loading. */
  private loads: string[] = [];
  private progress = { bytesDone: 0, bytesTotal: 0 };

  private syncLoading(): void {
    const head = this.loads[0];
    this.set({
      loading: head === undefined ? null : {
        name: head.split("/").pop() || head,
        waiting: this.loads.length - 1,
        ...this.progress,
      },
    });
  }

  /** Shows the wait sheet for `paths` now, before any ingest work starts. Each `openFile(path,
   * { queued: true })` retires one. */
  queueLoads(paths: string[]): void {
    if (paths.length === 0) return;
    this.loads.push(...paths);
    this.syncLoading();
  }

  /** Retires the queued load of `path` and queues `paths` at its position, so the sheet never blinks
   * off and the waiting files stay behind the files that replace it. */
  replaceLoad(path: string, paths: string[]): void {
    const i = this.loads.indexOf(path);
    if (i < 0) this.loads.push(...paths);
    else this.loads.splice(i, 1, ...paths);
    this.progress = { bytesDone: 0, bytesTotal: 0 };
    this.syncLoading();
  }

  /** The engine's IngestProgress for the load in flight. */
  setLoadProgress(bytesDone: number, bytesTotal: number): void {
    if (this.loads.length === 0) return;
    this.progress = { bytesDone, bytesTotal };
    this.syncLoading();
  }

  /** Retires one queued load of `path` (a finished or failed open). */
  endLoad(path: string): void {
    const i = this.loads.indexOf(path);
    if (i >= 0) this.loads.splice(i, 1);
    this.progress = { bytesDone: 0, bytesTotal: 0 };
    this.syncLoading();
  }

  // ---- tabs ----
  get activeTab(): TabState | null {
    return this.snap.tabs.find((t) => t.id === this.snap.activeId) ?? null;
  }

  /** Fetches the tall rows of `columns` for `generation`. Resolves `{}` when the backend has no
   * `fetchTallRows` (every row stays one line). Rejects only with a stale generation. */
  private async loadTall(fileId: number, generation: number, columns: string[]): Promise<Record<string, TallRows>> {
    if (columns.length === 0 || !this.backend.fetchTallRows) return {};
    const buf = await this.backend.fetchTallRows({ fileId, generation, columns });
    const lists = decodeTallRows(buf, columns.length);
    return Object.fromEntries(columns.map((c, i) => [c, lists[i]!]));
  }

  /** `queued`: the caller already called `queueLoads` for this path. Every other caller (Reopen last
   * closed, tests) gets its wait sheet here, before the backend is asked. */
  async openFile(path: string, opts: { queued?: boolean } = {}): Promise<string> {
    if (!opts.queued) this.queueLoads([path]);
    try {
      return await this.loadFile(path);
    } finally {
      this.endLoad(path);
    }
  }

  private async loadFile(path: string): Promise<string> {
    const schema = await this.backend.openFile({ path });
    const id = `tab${++this.seq}`;
    let columns = initColumns(schema);
    let view = EMPTY_VIEW;
    // The layout's widths, pinned column, sort, and groups (L-01, L-03, G-11). Columns it names no
    // width for get Best Fit once the tab has rows (L-04).
    let bestFit: string[] = [];
    let opened: LayoutOpen | null = null;
    try { opened = (await this.backend.layoutOpen?.(schema.fileId)) ?? null; } catch { /* the grid starts plain */ }
    if (opened) {
      const byName = new Map(columns.order.map((n) => [n.toLowerCase(), n]));
      const known = (n: string): string | undefined => byName.get(n.toLowerCase());
      // The layout names Line and Tag as columns of their own (colLine, colTag); the grid knows them
      // by their wire names. Their widths and a sort on either apply.
      const wire = (n: string): string => (n.toLowerCase() === "line" ? LINE : n.toLowerCase() === "tag" ? TAG : n);
      const widths: Record<string, number> = {};
      for (const [n, w] of Object.entries(opened.widths)) {
        const c = known(wire(n));
        if (c !== undefined) widths[c] = w;
      }
      columns = setWidths(columns, widths);
      // A file with no layout at all (a generic CSV) best-fits every column, Line and Tag included; a
      // layout leaves those two to its own widths.
      const noLayout = Object.keys(opened.widths).length === 0 && opened.view.sort.length === 0 && opened.view.groups.length === 0 && opened.firstPinned === null;
      bestFit = columns.order.filter((n) => (noLayout || (n !== LINE && n !== TAG)) && widths[n] === undefined);
      const sort = opened.view.sort.flatMap((s) => { const c = known(wire(s.field)); return c === undefined ? [] : [{ ...s, field: c }]; });
      const groups = opened.view.groups.flatMap((g) => { const c = known(g); return c === undefined ? [] : [c]; });
      view = { ...EMPTY_VIEW, sort, groups };
      const pinned = opened.firstPinned === null ? undefined : columns.order.find((n) => titleOf(n) === opened!.firstPinned);
      if (pinned !== undefined) columns = setFirstPinned(columns, pinned);
    }
    let ready;
    try {
      ready = await this.backend.setViewState({ fileId: schema.fileId, view });
    } catch (e) {
      if (view === EMPTY_VIEW) throw e;
      view = EMPTY_VIEW; // a layout sort or group the engine refuses: open unsorted
      ready = await this.backend.setViewState({ fileId: schema.fileId, view });
    }
    columns = setGrouped(columns, view.groups);
    let tall: Record<string, TallRows> = {};
    let tallError: string | null = null;
    try {
      tall = await this.loadTall(schema.fileId, ready.generation, displayColumns(columns).filter(isMultilineColumn));
    } catch (e) {
      tallError = String(e); // rows stay one line; the tab shows the error
    }
    try { await this.onFileOpened?.(schema.fileId); } catch { /* cells draw unstyled */ }
    const cache = new PageCache({
      backend: this.backend,
      fileId: schema.fileId,
      onPage: () => this.emit(id, "page"),
      onError: (e) => this.patchTab(id, (t) => ({ ...t, error: String(e) })),
    });
    cache.setColumns(requestColumns(columns));
    cache.reset(ready.generation, ready.rowCount);
    this.caches.set(id, cache);
    const tab: TabState = {
      id, title: path.split("/").pop() || path, path, fileId: schema.fileId, schema, columns, view,
      generation: ready.generation, rowCount: ready.rowCount, totalRows: ready.rowCount, tall,
      selection: EMPTY_SELECTION, error: tallError,
    };
    this.set({ tabs: [...this.snap.tabs, tab], activeId: id });
    if (bestFit.length > 0) void this.tab(id).bestFit(bestFit, true).catch(() => { /* the default widths stay */ });
    return id;
  }

  async closeTab(id: string): Promise<void> {
    const t = this.snap.tabs.find((x) => x.id === id);
    if (!t) return;
    const idx = this.snap.tabs.indexOf(t);
    const tabs = this.snap.tabs.filter((x) => x.id !== id);
    this.caches.delete(id);
    this.tabListeners.delete(id);
    this.visible.delete(id);
    const activeId = this.snap.activeId === id ? (tabs[Math.min(idx, tabs.length - 1)]?.id ?? null) : this.snap.activeId;
    this.set({ tabs, activeId });
    try {
      await this.backend.closeFile(t.fileId);
    } catch (e) {
      // The engine may have dropped the file already (an uncaught session error closes every doc):
      // the tab is gone either way.
      if (!(e instanceof IpcRejection && e.error.kind === "unknownFile")) throw e;
    }
  }

  activate(id: string): void {
    if (this.snap.tabs.some((t) => t.id === id)) this.set({ activeId: id });
  }
  setMultilineTabs(on: boolean): void {
    this.set({ multilineTabs: on });
  }
  togglePane(id: string): void {
    const open = this.snap.openPanes;
    this.set({ openPanes: open.includes(id) ? open.filter((p) => p !== id) : [...open, id] });
  }

  // ---- per-tab API ----
  tab(id: string): TabApi {
    const store = this;
    const get = (): TabState => {
      const t = store.snap.tabs.find((x) => x.id === id);
      if (!t) throw new Error(`no tab ${id}`);
      return t;
    };
    const cache = this.caches.get(id);
    if (!cache) throw new Error(`no tab ${id}`);
    const setCols = (f: (c: ColumnState) => ColumnState, refetch = false): void => {
      const shownBefore = [...searchColumns(get().columns)].sort().join("\0");
      store.patchTab(id, (t) => ({ ...t, columns: f(t.columns) }));
      cache.setColumns(requestColumns(get().columns));
      // S-05: search covers the visible columns (group levels included), so the engine learns each
      // change and an applied search runs again over the new set.
      const shown = searchColumns(get().columns);
      if (store.backend.setVisibleColumns && [...shown].sort().join("\0") !== shownBefore) {
        const fileId = get().fileId;
        void store.backend.setVisibleColumns(fileId, shown).then(
          () => {
            const t = store.snap.tabs.find((x) => x.id === id); // the tab may have closed meanwhile
            return t?.view.find ? api.dispatchView({ type: "view.refresh" }) : undefined;
          },
          (e) => { if (!isStaleGeneration(e) && !(e instanceof IpcRejection && e.error.kind === "unknownFile")) store.patchTab(id, (t) => ({ ...t, error: String(e) })); },
        );
      }
      ensureTall();
      if (refetch || cache.size === 0) {
        store.emit(id, "reset");
        const v = store.visible.get(id);
        if (v) cache.visibleChanged(v[0], v[1]);
      }
    };
    // A Zone column shown after the view loaded: fetch its tall rows once, then patch them in. The
    // grid rebuilds its index and keeps the top row in place (Grid.tsx anchor restore).
    const ensureTall = (): void => {
      const t = get();
      const gen = t.generation;
      const missing = displayColumns(t.columns).filter((c) => isMultilineColumn(c) && !(c in t.tall) && !store.tallInflight.has(`${gen}:${c}`));
      if (missing.length === 0 || !store.backend.fetchTallRows) return;
      const keys = missing.map((c) => `${gen}:${c}`);
      for (const k of keys) store.tallInflight.add(k);
      store.loadTall(t.fileId, gen, missing).then(
        (got) => {
          for (const k of keys) store.tallInflight.delete(k);
          if (!store.snap.tabs.some((x) => x.id === id) || get().generation !== gen) return;
          store.patchTab(id, (x) => ({ ...x, tall: { ...x.tall, ...got } }));
        },
        (e) => {
          for (const k of keys) store.tallInflight.delete(k);
          if (isStaleGeneration(e) || !store.snap.tabs.some((x) => x.id === id)) return;
          store.patchTab(id, (x) => ({ ...x, error: String(e) }));
        },
      );
    };
    // An expand or collapse takes a new generation with a new row count and the same view: the pages,
    // the tall rows, and the row count land together, and the grid keeps its top row (Grid.tsx).
    const expandLanded = async (run: () => Promise<{ generation: number; rowCount: number }>): Promise<void> => {
      let ready: { generation: number; rowCount: number };
      try {
        ready = await run();
      } catch (e) {
        // A stale generation: the view moved on, or a build is replacing it; the click does nothing.
        if (isStaleGeneration(e) || (e instanceof IpcRejection && e.error.kind === "unknownFile")) return;
        store.patchTab(id, (t) => ({ ...t, error: String(e) }));
        return;
      }
      if (ready.generation <= get().generation) return;
      let tall: Record<string, TallRows>;
      try {
        tall = await store.loadTall(get().fileId, ready.generation, displayColumns(get().columns).filter(isMultilineColumn));
      } catch (e) {
        if (isStaleGeneration(e)) return;
        store.patchTab(id, (t) => ({ ...t, error: String(e) }));
        return;
      }
      if (ready.generation <= get().generation) return;
      cache.reset(ready.generation, ready.rowCount);
      store.patchTab(id, (t) => ({ ...t, generation: ready.generation, rowCount: ready.rowCount, tall }));
      store.emit(id, "reset");
      const v = store.visible.get(id);
      if (v) cache.visibleChanged(v[0], v[1]);
    };
    const api: TabApi = {
      id,
      cache,
      get state() { return get(); },
      async dispatchView(action) {
        const view = reduceView(get().view, action);
        const ready = await store.backend.setViewState({ fileId: get().fileId, view });
        if (ready.generation <= get().generation) return; // a newer view already landed
        // The tall rows come with the view: the new generation, row count, and heights land in one
        // patch, so the grid never draws the new rows with the old heights (X6).
        // Group levels leave the grid's columns (R-01): they change with the view, in the same patch.
        const shownNow = setGrouped(get().columns, view.groups);
        let tall: Record<string, TallRows>;
        try {
          tall = await store.loadTall(get().fileId, ready.generation, displayColumns(shownNow).filter(isMultilineColumn));
        } catch (e) {
          if (isStaleGeneration(e)) return; // a newer view superseded this one
          store.patchTab(id, (t) => ({ ...t, error: String(e) }));
          return;
        }
        if (ready.generation <= get().generation) return;
        const columns = setGrouped(get().columns, view.groups);
        cache.setColumns(requestColumns(columns));
        cache.reset(ready.generation, ready.rowCount);
        store.patchTab(id, (t) => ({ ...t, view, columns: setGrouped(t.columns, view.groups), generation: ready.generation, rowCount: ready.rowCount, tall }));
        store.emit(id, "reset");
        const v = store.visible.get(id);
        if (v) cache.visibleChanged(v[0], v[1]);
      },
      setGroupExpandedAt: (row, expanded) => {
        const t = get();
        const call = store.backend.setGroupExpandedAt;
        return call ? expandLanded(() => call.call(store.backend, { fileId: t.fileId, generation: t.generation, row, expanded })) : Promise.resolve();
      },
      setAllGroupsExpanded: (expanded) => {
        const t = get();
        const call = store.backend.setAllGroupsExpanded;
        return call ? expandLanded(() => call.call(store.backend, { fileId: t.fileId, generation: t.generation, expanded })) : Promise.resolve();
      },
      resizeColumn: (n, w) => setCols((c) => resizeColumn(c, n, w)),
      moveColumn: (a, b) => setCols((c) => moveColumn(c, a, b)),
      hideColumn: (n) => setCols((c) => hideColumn(c, n)),
      showColumn: (n) => setCols((c) => showColumn(c, n)),
      pinColumn: (n) => setCols((c) => pinColumn(c, n)),
      unpinColumn: (n) => setCols((c) => unpinColumn(c, n)),
      setFirstPinned: (n) => setCols((c) => setFirstPinned(c, n)),
      resetWidths: () => setCols((c) => resetWidths(c)),
      async bestFit(name, auto = false) {
        const cols = get().columns;
        const names = Array.isArray(name) ? name : name ? [name] : displayColumns(cols);
        const texts = new Map<string, string[]>(names.map((n) => [n, []]));
        const take = (p: PageData, from: number, to: number) => {
          for (let i = from; i < to; i++) {
            for (const n of names) {
              const s = n === LINE ? String(p.line(i)) : n === TAG ? "" : p.text(n, i);
              if (s !== undefined && s !== "") texts.get(n)!.push(s.replace(/\r\n|\r|\n/g, " "));
            }
          }
        };
        const v = store.visible.get(id);
        if (v) {
          for (let r = v[0]; r <= v[1]; r++) {
            const hit = cache.locate(r);
            if (hit) take(hit.page, hit.i, hit.i + 1);
          }
        }
        for (const p of await cache.sample(BEST_FIT_MAX_ROWS)) take(p, 0, p.count);
        const measure = defaultMeasure();
        const widths: Record<string, number> = {};
        // The sample above is async. Only the automatic (open-time) Best Fit yields: it runs for seconds on
        // a big file, so a column whose width changed meanwhile (a drag, or an explicit Best Fit that
        // landed first) is newer than its measurement and keeps that width; the rest still fit. An
        // explicit Best Fit always applies.
        const now = get().columns.widths;
        for (const n of names) {
          if (!auto || now[n] === cols.widths[n]) widths[n] = n === TAG ? 44 : bestFitWidth(titleOf(n), texts.get(n)!, measure);
        }
        setCols((c) => setWidths(c, widths));
      },
      setSelection: (sel) => store.patchTab(id, (t) => ({ ...t, selection: sel })),
      clickCell: (c, mods) => store.patchTab(id, (t) => ({ ...t, selection: selClick(t.selection, c, mods) })),
      key(k, dims) {
        const r = navigate(get().selection, k, dims);
        if (!r.handled) return undefined;
        store.patchTab(id, (t) => ({ ...t, selection: r.selection }));
        return r.scrollTo;
      },
      visibleRows(first, last) {
        store.visible.set(id, [first, last]);
        cache.visibleChanged(first, last);
      },
      listen(fn) {
        let s = store.tabListeners.get(id);
        if (!s) store.tabListeners.set(id, (s = new Set()));
        s.add(fn);
        return () => s!.delete(fn);
      },
      togglePane: (p) => store.togglePane(p),
      async goToLine(line) {
        if (!Number.isInteger(line) || line < 1) return null;
        const t0 = get();
        let row: number | null;
        try {
          if (store.backend.locateLine) {
            row = await store.backend.locateLine({ fileId: t0.fileId, generation: t0.generation, line });
          } else {
            const v = t0.view;
            const plain = !v.filter && !v.sort.length && !v.groups.length && !v.find && !v.taggedOnly;
            row = plain && line <= t0.rowCount ? line - 1 : null;
          }
        } catch {
          return null; // a stale view or a closed file: silent, like a hidden line
        }
        if (row === null || row < 0 || row >= get().rowCount || get().generation !== t0.generation) return null;
        const cell = { col: get().selection.focus?.col ?? 0, row };
        store.patchTab(id, (t) => ({ ...t, selection: selectCell(cell) }));
        return cell;
      },
      tagRows: (ranges) => store.onTag?.(id, ranges) ?? Promise.resolve(),
      async afterTagChange() {
        if (viewDependsOnTags(get().view)) await api.dispatchView({ type: "view.refresh" });
        else await cache.refresh(store.visible.get(id));
      },
      async refreshStyles() {
        await cache.refresh(store.visible.get(id));
      },
      dropPages: () => cache.dropPages(),
      async findTagged(afterRow) {
        const t = get();
        if (t.rowCount === 0 || !store.backend.nextTagged) return null;
        // The engine walks the view from the focus and stops at the first hit; the generation guard
        // makes a view that moved on reject as stale .
        return store.backend.nextTagged({ fileId: t.fileId, generation: t.generation, afterRow });
      },
      selectRow(row) {
        if (row < 0 || row >= get().rowCount) return null;
        const cell = { col: get().selection.focus?.col ?? 0, row };
        store.patchTab(id, (t) => ({ ...t, selection: selectCell(cell) }));
        return cell;
      },
      rightDown() {
        if (store.snap.copyOnRightClick) store.onCopy?.(id, { headers: true });
      },
    };
    return api;
  }
}
