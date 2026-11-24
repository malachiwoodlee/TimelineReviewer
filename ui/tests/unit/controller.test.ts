import { afterEach, describe, expect, it } from "vitest";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { MockBackend } from "../../src/backend/mock";
import { IpcRejection, type Backend } from "../../src/backend/backend";
import { TauriBackend, type MenuState, type Native, type SessionOpen } from "../../src/backend/tauri";
import { Controller, GRID_ATTR, SUPER_TIMELINE, openFilesList, type ControllerHooks } from "../../src/shell/controller";
import { createElement } from "react";
import { GoToLineDialog } from "../../src/shell/GoToLineDialog";
import { LoadSheet, loadText } from "../../src/shell/LoadSheet";
import { render, screen, cleanup } from "@testing-library/react";
import { emitAppClosing, emitFilesOpened } from "../../src/shell/nativeEvents";
import { emitNativeMenu } from "../../src/shell/nativeMenu";
import { selectCell } from "../../src/grid/selection";
import { AppStore, setMeasure } from "../../src/shell/store";
import { tick, waitFor } from "./helpers";

afterEach(() => { clearMocks(); cleanup(); });

function setup(opts: {
  session?: SessionOpen; confirm?: boolean; fileType?: string; uiReady?: Native["uiReady"];
  /** What Quit's questions decide (A-09); the default is Yes to leaving and no session save. */
  exit?: { proceed: boolean; saveSession: boolean };
} = {}) {
  setMeasure((t) => t.length * 7);
  const backend = new MockBackend();
  if (opts.fileType) {
    const o = backend.openFile.bind(backend);
    backend.openFile = async (r) => ({ ...(await o(r)), fileType: opts.fileType! });
  }
  const store = new AppStore(backend);
  const calls: Array<[string, unknown]> = [];
  const menu: MenuState[] = [];
  const log = (n: string) => async (...a: unknown[]) => { calls.push([n, a]); };
  const native = {
    uiReady: opts.uiReady ?? (async () => ({ title: "t", pendingOpens: ["mock:50"], pendingSessions: [], copyColumnHeaders: true, copyRightClick: false, multilineTabs: false, detailsPane: false, theme: "System" })),
    setMenuState: async (s: MenuState) => { menu.push(s); },
    setToggles: log("setToggles"), setDebug: log("setDebug"), writeClipboard: log("writeClipboard"),
    copySelection: async (a: unknown) => { calls.push(["copySelection", a]); return 1; },
    openSession: async (p: string) => { calls.push(["openSession", p]); return opts.session ?? { kind: "caught" }; },
    saveSession: async (...a: unknown[]) => { calls.push(["saveSession", a]); return "/s.tle_sess"; },
    setSessionDirty: async (d: boolean) => { calls.push(["setSessionDirty", d]); calls.push(["tabsAtDirty", store.getSnapshot().tabs.length]); },
    confirmCloseAll: async (n: number) => { calls.push(["confirmCloseAll", n]); return opts.confirm ?? true; },
    showMessage: log("showMessage"),
    crashAlert: async (m: string) => { calls.push(["crashAlert", m]); calls.push(["tabsAtAlert", store.getSnapshot().tabs.length]); },
    sortPaths: async (p: string[]) => [...p].reverse(),
    setTags: async (...a: unknown[]) => { calls.push(["setTags", a]); },
    taggedLines: async () => [3, 4],
    saveLayout: async (id: number) => { calls.push(["saveLayout", id]); return null; },
    quitApp: log("quitApp"),
    exitPrompt: async () => { calls.push(["exitPrompt", null]); return opts.exit ?? { proceed: true, saveSession: false }; },
    beginExit: log("beginExit"),
    styleTable: async () => [{
      background: null, text: null, bold: false, italic: false,
      fontFamily: null, fontSizeCentipoints: null, strikeout: false, underline: false,
    }],
  } as unknown as Native;
  const seen = { format: 0, messages: 0, toggled: 0, list: 0, errors: [] as string[] };
  const hooks: ControllerHooks = {
    onMessages() {}, openMessages: () => { seen.messages++; }, onToggleMessages: () => { seen.toggled++; },
    onOpenFilesList: () => { seen.list++; }, onFormatPanel: () => { seen.format++; }, scrollTo() {}, onError: (m) => seen.errors.push(m),
  };
  const c = new Controller(store, native, backend, hooks);
  return { c, store, backend, calls, menu, seen };
}
const names = (calls: Array<[string, unknown]>) => calls.map((c) => c[0]);

/** A focusable element in the document, focused; `attr` marks it as the grid host. */
function focusIn(attr?: string, tag: "button" | "input" | "pre" = "button"): HTMLElement {
  const host = document.createElement("div");
  if (attr) host.setAttribute(attr, "");
  const el = document.createElement(tag);
  if (tag === "pre") el.tabIndex = -1;
  host.appendChild(el);
  document.body.appendChild(host);
  el.focus();
  return host;
}

describe("opening (O-04 to O-06)", () => {
  it("opens what Rust queued before the UI was ready, then files from open events, in order", async () => {
    const { c, store } = setup();
    await c.start();
    expect(store.getSnapshot().tabs.map((t) => t.path)).toEqual(["mock:50"]);
    emitFilesOpened(["mock:60", "mock:70"]);
    await waitFor(() => store.getSnapshot().tabs.length === 3);
    expect(store.getSnapshot().tabs.map((t) => t.path)).toEqual(["mock:50", "mock:60", "mock:70"]);
    c.stop();
  });

  it("a .tle_sess path in the file list is a data file: only the sessions list reaches session open (D-18)", async () => {
    const { c, store, calls } = setup({ session: { kind: "caught" } });
    await c.open(["/x/a.TLE_SESS", "mock:10"]);
    expect(names(calls)).not.toContain("openSession");
    expect(store.getSnapshot().tabs.map((t) => t.path)).toEqual(["/x/a.TLE_SESS", "mock:10"]);
  });

  it("an event with files and a session opens the session first, so it cannot close the files it just opened", async () => {
    const { c, store, calls } = setup({ session: { kind: "opened", files: [{ path: "mock:20", taggedLines: [] }] } });
    await c.open(["mock:30", "mock:40"], ["/x/s.tle_sess"]);
    expect(names(calls)).toContain("openSession");
    expect(store.getSnapshot().tabs.map((t) => t.path)).toEqual(["mock:20", "mock:30", "mock:40"]);
  });

  it("sessions that arrived before the UI was ready open first, then the queued files", async () => {
    const { c, store, calls } = setup({ session: { kind: "opened", files: [{ path: "mock:20", taggedLines: [] }] } });
    const ready = (c as unknown as { native: Native }).native;
    const orig = ready.uiReady.bind(ready);
    ready.uiReady = async (...a) => ({ ...(await orig(...a)), pendingSessions: ["/x/s.tle_sess"] });
    await c.start();
    expect(names(calls)).toContain("openSession");
    expect(store.getSnapshot().tabs.map((t) => t.path)).toEqual(["mock:20", "mock:50"]);
    c.stop();
  });

  it("while a session's files load, the wait sheet names the session's file, not the event's own file behind it", async () => {
    const { c, store, backend } = setup({ session: { kind: "opened", files: [{ path: "mock:20", taggedLines: [] }] } });
    const o = backend.openFile.bind(backend);
    const names: Array<string | undefined> = [];
    backend.openFile = (r) => { names.push(store.getSnapshot().loading?.name); return o(r); };
    await c.open(["mock:10"], ["/x/s.tle_sess"]);
    // the session's own file loads first (mock:20), with mock:10 waiting; then mock:10 itself
    expect(names).toEqual(["mock:20", "mock:10"]);
    expect(store.getSnapshot().loading).toBeNull();
  });

  it("an open delivered while ui_ready is returning runs after the opens Rust queued, in arrival order", async () => {
    const { c, store } = setup({
      uiReady: async () => {
        emitFilesOpened(["mock:11"]);
        return { title: "t", pendingOpens: ["mock:50"], pendingSessions: [], copyColumnHeaders: true, copyRightClick: false, multilineTabs: false, detailsPane: false, theme: "System" };
      },
    });
    await c.start();
    await waitFor(() => store.getSnapshot().tabs.length === 2);
    expect(store.getSnapshot().tabs.map((t) => t.path)).toEqual(["mock:50", "mock:11"]);
    c.stop();
  });

  it("a failing open reports the path and the next file still opens", async () => {
    const { c, store, backend, seen } = setup();
    const o = backend.openFile.bind(backend);
    backend.openFile = (r) => (r.path === "bad" ? Promise.reject(new Error("nope")) : o(r));
    await c.open(["bad", "mock:10"]);
    expect(seen.errors[0]).toContain("bad");
    expect(store.getSnapshot().tabs.map((t) => t.path)).toEqual(["mock:10"]);
  });
});

describe("sessions (O-05, D-21)", () => {
  it("opened: closes every tab, opens the files, applies the tags", async () => {
    const { c, store, calls } = setup({ session: { kind: "opened", files: [{ path: "mock:20", taggedLines: [1, 5] }, { path: "mock:30", taggedLines: [] }] } });
    await c.open(["mock:10"]);
    await c.open([], ["/x/a.tle_sess"]);
    expect(store.getSnapshot().tabs.map((t) => t.path)).toEqual(["mock:20", "mock:30"]);
    expect(calls.filter(([n]) => n === "setTags")).toHaveLength(1);
    expect((calls.find(([n]) => n === "setTags")![1] as unknown[])[1]).toEqual([1, 5]);
  });

  it("opened: the changed flag clears after the old tabs close and before the files open (LoadProject order)", async () => {
    const { c, calls } = setup({ session: { kind: "opened", files: [] } }); // every file was missing
    await c.open(["mock:10"]);
    await c.open([], ["/x/a.tle_sess"]);
    expect(calls.filter(([n]) => n === "setSessionDirty")).toEqual([["setSessionDirty", false]]);
    expect(calls.find(([n]) => n === "tabsAtDirty")![1]).toBe(0); // every old tab was already closed
  });

  it("caught: Messages opens and no tab changes", async () => {
    const { c, store, seen } = setup({ session: { kind: "caught" } });
    await c.open(["mock:10"], ["/x/a.tle_sess"]);
    expect(seen.messages).toBe(1);
    expect(store.getSnapshot().tabs).toHaveLength(1);
  });

  it("crashed: state changes (tabs close) and no tab opens", async () => {
    const { c, store } = setup({ session: { kind: "crashed", message: "Object reference not set to an instance of an object." } });
    await c.open(["mock:10", "mock:11"]);
    await c.open([], ["/x/a.tle_sess"]);
    expect(store.getSnapshot().tabs).toHaveLength(0);
  });

  it("crashed: the engine already dropped every file, yet every tab closes, layouts save, then the one alert shows (D-21)", async () => {
    const msg = "Object reference not set to an instance of an object.";
    const { c, store, backend, calls } = setup({ session: { kind: "crashed", message: msg } });
    await c.open(["mock:10", "mock:11", "mock:12"]);
    const real = backend.closeFile.bind(backend);
    const dropped = new Set<number>(store.getSnapshot().tabs.map((t) => t.fileId));
    for (const id of dropped) await real(id); // the engine closed them inside open_session
    await c.open([], ["/x/empty.tle_sess"]);
    expect(store.getSnapshot().tabs).toHaveLength(0);
    expect(names(calls).filter((n) => n === "saveLayout")).toHaveLength(3);
    expect(calls.filter(([n]) => n === "crashAlert")).toEqual([["crashAlert", msg]]);
    // The alert comes after the last tab closed and the last layout saved.
    expect(calls.find(([n]) => n === "tabsAtAlert")![1]).toBe(0);
    expect(names(calls).lastIndexOf("saveLayout")).toBeLessThan(names(calls).indexOf("crashAlert"));
  });

  it("a tab whose close fails for another reason is reported and the rest still close", async () => {
    const { c, store, backend, seen } = setup({ confirm: true });
    await c.open(["mock:10", "mock:11"]);
    const real = backend.closeFile.bind(backend);
    let n = 0;
    backend.closeFile = (id) => (n++ === 0 ? Promise.reject(new Error("disk")) : real(id));
    await c.closeAll();
    expect(store.getSnapshot().tabs).toHaveLength(0);
    expect(seen.errors[0]).toContain("disk");
  });

  it("save sends every open file with its path", async () => {
    const { c, calls } = setup();
    await c.open(["mock:10", "mock:11"]);
    await c.saveSession();
    const a = calls.find(([n]) => n === "saveSession")![1] as [number[], string[]];
    expect(a[1]).toEqual(["mock:10", "mock:11"]);
    expect(a[0]).toHaveLength(2);
  });
});

describe("menu state (A-10, D-19, M10 items 5, 6, 8)", () => {
  it("tracks the tab count, SuperTimeline, and Reopen", async () => {
    const { c, store, menu } = setup({ fileType: SUPER_TIMELINE });
    await c.start();
    await tick(70);
    expect(menu.at(-1)).toMatchObject({ openTabs: 1, superTimeline: true, canReopen: false });
    await store.closeTab(store.getSnapshot().tabs[0]!.id);
    await tick(70);
    expect(menu.at(-1)).toMatchObject({ openTabs: 0, superTimeline: false, canReopen: true });
    c.stop();
  });

  it("a non-SuperTimeline tab leaves Show Details off", async () => {
    const { c, menu } = setup({ fileType: "TLEFileEZTools.MFT" });
    await c.start();
    await tick(70);
    expect(menu.at(-1)).toMatchObject({ openTabs: 1, superTimeline: false });
    c.stop();
  });
});

describe("menu state is pushed on change only, debounced (M10 item 14)", () => {
  it("many store updates and unchanged state send one setMenuState", async () => {
    const { c, store, menu } = setup();
    await c.start();
    await tick(70);
    const before = menu.length;
    await c.open(["mock:100"]);
    const t = store.activeTab!;
    for (let i = 0; i < 20; i++) store.tab(t.id).setSelection({ ...selectCell({ col: 2, row: i }), ranges: [{ col: 2, row: i, width: 1, height: 1 }] });
    await tick(70);
    expect(menu.length - before).toBe(1); // the new tab changed the state once
    for (let i = 0; i < 20; i++) store.tab(t.id).setSelection({ ...selectCell({ col: 2, row: i }), ranges: [{ col: 2, row: i, width: 1, height: 1 }] });
    await tick(70);
    expect(menu.length - before).toBe(1); // selection changes sent nothing
    c.stop();
  });
});

describe("closing and reopening (B-07, B-08)", () => {
  it("Close all asks first: No keeps the tabs, Yes closes them", async () => {
    const no = setup({ confirm: false });
    await no.c.open(["mock:10", "mock:11"]);
    await no.c.closeAll();
    expect(no.store.getSnapshot().tabs).toHaveLength(2);
    expect(no.calls.find(([n]) => n === "confirmCloseAll")![1]).toBe(2);
    const yes = setup({ confirm: true });
    await yes.c.open(["mock:10", "mock:11"]);
    await yes.c.closeAll();
    expect(yes.store.getSnapshot().tabs).toHaveLength(0);
    // Close all is not a "last closed tab": Reopen has nothing.
    await yes.c.reopenLast();
    expect(yes.store.getSnapshot().tabs).toHaveLength(0);
  });

  it("Reopen brings back one closed tab with its tags, once", async () => {
    const { c, store, calls } = setup();
    await c.open(["mock:10"]);
    await store.closeTab(store.getSnapshot().tabs[0]!.id);
    expect(names(calls)).toContain("saveLayout"); // L-02: the layout saves on tab close
    await c.reopenLast();
    expect(store.getSnapshot().tabs.map((t) => t.path)).toEqual(["mock:10"]);
    expect((calls.find(([n]) => n === "setTags")![1] as unknown[])[1]).toEqual([3, 4]);
    await c.reopenLast();
    expect(store.getSnapshot().tabs).toHaveLength(1);
  });

  it("Open files takes Rust's culture order when it has one, ordinal as a stand-in", async () => {
    const { c, store } = setup();
    await c.open(["/B", "/a", "/b", "/A"]);
    const tabs = store.getSnapshot().tabs;
    expect(openFilesList(tabs).map((t) => t.path)).toEqual(["/A", "/B", "/a", "/b"]); // ordinal
    expect(openFilesList(tabs, ["/a", "/A", "/b", "/B"]).map((t) => t.path)).toEqual(["/a", "/A", "/b", "/B"]);
  });

  it("Open files lists full paths alphabetically", async () => {
    const { c, store } = setup();
    await c.open(["mock:30", "mock:10", "mock:20"]);
    expect(openFilesList(store.getSnapshot().tabs).map((t) => t.path)).toEqual(["mock:10", "mock:20", "mock:30"]);
  });
});

describe("clipboard (X4, G-19)", () => {
  it("sends the selection ranges and the display columns to Rust, with headers by default", async () => {
    const { c, store, calls } = setup();
    await c.open(["mock:100"]);
    const t = store.activeTab!;
    store.tab(t.id).setSelection({ ...selectCell({ col: 2, row: 4 }), ranges: [{ col: 2, row: 4, width: 3, height: 5 }] });
    emitNativeMenu("edit.copy"); // not subscribed until start: no effect
    const grid = focusIn(GRID_ATTR);
    await c.copy();
    grid.remove();
    const a = calls.find(([n]) => n === "copySelection")![1] as { ranges: unknown[]; columns: string[]; headers: boolean; generation: number };
    expect(a.ranges).toEqual([{ row: 4, height: 5, col: 2, width: 3 }]);
    expect(a.columns[0]).toBe("Line");
    expect(a.headers).toBe(true);
    expect(a.generation).toBe(t.generation);
  });

  it("copy-on-right-click is off by default and the toggle reaches the store and Rust", async () => {
    const { c, store, calls } = setup();
    await c.start();
    expect(store.getSnapshot().copyOnRightClick).toBe(false);
    await c.onMenu("tools.copy_on_right_click");
    expect(store.getSnapshot().copyOnRightClick).toBe(true);
    expect((calls.find(([n]) => n === "setToggles")![1] as unknown[])[0]).toMatchObject({ copyRightClick: true, copyColumnHeaders: true });
    c.stop();
  });

  it("⌘C copies cells only from focus in the grid", async () => {
    const { c, store, calls } = setup();
    await c.open(["mock:100"]);
    const t = store.activeTab!;
    store.tab(t.id).setSelection({ ...selectCell({ col: 2, row: 4 }), ranges: [{ col: 2, row: 4, width: 1, height: 1 }] });
    const other = focusIn(undefined, "button"); // focus outside the grid, nothing selected
    await c.copy();
    other.remove();
    await c.copy(); // body has focus
    expect(names(calls)).not.toContain("copySelection");
    const grid = focusIn(GRID_ATTR);
    await c.copy();
    grid.remove();
    expect(names(calls)).toContain("copySelection");
  });

  it("a focused text field copies its own selection, with no tab open", async () => {
    const { c, calls } = setup();
    const host = focusIn(undefined, "input");
    const input = host.querySelector("input")!;
    input.value = "datetime format";
    input.setSelectionRange(0, 8);
    await c.copy();
    host.remove();
    expect(calls.find(([n]) => n === "writeClipboard")![1]).toEqual(["datetime"]);
    expect(names(calls)).not.toContain("copySelection");
  });

  it("with the Go to line box open, ⌘C copies the box's text even when DOM focus sits in the grid", async () => {
    const { c, store, calls } = setup();
    await c.open(["mock:100"]);
    const t = store.activeTab!;
    store.tab(t.id).setSelection({ ...selectCell({ col: 2, row: 4 }), ranges: [{ col: 2, row: 4, width: 1, height: 1 }] });
    const { unmount } = render(createElement(GoToLineDialog, { onSubmit() {}, onCancel() {} }));
    const input = screen.getByTestId("goto-input") as HTMLInputElement;
    input.value = "12588";
    input.setSelectionRange(0, 5);
    const grid = focusIn(GRID_ATTR); // a focus steal: the grid host has the focus (and the dialog pulls it back)
    await tick(5);
    await c.copy();
    expect(calls.find(([n]) => n === "writeClipboard")![1]).toEqual(["12588"]);
    expect(names(calls)).not.toContain("copySelection");
    // The box itself focused behaves the same.
    input.focus();
    calls.length = 0;
    await c.copy();
    expect(calls.find(([n]) => n === "writeClipboard")![1]).toEqual(["12588"]);
    expect(names(calls)).not.toContain("copySelection");
    grid.remove();
    unmount();
    // Dialog closed, grid focused: cells copy again.
    const g2 = focusIn(GRID_ATTR);
    calls.length = 0;
    await c.copy();
    g2.remove();
    expect(names(calls)).toContain("copySelection");
  });

  it("the Go to line dialog takes focus back when it moves to the grid, so cut and paste reach the box", async () => {
    const { unmount } = render(createElement(GoToLineDialog, { onSubmit() {}, onCancel() {} }));
    const input = screen.getByTestId("goto-input");
    expect(document.activeElement).toBe(input);
    const grid = focusIn(GRID_ATTR);
    expect(document.activeElement).toBe(input); // focusin outside the dialog returned it
    grid.remove();
    (screen.getByTestId("goto-ok") as HTMLElement).focus();
    expect(document.activeElement).toBe(screen.getByTestId("goto-ok")); // inside the dialog: free to move
    unmount();
  });

  it("selected text outside the grid (Messages) copies that text, not the grid selection", async () => {
    const { c, store, calls } = setup();
    await c.open(["mock:100"]);
    const t = store.activeTab!;
    store.tab(t.id).setSelection({ ...selectCell({ col: 2, row: 4 }), ranges: [{ col: 2, row: 4, width: 1, height: 1 }] });
    const host = focusIn(undefined, "pre");
    const pre = host.querySelector("pre")!;
    pre.textContent = "Messages line one";
    const range = document.createRange();
    range.selectNodeContents(pre);
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);
    await c.copy();
    sel.removeAllRanges();
    host.remove();
    expect(calls.find(([n]) => n === "writeClipboard")![1]).toEqual(["Messages line one"]);
    expect(names(calls)).not.toContain("copySelection");
  });

  it("with no selection nothing is copied", async () => {
    const { c, calls } = setup();
    await c.open(["mock:10"]);
    const grid = focusIn(GRID_ATTR);
    await c.copy();
    grid.remove();
    expect(names(calls)).not.toContain("copySelection");
  });
});

describe("layout save (C-07)", () => {
  it("re-fetches the styles and resets the pages after a save", async () => {
    const { c, store, calls } = setup();
    await c.open(["mock:100"]);
    const t = store.activeTab!;
    const gen = t.generation;
    await c.saveLayout(t.id);
    expect(names(calls)).toContain("saveLayout");
    expect(c.styles.get(t.fileId)).toHaveLength(1);
    expect(store.activeTab!.generation).toBeGreaterThan(gen);
  });

  it("hands Rust the grid's columns and Search options with every layout save (L-02, L-03)", async () => {
    const { c, store } = setup();
    await c.open(["mock:100"]);
    const t = store.activeTab!;
    store.tab(t.id).resizeColumn("FileName", 321);
    store.tab(t.id).hideColumn("Extension");
    const native = (c as unknown as { native: { saveLayout: (id: number, s?: unknown) => Promise<null> } }).native;
    const saved: unknown[] = [];
    native.saveLayout = async (_id, s) => { saved.push(s); return null; };
    await c.saveLayout(t.id);
    await store.closeTab(t.id);
    expect(saved).toHaveLength(2);
    const snap = saved[0] as { columns: { field: string; visible: boolean; width: number | null }[]; behavior: unknown };
    expect(snap.columns.find((x) => x.field === "FileName")!.width).toBe(321);
    expect(snap.columns.find((x) => x.field === "Extension")!.visible).toBe(false);
    expect(snap.behavior).toBeNull(); // an untouched Behavior stays unset
  });
});

describe("TauriBackend over mockIPC", () => {
  it("maps commands to the §3.14 names and returns page bytes untouched", async () => {
    const seen: Array<[string, unknown]> = [];
    mockIPC((cmd, args) => {
      seen.push([cmd, args]);
      if (cmd === "fetch_page") return new Uint8Array([1, 2, 3]).buffer;
      if (cmd === "locate_line") return 7;
      if (cmd === "set_view_state") return { generation: 2, rowCount: 5, groupCount: 0 };
      if (cmd === "close_file") throw { kind: "unknownFile" };
      return null;
    });
    const be = new TauriBackend();
    expect(new Uint8Array(await be.fetchPage({ fileId: 1, generation: 2, start: 0, count: 3, columns: ["A"] }))).toEqual(new Uint8Array([1, 2, 3]));
    expect(await be.locateLine({ fileId: 1, generation: 2, line: 9 })).toBe(7);
    expect(await be.setViewState({ fileId: 1, view: { filter: null, sort: [], groups: [], find: null, taggedOnly: false } })).toEqual({ generation: 2, rowCount: 5, groupCount: 0 });
    expect(seen.find(([c]) => c === "locate_line")![1]).toEqual({ fileId: 1, generation: 2, line: 9 });
    await expect(be.closeFile(1)).rejects.toBeInstanceOf(IpcRejection);
  });
});

describe("layouts save at exit and on Close all (L-02)", () => {
  it("quitting saves every open tab's layout, then asks Rust to exit", async () => {
    const { c, calls } = setup();
    await c.start();
    await c.open(["mock:10", "mock:11"]);
    emitAppClosing();
    await waitFor(() => names(calls).includes("quitApp"));
    expect(names(calls).filter((n) => n === "saveLayout")).toHaveLength(3); // mock:50 from start, and the two
    expect(names(calls).at(-1)).toBe("quitApp");
    c.stop();
  });

  it("A-09: Quit asks first, then saves layouts, with no session save when the session is unchanged", async () => {
    const { c, calls } = setup();
    await c.start();
    await c.open(["mock:10"]);
    calls.length = 0;
    emitAppClosing();
    await waitFor(() => names(calls).includes("quitApp"));
    const n = names(calls);
    expect(n.slice(0, 2)).toEqual(["exitPrompt", "beginExit"]);
    expect(n).not.toContain("saveSession");
    expect(n.indexOf("beginExit")).toBeLessThan(n.indexOf("saveLayout"));
    expect(n.at(-1)).toBe("quitApp");
    c.stop();
  });

  it("A-09: Yes to saving the changed session saves it before the layouts and the exit", async () => {
    const { c, calls } = setup({ exit: { proceed: true, saveSession: true } });
    await c.start();
    await c.open(["mock:10"]);
    calls.length = 0;
    emitAppClosing();
    await waitFor(() => names(calls).includes("quitApp"));
    const n = names(calls);
    expect(n.slice(0, 3)).toEqual(["exitPrompt", "saveSession", "beginExit"]);
    expect(n.indexOf("saveSession")).toBeLessThan(n.indexOf("saveLayout"));
    expect(n.at(-1)).toBe("quitApp");
    c.stop();
  });

  it("A-09: No to leaving keeps the app open: nothing saves and nothing quits", async () => {
    const { c, calls } = setup({ exit: { proceed: false, saveSession: false } });
    await c.start();
    await c.open(["mock:10"]);
    calls.length = 0;
    emitAppClosing();
    await waitFor(() => names(calls).includes("exitPrompt"));
    await tick(10);
    expect(names(calls)).toEqual(["exitPrompt"]);
    // A later Quit asks again.
    emitAppClosing();
    await waitFor(() => names(calls).filter((x) => x === "exitPrompt").length === 2);
    c.stop();
  });

  it("Close all and a session open save each tab's layout before it closes", async () => {
    const a = setup({ confirm: true });
    await a.c.open(["mock:10", "mock:11"]);
    await a.c.closeAll();
    expect(names(a.calls).filter((n) => n === "saveLayout")).toHaveLength(2);
    const b = setup({ session: { kind: "opened", files: [] } });
    await b.c.open(["mock:10", "mock:11"]);
    await b.c.open([], ["/x/a.tle_sess"]);
    expect(names(b.calls).filter((n) => n === "saveLayout")).toHaveLength(2);
  });
});

describe("Tabs, Tools menu wiring", () => {
  it("the Open files submenu lists every path with its tab id, and choosing one activates its tab", async () => {
    const { c, store, menu } = setup();
    await c.start();
    await c.open(["mock:30", "mock:20"]);
    await tick(70);
    const last = menu.at(-1)!;
    // Rust sorts the list in the culture compare (menu.rs `sorted_paths`); the UI sends every open file.
    expect(last.openFiles.map((f) => f.path).sort()).toEqual(["mock:20", "mock:30", "mock:50"]);
    await c.onMenu(`tabs.open_file:${last.openFiles.find((f) => f.path === "mock:20")!.id}`);
    expect(store.activeTab!.path).toBe("mock:20");
    c.stop();
  });

  it("Datetime format, Font, and Font size open one panel; Clear groups clears the groups", async () => {
    const { c, store, seen } = setup();
    await c.open(["mock:50"]);
    for (const id of ["tools.datetime_format", "tools.font", "tools.font_size"]) await c.onMenu(id);
    expect(seen.format).toBe(3);
    const api = store.tab(store.activeTab!.id);
    await api.dispatchView({ type: "group.add", field: "FileName" });
    await c.onMenu("tools.clear_groups");
    await tick(20);
    expect(api.state.view.groups).toEqual([]);
  });
});

describe("Tools menu: collapse and expand all groups (R-05)", () => {
  it("Collapse all groups and Expand all groups call the engine for the active tab", async () => {
    const { c, store, backend } = setup();
    await c.open(["mock:50"]);
    const asked: boolean[] = [];
    const be: Backend = backend;
    be.setAllGroupsExpanded = async (r) => {
      asked.push(r.expanded);
      return { generation: r.generation, rowCount: 1, groupCount: 1 }; // not newer: the tab keeps its view
    };
    await c.onMenu("tools.collapse_groups");
    await c.onMenu("tools.expand_groups");
    expect(asked).toEqual([false, true]);
    expect(store.activeTab!.rowCount).toBe(50);
  });
});

const readyReply = { title: "t", pendingOpens: [] as string[], pendingSessions: [] as string[], copyColumnHeaders: true, copyRightClick: false, multilineTabs: false, detailsPane: false, theme: "System" };

describe("events between listener registration and ui_ready", () => {
  it("an open event that fires while uiReady is in flight still opens", async () => {
    const { c, store } = setup({
      uiReady: async () => {
        emitFilesOpened(["mock:11"]); // Rust emitted it before `ui_ready` returned
        await tick(5);
        return readyReply;
      },
    });
    await c.start();
    await waitFor(() => store.getSnapshot().tabs.length === 1);
    expect(store.getSnapshot().tabs.map((t) => t.path)).toEqual(["mock:11"]);
    c.stop();
  });

  it("an app-closing event during uiReady saves and quits, a menu click during it runs", async () => {
    const { c, calls, store } = setup({
      uiReady: async () => {
        emitAppClosing();
        emitNativeMenu("tabs.close_all");
        await tick(5);
        return readyReply;
      },
    });
    await c.start();
    await waitFor(() => names(calls).includes("quitApp"));
    expect(store.getSnapshot().tabs).toHaveLength(0);
    c.stop();
  });

  it("every listener is registered before uiReady is asked", async () => {
    // An emit before registration would reach nobody; here the stub proves delivery is wired first.
    let wired = false;
    const { c } = setup({
      uiReady: async () => {
        let got = 0;
        const off = (await import("../../src/shell/nativeEvents")).subscribeFilesOpened(() => { got++; });
        emitFilesOpened(["x"]);
        off();
        wired = got === 1;
        return readyReply;
      },
    });
    await c.start();
    expect(wired).toBe(true);
    c.stop();
  });
});

/** A backend whose openFile waits for `release`: the time ingest takes. */
function gated(backend: MockBackend) {
  const orig = backend.openFile.bind(backend);
  let release!: () => void;
  const gate = new Promise<void>((r) => { release = r; });
  backend.openFile = async (r) => { await gate; return orig(r); };
  return release;
}

describe("loading feedback (O-09)", () => {
  it("every open path shows the wait sheet synchronously, before the backend is asked", async () => {
    const { c, store, backend } = setup({ session: { kind: "opened", files: [{ path: "mock:20", taggedLines: [] }] } });
    let backendAsked = false;
    const orig = backend.openFile.bind(backend);
    backend.openFile = async (r) => { backendAsked = true; return orig(r); };

    // Panel, window drop, Dock drop, Open With: all arrive as FilesOpened -> open.
    const p = c.open(["mock:10"]);
    expect(backendAsked).toBe(false);
    expect(store.getSnapshot().loading).toEqual({ name: "mock:10", waiting: 0, bytesDone: 0, bytesTotal: 0 });
    await p;
    expect(store.getSnapshot().loading).toBeNull();

    // Session open (no files asked of the backend until the session reply).
    const s = c.open([], ["/x/a.tle_sess"]);
    expect(store.getSnapshot().loading?.name).toBe("a.tle_sess");
    await s;
    expect(store.getSnapshot().loading).toBeNull();

    // Reopen last closed.
    await store.closeTab(store.getSnapshot().tabs[0]!.id);
    const r = c.reopenLast();
    expect(store.getSnapshot().loading?.name).toBe("mock:20");
    await r;
    expect(store.getSnapshot().loading).toBeNull();
  });

  it("counts the files waiting behind the one loading, and clears on a failed open", async () => {
    const { c, store, backend } = setup();
    const release = gated(backend);
    const p = c.open(["mock:10", "mock:20", "mock:30"]);
    expect(store.getSnapshot().loading).toMatchObject({ name: "mock:10", waiting: 2 });
    release();
    await p;
    expect(store.getSnapshot().loading).toBeNull();

    backend.openFile = async () => { throw new Error("nope"); };
    await c.open(["mock:40"]);
    expect(store.getSnapshot().loading).toBeNull(); // the sheet never sticks
  });

  it("a session's own sheet hands over to its files without blinking off", async () => {
    const { c, store } = setup({ session: { kind: "opened", files: [{ path: "mock:20", taggedLines: [] }, { path: "mock:30", taggedLines: [] }] } });
    const seen: Array<string | null> = [];
    store.subscribe(() => seen.push(store.getSnapshot().loading?.name ?? null));
    await c.open([], ["/x/a.tle_sess"]);
    expect(seen.indexOf(null)).toBe(seen.length - 1); // null only at the end
    expect(seen).toContain("mock:20");
  });

  it("IngestProgress feeds the sheet", async () => {
    const { c, store, backend } = setup();
    const release = gated(backend);
    const p = c.open(["mock:10"]);
    (c as unknown as { onStream(e: unknown): void }).onStream({ event: "ingestProgress", fileId: 1, rows: 5, bytesDone: 50, bytesTotal: 200 });
    expect(store.getSnapshot().loading).toMatchObject({ bytesDone: 50, bytesTotal: 200 });
    release();
    await p;
    expect(store.getSnapshot().loading).toBeNull();
  });

  it("StyleChanged fetches the visible pages of that file's tab again, and ignores a file with no tab", async () => {
    const { c, store, backend } = setup();
    const id = await store.openFile("mock:50");
    const api = store.tab(id);
    api.visibleRows(0, 20);
    await waitFor(() => api.cache.has(0));
    let fetches = 0;
    const real = backend.fetchPage.bind(backend);
    backend.fetchPage = async (r) => { fetches++; return real(r); };
    const onStream = (e: unknown) => (c as unknown as { onStream(e: unknown): void }).onStream(e);
    onStream({ event: "styleChanged", fileId: 999 });
    await tick();
    expect(fetches).toBe(0);
    onStream({ event: "styleChanged", fileId: store.getSnapshot().tabs[0]!.fileId });
    await waitFor(() => fetches > 0);
  });

  it("a source-stop Error drops that tab's cached pages, and nothing else does", async () => {
    const { c, store } = setup();
    const id = await store.openFile("mock:50");
    const other = await store.openFile("mock:50");
    const api = store.tab(id);
    const otherApi = store.tab(other);
    api.visibleRows(0, 20);
    otherApi.visibleRows(0, 20);
    await waitFor(() => api.cache.has(0) && otherApi.cache.has(0));
    const onStream = (e: unknown) => (c as unknown as { onStream(e: unknown): void }).onStream(e);
    const fileId = store.getSnapshot().tabs.find((t) => t.id === id)!.fileId;
    const stop = "'a.csv' changed on disk after it was opened. Its rows can't be shown. Close the tab and open the file again.";
    // Not a stop: another Error for the file, a stop text at Info level, a stop for a file with no tab.
    onStream({ event: "log", message: { level: "error", text: "Could not export.", file: fileId } });
    onStream({ event: "log", message: { level: "info", text: stop, file: fileId } });
    onStream({ event: "log", message: { level: "error", text: stop, file: 999 } });
    onStream({ event: "log", message: { level: "error", text: stop, file: null } });
    expect(api.cache.has(0)).toBe(true);
    onStream({ event: "log", message: { level: "error", text: stop, file: fileId } });
    expect(api.cache.size).toBe(0);
    expect(otherApi.cache.has(0)).toBe(true);
  });

  it("the sheet text follows O-09: name, thousands-separated waiting count", () => {
    expect(loadText({ name: "a.csv", waiting: 0, bytesDone: 0, bytesTotal: 0 })).toBe("Loading file a.csv...");
    expect(loadText({ name: "a.csv", waiting: 1234, bytesDone: 0, bytesTotal: 0 })).toBe("Loading file a.csv... (1,234 more waiting)");
    render(createElement(LoadSheet, { loading: { name: "a.csv", waiting: 2, bytesDone: 50, bytesTotal: 100 } }));
    expect(screen.getByTestId("wait-sheet-text").textContent).toBe("Loading file a.csv... (2 more waiting)");
    expect(screen.getByRole("dialog", { name: "Working..." })).toBeTruthy();
    expect((screen.getByTestId("wait-sheet-progress") as HTMLProgressElement).value).toBe(50);
  });
});
