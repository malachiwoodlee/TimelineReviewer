// The real backend (SPEC section 3.14): every call is a Tauri command in src-tauri/src/commands.rs.
// Pages and tall-row lists come back as an ArrayBuffer (`tauri::ipc::Response`), never JSON.
// Plugins are not called from here; Rust owns the dialogs and the clipboard.

import { Channel, invoke } from "@tauri-apps/api/core";
import { decodeFileSchema, decodeIpcError, decodeLayoutModel, decodeStreamEvent, decodeViewReady, decodeViewState } from "../ipc/decode";
import type {
  ColumnType, FetchPageRequest, FetchTallRowsRequest, FileSchema, FindCondition, FindMode, FindParser, FindQuery, FormatRule, OpenFileRequest, SetViewStateRequest, StreamEvent, ViewReady,
} from "../ipc/types";
import { IpcRejection, type Backend, type LayoutOpen, type LocateLineRequest, type NextMatchRequest, type NextTaggedRequest } from "./backend";

/** One row of the Find-across-files results grid (src-tauri commands.rs `FindRow`). */
export interface FindRow { fileId: number; fileName: string; fullFileName: string; term: string; hits: number }
export interface FindResponse { rows: FindRow[]; notSearched: string[]; stopped: string[]; seconds: number }

/** One entry of the per-snapshot style table (engine `StyleEntry`). Index 0 is "no style". */
export interface StyleEntry {
  background: string | null;
  text: string | null;
  bold: boolean;
  italic: boolean;
  /** The rule's font, replacing the grid font; null keeps the grid font. Size in hundredths of a point. */
  fontFamily: string | null;
  fontSizeCentipoints: number | null;
  strikeout: boolean;
  underline: boolean;
}

export interface UiReady {
  title: string;
  pendingOpens: string[];
  /** Sessions that arrived before the webview was ready; they open first. */
  pendingSessions: string[];
  copyColumnHeaders: boolean;
  copyRightClick: boolean;
  multilineTabs: boolean;
  detailsPane: boolean;
  theme: string;
}

/** What the native menu needs to know (src-tauri/src/menu.rs `MenuState`). */
export interface MenuState {
  openTabs: number;
  /** The open files, sorted by full path (B-10), for Tabs > Open files. */
  openFiles: { id: string; path: string }[];
  superTimeline: boolean;
  canReopen: boolean;
  copyColumnHeaders: boolean;
  copyRightClick: boolean;
  multilineTabs: boolean;
  debugMessages: boolean;
  detailsPane: boolean;
}

export type SessionOpen =
  | { kind: "opened"; files: { path: string; taggedLines: number[] }[] }
  | { kind: "caught" }
  | { kind: "crashed"; message: string };

/** Tools > Datetime format, Font, Font size (TLE_settings.xml DateTimeFormat, FontName, FontSize). */
export interface FormatSettings { dateTimeFormat: string; fontName: string; fontSize: string }

/** What only the grid knows when a layout saves (core `LayoutSnapshot`): the data columns in display
 * order, the Search options, and the first pinned column's caption. */
export interface LayoutSnapshot {
  columns: { field: string; visible: boolean; width: number | null }[];
  /** null while the layout had no Behavior and the tab still shows the default. */
  behavior: FindMode | null;
  condition: FindCondition;
  parser: FindParser;
  firstPinned: string | null;
}

export interface CopyRange { row: number; height: number; col: number; width: number }

export type ExportFormat = "csv" | "xlsx";
/** What `export_view` did (src-tauri/src/export_cmd.rs); Rust already showed any message. */
export type ExportOutcome =
  | { kind: "noData" }
  | { kind: "cancelled" }
  | { kind: "done"; path: string; rows: number }
  | { kind: "failed"; path: string; message: string };
/** Progress of a running export (src-tauri/src/export_cmd.rs `ExportEvent`). */
export type ExportEvent = { event: "started"; total: number } | { event: "rows"; rows: number };
export interface ExportRequest { fileId: number; generation: number; format: ExportFormat; columns: string[]; visibleRows: number }

/** The Rust-only services the shell uses besides the `Backend` calls. Tests stub it. */
export interface Native {
  uiReady(onEvent: (e: StreamEvent) => void, onMessages: (text: string) => void): Promise<UiReady>;
  setMenuState(s: MenuState): Promise<void>;
  setToggles(t: { copyColumnHeaders: boolean; copyRightClick: boolean; multilineTabs: boolean; detailsPane: boolean }): Promise<void>;
  setDebug(on: boolean): Promise<void>;
  copySelection(a: { fileId: number; generation: number; ranges: CopyRange[]; columns: string[]; headers: boolean }): Promise<number>;
  writeClipboard(text: string): Promise<void>;
  openSession(path: string): Promise<SessionOpen>;
  saveSession(fileIds: number[], paths: string[]): Promise<string | null>;
  confirmCloseAll(count: number): Promise<boolean>;
  showMessage(title: string, text: string): Promise<void>;
  /** TLE's crash report for an uncaught session error: shown after the tabs closed (D-21). */
  crashAlert(message: string): Promise<void>;
  /** Paths in the culture compare (B-10). */
  sortPaths(paths: string[]): Promise<string[]>;
  setTags(fileId: number, lines: number[], tagged: boolean): Promise<void>;
  /** Flips the tag of every row of the view in `ranges` (view row indexes of `generation`), in Rust: a select-all
   * on 2M rows sends two numbers, not two million Lines. Resolves with the number of rows whose tag changed. */
  toggleTags(fileId: number, generation: number, ranges: { first: number; last: number }[]): Promise<number>;
  taggedLines(fileId: number): Promise<number[]>;
  getFormat(): Promise<FormatSettings>;
  setFormat(f: FormatSettings): Promise<void>;
  saveLayout(fileId: number, snapshot?: LayoutSnapshot): Promise<string | null>;
  /** Sets the session-changed flag (N-06). */
  setSessionDirty?(dirty: boolean): Promise<void>;
  styleTable(fileId: number): Promise<StyleEntry[]>;
  /** The tab's format rules (global copies included, in order), and their replacement (M15). */
  formatRules(fileId: number): Promise<FormatRule[]>;
  setFormatRules(fileId: number, rules: FormatRule[]): Promise<void>;
  /** The Global format rules window (C-12): the rules file's rules, and a save with the column list. */
  globalFormatRules(): Promise<FormatRule[]>;
  saveGlobalFormatRules(rules: FormatRule[], columns: Array<[string, ColumnType]>): Promise<void>;
  quitApp(): Promise<void>;
  /** Quit's questions (A-09): "Are you sure you want to exit?", then "Save session before exiting?"
   * when a session file is open and changed. Absent in test doubles, which quit without asking. */
  exitPrompt?(): Promise<{ proceed: boolean; saveSession: boolean }>;
  /** The questions are answered: Rust starts its exit timer. */
  beginExit?(): Promise<void>;
  /** File ▸ Export (E-01): Rust asks where, writes the file, and shows TLE's messages. `onEvent`
   * hears `started` (with the rows to write) once the panel is confirmed, then the rows written. */
  exportView(req: ExportRequest, onEvent: (e: ExportEvent) => void): Promise<ExportOutcome>;
}

/** A rejected invoke carries the serialized `IpcError`; anything else becomes `failed`. */
async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    let error;
    try {
      error = decodeIpcError(e);
    } catch {
      error = { kind: "failed" as const, message: String(e) };
    }
    throw new IpcRejection(error);
  }
}

export class TauriBackend implements Backend, Native {
  openFile = async (req: OpenFileRequest): Promise<FileSchema> =>
    decodeFileSchema(await call("open_file", { path: req.path }));
  setViewState = async (req: SetViewStateRequest): Promise<ViewReady> =>
    decodeViewReady(await call("set_view_state", { req }));
  fetchPage = (req: FetchPageRequest): Promise<ArrayBuffer> => call("fetch_page", { req });
  fetchTallRows = (req: FetchTallRowsRequest): Promise<ArrayBuffer> => call("fetch_tall_rows", { req });
  closeFile = (fileId: number): Promise<void> => call("close_file", { fileId });
  locateLine = (req: LocateLineRequest): Promise<number | null> =>
    call("locate_line", { fileId: req.fileId, generation: req.generation, line: req.line });
  setGroupExpandedAt = async (req: { fileId: number; generation: number; row: number; expanded: boolean }): Promise<ViewReady> =>
    decodeViewReady(await call("set_group_expanded_at", { fileId: req.fileId, generation: req.generation, row: req.row, expanded: req.expanded }));
  setAllGroupsExpanded = async (req: { fileId: number; generation: number; expanded: boolean }): Promise<ViewReady> =>
    decodeViewReady(await call("set_all_groups_expanded", { fileId: req.fileId, generation: req.generation, expanded: req.expanded }));
  nextMatch = (req: NextMatchRequest): Promise<number | null> =>
    call("next_match", { fileId: req.fileId, generation: req.generation, fromRow: req.fromRow, backward: req.backward });
  setVisibleColumns = (fileId: number, columns: string[]): Promise<void> => call("set_visible_columns", { fileId, columns });
  layoutFind = async (fileId: number): Promise<(FindQuery & { behavior: FindMode | null }) | null> => {
    const l = decodeLayoutModel(await call("get_layout", { fileId }));
    return { ...l.find, behavior: l.findBehavior };
  };
  layoutOpen = async (fileId: number): Promise<LayoutOpen> => {
    const o = await call<{ view: unknown; widths: Record<string, number>; firstPinned: string | null }>("layout_open", { fileId });
    return { view: decodeViewState(o.view), widths: o.widths, firstPinned: o.firstPinned };
  };
  /** Find across files (S-07): the rows, the files that could not be searched, and the seconds taken. */
  findAcrossFiles = (terms: string[]): Promise<FindResponse> => call("find_across_files", { terms });
  showFindWindow = (): Promise<void> => call("show_find_window");
  /** A double click on a Find result: the main window opens that file's tab on `term`. */
  openFindResult = (fileId: number, term: string): Promise<void> => call("open_find_result", { fileId, term });
  nextTagged = (req: NextTaggedRequest): Promise<number | null> =>
    call("next_tagged", { fileId: req.fileId, generation: req.generation, afterRow: req.afterRow });

  uiReady(onEvent: (e: StreamEvent) => void, onMessages: (text: string) => void): Promise<UiReady> {
    const events = new Channel<unknown>();
    events.onmessage = (m) => {
      try {
        onEvent(decodeStreamEvent(m));
      } catch (e) {
        console.error("bad stream event", e);
      }
    };
    const messages = new Channel<string>();
    messages.onmessage = onMessages;
    return call("ui_ready", { events, messages });
  }
  setMenuState = (state: MenuState): Promise<void> => call("set_menu_state", { state });
  setToggles = (t: { copyColumnHeaders: boolean; copyRightClick: boolean; multilineTabs: boolean; detailsPane: boolean }): Promise<void> =>
    call("set_toggles", t);
  setDebug = (on: boolean): Promise<void> => call("set_debug", { on });
  copySelection = (a: { fileId: number; generation: number; ranges: CopyRange[]; columns: string[]; headers: boolean }): Promise<number> =>
    call("copy_selection", a);
  writeClipboard = (text: string): Promise<void> => call("write_clipboard", { text });
  openSession = (path: string): Promise<SessionOpen> => call("open_session", { path });
  saveSession = (fileIds: number[], paths: string[]): Promise<string | null> => call("save_session", { fileIds, paths });
  confirmCloseAll = (count: number): Promise<boolean> => call("confirm_close_all", { count });
  showMessage = (title: string, text: string): Promise<void> => call("show_message", { title, text });
  crashAlert = (message: string): Promise<void> => call("crash_alert", { message });
  sortPaths = (paths: string[]): Promise<string[]> => call("sort_paths", { paths });
  setTags = (fileId: number, lines: number[], tagged: boolean): Promise<void> => call("set_tags", { fileId, lines, tagged });
  toggleTags = (fileId: number, generation: number, ranges: { first: number; last: number }[]): Promise<number> =>
    call("toggle_tags", { fileId, generation, ranges });
  getFormat = (): Promise<FormatSettings> => call("get_format");
  setFormat = (f: FormatSettings): Promise<void> => call("set_format", { f });
  taggedLines = (fileId: number): Promise<number[]> => call("tagged_lines", { fileId });
  setSessionDirty = (dirty: boolean): Promise<void> => call("set_session_dirty", { dirty });
  saveLayout = (fileId: number, snapshot?: LayoutSnapshot): Promise<string | null> =>
    call("save_layout", { fileId, snapshot: snapshot ?? null });
  styleTable = (fileId: number): Promise<StyleEntry[]> => call("style_table", { fileId });
  formatRules = async (fileId: number): Promise<FormatRule[]> =>
    decodeLayoutModel(await call("get_layout", { fileId })).formatRules;
  setFormatRules = (fileId: number, rules: FormatRule[]): Promise<void> => call("set_format_rules", { fileId, rules });
  globalFormatRules = (): Promise<FormatRule[]> => call("global_format_rules");
  saveGlobalFormatRules = (rules: FormatRule[], columns: Array<[string, ColumnType]>): Promise<void> =>
    call("save_global_format_rules", { rules, columns });
  quitApp = (): Promise<void> => call("quit_app");
  exitPrompt = (): Promise<{ proceed: boolean; saveSession: boolean }> => call("exit_prompt");
  beginExit = (): Promise<void> => call("begin_exit");
  exportView(req: ExportRequest, onEvent: (e: ExportEvent) => void): Promise<ExportOutcome> {
    const progress = new Channel<ExportEvent>();
    progress.onmessage = onEvent;
    return call("export_view", { ...req, progress });
  }
}

export const inTauri = (): boolean => typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
