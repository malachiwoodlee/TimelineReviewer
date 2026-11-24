// The main window's side of the two extra windows: it opens Cell contents for a cell clicked twice
// (G-26), and keeps the super timeline Details window on the focused row (D-04). The windows
// themselves live in Rust (src-tauri/src/aux_windows.rs).

import { invoke } from "@tauri-apps/api/core";
import type { Backend } from "../backend/backend";
import { isStaleGeneration } from "../backend/backend";
import { displayColumns } from "../grid/columns";
import type { Cell } from "../grid/selection";
import type { AppStore, TabState } from "../shell/store";
import { subscribeNativeMenu } from "../shell/nativeMenu";
import { listenOwn } from "../shell/ownListen";
import type { DetailsEntry } from "./auxHost";
import { fetchDetailsRow } from "./paneModel";
import { detailsTitle } from "./superDetails";

/** SuperTimeline files get the Details window; every other file gets Cell contents (X17). */
const SUPER_TIMELINE = "TLEFileTimelines.SuperTimeline";

/** What the main window asks of Rust for the extra windows. */
export interface WindowsHost {
  openCellViewer(text: string): Promise<unknown>;
  showDetails(entry: DetailsEntry): Promise<void>;
  updateDetails(entry: DetailsEntry): Promise<void>;
  clearDetails(): Promise<void>;
  /** Previous record (false) or Next record (true) pressed in the Details window. */
  onNav(fn: (forward: boolean) => void): () => void;
}

export const tauriWindowsHost: WindowsHost = {
  openCellViewer: (text) => invoke("open_cell_viewer", { text }),
  showDetails: (entry) => invoke("show_details_window", { entry }),
  updateDetails: (entry) => invoke("update_details_window", { entry }),
  clearDetails: () => invoke("clear_details_window"),
  onNav(fn) {
    let off: (() => void) | null = null;
    let gone = false;
    void listenOwn<boolean>("details-nav", (e) => fn(e.payload)).then((u) => { if (gone) u(); else off = u; });
    return () => { gone = true; off?.(); };
  },
};

const isSuper = (t: TabState | null | undefined): boolean => t?.schema.fileType === SUPER_TIMELINE;

export class DetailsController {
  private stops: Array<() => void> = [];
  /** The tab the Details window is bound to (the super timeline it was opened on), or null while
   * the window is not up. The window follows that tab's focus whichever tab is active, and goes
   * away only when that tab closes. */
  private bound: string | null = null;
  /** What the window shows now, so an unrelated store change sends nothing. */
  private shownKey = "";
  /** Counts fetches, so a slow fetch for a row the focus has left never overwrites a newer one. */
  private fetchSeq = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    private readonly store: AppStore,
    private readonly backend: Backend,
    private readonly host: WindowsHost,
    private readonly scrollTo: (cell: Cell) => void,
    private readonly onError: (message: string) => void = () => {},
  ) {}

  start(): void {
    this.stops.push(
      subscribeNativeMenu((id) => { if (id === "tools.show_details") void this.showDetails(); }),
      this.store.subscribe(() => this.follow()),
      this.host.onNav((forward) => this.move(forward ? 1 : -1)),
    );
  }

  stop(): void {
    for (const s of this.stops.splice(0)) s();
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
  }

  /** The Details entry for view row `row` of `tab`: its title and every column's display text. */
  async entryFor(tab: TabState, row: number): Promise<DetailsEntry | null> {
    const rows = await fetchDetailsRow(this.backend, tab, row);
    if (rows.length === 0) return null;
    const values: Record<string, string> = {};
    for (const r of rows) values[r.column] = r.value;
    return { title: detailsTitle(values), values };
  }

  /** Tools ▸ Show Details (⌘D): the focused row of a super timeline tab. With no focused row
   * nothing happens. */
  async showDetails(row?: number): Promise<void> {
    const t = this.store.activeTab;
    if (!t || !isSuper(t)) return;
    const r = row ?? t.selection.focus?.row;
    if (r === undefined) return;
    const seq = ++this.fetchSeq;
    try {
      const e = await this.entryFor(t, r);
      if (!e || seq !== this.fetchSeq) return;
      this.bound = t.id;
      this.shownKey = this.keyOf(t, r);
      await this.host.showDetails(e);
    } catch (err) {
      if (!isStaleGeneration(err)) this.onError(`${t.path}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  /** A data cell was clicked twice (G-26). `col` is the grid's column, which counts the row
   * indicator as column 0. Super timeline rows open Details; every other file opens Cell contents
   * with the cell's display text. */
  async cellActivated(tabId: string, col: number, row: number): Promise<void> {
    const t = this.store.getSnapshot().tabs.find((x) => x.id === tabId);
    if (!t || col < 1 || row < 0) return;
    if (isSuper(t)) {
      await this.showDetails(row);
      return;
    }
    const column = displayColumns(t.columns)[col - 1];
    if (column === undefined) return;
    try {
      const rows = await fetchDetailsRow(this.backend, t, row);
      const text = rows.find((r) => r.column === column)?.value;
      if (text !== undefined) await this.host.openCellViewer(text);
    } catch (err) {
      if (!isStaleGeneration(err)) this.onError(`${t.path}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  private keyOf(t: TabState, row: number): string {
    return `${t.id}:${t.generation}:${row}`;
  }

  /** The store changed: keep the window on the bound tab's focused row, or hide it when that tab
   * has closed. Switching to another tab leaves the window as it is. */
  private follow(): void {
    if (this.bound === null || this.timer) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.sync();
    }, 0);
  }

  private async sync(): Promise<void> {
    const id = this.bound;
    const t = id === null ? undefined : this.store.getSnapshot().tabs.find((x) => x.id === id);
    if (!t) {
      this.bound = null;
      this.shownKey = "";
      this.fetchSeq++;
      await this.host.clearDetails().catch(() => {});
      return;
    }
    const row = t.selection.focus?.row;
    if (row === undefined) return;
    const key = this.keyOf(t, row);
    if (key === this.shownKey) return;
    this.shownKey = key;
    const seq = ++this.fetchSeq;
    try {
      const e = await this.entryFor(t, row);
      if (e && seq === this.fetchSeq && this.bound === t.id) await this.host.updateDetails(e);
    } catch (err) {
      if (!isStaleGeneration(err)) this.onError(`${t.path}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }

  /** Previous record and Next record: the focus of the bound tab (the active super timeline when
   * none is bound) moves to the row before or after the focused one. The grid scrolls only when
   * that tab is the one on screen. */
  private move(by: -1 | 1): void {
    const active = this.store.activeTab;
    const bound = this.bound === null ? undefined : this.store.getSnapshot().tabs.find((x) => x.id === this.bound);
    const t = bound ?? (active && isSuper(active) ? active : undefined);
    if (!t) return;
    const row = t.selection.focus?.row;
    if (row === undefined) return;
    const next = row + by;
    if (next < 0 || next >= t.rowCount) return;
    const cell = this.store.tab(t.id).selectRow(next);
    if (cell && active?.id === t.id) this.scrollTo(cell);
  }
}

