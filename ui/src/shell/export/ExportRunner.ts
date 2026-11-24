// File ▸ Export ▸ Excel and CSV (SPEC E-01 to E-05). Rust runs the whole sequence (no-rows message,
// save panel, export, result message); this class gathers what the export covers (the active tab's
// visible columns in display order, group levels included, at its current view generation) and tracks progress for the
// sheet. The sheet stands in for TLE's modal export (the work runs off the main thread here, and the
// sheet blocks the window as TLE's frozen UI did). TLE shows nothing for a short export, so the
// sheet's delay starts when Rust reports that writing began (after the save panel), never at the
// menu click: time in the panel does not count, and a panel Cancel never shows the sheet.

import type { ExportFormat, ExportOutcome, Native } from "../../backend/tauri";
import { dataColumns, titleOf } from "../../grid/columns";
import type { AppStore } from "../store";

/** What the progress sheet shows: the rows written of the rows Rust will write. */
export interface ExportProgress { rows: number; total: number }

/** An export shorter than this, from the moment writing starts, never shows the sheet. */
export const SHEET_DELAY_MS = 400;

export const FORMAT_OF_MENU: Record<string, ExportFormat> = { "file.export_excel": "xlsx", "file.export_csv": "csv" };

export class ExportRunner {
  private busy = false;
  private state: ExportProgress = { rows: 0, total: 0 };
  private shown = false;
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    private readonly store: AppStore,
    private readonly native: Native,
    /** Called with the sheet's state, and with null when it should go away. */
    private readonly onProgress: (p: ExportProgress | null) => void,
    private readonly onError: (message: string) => void,
    private readonly delayMs = SHEET_DELAY_MS,
  ) {}

  get running(): boolean {
    return this.busy;
  }

  /** Exports the active tab's view. Resolves with how it ended; null when there was nothing to do
   * (no tab, or an export already running). */
  async run(format: ExportFormat): Promise<ExportOutcome | null> {
    const tab = this.store.activeTab;
    if (!tab || this.busy) return null;
    this.busy = true;
    this.state = { rows: 0, total: 0 };
    this.shown = false;
    try {
      return await this.native.exportView(
        {
          fileId: tab.fileId,
          generation: tab.generation,
          format,
          // Rust knows Line and Tag by their titles, as for copy.
          // Group levels stay in: an export never drops a column's values, so a grouped column is
          // written at the place it has when nothing is grouped.
          columns: dataColumns(tab.columns).map(titleOf),
          visibleRows: tab.rowCount,
        },
        (e) => {
          if (e.event === "started") {
            this.state = { rows: 0, total: e.total };
            if (!this.timer) this.timer = setTimeout(() => { this.shown = true; this.push(); }, this.delayMs);
          } else {
            this.state = { ...this.state, rows: e.rows };
            this.push();
          }
        },
      );
    } catch (e) {
      this.onError(e instanceof Error ? e.message : String(e));
      return null;
    } finally {
      if (this.timer) clearTimeout(this.timer);
      this.timer = null;
      this.busy = false;
      if (this.shown) this.onProgress(null);
      this.shown = false;
    }
  }

  private push(): void {
    if (this.shown) this.onProgress({ ...this.state });
  }
}
