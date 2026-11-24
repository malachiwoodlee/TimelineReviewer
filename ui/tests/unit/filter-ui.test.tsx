// M11 and M14 on screen: the auto filter row (F-01, F-02, F-04, F-05), the column popup (F-06), the Filter
// Editor (F-07), the filter panel and recent filters (F-08, F-09), Clear filters and Apply value as filter
// (F-10, F-11, F-14), and the Tag filter (T-05). The engine is the mock, which records each view state
// it is sent; the criteria parser and printer are stood in for by JSON, because the real ones are Rust's
// (crates/engine/tests/filters.rs and crates/query run the criteria for real).
import { act, cleanup, fireEvent, render, screen, waitFor as rtlWaitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MockBackend } from "../../src/backend/mock";
import type { Native } from "../../src/backend/tauri";
import { LINE, TAG } from "../../src/grid/columns";
import type { FilterNode, ViewState } from "../../src/ipc/types";
import { App } from "../../src/shell/App";
import { Controller, type ControllerHooks } from "../../src/shell/controller";
import { filterServices, type ColumnValues, type FilterApi, type FilterState } from "../../src/shell/filter/api";
import { applyValueAsFilter, clearFilters, seedFromLayout } from "../../src/shell/filter/actions";
import { AUTO_OPS, columnConjunct, noRowsFor } from "../../src/shell/filter/model";
import { parseTicks } from "../../src/shell/filter/ticks";
import { filterUi } from "../../src/shell/filter/state";
import { AUTO_FILTER_DELAY_MS } from "../../src/shell/filter/AutoFilterRow";
import { openFindResult } from "../../src/shell/find/openResult";
import { searchModel } from "../../src/shell/find/searchModel";
import { viewOptions } from "../../src/shell/viewOptions";
import { AppStore, setMeasure } from "../../src/shell/store";
import { FakeGrid, tick, waitFor } from "./helpers";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  filterServices.api = null;
  filterUi.reset();
  viewOptions.reset();
});
beforeEach(() => setMeasure((t) => t.length * 7));

const text = (v: string): FilterNode => ({ op: "literal", value: { t: "text", v } });
const col = (name: string): FilterNode => ({ op: "column", name });
const contains = (c: string, v: string): FilterNode => ({ op: "function", name: "Contains", args: [col(c), text(v)] });

interface Fake {
  api: FilterApi;
  states: FilterState[];
  searches: Array<{ column: string; search: string | null }>;
}

const VALUES: Record<string, ColumnValues> = {
  FileName: {
    ty: "text", total: 4, hasBlanks: true,
    items: ["a", "A", "beta", "gamma"].map((v) => ({ value: { t: "text" as const, v }, text: v })),
  },
  Created: {
    ty: "ticks", total: 3, hasBlanks: false,
    items: ["2024-01-01", "2024-01-15", "2024-02-01"].map((d) => ({ value: { t: "ticks" as const, v: String(parseTicks(d)) }, text: d })),
  },
};

function fakeApi(layout: FilterState = { filter: null, recentFilters: [] }): Fake {
  const states: FilterState[] = [];
  const searches: Fake["searches"] = [];
  const api: FilterApi = {
    parse: async (t) => {
      try { return { kind: "ok", node: JSON.parse(t) as FilterNode }; } catch { return { kind: "error", message: "Unexpected character", pos: 2 }; }
    },
    print: async (n) => JSON.stringify(n),
    complete: async () => ({ from: 0, to: 0, items: [] }),
    columnValues: async (_f, column, search) => {
      searches.push({ column, search });
      const all = VALUES[column] ?? { ty: "text", total: 0, hasBlanks: false, items: [] };
      const items = search ? all.items.filter((i) => i.text.toLowerCase().includes(search.toLowerCase())) : all.items;
      return { ...all, items, total: items.length };
    },
    setFilterState: async (_f, s) => { states.push(s); },
    layoutFilterState: async () => layout,
  };
  return { api, states, searches };
}

interface Hook { store: AppStore; backend: MockBackend; open(p: string): Promise<string> }
const hook = () => (window as unknown as { __tle: Hook }).__tle;
const lastView = (): ViewState => hook().backend.viewLog.at(-1)!;

async function openApp(fake: Fake = fakeApi()) {
  filterServices.api = fake.api;
  render(<App backend={new MockBackend()} Grid={FakeGrid} />);
  await act(async () => {
    hook().open("mock:100");
    await waitFor(() => !!screen.queryByTestId("fake-grid"));
    await tick(20);
  });
  const tab = () => hook().store.activeTab!;
  const api = () => hook().store.tab(tab().id);
  return { fake, tab, api, store: hook().store };
}

/** Lets the debounce and the view round trip finish. */
const settle = async () => { await act(async () => { await tick(30); }); };

describe("F-01: the auto filter row", () => {
  it("shows a cell under every header: the indicator blank, Tag a checkbox, the rest an operator and a text box", async () => {
    await openApp();
    expect(screen.getByTestId("auto-filter-row")).toBeTruthy();
    expect(screen.getByTestId(`afr-cell-__indicator`).children.length).toBe(0);
    expect(screen.getByTestId("afr-tag")).toBeTruthy();
    for (const c of ["FileName", "FileSize", "Created", LINE]) {
      expect(screen.getByTestId(`afr-input-${c}`)).toBeTruthy();
      expect(screen.getByTestId(`afr-op-btn-${c}`).getAttribute("title")).toBe(c === LINE ? "Equals" : "Contains");
    }
  });

  it("Hide Auto Filter Row removes it and Show brings it back", async () => {
    const r = await openApp();
    act(() => filterUi.setAutoRow(r.tab().id, false));
    expect(screen.queryByTestId("auto-filter-row")).toBeNull();
    act(() => filterUi.setAutoRow(r.tab().id, true));
    expect(screen.getByTestId("auto-filter-row")).toBeTruthy();
  });
});

function controllerFor(store: AppStore, backend: MockBackend) {
  const native = { setMenuState: async () => {}, saveLayout: async () => null } as unknown as Native;
  const hooks: ControllerHooks = { onMessages() {}, openMessages() {}, onToggleMessages() {}, onOpenFilesList() {}, onFormatPanel() {}, scrollTo() {}, onError() {} } as unknown as ControllerHooks;
  return new Controller(store, native, backend, hooks);
}

describe("F-04: a text filter applies 1,250 ms after the last keystroke", () => {
  it("the delay is 1,250 ms", () => {
    expect(AUTO_FILTER_DELAY_MS).toBe(1250);
  });

  it("waits, then applies Contains; a newer edit replaces the older one", async () => {
    await openApp();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const before = hook().backend.viewLog.length;
    const input = screen.getByTestId("afr-input-FileName");
    fireEvent.change(input, { target: { value: "a" } });
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    fireEvent.change(input, { target: { value: "ab" } });
    await act(async () => { await vi.advanceTimersByTimeAsync(1249); });
    expect(hook().backend.viewLog.length).toBe(before); // 1,249 ms after the second key: nothing yet
    await act(async () => { await vi.advanceTimersByTimeAsync(2); });
    expect(hook().backend.viewLog.length).toBe(before + 1); // one view for both keys
    expect(lastView().filter).toEqual(contains("FileName", "ab"));
  });

  it("Clear filters inside the delay drops the typed text: nothing is applied later and the cell is empty", async () => {
    const r = await openApp();
    const c = controllerFor(r.store, hook().backend);
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const input = screen.getByTestId("afr-input-FileName") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "evil" } });
    await act(async () => { await vi.advanceTimersByTimeAsync(300); });
    await act(async () => { await c.onMenu("tools.clear_filters"); });
    const n = hook().backend.viewLog.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
    expect(hook().backend.viewLog.length).toBe(n);
    expect(lastView().filter).toBeNull();
    expect(input.value).toBe("");
  });

  it("Enter applies at once", async () => {
    await openApp();
    const input = screen.getByTestId("afr-input-FileName");
    fireEvent.change(input, { target: { value: "x" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await settle();
    expect(lastView().filter).toEqual(contains("FileName", "x"));
    expect((input as HTMLInputElement).value).toBe("x");
  });

  it("clearing the text removes the column's filter and leaves the others", async () => {
    const { api } = await openApp();
    const a = screen.getByTestId("afr-input-FileName");
    const b = screen.getByTestId("afr-input-Extension");
    fireEvent.change(a, { target: { value: "x" } }); fireEvent.keyDown(a, { key: "Enter" });
    await settle();
    fireEvent.change(b, { target: { value: "y" } }); fireEvent.keyDown(b, { key: "Enter" });
    await settle();
    expect(lastView().filter).toEqual({ op: "and", children: [contains("FileName", "x"), contains("Extension", "y")] });
    fireEvent.change(a, { target: { value: "" } }); fireEvent.keyDown(a, { key: "Enter" });
    await settle();
    expect(lastView().filter).toEqual(contains("Extension", "y"));
    expect(columnConjunct(api().state.view.filter, "FileName")).toBeNull();
  });
});

describe("F-02: the operator menu", () => {
  it("lists the operators in order and applies a new operator to the text already typed", async () => {
    await openApp();
    const input = screen.getByTestId("afr-input-FileName");
    fireEvent.change(input, { target: { value: "ab" } }); fireEvent.keyDown(input, { key: "Enter" });
    await settle();
    fireEvent.click(screen.getByTestId("afr-op-btn-FileName"));
    expect(screen.getAllByRole("menuitemradio").map((b) => b.textContent?.replace("✓", ""))).toEqual(AUTO_OPS.map((o) => o.label));
    expect(screen.getByTestId("afr-op-contains").getAttribute("aria-checked")).toBe("true");
    fireEvent.click(screen.getByTestId("afr-op-beginsWith"));
    await settle();
    expect(lastView().filter).toEqual({ op: "function", name: "StartsWith", args: [col("FileName"), text("ab")] });
    expect(screen.getByTestId("afr-op-btn-FileName").getAttribute("title")).toBe("Begins With");
  });

  it("an operator picked with no text waits for text; Is Blank needs none and disables the box", async () => {
    await openApp();
    const before = hook().backend.viewLog.length;
    fireEvent.click(screen.getByTestId("afr-op-btn-FileName"));
    fireEvent.click(screen.getByTestId("afr-op-endsWith"));
    await settle();
    expect(hook().backend.viewLog.length).toBe(before);
    const input = screen.getByTestId("afr-input-FileName") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "z" } }); fireEvent.keyDown(input, { key: "Enter" });
    await settle();
    expect(lastView().filter).toEqual({ op: "function", name: "EndsWith", args: [col("FileName"), text("z")] });
    fireEvent.click(screen.getByTestId("afr-op-btn-FileName"));
    fireEvent.click(screen.getByTestId("afr-op-isBlank"));
    await settle();
    expect(lastView().filter).toEqual({ op: "function", name: "IsNullOrEmpty", args: [col("FileName")] });
    expect(input.disabled).toBe(true);
  });

  it("a number column compares typed: Greater than 10", async () => {
    await openApp();
    fireEvent.click(screen.getByTestId("afr-op-btn-FileSize"));
    fireEvent.click(screen.getByTestId("afr-op-greater"));
    const input = screen.getByTestId("afr-input-FileSize");
    fireEvent.change(input, { target: { value: "10" } }); fireEvent.keyDown(input, { key: "Enter" });
    await settle();
    expect(lastView().filter).toEqual({ op: "compare", cmp: "gt", left: col("FileSize"), right: { op: "literal", value: { t: "uInt64", v: "10" } } });
  });
});

describe("F-05, T-05: the Tag checkbox in the auto filter row", () => {
  it("cycles all rows, tagged rows only, untagged rows only, all rows", async () => {
    const { api } = await openApp();
    const box = () => screen.getByTestId("afr-tag") as HTMLInputElement;
    expect(box().dataset.state).toBe("any");
    expect(box().indeterminate).toBe(true);
    const tagEq = (v: boolean): FilterNode => ({ op: "compare", cmp: "eq", left: col("Tag"), right: { op: "literal", value: { t: "bool", v } } });
    fireEvent.click(box()); await settle();
    expect(lastView().filter).toEqual(tagEq(true));
    expect(box().dataset.state).toBe("tagged");
    expect(box().checked).toBe(true);
    fireEvent.click(box()); await settle();
    expect(lastView().filter).toEqual(tagEq(false));
    expect(box().dataset.state).toBe("untagged");
    fireEvent.click(box()); await settle();
    expect(lastView().filter).toBeNull();
    expect(box().dataset.state).toBe("any");
    expect(api().state.view.taggedOnly).toBe(false);
  });

  it("combines with a text filter and a tag change rebuilds the view (T-08)", async () => {
    const { api } = await openApp();
    const input = screen.getByTestId("afr-input-FileName");
    fireEvent.change(input, { target: { value: "x" } }); fireEvent.keyDown(input, { key: "Enter" });
    await settle();
    fireEvent.click(screen.getByTestId("afr-tag")); await settle();
    expect(lastView().filter).toMatchObject({ op: "and" });
    const n = hook().backend.viewLog.length;
    await act(async () => { await api().afterTagChange(); });
    expect(hook().backend.viewLog.length).toBe(n + 1); // the view depends on Tag, so it rebuilds
  });
});

describe("F-08: the filter panel", () => {
  it("is absent without a filter, then shows the filter as words with the enable box checked", async () => {
    await openApp();
    expect(screen.queryByTestId("filter-panel")).toBeNull();
    const input = screen.getByTestId("afr-input-FileName");
    fireEvent.change(input, { target: { value: "ab" } }); fireEvent.keyDown(input, { key: "Enter" });
    await settle();
    expect(screen.getByTestId("fp-text").textContent).toBe("[FileName] Contains 'ab'");
    expect((screen.getByTestId("fp-enabled") as HTMLInputElement).checked).toBe(true);
  });

  it("the checkbox switches the filter off and on without losing it; the layout keeps both states", async () => {
    const fake = fakeApi();
    await openApp(fake);
    const input = screen.getByTestId("afr-input-FileName");
    fireEvent.change(input, { target: { value: "ab" } }); fireEvent.keyDown(input, { key: "Enter" });
    await settle();
    fireEvent.click(screen.getByTestId("fp-enabled")); await settle();
    expect(lastView().filter).toBeNull();
    expect(screen.getByTestId("fp-text").textContent).toBe("[FileName] Contains 'ab'");
    expect((screen.getByTestId("afr-input-FileName") as HTMLInputElement).value).toBe("ab");
    expect(JSON.parse(fake.states.at(-1)!.filter!.criteria)).toEqual(contains("FileName", "ab"));
    expect(fake.states.at(-1)!.filter!.enabled).toBe(false);
    fireEvent.click(screen.getByTestId("fp-enabled")); await settle();
    expect(lastView().filter).toEqual(contains("FileName", "ab"));
    expect(fake.states.at(-1)!.filter!.enabled).toBe(true);
  });

  it("typing in a column while the filter is off turns it back on, keeping the other columns", async () => {
    await openApp();
    const a = screen.getByTestId("afr-input-FileName");
    fireEvent.change(a, { target: { value: "x" } }); fireEvent.keyDown(a, { key: "Enter" });
    await settle();
    fireEvent.click(screen.getByTestId("fp-enabled")); await settle();
    const b = screen.getByTestId("afr-input-Extension");
    fireEvent.change(b, { target: { value: "y" } }); fireEvent.keyDown(b, { key: "Enter" });
    await settle();
    expect(lastView().filter).toEqual({ op: "and", children: [contains("FileName", "x"), contains("Extension", "y")] });
    expect((screen.getByTestId("fp-enabled") as HTMLInputElement).checked).toBe(true);
  });

  it("Clear removes the filter, and an unsupported fragment shows in red", async () => {
    const { api } = await openApp();
    await act(async () => { await api().dispatchView({ type: "filter.set", filter: { op: "unsupported", text: "Foo([A])" } }); });
    expect(screen.getByTestId("fp-text").dataset.unsupported).toBe("true");
    expect(screen.getByTestId("fp-text").textContent).toBe("Foo([A])");
    fireEvent.click(screen.getByTestId("fp-clear")); await settle();
    expect(lastView().filter).toBeNull();
    expect(screen.queryByTestId("filter-panel")).toBeNull();
  });
});

describe("F-06: the Excel-style column popup", () => {
  const open = async (column = "FileName") => {
    const r = await openApp();
    act(() => filterUi.openPopup(r.tab().id, column, { x: 100, y: 20, width: 120, height: 26 }));
    await settle();
    return r;
  };

  it("has the observed layout: two tabs, the search box, (All), (Blanks), the values in order, Clear Filter disabled, Close, a grip", async () => {
    await open();
    expect(within(screen.getByTestId("column-filter-popup")).getAllByRole("tab").map((t) => t.textContent)).toEqual(["Values", "Text Filters"]);
    expect(screen.getByTestId("pf-tab-values").getAttribute("aria-selected")).toBe("true");
    expect((screen.getByTestId("pv-search") as HTMLInputElement).placeholder).toBe("Enter text to search...");
    const labels = Array.from(screen.getByTestId("pv-list").querySelectorAll("label")).map((l) => l.textContent);
    // Lowercase before uppercase, no counts.
    expect(labels).toEqual(["(All)", "(Blanks)", "a", "A", "beta", "gamma"]);
    expect((screen.getByTestId("pf-clear") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("pf-close").textContent).toBe("Close");
    expect(screen.getByTestId("pf-grip")).toBeTruthy();
    expect((screen.getByTestId("pv-all") as HTMLInputElement).checked).toBe(true);
  });

  it("the second tab is named for the column's type", async () => {
    await open("FileSize");
    expect(screen.getByTestId("pf-tab-filters").textContent).toBe("Number Filters");
    cleanup();
    filterUi.reset();
    await open("Created");
    expect(screen.getByTestId("pf-tab-filters").textContent).toBe("Date Filters");
  });

  it("unchecking a value filters at once with everything else; (All) checks them all again", async () => {
    const { api } = await open();
    fireEvent.click(screen.getByTestId("pv-value-beta")); await settle();
    expect(lastView().filter).toEqual({
      op: "not", child: { op: "function", name: "ExactIn", args: [col("FileName"), { op: "literal", value: { t: "text", v: "beta" } }] },
    });
    expect((screen.getByTestId("pv-value-beta") as HTMLInputElement).checked).toBe(false);
    expect((screen.getByTestId("pv-value-a") as HTMLInputElement).checked).toBe(true);
    expect((screen.getByTestId("pv-all") as HTMLInputElement).indeterminate).toBe(true);
    expect((screen.getByTestId("pf-clear") as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(screen.getByTestId("pv-all")); await settle();
    expect(lastView().filter).toBeNull();
    expect(api().state.view.filter).toBeNull();
  });

  it("(All) unchecked shows nothing; checking one value then shows only it, case-sensitive keys apart", async () => {
    await open();
    fireEvent.click(screen.getByTestId("pv-all")); await settle();
    expect(lastView().filter).toEqual(noRowsFor("FileName"));
    expect((screen.getByTestId("pv-blanks") as HTMLInputElement).checked).toBe(false);
    fireEvent.click(screen.getByTestId("pv-value-A")); await settle();
    expect(lastView().filter).toEqual({ op: "function", name: "ExactIn", args: [col("FileName"), { op: "literal", value: { t: "text", v: "A" } }] });
    expect((screen.getByTestId("pv-value-A") as HTMLInputElement).checked).toBe(true);
    expect((screen.getByTestId("pv-value-a") as HTMLInputElement).checked).toBe(false); // "a" is its own value
    fireEvent.click(screen.getByTestId("pv-blanks")); await settle();
    expect(lastView().filter).toMatchObject({ op: "or" });
  });

  it("the search box asks the engine, after a short delay, and narrows the list", async () => {
    const r = await open();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    fireEvent.change(screen.getByTestId("pv-search"), { target: { value: "bet" } });
    await act(async () => { await vi.advanceTimersByTimeAsync(300); });
    vi.useRealTimers();
    await rtlWaitFor(() => expect(Array.from(screen.getByTestId("pv-list").querySelectorAll("label")).map((l) => l.textContent)).toEqual(["(All)", "(Blanks)", "beta"]));
    expect(r.fake.searches.at(-1)).toEqual({ column: "FileName", search: "bet" });
  });

  it("a selection made under a search keeps earlier choices", async () => {
    await open();
    fireEvent.click(screen.getByTestId("pv-all")); // nothing checked
    await settle();
    fireEvent.click(screen.getByTestId("pv-value-gamma")); await settle();
    fireEvent.change(screen.getByTestId("pv-search"), { target: { value: "bet" } });
    await rtlWaitFor(() => expect(screen.queryByTestId("pv-value-gamma")).toBeNull());
    fireEvent.click(screen.getByTestId("pv-value-beta")); await settle();
    const f = lastView().filter as { op: string; name: string; args: Array<{ value?: { v: string } }> };
    expect(f.name).toBe("ExactIn");
    expect(f.args.slice(1).map((v) => v.value!.v).sort()).toEqual(["beta", "gamma"]);
  });

  it("Clear Filter removes this column's filter only; Close and Escape close the popup", async () => {
    const r = await open();
    const other = screen.getByTestId("afr-input-Extension");
    fireEvent.change(other, { target: { value: "k" } }); fireEvent.keyDown(other, { key: "Enter" });
    await settle();
    fireEvent.click(screen.getByTestId("pv-value-beta")); await settle();
    fireEvent.click(screen.getByTestId("pf-clear")); await settle();
    expect(lastView().filter).toEqual(contains("Extension", "k"));
    fireEvent.click(screen.getByTestId("pf-close"));
    expect(screen.queryByTestId("column-filter-popup")).toBeNull();
    act(() => filterUi.openPopup(r.tab().id, "FileName", { x: 0, y: 0, width: 50, height: 26 }));
    expect(screen.getByTestId("column-filter-popup")).toBeTruthy();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByTestId("column-filter-popup")).toBeNull();
  });

  it("the grip resizes the popup", async () => {
    await open();
    const box = screen.getByTestId("column-filter-popup");
    const w0 = parseInt(box.style.width, 10);
    const grip = screen.getByTestId("pf-grip");
    fireEvent.pointerDown(grip, { clientX: 300, clientY: 300, pointerId: 1 });
    fireEvent.pointerMove(grip, { clientX: 360, clientY: 340, pointerId: 1 });
    expect(parseInt(box.style.width, 10)).toBe(w0 + 60);
    fireEvent.pointerUp(grip, { pointerId: 1 });
  });

  it("a timestamp column shows a year, month, day tree; unchecking a month unchecks its days", async () => {
    await open("Created");
    expect(screen.getByTestId("pv-year-2024")).toBeTruthy();
    expect(screen.getByTestId("pv-month-2024-01")).toBeTruthy();
    expect(screen.getByTestId("pv-value-2024-01-15")).toBeTruthy();
    fireEvent.click(screen.getByTestId("pv-month-2024-01")); await settle();
    expect((screen.getByTestId("pv-value-2024-01-01") as HTMLInputElement).checked).toBe(false);
    expect((screen.getByTestId("pv-value-2024-02-01") as HTMLInputElement).checked).toBe(true);
    expect((screen.getByTestId("pv-year-2024") as HTMLInputElement).indeterminate).toBe(true);
    expect(lastView().filter).toMatchObject({ op: "not" });
  });

  it("Text Filters writes the same filter as the auto filter row, and the row shows it", async () => {
    await open();
    fireEvent.click(screen.getByTestId("pf-tab-filters"));
    fireEvent.change(screen.getByTestId("pf-op"), { target: { value: "endsWith" } });
    const v = screen.getByTestId("pf-value");
    fireEvent.change(v, { target: { value: ".exe" } }); fireEvent.keyDown(v, { key: "Enter" });
    await settle();
    expect(lastView().filter).toEqual({ op: "function", name: "EndsWith", args: [col("FileName"), text(".exe")] });
    expect((screen.getByTestId("afr-input-FileName") as HTMLInputElement).value).toBe(".exe");
    expect(screen.getByTestId("afr-op-btn-FileName").getAttribute("title")).toBe("Ends With");
  });
});

describe("F-07: the Filter Editor", () => {
  const open = async (fake = fakeApi()) => {
    const r = await openApp(fake);
    act(() => filterUi.openEditor(r.tab().id));
    return r;
  };

  it("builds a filter in the visual tree and OK applies it", async () => {
    await open();
    expect(screen.getByTestId("fe-group-root")).toBeTruthy();
    fireEvent.click(screen.getByTestId("fe-add-cond-root"));
    fireEvent.change(screen.getByTestId("fe-col-0"), { target: { value: "FileName" } });
    fireEvent.change(screen.getByTestId("fe-val-0"), { target: { value: "ab" } });
    fireEvent.click(screen.getByTestId("fe-add-cond-root"));
    fireEvent.change(screen.getByTestId("fe-col-1"), { target: { value: "FileSize" } });
    fireEvent.change(screen.getByTestId("fe-op-1"), { target: { value: "greater" } });
    fireEvent.change(screen.getByTestId("fe-val-1"), { target: { value: "5" } });
    fireEvent.click(screen.getByTestId("fe-ok")); await settle();
    expect(lastView().filter).toEqual({
      op: "and",
      children: [contains("FileName", "ab"), { op: "compare", cmp: "gt", left: col("FileSize"), right: { op: "literal", value: { t: "uInt64", v: "5" } } }],
    });
    expect(screen.queryByTestId("filter-editor")).toBeNull();
    expect((screen.getByTestId("afr-input-FileName") as HTMLInputElement).value).toBe("ab"); // the row shows it
  });

  it("an Or group and Not And negate; a number column flags text that is not a number", async () => {
    await open();
    fireEvent.change(screen.getByTestId("fe-join-root"), { target: { value: "notor" } });
    fireEvent.click(screen.getByTestId("fe-add-cond-root"));
    fireEvent.change(screen.getByTestId("fe-col-0"), { target: { value: "FileSize" } });
    fireEvent.change(screen.getByTestId("fe-op-0"), { target: { value: "equals" } });
    fireEvent.change(screen.getByTestId("fe-val-0"), { target: { value: "abc" } });
    expect(screen.getByTestId("fe-val-0").getAttribute("aria-invalid")).toBe("true");
    fireEvent.change(screen.getByTestId("fe-val-0"), { target: { value: "12" } });
    expect(screen.getByTestId("fe-val-0").getAttribute("aria-invalid")).toBe("false");
    fireEvent.click(screen.getByTestId("fe-apply")); await settle();
    expect(lastView().filter).toMatchObject({ op: "not", child: { op: "compare", cmp: "eq" } });
    expect(screen.getByTestId("filter-editor")).toBeTruthy(); // Apply keeps it open
  });

  it("Cancel and Escape close without applying", async () => {
    const r = await open();
    const n = hook().backend.viewLog.length;
    fireEvent.click(screen.getByTestId("fe-add-cond-root"));
    fireEvent.change(screen.getByTestId("fe-val-0"), { target: { value: "zzz" } });
    fireEvent.click(screen.getByTestId("fe-cancel"));
    expect(screen.queryByTestId("filter-editor")).toBeNull();
    act(() => filterUi.openEditor(r.tab().id));
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByTestId("filter-editor")).toBeNull();
    expect(hook().backend.viewLog.length).toBe(n);
  });

  it("opens on the current filter, and removing every row then OK clears it", async () => {
    const r = await openApp();
    await act(async () => { await r.api().dispatchView({ type: "filter.set", filter: contains("FileName", "q") }); });
    act(() => filterUi.openEditor(r.tab().id));
    expect((screen.getByTestId("fe-val-0") as HTMLInputElement).value).toBe("q");
    fireEvent.click(screen.getByTestId("fe-remove-0"));
    fireEvent.click(screen.getByTestId("fe-ok")); await settle();
    expect(lastView().filter).toBeNull();
  });

  it("the Text tab shows the printed criteria, applies edited text, and reports a parse error without closing", async () => {
    await open();
    fireEvent.click(screen.getByTestId("fe-tab-text"));
    const area = (await rtlWaitFor(() => screen.getByTestId("fe-text"))) as HTMLTextAreaElement;
    fireEvent.change(area, { target: { value: "not json" } });
    fireEvent.click(screen.getByTestId("fe-ok")); await settle();
    expect(screen.getByTestId("fe-error").textContent).toContain("Unexpected character");
    expect(screen.getByTestId("filter-editor")).toBeTruthy();
    fireEvent.change(area, { target: { value: JSON.stringify(contains("FileName", "t")) } });
    expect(screen.queryByTestId("fe-error")).toBeNull();
    fireEvent.click(screen.getByTestId("fe-tab-visual")); await settle();
    expect((screen.getByTestId("fe-val-0") as HTMLInputElement).value).toBe("t"); // the text became rows
    fireEvent.click(screen.getByTestId("fe-ok")); await settle();
    expect(lastView().filter).toEqual(contains("FileName", "t"));
  });

  it("the Text tab asks for completions and applies a chosen one", async () => {
    const fake = fakeApi();
    fake.api.complete = async () => ({ from: 0, to: 2, items: [{ label: "FileName", kind: "column", insert: "[FileName]" }] });
    await open(fake);
    fireEvent.click(screen.getByTestId("fe-tab-text"));
    const area = (await rtlWaitFor(() => screen.getByTestId("fe-text"))) as HTMLTextAreaElement;
    fireEvent.change(area, { target: { value: "fi" } });
    await rtlWaitFor(() => expect(screen.getByTestId("fe-completion-FileName")).toBeTruthy());
    fireEvent.keyDown(area, { key: "Enter" });
    await settle();
    expect(area.value).toBe("[FileName]");
    expect(screen.queryByTestId("fe-completions")).toBeNull();
  });

  it("an expression the rows cannot show is kept and listed as written", async () => {
    const r = await openApp();
    const odd: FilterNode = { op: "unsupported", text: "Foo([A])" };
    await act(async () => { await r.api().dispatchView({ type: "filter.set", filter: { op: "and", children: [contains("FileName", "q"), odd] } }); });
    act(() => filterUi.openEditor(r.tab().id));
    expect(screen.getByTestId("fe-raw-1").textContent).toContain("Foo([A])");
    fireEvent.click(screen.getByTestId("fe-ok")); await settle();
    expect(lastView().filter).toEqual({ op: "and", children: [contains("FileName", "q"), odd] });
  });
});

describe("F-09: recent filters", () => {
  it("an applied editor filter joins the list (newest first, no duplicates, 20 at most) and can be re-applied", async () => {
    const fake = fakeApi();
    const r = await openApp(fake);
    for (const v of ["one", "two", "one"]) {
      act(() => filterUi.openEditor(r.tab().id));
      fireEvent.click(screen.getByTestId("fe-add-cond-root"));
      fireEvent.change(screen.getByTestId("fe-col-0"), { target: { value: "FileName" } });
      fireEvent.change(screen.getByTestId("fe-val-0"), { target: { value: v } });
      fireEvent.click(screen.getByTestId("fe-ok")); await settle();
    }
    expect(filterUi.tab(r.tab().id).mru.map((t) => JSON.parse(t).args[1].value.v)).toEqual(["one", "two"]);
    expect(fake.states.at(-1)!.recentFilters.length).toBe(2);
    fireEvent.click(screen.getByTestId("fp-mru"));
    fireEvent.click(screen.getByTestId("fp-mru-1")); await settle();
    expect(lastView().filter).toEqual(contains("FileName", "two"));
  });

  it("keeps twenty", async () => {
    const r = await openApp();
    for (let i = 0; i < 25; i++) {
      act(() => filterUi.setMru(r.tab().id, [`f${i}`, ...filterUi.tab(r.tab().id).mru]));
    }
    expect(filterUi.tab(r.tab().id).mru.length).toBe(20);
  });
});

describe("F-10, F-14: Clear filters (⌘E)", () => {

  it("clears every column filter and the find text, and leaves sorting and grouping", async () => {
    const r = await openApp();
    const c = controllerFor(r.store, hook().backend);
    await act(async () => {
      await r.api().dispatchView({ type: "sort.set", field: "FileName", direction: "ascending" });
      await r.api().dispatchView({ type: "group.add", field: "Extension" });
      await r.api().dispatchView({ type: "filter.set", filter: contains("FileName", "q") });
      await r.api().dispatchView({ type: "find.set", query: { text: "abc", mode: "filter", condition: "contains", parser: "mixed" } });
    });
    expect(lastView().find).not.toBeNull();
    await act(async () => { await c.onMenu("tools.clear_filters"); });
    const v = lastView();
    expect(v.filter).toBeNull();
    expect(v.find).toBeNull();
    expect(v.sort).toEqual([{ field: "FileName", direction: "ascending" }]);
    expect(v.groups).toEqual(["Extension"]);
    expect((screen.getByTestId("afr-input-FileName") as HTMLInputElement).value).toBe("");
    expect(screen.queryByTestId("filter-panel")).toBeNull();
  });

  it("also clears a filter the panel switched off", async () => {
    const r = await openApp();
    await act(async () => {
      await r.api().dispatchView({ type: "filter.set", filter: contains("FileName", "q") });
    });
    fireEvent.click(screen.getByTestId("fp-enabled")); await settle();
    expect(screen.getByTestId("filter-panel")).toBeTruthy();
    await act(async () => { await clearFilters(r.api()); });
    expect(screen.queryByTestId("filter-panel")).toBeNull();
    expect(filterUi.tab(r.tab().id).stash).toBeNull();
  });
});

describe("Clear filters empties the find box; a Find result clears the switched-off filter", () => {
  it("⌘E empties the find box text", async () => {
    const r = await openApp();
    searchModel.setText(r.tab().id, "chrome");
    const c = controllerFor(r.store, hook().backend);
    await act(async () => { await c.onMenu("tools.clear_filters"); });
    expect(searchModel.get(r.tab().id).text).toBe("");
  });

  it("find.openResult drops the panel's switched-off filter, so the next column edit does not bring it back", async () => {
    const r = await openApp();
    await act(async () => { await r.api().dispatchView({ type: "filter.set", filter: contains("FileName", "old") }); });
    fireEvent.click(screen.getByTestId("fp-enabled")); await settle();
    expect(filterUi.tab(r.tab().id).stash).not.toBeNull();
    await act(async () => { await openFindResult(r.store, { fileId: r.tab().fileId, term: "x" }); });
    expect(filterUi.tab(r.tab().id).stash).toBeNull();
    const input = screen.getByTestId("afr-input-Extension");
    fireEvent.change(input, { target: { value: "y" } }); fireEvent.keyDown(input, { key: "Enter" });
    await settle();
    expect(lastView().filter).toEqual(contains("Extension", "y"));
  });
});

describe("F-11: Apply value as filter (⇧⌘F)", () => {
  it("writes the focused cell's text into its column's auto filter cell, so it filters with Contains", async () => {
    const r = await openApp();
    const api = r.api();
    api.visibleRows(0, 30);
    await waitFor(() => api.cache.has(0));
    const names = r.tab().columns.order.filter((n) => !r.tab().columns.hidden.includes(n));
    const colIx = names.indexOf("FileName");
    api.setSelection({ focus: { col: colIx, row: 2 }, edge: { col: colIx, row: 2 }, ranges: [{ col: colIx, row: 2, width: 1, height: 1 }] });
    const cellText = api.cache.locate(2)!.page.text("FileName", api.cache.locate(2)!.i)!;
    await act(async () => { await applyValueAsFilter(api); });
    expect(lastView().filter).toEqual(contains("FileName", cellText));
    expect((screen.getByTestId("afr-input-FileName") as HTMLInputElement).value).toBe(cellText);
  });

  it("uses the operator the cell shows, and Line writes its number", async () => {
    const r = await openApp();
    const api = r.api();
    api.visibleRows(0, 30);
    await waitFor(() => api.cache.has(0));
    filterUi.setOp(r.tab().id, "FileName", "equals");
    const names = r.tab().columns.order.filter((n) => !r.tab().columns.hidden.includes(n));
    const at = (name: string, row: number) => api.setSelection({ focus: { col: names.indexOf(name), row }, edge: { col: names.indexOf(name), row }, ranges: [{ col: names.indexOf(name), row, width: 1, height: 1 }] });
    at("FileName", 1);
    await act(async () => { await applyValueAsFilter(api); });
    expect(lastView().filter).toMatchObject({ op: "compare", cmp: "eq" });
    // Line starts with Equals, as TLE shows `=` for it: Line 5 only, not 15, 50 to 59, ...
    expect(filterUi.opFor(r.tab().id, LINE)).toBe("equals");
    expect(screen.getByTestId(`afr-op-btn-${LINE}`).getAttribute("title")).toBe("Equals");
    at(LINE, 4);
    await act(async () => { await applyValueAsFilter(api); });
    const f = lastView().filter as { children: FilterNode[] };
    expect(f.children[1]).toEqual({ op: "compare", cmp: "eq", left: col("Line"), right: { op: "literal", value: { t: "uInt64", v: "5" } } });
  });

  it("typing 12 into Line's cell filters Line equal to 12", async () => {
    await openApp();
    const input = screen.getByTestId(`afr-input-${LINE}`);
    fireEvent.change(input, { target: { value: "12" } }); fireEvent.keyDown(input, { key: "Enter" });
    await settle();
    expect(lastView().filter).toEqual({ op: "compare", cmp: "eq", left: col("Line"), right: { op: "literal", value: { t: "uInt64", v: "12" } } });
  });

  it("does nothing with no focus, on the Tag column, or when the row is not loaded", async () => {
    const r = await openApp();
    const api = r.api();
    const n = hook().backend.viewLog.length;
    await act(async () => { await applyValueAsFilter(api); });
    const names = r.tab().columns.order.filter((c) => !r.tab().columns.hidden.includes(c));
    const colIx = names.indexOf(TAG);
    api.setSelection({ focus: { col: colIx, row: 0 }, edge: { col: colIx, row: 0 }, ranges: [{ col: colIx, row: 0, width: 1, height: 1 }] });
    await act(async () => { await applyValueAsFilter(api); });
    expect(hook().backend.viewLog.length).toBe(n);
  });
});

describe("the layout's filter on open (F-08, F-09)", () => {
  it("an enabled layout filter applies and its recent list loads", async () => {
    const fake = fakeApi({ filter: { criteria: JSON.stringify(contains("FileName", "L")), enabled: true }, recentFilters: ["r1", "r2"] });
    const r = await openApp(fake);
    await rtlWaitFor(() => expect(lastView().filter).toEqual(contains("FileName", "L")));
    expect(filterUi.tab(r.tab().id).mru).toEqual(["r1", "r2"]);
    expect(screen.getByTestId("fp-text").textContent).toBe("[FileName] Contains 'L'");
  });

  it("a disabled layout filter shows in the panel, switched off, and does not filter", async () => {
    const fake = fakeApi({ filter: { criteria: JSON.stringify(contains("FileName", "L")), enabled: false }, recentFilters: [] });
    await openApp(fake);
    await rtlWaitFor(() => expect(screen.getByTestId("fp-text")).toBeTruthy());
    expect((screen.getByTestId("fp-enabled") as HTMLInputElement).checked).toBe(false);
    expect(hook().backend.viewLog.every((v) => v.filter === null)).toBe(true);
  });

  it("a criteria text that does not parse, or no services at all, leaves the tab unfiltered", async () => {
    const fake = fakeApi({ filter: { criteria: "not json", enabled: true }, recentFilters: [] });
    await openApp(fake);
    await settle();
    expect(hook().backend.viewLog.every((v) => v.filter === null)).toBe(true);
    const store = new AppStore(new MockBackend());
    const id = await store.openFile("mock:10");
    filterServices.api = null;
    await seedFromLayout(store.tab(id)); // resolves, changes nothing
    expect(store.tab(id).state.view.filter).toBeNull();
  });
});
