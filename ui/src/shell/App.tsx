// M8 shell: tab strip, grid, side-pane host, status bar. The backend is the mock until M10 wires the
// Tauri one; swapping grids means passing a different `Grid` component (grid/adapter.ts).

import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { Backend } from "../backend/backend";
import { MockBackend } from "../backend/mock";
import { TauriBackend, inTauri, type Native } from "../backend/tauri";
import type { Bounds, GridComponent, GridHandle } from "../grid/adapter";
import { GlideGrid } from "../grid/GlideGrid";
import { GridView } from "../grid/Grid";
import { ColumnChooser } from "./ColumnChooser";
import { GoToLineDialog } from "./GoToLineDialog";
import { HeaderMenu, type HeaderMenuState } from "./HeaderMenu";
import { registerBuiltinHeaderMenu } from "./headerMenuItems";
import { subscribeNativeMenu } from "./nativeMenu";
import { SidePaneHost, registerSidePane } from "./SidePaneHost";
import { Controller, GRID_ATTR } from "./controller";
import { LoadSheet } from "./LoadSheet";
import { ExportSheet } from "./export/ExportSheet";
import type { ExportProgress } from "./export/ExportRunner";
import { MessagesWindow } from "./MessagesWindow";
import { FormatPanel } from "./FormatPanel";
import { FormatHost } from "./format";
import { HelpHost } from "./help";
import { OpenFilesList } from "./OpenFilesList";
import { StatusBar } from "./StatusBar";
import { TabStrip } from "./TabStrip";
import { GroupPanel } from "./group/GroupPanel";
import { FindPanel, ackOpenResult, openFindResult, searchModel, subscribeFindOpenResult } from "./find";
import { AppStore } from "./store";
import { filterServices, tauriFilterApi } from "./filter/api";
import { FilterHost } from "./filter/FilterHost";
import { installRealTestHook, installTestHook } from "./testHook";
import { DetailsPane } from "../details/DetailsPane";
import { DetailsController, tauriWindowsHost } from "../details/windows";

registerBuiltinHeaderMenu();
registerSidePane({ id: "columnChooser", title: "Column Chooser", order: 100, Component: ColumnChooser });

const STYLE = `
:root{--bg:#fff;--chrome:#f3f3f5;--border:#d8d8dc;--menu-bg:#fff;--accent:#0a64ff;--fg:#1d1d1f}
@media (prefers-color-scheme:dark){:root{--bg:#1e1e20;--chrome:#2a2a2d;--border:#3a3a3e;--menu-bg:#2a2a2d;--accent:#4c8dff;--fg:#f2f2f4}}
html,body,#root{height:100%;margin:0}body{background:var(--bg);color:var(--fg);font:13px system-ui}
`;

function useDark(): boolean {
  const [dark, setDark] = useState(() => typeof matchMedia === "function" && matchMedia("(prefers-color-scheme: dark)").matches);
  useEffect(() => {
    if (typeof matchMedia !== "function") return;
    const m = matchMedia("(prefers-color-scheme: dark)");
    const f = () => setDark(m.matches);
    m.addEventListener("change", f);
    return () => m.removeEventListener("change", f);
  }, []);
  return dark;
}

export interface AppProps {
  backend?: Backend;
  /** The Rust-only services (dialogs, clipboard, sessions). Defaults to the backend when it is the Tauri one. */
  native?: Native;
  Grid?: GridComponent;
}

/** The mock when asked for (`?backend=mock`, used by the mock-grid e2e flows) or outside Tauri. */
function defaultBackend(): Backend {
  const mock = typeof location !== "undefined" && new URLSearchParams(location.search).get("backend") === "mock";
  return !mock && inTauri() ? new TauriBackend() : new MockBackend();
}

export function App({ backend, native, Grid = GlideGrid }: AppProps) {
  const be = useMemo(() => backend ?? defaultBackend(), [backend]);
  const nat = native ?? (be instanceof TauriBackend ? be : null);
  // The filter UI's engine services (criteria parse and print, popup values) exist only under Tauri. Set
  // while rendering, because the children that read it run their effects before this component's.
  if (be instanceof TauriBackend) filterServices.api = tauriFilterApi;
  const store = useMemo(() => new AppStore(be), [be]);
  const state = useSyncExternalStore(store.subscribe, store.getSnapshot);
  const dark = useDark();
  const handle = useRef<GridHandle | null>(null);
  const [menu, setMenu] = useState<HeaderMenuState | null>(null);
  const [goto, setGoto] = useState(false);
  const [messages, setMessages] = useState<{ text: string; open: boolean }>({ text: "", open: false });
  const [filesList, setFilesList] = useState(false);
  const [formatPanel, setFormatPanel] = useState(false);
  const [alertText, setAlertText] = useState<string | null>(null);
  const [exporting, setExporting] = useState<ExportProgress | null>(null);
  const detailsWindows = useRef<DetailsController | null>(null);
  const [size, setSize] = useState({ w: 800, h: 400 });
  const host = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (be instanceof MockBackend) installTestHook(store, be, () => handle.current);
  }, [store, be]);

  // M10: the Rust shell. Absent under the mock backend and in unit tests.
  useEffect(() => {
    if (!nat) return;
    const c = new Controller(store, nat, be, {
      onMessages: (text) => setMessages((m) => ({ ...m, text })),
      openMessages: () => setMessages((m) => ({ ...m, open: true })),
      onToggleMessages: () => setMessages((m) => ({ ...m, open: !m.open })),
      onOpenFilesList: () => setFilesList((o) => !o),
      onFormatPanel: () => setFormatPanel(true),
      scrollTo: (cell) => handle.current?.scrollToCell({ col: cell.col + 1, row: cell.row }),
      onError: setAlertText,
      onExport: setExporting,
    });
    if (typeof window !== "undefined" && "__TAURI__" in window) installRealTestHook(store, c);
    void c
      .start()
      .then(async () => {
        // M20: the P12 measurement build only (VITE_GATE_MODE=1); a normal build drops this branch.
        if (import.meta.env.VITE_GATE_MODE === "1") await (await import("./gateMode")).startGateMode(store, c);
      })
      .catch((e) => setAlertText(String(e)));
    // The Cell contents and Details windows (G-26, D-04).
    const d = new DetailsController(
      store, be, tauriWindowsHost, (cell) => handle.current?.scrollToCell({ col: cell.col + 1, row: cell.row }), setAlertText,
    );
    detailsWindows.current = d;
    // The e2e build drives a double click through this: a canvas click depends on the window size.
    if (typeof window !== "undefined" && "__TAURI__" in window) (window as unknown as { __tleDetails: DetailsController }).__tleDetails = d;
    d.start();
    return () => {
      c.stop();
      d.stop();
      detailsWindows.current = null;
    };
  }, [store, nat, be]);

  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const measure = () => setSize({ w: Math.max(100, el.clientWidth), h: Math.max(100, el.clientHeight) });
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const tab = state.tabs.find((t) => t.id === state.activeId) ?? null;
  const api = useMemo(() => (tab ? store.tab(tab.id) : null), [store, tab?.id]); // eslint-disable-line react-hooks/exhaustive-deps
  const apiRef = useRef(api);
  apiRef.current = api;
  // D-13: ⌘G is the native menu item tools.go_to_line; the click arrives as a menu event. No tab, no dialog (A-10).
  useEffect(
    () => subscribeNativeMenu((id) => { if (id === "tools.go_to_line" && apiRef.current) setGoto(true); }),
    [],
  );
  // S-07: a double click in the Find across files window opens that file's tab on the term.
  useEffect(() => subscribeFindOpenResult((r) => void openFindResult(store, r).catch(() => false).then(() => ackOpenResult())), [store]);
  useEffect(() => searchModel.prune(state.tabs.map((t) => t.id)), [state.tabs]);
  const scrollToFound = useCallback((cell: { col: number; row: number }) => handle.current?.scrollToCell({ col: cell.col + 1, row: cell.row }), []);
  const submitGoto = useCallback(async (line: number | null) => {
    setGoto(false);
    const a = apiRef.current;
    if (line === null || !a) return; // not a number: nothing happens
    const cell = await a.goToLine(line); // a line the view hides: nothing happens (X10)
    if (cell) handle.current?.scrollToCell({ col: cell.col + 1, row: cell.row }); // +1: the row-indicator column
  }, []);
  const onMenu = useCallback((column: string, anchor: Bounds) => setMenu({ column, anchor }), []);
  const closeMenu = useCallback(() => setMenu(null), []);
  // A tab change leaves no header menu open over the new tab.
  useEffect(() => setMenu(null), [tab?.id]);
  const setHandle = useCallback((h: GridHandle | null) => { handle.current = h; }, []);

  return (
    <div
      style={{ height: "100%", display: "flex", flexDirection: "column", position: "relative", cursor: state.loading ? "wait" : undefined }}
      // TLE shows no menu on a right-click in the grid (X4: copy only when CopyRightClick is on), so
      // WebKit's own menu (Reload, Inspect Element, Copy) never appears, in any build. Text fields
      // keep theirs (cut, copy, paste).
      onContextMenu={(e) => {
        const t = e.target;
        if (!(t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement)) e.preventDefault();
      }}
    >
      <style>{STYLE}</style>
      <TabStrip store={store} state={state} />
      {tab && api ? <FindPanel key={tab.id} tab={api} state={tab} backend={be} scrollTo={scrollToFound} /> : null}
      {tab && api ? <GroupPanel key={`group-${tab.id}`} tab={api} state={tab} /> : null}
      <div style={{ display: "flex", flex: 1, minHeight: 0 }}>
        <div ref={host} {...{ [GRID_ATTR]: "" }} tabIndex={-1} style={{ flex: 1, minWidth: 0, position: "relative", outline: "none" }}>
          {tab && api ? (
            <GridView
              key={tab.id}
              tab={api}
              state={tab}
              Component={Grid}
              width={size.w}
              height={size.h}
              dark={dark}
              onHeaderMenu={onMenu}
              handleRef={setHandle}
              onCellActivated={(col, row) => void detailsWindows.current?.cellActivated(tab.id, col, row)}
            />
          ) : (
            <main style={{ padding: 24 }}>
              <h1 style={{ fontSize: 18 }}>TimelineReviewer</h1>
              <p data-testid="empty-state">Open a file to begin.</p>
              {be instanceof MockBackend ? (
                <p>
                  {["mock:10000", "mock:2000000", "mock:25000000"].map((p) => (
                    <button key={p} onClick={() => void store.openFile(p)} style={{ marginRight: 8 }}>
                      Open {p}
                    </button>
                  ))}
                </p>
              ) : null}
            </main>
          )}
        </div>
        {api && tab && state.detailsPane ? <DetailsPane tab={api} state={tab} backend={be} /> : null}
        {api ? <SidePaneHost tab={api} open={state.openPanes} onClose={(id) => store.togglePane(id)} /> : null}
      </div>
      {messages.open ? <MessagesWindow text={messages.text} onClose={() => setMessages((m) => ({ ...m, open: false }))} /> : null}
      {formatPanel && nat ? <FormatPanel native={nat} onClose={() => setFormatPanel(false)} /> : null}
      {filesList ? <OpenFilesList store={store} state={state} sortPaths={nat ? (p) => nat.sortPaths(p) : undefined} onClose={() => setFilesList(false)} /> : null}
      {alertText ? (
        <div role="alert" data-testid="error-banner" style={{ position: "absolute", top: 40, left: 24, right: 24, padding: 8, background: "#fde8e8", color: "#600", border: "1px solid #c66", zIndex: 30 }}>
          {alertText} <button onClick={() => setAlertText(null)}>Dismiss</button>
        </div>
      ) : null}
      {state.loading ? <LoadSheet loading={state.loading} /> : null}
      {exporting ? <ExportSheet progress={exporting} /> : null}
      {goto ? <GoToLineDialog onSubmit={(n) => void submitGoto(n)} onCancel={() => setGoto(false)} /> : null}
      {menu && api ? <HeaderMenu menu={menu} tab={api} onClose={closeMenu} /> : null}
      <FilterHost store={store} state={state} />
      <FormatHost store={store} />
      <HelpHost />
      <StatusBar state={state} tab={api} />
    </div>
  );
}
