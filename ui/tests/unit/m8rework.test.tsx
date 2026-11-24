// M8 rework: D-23 font and Best Fit, G-16 / X10 Go to line (dialog, menu wiring, silent no-op).
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MockBackend } from "../../src/backend/mock";
import { GRID_FONT, GRID_FONT_FAMILY, GRID_FONT_SIZE_PX } from "../../src/grid/font";
import { App } from "../../src/shell/App";
import { emitNativeMenu } from "../../src/shell/nativeMenu";
import { GOTO_PROMPT, GOTO_TITLE, parseLineInput } from "../../src/shell/GoToLineDialog";
import { AppStore, setMeasure } from "../../src/shell/store";
import { FakeGrid, tick, waitFor } from "./helpers";

const listenMock = vi.hoisted(() => ({ cb: null as null | ((e: { payload: unknown }) => void) }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  // Only the native-event channel is the menu's; other events (find-open-result) have their own listeners.
  getCurrentWebviewWindow: () => ({
    label: "main",
    listen: async (name: string, cb: (e: { payload: unknown }) => void) => {
      if (name !== "native-event") return () => {};
      listenMock.cb = cb;
      return () => { listenMock.cb = null; };
    },
  }),
}));

afterEach(() => {
  cleanup();
  setMeasure(null);
  vi.restoreAllMocks();
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
});

describe("D-23 font and Best Fit", () => {
  it("the stack is Consolas, ui-monospace, Menlo, monospace at 16 px, and only font.ts spells it", () => {
    expect(GRID_FONT_FAMILY).toBe("Consolas, ui-monospace, Menlo, monospace");
    expect(GRID_FONT_SIZE_PX).toBe(16);
    expect(GRID_FONT).toBe("16px Consolas, ui-monospace, Menlo, monospace");
    const dir = join(__dirname, "../../src");
    const files = (readdirSync(dir, { recursive: true }) as string[]).filter((f) => /\.tsx?$/.test(f) && !f.endsWith("grid/font.ts"));
    for (const f of files) {
      const src = readFileSync(join(dir, f), "utf8");
      expect(src, f).not.toMatch(/Consolas|Menlo|ui-monospace|monospace/);
      expect(src, f).not.toMatch(/\b12px\b/);
    }
  });

  it("Best Fit measures with the font the grid draws and fits the widest text at that font", async () => {
    const fonts: string[] = [];
    const px = (font: string) => Number(/(\d+)px/.exec(font)![1]);
    let font = "";
    const ctx = {
      set font(f: string) { font = f; fonts.push(f); },
      get font() { return font; },
      measureText: (t: string) => ({ width: t.length * px(font) * 0.6 }),
    };
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(ctx as unknown as CanvasRenderingContext2D);
    setMeasure(null); // use the store's own canvas measurer
    const store = new AppStore(new MockBackend());
    const id = await store.openFile("mock:5000");
    const api = store.tab(id);
    api.visibleRows(0, 30);
    await waitFor(() => !!api.cache.locate(30));
    await api.bestFit("FileName");
    expect(fonts).toContain(GRID_FONT);
    expect(fonts.every((f) => f === GRID_FONT)).toBe(true);
    let widest = 0;
    for (let r = 0; r <= 30; r++) {
      const hit = api.cache.locate(r)!;
      const t = (hit.page.text("FileName", hit.i) ?? "").replace(/\r\n|\r|\n/g, " ");
      widest = Math.max(widest, t.length * GRID_FONT_SIZE_PX * 0.6);
    }
    expect(api.state.columns.widths.FileName).toBeGreaterThanOrEqual(widest);
    expect(widest).toBeGreaterThan(12 * 0.6 * 12); // a 12 px measure would come in under the drawn width
  });
});

describe("parseLineInput (G-16)", () => {
  it("accepts integers only", () => {
    expect(parseLineInput("42")).toBe(42);
    expect(parseLineInput(" 7 ")).toBe(7);
    for (const bad of ["", "abc", "4.5", "1e3", "12a", "0x10"]) expect(parseLineInput(bad)).toBeNull();
  });
});

describe("goToLine on the tab API (G-16, X10)", () => {
  it("selects the row of a visible line, in an unsorted view and a sorted one", async () => {
    const store = new AppStore(new MockBackend());
    const id = await store.openFile("mock:1000");
    const api = store.tab(id);
    expect(await api.goToLine(5)).toEqual({ col: 0, row: 4 });
    expect(api.state.selection.focus).toEqual({ col: 0, row: 4 });
    await api.dispatchView({ type: "sort.set", field: "FileSize", direction: "descending" });
    const cell = (await api.goToLine(77))!;
    expect(cell).not.toBeNull();
    await api.cache.ensure(Math.floor(cell.row / 256));
    const hit = api.cache.locate(cell.row)!;
    expect(hit.page.line(hit.i)).toBe(77);
    expect(api.state.selection.focus).toEqual(cell);
  });
  it("does nothing, silently, for a line outside the file", async () => {
    const store = new AppStore(new MockBackend());
    const api = store.tab(await store.openFile("mock:1000"));
    const before = api.state.selection;
    for (const n of [0, -3, 1001, 1.5, Number.NaN]) expect(await api.goToLine(n)).toBeNull();
    expect(api.state.selection).toBe(before);
  });
  it("does nothing when the view does not show the line (the backend returns null)", async () => {
    class HidingBackend extends MockBackend {
      async locateLine() { return null; }
    }
    const store = new AppStore(new HidingBackend());
    const api = store.tab(await store.openFile("mock:1000"));
    const before = api.state.selection;
    expect(await api.goToLine(10)).toBeNull();
    expect(api.state.selection).toBe(before);
  });
});

async function mountApp(rows = 1000) {
  setMeasure((t) => t.length * 7);
  const backend = new MockBackend();
  render(<App backend={backend} Grid={FakeGrid} />);
  await act(async () => {
    (window as unknown as { __tle: { open(p: string): Promise<string> } }).__tle.open(`mock:${rows}`);
    await waitFor(() => !!screen.queryByTestId("fake-grid"));
    await tick(30);
  });
}
const focus = () => (window as unknown as { __tle: { store: { activeTab: { selection: { focus: unknown } } } } }).__tle.store.activeTab.selection.focus;

describe("⌘G Go to line # dialog (D-13, G-16)", () => {
  it("the tools.go_to_line menu event opens a dialog with TLE's title and prompt and an empty field", async () => {
    await mountApp();
    await act(async () => { emitNativeMenu("tools.go_to_line"); });
    const dlg = screen.getByRole("dialog");
    expect(dlg.getAttribute("aria-label")).toBe(GOTO_TITLE);
    expect(GOTO_TITLE).toBe("Go to line #");
    expect(GOTO_PROMPT).toBe("Enter line number");
    expect(dlg.textContent).toContain("Enter line number");
    expect((screen.getByTestId("goto-input") as HTMLInputElement).value).toBe("");
  });
  it("a valid line selects that row and closes; a non-number or a hidden line only closes", async () => {
    await mountApp();
    const submit = async (text: string) => {
      await act(async () => { emitNativeMenu("tools.go_to_line"); });
      fireEvent.change(screen.getByTestId("goto-input"), { target: { value: text } });
      await act(async () => { fireEvent.click(screen.getByTestId("goto-ok")); await tick(20); });
      expect(screen.queryByRole("dialog")).toBeNull();
    };
    expect(focus()).toBeNull();
    await submit("abc");
    expect(focus()).toBeNull();
    await submit("5000"); // past the end of a 1,000-line file: not in view
    expect(focus()).toBeNull();
    await submit("42");
    expect(focus()).toEqual({ col: 0, row: 41 });
    await submit("nope");
    expect(focus()).toEqual({ col: 0, row: 41 });
  });
  it("Cancel and Escape close it without moving", async () => {
    await mountApp();
    await act(async () => { emitNativeMenu("tools.go_to_line"); });
    await act(async () => { fireEvent.click(screen.getByTestId("goto-cancel")); });
    expect(screen.queryByRole("dialog")).toBeNull();
    await act(async () => { emitNativeMenu("tools.go_to_line"); });
    await act(async () => { fireEvent.keyDown(screen.getByTestId("goto-input"), { key: "Escape" }); });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(focus()).toBeNull();
  });
  it("with no tab open the menu event does nothing", async () => {
    render(<App backend={new MockBackend()} Grid={FakeGrid} />);
    await act(async () => { emitNativeMenu("tools.go_to_line"); });
    expect(screen.queryByRole("dialog")).toBeNull();
  });
  it("inside Tauri, a native-event menu payload with id tools.go_to_line opens it", async () => {
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
    await mountApp();
    await waitFor(() => listenMock.cb !== null);
    await act(async () => { listenMock.cb!({ payload: { event: "menu", id: "tools.go_to_line" } }); });
    expect(screen.getByRole("dialog")).toBeTruthy();
    await act(async () => { listenMock.cb!({ payload: { event: "menu", id: "file.open" } }); });
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
  });
});
