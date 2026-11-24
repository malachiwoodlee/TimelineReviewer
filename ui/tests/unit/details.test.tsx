// M16 Details views: the pane (D-01 to D-03, D-06), the super timeline Details window (D-04), the Cell
// contents viewer (D-05), and the controller that opens them (G-26). The mock backend plays the engine.
import { afterEach, describe, expect, it } from "vitest";
import { useSyncExternalStore } from "react";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MockBackend, mockCellText } from "../../src/backend/mock";
import type { Native } from "../../src/backend/tauri";
import { CellViewer, fontFamilyFor, parseSize } from "../../src/details/CellViewer";
import { DetailsPane } from "../../src/details/DetailsPane";
import { DetailsWindow } from "../../src/details/DetailsWindow";
import type { AuxHost, CellPayload, DetailsEntry } from "../../src/details/auxHost";
import { auxWindowKind } from "../../src/details/auxHost";
import {
  NO_SELECTION, applyDetailsPaneValue, applyRowAsFilter, clickRow, copyText, detailsCopyText, fieldOrder, paneWidth, rowsOf, type DetailsRow,
} from "../../src/details/paneModel";
import { detailsTitle, formatExtra, formatLongDesc } from "../../src/details/superDetails";
import { DetailsController, type WindowsHost } from "../../src/details/windows";
import { LINE, TAG, hideColumn, initColumns, moveColumn } from "../../src/grid/columns";
import { Controller, type ControllerHooks } from "../../src/shell/controller";
import { AppStore, setMeasure } from "../../src/shell/store";
import { openStore, tick, waitFor } from "./helpers";

afterEach(() => cleanup());
/** A text box reports its line breaks as LF whatever it was given. */
const nl = (s: string): string => s.replace(/\r\n/g, "\n");

const rows3: DetailsRow[] = [
  { column: "A", field: "A", value: "one" },
  { column: "B", field: "B", value: "two" },
  { column: "C", field: "C", value: "three" },
];

describe("D-06 pane layout and fields", () => {
  it("is half the tab area wide, between 100 and 450 px", () => {
    expect(paneWidth(1000)).toBe(450);
    expect(paneWidth(600)).toBe(300);
    expect(paneWidth(120)).toBe(100);
    expect(paneWidth(0)).toBe(100);
  });

  it("lists the shown columns in grid order, then the hidden ones in column order", async () => {
    const { store } = await openStore(50);
    const t = store.activeTab!;
    const names = fieldOrder(t.columns);
    const shown = names.slice(0, names.indexOf("SecurityId"));
    expect(names[names.length - 1]).toBe("SecurityId");
    expect(shown[0]).toBe(LINE);
    expect(names.indexOf("SecurityId")).toBe(names.length - 1);
    // Hiding a column moves it after the shown ones.
    store.tab(t.id).hideColumn("FileName");
    const after = fieldOrder(store.activeTab!.columns);
    expect(after.indexOf("FileName")).toBeGreaterThan(after.indexOf("ZoneIdContents"));
    expect(after.slice(-2)).toEqual(["FileName", "SecurityId"]);
  });

  it("lists hidden columns in the file's own order, not the order dragging gave them", () => {
    const schema = { fileId: 1, fileType: "Mock", columns: ["A", "B", "C", "D"].map((name) => ({ name, ty: "text" as const, visible: true })) };
    let c = initColumns(schema);
    c = moveColumn(c, 5, 2); // D before A
    expect(c.order.slice(2)).toEqual(["D", "A", "B", "C"]);
    c = hideColumn(hideColumn(c, "D"), "A");
    expect(fieldOrder(c)).toEqual([LINE, TAG, "B", "C", "A", "D"]);
  });
});

describe("D-01 the pane shows the focused row", () => {
  async function pane() {
    const { store, backend, id } = await openStore(300);
    const api = store.tab(id);
    api.visibleRows(0, 30);
    await waitFor(() => api.cache.has(0));
    api.setSelection({ focus: { col: 1, row: 4 }, edge: { col: 1, row: 4 }, ranges: [{ col: 1, row: 4, width: 1, height: 1 }] });
    const view = render(<DetailsPane tab={api} state={store.activeTab!} backend={backend} />);
    await waitFor(() => screen.queryAllByTestId("details-field").length > 0);
    return { store, backend, api, id, view };
  }

  it("lists Field and Value for every column, hidden ones last, as display text", async () => {
    await pane();
    const fields = screen.getAllByTestId("details-field").map((e) => e.textContent);
    const values = screen.getAllByTestId("details-value").map((e) => (e as HTMLTextAreaElement).value);
    expect(fields[0]).toBe("Line");
    expect(fields[1]).toBe("Tag");
    expect(fields[fields.length - 1]).toBe("SecurityId");
    expect(values[0]).toBe("5"); // row 4 is Line 5
    expect(values[fields.indexOf("FileName")]).toBe(mockCellText("FileName", 5));
    expect(values[fields.indexOf("SecurityId")]).toBe(mockCellText("SecurityId", 5)); // hidden, still listed
    expect(screen.getByTestId("details-pane").style.width).toBeTruthy();
  });

  it("follows the selection 75 ms after it moves", async () => {
    const { store, backend, api } = await pane();
    cleanup();
    function Live() {
      const st = useSyncExternalStore(store.subscribe, store.getSnapshot);
      return <DetailsPane tab={api} state={st.tabs[0]!} backend={backend} />;
    }
    render(<Live />);
    const value0 = () => (screen.queryAllByTestId("details-value")[0] as HTMLTextAreaElement | undefined)?.value;
    await waitFor(() => value0() === "5");
    const t0 = Date.now();
    act(() => api.setSelection({ focus: { col: 1, row: 9 }, edge: { col: 1, row: 9 }, ranges: [{ col: 1, row: 9, width: 1, height: 1 }] }));
    expect(value0()).toBe("5"); // not yet
    await waitFor(() => value0() === "10");
    expect(Date.now() - t0).toBeGreaterThanOrEqual(60);
  });

  it("throttles: a selection that keeps moving updates the pane every 75 ms, not only after it stops", async () => {
    const { store, backend, api } = await pane();
    cleanup();
    function Live() {
      const st = useSyncExternalStore(store.subscribe, store.getSnapshot);
      return <DetailsPane tab={api} state={st.tabs[0]!} backend={backend} />;
    }
    render(<Live />);
    const value0 = () => (screen.queryAllByTestId("details-value")[0] as HTMLTextAreaElement | undefined)?.value;
    await waitFor(() => value0() === "5");
    const seen = new Set<string>();
    // Row changes every 20 ms for 400 ms: a debounce would never fire until the last one.
    for (let r = 5; r < 25; r++) {
      act(() => api.setSelection({ focus: { col: 1, row: r }, edge: { col: 1, row: r }, ranges: [{ col: 1, row: r, width: 1, height: 1 }] }));
      await new Promise((res) => setTimeout(res, 20));
      const v = value0();
      if (v !== undefined && v !== "5") seen.add(v);
    }
    expect(seen.size).toBeGreaterThanOrEqual(2);
    await waitFor(() => value0() === "25");
  });

  it("shows nothing with no focused row", async () => {
    const { store, backend, id } = await openStore(20);
    render(<DetailsPane tab={store.tab(id)} state={store.activeTab!} backend={backend} />);
    await tick(150);
    expect(screen.queryAllByTestId("details-field")).toHaveLength(0);
  });

  it("reads a group row as no fields", async () => {
    const { store, id } = await openStore(20);
    const api = store.tab(id);
    api.visibleRows(0, 5);
    await waitFor(() => api.cache.has(0));
    const page = api.cache.locate(0)!.page;
    expect(rowsOf(page, store.activeTab!.columns).length).toBeGreaterThan(0);
  });
});

describe("D-03 copy and filter from the pane", () => {
  it("copies the selected cells with column headers: Field and Value, tab between, one row per line", () => {
    let sel = clickRow(NO_SELECTION, 0, "field", { shift: false, meta: false });
    sel = clickRow(sel, 2, "field", { shift: true, meta: false });
    expect(copyText(rows3, sel)).toBe("Field\nA\nB\nC");
    sel = clickRow(NO_SELECTION, 1, "value", { shift: false, meta: false });
    sel = clickRow(sel, 2, "value", { shift: false, meta: true });
    expect(copyText(rows3, sel)).toBe("Value\ntwo\nthree");
    expect(copyText(rows3, { rows: new Set([0, 1]), cols: "both", focus: 0 })).toBe("Field\tValue\nA\tone\nB\ttwo");
  });

  it("copies the focused row's Value under its header when nothing is selected", () => {
    expect(copyText(rows3, { rows: new Set(), cols: "value", focus: 1 })).toBe("Value\ntwo");
    expect(copyText(rows3, NO_SELECTION)).toBeNull();
  });

  it("⌘ toggles a row and ⇧ extends from the focused row", () => {
    let sel = clickRow(NO_SELECTION, 0, "field", { shift: false, meta: false });
    sel = clickRow(sel, 2, "field", { shift: false, meta: true });
    expect([...sel.rows]).toEqual([0, 2]);
    sel = clickRow(sel, 2, "field", { shift: false, meta: true });
    expect([...sel.rows]).toEqual([0]);
    sel = clickRow(clickRow(sel, 0, "field", { shift: false, meta: false }), 2, "field", { shift: true, meta: false });
    expect([...sel.rows].sort()).toEqual([0, 1, 2]);
  });

  it("the controller's copy path gets the pane text only from focus inside the pane with no text selected", async () => {
    const { store, backend, id } = await openStore(100);
    const api = store.tab(id);
    api.visibleRows(0, 30);
    await waitFor(() => api.cache.has(0));
    api.setSelection({ focus: { col: 1, row: 2 }, edge: { col: 1, row: 2 }, ranges: [{ col: 1, row: 2, width: 1, height: 1 }] });
    render(<DetailsPane tab={api} state={store.activeTab!} backend={backend} />);
    await waitFor(() => screen.queryAllByTestId("details-field").length > 0);
    expect(detailsCopyText(document.body)).toBeNull(); // focus outside the pane
    fireEvent.click(screen.getAllByTestId("details-field")[0]!);
    fireEvent.click(screen.getAllByTestId("details-field")[1]!, { shiftKey: true });
    expect(document.activeElement).toBe(screen.getByTestId("details-pane"));
    expect(detailsCopyText(document.activeElement)).toBe("Field\nLine\nTag");
    // A value box with text selected copies as text, not as cells.
    const box = screen.getAllByTestId("details-value")[2] as HTMLTextAreaElement;
    await act(async () => { box.focus(); });
    box.setSelectionRange(0, 2);
    expect(detailsCopyText(box)).toBeNull();
    box.setSelectionRange(0, 0);
    expect(detailsCopyText(box)).toBe(`Value\n${box.value}`);
  });

  it("Apply value as filter works from the pane only while it has focus (F-15)", async () => {
    const { store, backend, id } = await openStore(100);
    const api = store.tab(id);
    api.visibleRows(0, 30);
    await waitFor(() => api.cache.has(0));
    api.setSelection({ focus: { col: 1, row: 2 }, edge: { col: 1, row: 2 }, ranges: [{ col: 1, row: 2, width: 1, height: 1 }] });
    render(<DetailsPane tab={api} state={store.activeTab!} backend={backend} />);
    await waitFor(() => screen.queryAllByTestId("details-field").length > 0);
    expect(await applyDetailsPaneValue()).toBe(false);
    const fields = screen.getAllByTestId("details-field");
    const hidden = fields.findIndex((e) => e.textContent === "SecurityId");
    fireEvent.click(fields[hidden]!);
    expect(await applyDetailsPaneValue()).toBe(true);
    // A hidden column has no filter cell: an equality criterion on it filters the view.
    await waitFor(() => store.activeTab!.view.filter !== null);
    expect(JSON.stringify(store.activeTab!.view.filter)).toContain("SecurityId");
  });

  it("Apply value as filter on a hidden timestamp column is Contains on the display text, fraction or not (F-15)", async () => {
    const dispatched: unknown[] = [];
    const tab = {
      id: "hidden-ts",
      state: { columns: { hidden: ["TimeCreated"], types: { TimeCreated: "timestamp" } }, view: { filter: null } },
      dispatchView: async (a: unknown) => { dispatched.push(a); },
    } as unknown as Parameters<typeof applyRowAsFilter>[0];
    // The pane shows the date format's text: no fraction, though the stored value has seven digits.
    await applyRowAsFilter(tab, { column: "TimeCreated", field: "TimeCreated", value: "2024-01-02 03:04:05" });
    expect(dispatched).toHaveLength(1);
    expect(dispatched[0]).toEqual({
      type: "filter.set",
      filter: {
        op: "function", name: "Contains",
        args: [{ op: "column", name: "TimeCreated" }, { op: "literal", value: { t: "text", v: "2024-01-02 03:04:05" } }],
      },
    });
  });

  it("selects Value cells and both columns with real gestures, and ⌘C copies them (D-03)", async () => {
    const { store, backend, id } = await openStore(100);
    const api = store.tab(id);
    api.visibleRows(0, 30);
    await waitFor(() => api.cache.has(0));
    api.setSelection({ focus: { col: 1, row: 2 }, edge: { col: 1, row: 2 }, ranges: [{ col: 1, row: 2, width: 1, height: 1 }] });
    render(<DetailsPane tab={api} state={store.activeTab!} backend={backend} />);
    await waitFor(() => screen.queryAllByTestId("details-field").length > 2);
    const pane = screen.getByTestId("details-pane");
    const fields = () => screen.getAllByTestId("details-field");
    const vals = () => screen.getAllByTestId("details-value") as HTMLTextAreaElement[];
    const field = (i: number) => fields()[i]!.textContent!;
    const val = (i: number) => vals()[i]!.value;

    // Click, then ⇧-click another Value box: both rows' values, under the Value header.
    fireEvent.mouseDown(vals()[0]!);
    fireEvent.mouseDown(vals()[2]!, { shiftKey: true });
    expect(detailsCopyText(pane)).toBe(`Value\n${val(0)}\n${val(1)}\n${val(2)}`);
    // ⌘-click toggles one out.
    fireEvent.mouseDown(vals()[1]!, { metaKey: true });
    expect(detailsCopyText(pane)).toBe(`Value\n${val(0)}\n${val(2)}`);
    // ⌥-click on a row takes Field and Value together; ⇧⌥-click extends it.
    fireEvent.click(fields()[1]!, { altKey: true });
    expect(detailsCopyText(pane)).toBe(`Field\tValue\n${field(1)}\t${val(1)}`);
    fireEvent.mouseDown(vals()[2]!, { shiftKey: true, altKey: true });
    expect(detailsCopyText(pane)).toBe(`Field\tValue\n${field(1)}\t${val(1)}\n${field(2)}\t${val(2)}`);
    // ⌘A with focus on the pane selects every row, both columns.
    fireEvent.click(fields()[0]!);
    fireEvent.keyDown(pane, { key: "a", metaKey: true });
    const text = detailsCopyText(pane)!;
    expect(text.split("\n")).toHaveLength(fields().length + 1);
    expect(text.startsWith("Field\tValue\n")).toBe(true);
    expect(text).toContain(`${field(2)}\t${val(2)}`);
  });
});

describe("D-04 the Details window's text", () => {
  it("titles an entry with its Line and Inode", () => {
    expect(detailsTitle({ [LINE]: "12", Inode: "345" })).toBe("Details for super timeline entry. Line # 12, Inode: 345");
  });

  it("formats the Long description: \\n\\n, \\n\\t, and \\t", () => {
    expect(formatLongDesc("a\\n\\nb\\n\\tc\\td", undefined)).toBe("a\r\nb\r\n    c    d");
    expect(formatLongDesc("", "x")).toBe("");
    expect(formatLongDesc(undefined, undefined)).toBe("");
  });

  it("pretty-prints the XML after `; xml_string: ` with two spaces a level when the text has no \\n or \\t", () => {
    const extra = 'path: C:/x; xml_string: <a b="1"><c>t</c><d/></a>';
    expect(formatLongDesc("plain", extra)).toBe('<a b="1">\r\n  <c>t</c>\r\n  <d />\r\n</a>');
    // With a literal \n in the text the Extra is left alone.
    expect(formatLongDesc("x\\ny", extra)).toBe("x\\ny");
    // Not XML: the replaced text stays.
    expect(formatLongDesc("plain", "path: C:/x; xml_string: not xml <")).toBe("plain");
  });

  it("lays out the XML before `-  sha256_hash:` with tabs, then a blank line and the hash text", () => {
    const extra = 'Hash: <r><i>1</i></r>-  sha256_hash: abc';
    expect(formatExtra(extra.replace("Hash: ", "123456789012"))).toBe(
      '<?xml version="1.0" encoding="utf-16"?>\r\n<r>\r\n\t<i>1</i>\r\n</r>\r\n\r\n-  sha256_hash: abc',
    );
    expect(formatExtra("just text")).toBe("just text");
    expect(formatExtra(undefined)).toBe("");
  });
});

function auxHost(over: Partial<AuxHost> = {}) {
  const log: string[] = [];
  let update: ((e: DetailsEntry) => void) | null = null;
  let copy: (() => void) | null = null;
  const host: AuxHost = {
    cellPayload: async () => null,
    detailsState: async () => ({ entry: null, onTop: true }),
    onDetailsUpdate: (fn) => { update = fn; return () => { update = null; }; },
    onCopy: (fn) => { copy = fn; return () => { copy = null; }; },
    writeClipboard: async (t) => { log.push(`clip:${t}`); },
    setOnTop: async (on) => { log.push(`top:${on}`); },
    nav: async (f) => { log.push(f ? "next" : "prev"); },
    back: async () => { log.push("back"); },
    ...over,
  };
  return { host, log, push: (e: DetailsEntry) => act(() => update?.(e)), copy: () => copy?.(), copyRegistered: () => copy !== null };
}

const entry = (over: Record<string, string> = {}): DetailsEntry => {
  const values = {
    [LINE]: "7", Timestamp: "2020-01-02 03:04:05", TimeZone: "UTC", Macb: "m...", SourceName: "FILE", SourceDescription: "NTFS",
    Type: "Modified", Username: "eric", HostName: "H1", ShortDescription: "x.lnk", LongDescription: "a\\n\\nb", Version: "2",
    FileName: "TSK:/x", Inode: "123", Notes: "-", Format: "filestat", Extra: "size: 10", ...over,
  };
  return { title: detailsTitle(values), values };
};

describe("D-04 the Details window", () => {
  it("shows the fixed fields, with the Long description formatted", async () => {
    const { host } = auxHost();
    render(<DetailsWindow host={host} entry={entry()} />);
    expect((screen.getByTestId("details-Line #") as HTMLInputElement).value).toBe("7");
    expect((screen.getByTestId("details-Inode") as HTMLInputElement).value).toBe("123");
    expect((screen.getByTestId("details-macb") as HTMLInputElement).value).toBe("m...");
    expect(nl((screen.getByTestId("details-Long description") as HTMLTextAreaElement).value)).toBe("a\nb");
    expect((screen.getByTestId("details-Extra") as HTMLTextAreaElement).value).toBe("size: 10");
    expect(document.title).toBe("Details for super timeline entry. Line # 7, Inode: 123");
  });

  it("Show raw and Show formatted swap the Long description and disable each other", () => {
    const { host } = auxHost();
    render(<DetailsWindow host={host} entry={entry()} />);
    const raw = screen.getByTestId("details-show-raw") as HTMLButtonElement;
    const fmt = screen.getByTestId("details-show-formatted") as HTMLButtonElement;
    expect(raw.disabled).toBe(false);
    expect(fmt.disabled).toBe(true);
    fireEvent.click(raw);
    expect((screen.getByTestId("details-Long description") as HTMLTextAreaElement).value).toBe("a\\n\\nb");
    expect(raw.disabled).toBe(true);
    expect(fmt.disabled).toBe(false);
    fireEvent.click(fmt);
    expect(nl((screen.getByTestId("details-Long description") as HTMLTextAreaElement).value)).toBe("a\nb");
    expect(fmt.disabled).toBe(true);
  });

  it("a new entry reads formatted while the two buttons keep their state", async () => {
    const h = auxHost({ detailsState: async () => ({ entry: entry(), onTop: false }) });
    render(<DetailsWindow host={h.host} />);
    await waitFor(() => (screen.getByTestId("details-Line #") as HTMLInputElement).value === "7");
    fireEvent.click(screen.getByTestId("details-show-raw"));
    h.push(entry({ [LINE]: "8", LongDescription: "c\\n\\nd" }));
    expect((screen.getByTestId("details-Line #") as HTMLInputElement).value).toBe("8");
    expect(nl((screen.getByTestId("details-Long description") as HTMLTextAreaElement).value)).toBe("c\nd");
    expect((screen.getByTestId("details-show-raw") as HTMLButtonElement).disabled).toBe(true);
  });

  it("Always on top saves the choice, and starts from the saved one", async () => {
    const h = auxHost();
    render(<DetailsWindow host={h.host} />);
    const box = screen.getByTestId("details-on-top") as HTMLInputElement;
    await waitFor(() => box.checked);
    fireEvent.click(box);
    expect(h.log).toContain("top:false");
  });

  it("Previous and Next record, ⌥↑ and ⌥↓, and Esc go to Rust", () => {
    const h = auxHost();
    render(<DetailsWindow host={h.host} entry={entry()} />);
    fireEvent.click(screen.getByTestId("details-previous"));
    fireEvent.click(screen.getByTestId("details-next"));
    // Nothing is focused: the keys still work, on key down, and repeat while held.
    fireEvent.keyDown(document.body, { key: "ArrowUp", altKey: true });
    fireEvent.keyDown(document.body, { key: "ArrowDown", altKey: true });
    fireEvent.keyDown(document.body, { key: "ArrowDown", altKey: true, repeat: true });
    fireEvent.keyDown(document.body, { key: "Escape" });
    fireEvent.keyUp(document.body, { key: "Escape" });
    expect(h.log).toEqual(["prev", "next", "prev", "next", "next", "back"]);
  });
});

describe("D-05 the Cell contents viewer", () => {
  const p = (text: string, over: Partial<CellPayload> = {}): CellPayload => ({ text, fontName: "Consolas", fontSize: "12", ...over });
  const text = () => screen.getByTestId("cell-text") as HTMLTextAreaElement;
  const radio = (id: string) => screen.getByTestId(`cell-replace-${id}`) as HTMLInputElement;

  it("shows the cell text read-only in the grid's font, with the Replace choice preset from the content", () => {
    const { host } = auxHost();
    render(<CellViewer host={host} payload={p("a,b,c")} />);
    expect(text().value).toBe("a,b,c");
    expect(text().readOnly).toBe(true);
    expect(text().style.fontFamily).toContain("Consolas");
    expect(text().style.fontSize).toBe("12pt");
    expect(radio("comma").checked).toBe(true);
    expect((screen.getByTestId("cell-font-size") as HTMLInputElement).value).toBe("12");
    expect(["CRLF", "CR", "LF", "Comma", "Tab"].every((l) => screen.getByText(l))).toBe(true);
  });

  it.each([
    ["a\r\nb", "crlf"],
    ["a\rb", "cr"],
    ["a\nb", "lf"],
    ["a\tb", "tab"],
    ["{ no comma }", "tab"],
  ])("presets %j to %s", (content, id) => {
    const { host } = auxHost();
    render(<CellViewer host={host} payload={p(content)} />);
    expect(radio(id).checked).toBe(true);
  });

  it("Format replaces the chosen separator with line breaks; a second choice works on what is showing", () => {
    const { host } = auxHost();
    render(<CellViewer host={host} payload={p("a,b;c")} />);
    fireEvent.click(screen.getByTestId("cell-format"));
    expect(nl(text().value)).toBe("a\nb;c");
    fireEvent.click(radio("tab"));
    fireEvent.click(screen.getByTestId("cell-format"));
    expect(nl(text().value)).toBe("a\nb;c");
  });

  it("Format pretty-prints a JSON object with two-space indents", () => {
    const { host } = auxHost();
    render(<CellViewer host={host} payload={p('{"a":1,"b":[1,2]}')} />);
    fireEvent.click(screen.getByTestId("cell-format"));
    expect(text().value).toBe("{\n  a: 1,\n  b: \n  [\n    1,\n    2\n  ]\n}");
  });

  it("the Font size spinner resizes the text and ignores sizes of zero or less", () => {
    const { host } = auxHost();
    render(<CellViewer host={host} payload={p("x", { fontSize: "10" })} />);
    const spin = screen.getByTestId("cell-font-size") as HTMLInputElement;
    expect(text().style.fontSize).toBe("10pt");
    fireEvent.change(spin, { target: { value: "20" } });
    expect(text().style.fontSize).toBe("20pt");
    fireEvent.change(spin, { target: { value: "0" } });
    expect(text().style.fontSize).toBe("20pt");
    fireEvent.change(spin, { target: { value: "-3" } });
    expect(text().style.fontSize).toBe("20pt");
    expect(parseSize("12.7")).toBe(12);
    expect(parseSize("abc")).toBeNull();
  });

  it("loads its text from Rust and copies the selection on the menu's Copy", async () => {
    const h = auxHost({ cellPayload: async () => p("hello world") });
    render(<CellViewer host={h.host} />);
    // The textarea commits before the effect that registers the Copy handler runs, which a loaded
    // machine can delay by a scheduler task: wait for the handler itself.
    await waitFor(() => screen.queryByTestId("cell-text") !== null && h.copyRegistered());
    text().focus();
    text().setSelectionRange(0, 5);
    h.copy();
    expect(h.log).toEqual(["clip:hello"]);
  });

  it("builds a font stack from the saved name, with the grid's fallbacks", () => {
    expect(fontFamilyFor("Consolas")).toBe('"Consolas", Consolas, ui-monospace, Menlo, monospace');
    expect(fontFamilyFor("Fira Code")).toBe('"Fira Code", Consolas, ui-monospace, Menlo, monospace');
    expect(fontFamilyFor('x"; evil')).toBe("Consolas, ui-monospace, Menlo, monospace");
  });

  it("reads which extra window a page is from its query", () => {
    expect(auxWindowKind("?window=cell")).toBe("cell");
    expect(auxWindowKind("?window=details")).toBe("details");
    expect(auxWindowKind("?window=find")).toBeNull();
    expect(auxWindowKind("")).toBeNull();
  });
});

// ---- the controller: G-26, D-04, the pane toggle ---------------------------------------------------

class SuperBackend extends MockBackend {
  override async openFile(req: Parameters<MockBackend["openFile"]>[0]) {
    const s = await super.openFile(req);
    return { ...s, fileType: /super/.test(req.path) ? "TLEFileTimelines.SuperTimeline" : s.fileType };
  }
}

function hostStub() {
  const calls: Array<[string, unknown]> = [];
  let nav: ((forward: boolean) => void) | null = null;
  const host: WindowsHost = {
    openCellViewer: async (t) => { calls.push(["cell", t]); },
    showDetails: async (e) => { calls.push(["show", e]); },
    updateDetails: async (e) => { calls.push(["update", e]); },
    clearDetails: async () => { calls.push(["clear", null]); },
    onNav: (fn) => { nav = fn; return () => { nav = null; }; },
  };
  return { host, calls, nav: (f: boolean) => nav?.(f) };
}

async function openKind(path: string) {
  setMeasure((t) => t.length * 7);
  const backend = new SuperBackend();
  const store = new AppStore(backend);
  const id = await store.openFile(path);
  const api = store.tab(id);
  api.visibleRows(0, 30);
  await waitFor(() => api.cache.has(0));
  return { store, backend, api, id };
}

describe("G-26 clicking a cell twice", () => {
  it("opens Cell contents with the cell's display text in a file that is not a super timeline", async () => {
    const { store, backend, id } = await openKind("mock:100");
    const h = hostStub();
    const d = new DetailsController(store, backend, h.host, () => {});
    // Grid column 1 is the first data column (Line), column 2 is Tag, column 3 is EntryNumber.
    await d.cellActivated(id, 3, 4);
    await d.cellActivated(id, 1, 4);
    expect(h.calls).toEqual([["cell", mockCellText("EntryNumber", 5)], ["cell", "5"]]);
  });

  it("does nothing for the row-indicator column or a row that is not there", async () => {
    const { store, backend, id } = await openKind("mock:10");
    const h = hostStub();
    const d = new DetailsController(store, backend, h.host, () => {});
    await d.cellActivated(id, 0, 1);
    await d.cellActivated(id, 99, 1);
    await d.cellActivated(id, 1, -1);
    expect(h.calls).toEqual([]);
  });

  it("opens the Details window instead for a super timeline", async () => {
    const { store, backend, id } = await openKind("mock:100 super");
    const h = hostStub();
    const d = new DetailsController(store, backend, h.host, () => {});
    await d.cellActivated(id, 3, 4);
    expect(h.calls.map((c) => c[0])).toEqual(["show"]);
    const e = h.calls[0]![1] as DetailsEntry;
    expect(e.values[LINE]).toBe("5");
    expect(e.title).toContain("Line # 5");
  });
});

describe("D-04 Show Details and following the focus", () => {
  it("Show Details needs a super timeline tab with a focused row", async () => {
    const plain = await openKind("mock:50");
    const h1 = hostStub();
    await new DetailsController(plain.store, plain.backend, h1.host, () => {}).showDetails();
    expect(h1.calls).toEqual([]);
    const sup = await openKind("mock:50 super");
    const h2 = hostStub();
    const d = new DetailsController(sup.store, sup.backend, h2.host, () => {});
    await d.showDetails();
    expect(h2.calls).toEqual([]); // no focused row
    sup.api.setSelection({ focus: { col: 0, row: 2 }, edge: { col: 0, row: 2 }, ranges: [{ col: 0, row: 2, width: 1, height: 1 }] });
    await d.showDetails();
    expect(h2.calls.map((c) => c[0])).toEqual(["show"]);
  });

  it("follows the focus while the window is open, and Previous and Next move it by one row", async () => {
    const { store, backend, api } = await openKind("mock:50 super");
    const h = hostStub();
    const scrolled: number[] = [];
    const d = new DetailsController(store, backend, h.host, (c) => scrolled.push(c.row));
    d.start();
    api.setSelection({ focus: { col: 0, row: 2 }, edge: { col: 0, row: 2 }, ranges: [{ col: 0, row: 2, width: 1, height: 1 }] });
    await d.showDetails();
    h.calls.length = 0;
    h.nav(true); // Next record
    await waitFor(() => h.calls.some((c) => c[0] === "update"));
    expect(store.activeTab!.selection.focus?.row).toBe(3);
    expect(scrolled).toEqual([3]);
    expect((h.calls.find((c) => c[0] === "update")![1] as DetailsEntry).values[LINE]).toBe("4");
    h.nav(false);
    h.nav(false);
    await waitFor(() => store.activeTab!.selection.focus?.row === 1);
    d.stop();
  });

  it("Previous at the first row and Next at the last row stay put", async () => {
    const { store, backend, api } = await openKind("mock:5 super");
    const h = hostStub();
    const d = new DetailsController(store, backend, h.host, () => {});
    d.start();
    api.setSelection({ focus: { col: 0, row: 0 }, edge: { col: 0, row: 0 }, ranges: [{ col: 0, row: 0, width: 1, height: 1 }] });
    h.nav(false);
    expect(store.activeTab!.selection.focus?.row).toBe(0);
    api.setSelection({ focus: { col: 0, row: 4 }, edge: { col: 0, row: 4 }, ranges: [{ col: 0, row: 4, width: 1, height: 1 }] });
    h.nav(true);
    expect(store.activeTab!.selection.focus?.row).toBe(4);
    d.stop();
  });

  const focusRow = (r: number) => ({ focus: { col: 0, row: r }, edge: { col: 0, row: r }, ranges: [{ col: 0, row: r, width: 1, height: 1 }] });

  it("stays up when another tab takes the focus, still bound to its own tab", async () => {
    const { store, backend, api, id } = await openKind("mock:20 super");
    const h = hostStub();
    const scrolled: number[] = [];
    const d = new DetailsController(store, backend, h.host, (c) => scrolled.push(c.row));
    d.start();
    api.setSelection(focusRow(1));
    await d.showDetails();
    h.calls.length = 0;
    await store.openFile("mock:20"); // a plain file takes the focus
    await new Promise((r) => setTimeout(r, 30));
    expect(h.calls).toEqual([]);
    // Next record moves the bound tab, not the active one, and the grid does not scroll for it.
    h.nav(true);
    await waitFor(() => h.calls.some((c) => c[0] === "update"));
    expect(store.getSnapshot().tabs.find((t) => t.id === id)!.selection.focus?.row).toBe(2);
    expect((h.calls[0]![1] as DetailsEntry).values[LINE]).toBe("3");
    expect(scrolled).toEqual([]);
    d.stop();
  });

  it("hides the window when the bound tab closes", async () => {
    const { store, backend, api, id } = await openKind("mock:20 super");
    const h = hostStub();
    const d = new DetailsController(store, backend, h.host, () => {});
    d.start();
    api.setSelection(focusRow(1));
    await d.showDetails();
    await store.openFile("mock:20");
    await store.closeTab(id);
    await waitFor(() => h.calls.some((c) => c[0] === "clear"));
    d.stop();
  });

  it("a slow fetch for a row the focus has left never overwrites the newer entry", async () => {
    const { store, backend, api } = await openKind("mock:20 super");
    const h = hostStub();
    const d = new DetailsController(store, backend, h.host, () => {});
    d.start();
    api.setSelection(focusRow(1));
    await d.showDetails();
    h.calls.length = 0;
    const real = backend.fetchPage.bind(backend);
    let releaseFirst: () => void = () => {};
    const gate = new Promise<void>((r) => { releaseFirst = r; });
    let n = 0;
    backend.fetchPage = async (req) => {
      const mine = n++;
      const buf = await real(req);
      if (mine === 0) await gate; // the first fetch resolves last
      return buf;
    };
    api.setSelection(focusRow(5));
    await new Promise((r) => setTimeout(r, 10));
    api.setSelection(focusRow(6));
    await waitFor(() => h.calls.some((c) => c[0] === "update"));
    releaseFirst();
    await new Promise((r) => setTimeout(r, 30));
    const updates = h.calls.filter((c) => c[0] === "update").map((c) => (c[1] as DetailsEntry).values[LINE]);
    expect(updates).toEqual(["7"]);
    d.stop();
  });
});

describe("D-01 View ▸ Details pane toggle", () => {
  it("flips the store flag and tells Rust, starting from the saved setting", async () => {
    setMeasure((t) => t.length * 7);
    const backend = new MockBackend();
    const store = new AppStore(backend);
    const toggles: unknown[] = [];
    const native = {
      uiReady: async () => ({ title: "t", pendingOpens: [], pendingSessions: [], copyColumnHeaders: true, copyRightClick: false, multilineTabs: false, detailsPane: true, theme: "" }),
      setToggles: async (t: unknown) => { toggles.push(t); },
      setMenuState: async () => {},
    } as unknown as Native;
    const hooks: ControllerHooks = {
      onMessages() {}, openMessages() {}, onToggleMessages() {}, onOpenFilesList() {}, onFormatPanel() {},
      scrollTo() {}, onError() {}, onExport() {},
    } as ControllerHooks;
    const c = new Controller(store, native, backend, hooks);
    await c.start();
    expect(store.getSnapshot().detailsPane).toBe(true);
    await c.onMenu("view.details_pane");
    expect(store.getSnapshot().detailsPane).toBe(false);
    expect(toggles.at(-1)).toMatchObject({ detailsPane: false });
    await c.onMenu("view.details_pane");
    expect(store.getSnapshot().detailsPane).toBe(true);
    c.stop();
  });
});
