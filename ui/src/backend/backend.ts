// The UI's view of the Rust side (SPEC section 3.14). M8 builds against `MockBackend`; M10 supplies
// a Tauri-invoke implementation of this same interface. Request and response shapes come from
// ../ipc/types.ts (read-only here: the contract is frozen).

import type {
  FetchPageRequest, FetchTallRowsRequest, FileSchema, FindMode, FindQuery, IpcError, OpenFileRequest, SetViewStateRequest, ViewReady,
  ViewState,
} from "../ipc/types";

/** What a rejected backend call carries: the wire `IpcError`. */
export class IpcRejection extends Error {
  constructor(public readonly error: IpcError) {
    super(error.kind === "failed" ? error.message : error.kind);
  }
}

export const isStaleGeneration = (e: unknown): boolean =>
  e instanceof IpcRejection && e.error.kind === "staleGeneration";

/** Go to line #: where Line `line` sits in the current view. Not in the frozen M3 contract; M10 adds it. */
export interface LocateLineRequest { fileId: number; generation: number; line: number }

/** Select next tagged row (T-03): the engine finds it, so no row crosses IPC. */
export interface NextTaggedRequest { fileId: number; generation: number; afterRow: number | null }

/** F3 and Shift+F3 in Search mode (S-03): the engine finds the next matching row of the view. */
export interface NextMatchRequest { fileId: number; generation: number; fromRow: number | null; backward: boolean }

export interface Backend {
  openFile(req: OpenFileRequest): Promise<FileSchema>;
  /** Applies a view state; returns the new generation and row count. */
  setViewState(req: SetViewStateRequest): Promise<ViewReady>;
  /** One Arrow IPC stream message (the page format of SPEC section 3.14). Rejects with
   * `IpcRejection({kind:"staleGeneration"})` when `req.generation` is not the current one. */
  fetchPage(req: FetchPageRequest): Promise<ArrayBuffer>;
  /** The tall rows per requested `*Zone*` column: one binary message (layout in `decodeTallRows`).
   * Called after each `setViewState` and before the first draw (SPEC section 3.13). Rejects with
   * `staleGeneration` for an old generation. Optional until the engine has it (M9/M10): without it
   * every row is one line. */
  fetchTallRows?(req: FetchTallRowsRequest): Promise<ArrayBuffer>;
  closeFile(fileId: number): Promise<void>;
  /** The row of a Line in the current view (G-16), or null when the view does not show it (X10).
   * Optional until the Rust side has it; without it the store only resolves unsorted, unfiltered views. */
  locateLine?(req: LocateLineRequest): Promise<number | null>;
  /** The view row of the first tagged data row after `afterRow` (from the top when null), wrapping to row 0;
   * null when no row of the view is tagged. Rejects with `staleGeneration` for an old generation. */
  nextTagged?(req: NextTaggedRequest): Promise<number | null>;
  /** The view row of the next (or previous) row matching the view's Search-mode query, wrapping; null
   * when nothing matches. Rejects with `staleGeneration` for an old generation. */
  nextMatch?(req: NextMatchRequest): Promise<number | null>;
  /** Opens or closes the group row at view row `row`; returns the new generation and row count. Rejects with
   * `staleGeneration` for an old generation or while a view build is in flight. Optional: the mock has no groups. */
  setGroupExpandedAt?(req: { fileId: number; generation: number; row: number; expanded: boolean }): Promise<ViewReady>;
  /** Collapse all groups or expand all. */
  setAllGroupsExpanded?(req: { fileId: number; generation: number; expanded: boolean }): Promise<ViewReady>;
  /** Tells the engine which columns are visible (search covers those only, S-05). The caller rebuilds the view. */
  setVisibleColumns?(fileId: number, columns: string[]): Promise<void>;
  /** The tab's layout find options, which the Search options start from (S-02). `behavior` is the
   * layout's own Behavior: null when it has none (Filter); absent when the backend cannot tell. */
  layoutFind?(fileId: number): Promise<(FindQuery & { behavior?: FindMode | null }) | null>;
  /** What a tab starts from (L-01, L-03, L-04, G-11): the layout's sort and groups, the widths it
   * names (the other columns get Best Fit), and the pinned column's caption. */
  layoutOpen?(fileId: number): Promise<LayoutOpen>;
}

export interface LayoutOpen {
  view: ViewState;
  widths: Record<string, number>;
  firstPinned: string | null;
}
