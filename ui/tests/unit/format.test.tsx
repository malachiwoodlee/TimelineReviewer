import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { StyleEntry } from "../../src/backend/tauri";
import { formatDecorator, mergeStyles } from "../../src/grid/formatStyles";
import { toGlideCell } from "../../src/grid/GlideGrid";
import { globalDraft, tabTarget } from "../../src/shell/format/target";
import { TAG } from "../../src/grid/columns";
import type { CellContext, CellModel } from "../../src/grid/cells";
import type { PageData } from "../../src/grid/pageCache";
import { pxOfCentipoints, ruleFontCss } from "../../src/grid/ruleFont";
import type { FormatRule } from "../../src/ipc/types";
import { HeaderMenu } from "../../src/shell/HeaderMenu";
import { PREDEFINED } from "../../src/shell/format/appearances";
import { highlightExpression, insertOwn, literal, nextRuleName } from "../../src/shell/format/criteria";
import { conditionalFormattingChildren } from "../../src/shell/format/menu";
import { formatUi } from "../../src/shell/format/state";
import { HighlightRuleDialog } from "../../src/shell/format/HighlightRuleDialog";
import { GlobalRulesWindow, LEGEND, LEGEND_TITLE, LegendWindow } from "../../src/shell/format/windows";
import { formatServices } from "../../src/shell/format/actions";
import { registerBuiltinHeaderMenu } from "../../src/shell/headerMenuItems";
import { openStore, tick } from "./helpers";

afterEach(() => {
  cleanup();
  formatServices.native = null;
});

const style = (o: Partial<StyleEntry>): StyleEntry => ({
  background: null, text: null, bold: false, italic: false, fontFamily: null, fontSizeCentipoints: null, strikeout: false, underline: false, ...o,
});
const TAHOMA_BOLD = style({ bold: true, fontFamily: "Tahoma", fontSizeCentipoints: 825 });

describe("rule fonts", () => {
  it("8.25 pt is 11 px and the font stack falls back to the system face", () => {
    expect(pxOfCentipoints(825)).toBe(11);
    expect(ruleFontCss(TAHOMA_BOLD)).toBe("bold 11px Tahoma, system-ui, sans-serif");
    expect(ruleFontCss(style({ italic: true, fontFamily: "Segoe UI", fontSizeCentipoints: 1200 }))).toBe('italic 16px "Segoe UI", system-ui, sans-serif');
  });
  it("a rule with no font keeps the grid font", () => {
    expect(ruleFontCss(style({ background: "#FF0000" }))).toBeUndefined();
  });
});

describe("style merging: the cell wins per attribute and the row fills the rest", () => {
  it("takes the cell's color and the row's background", () => {
    const row = style({ background: "#112233", text: "#AAAAAA" });
    const cell = style({ text: "#FF0000" });
    expect(mergeStyles(row, cell)).toEqual({ background: "#112233", color: "#FF0000" });
  });
  it("a cell font replaces the row font whole", () => {
    const merged = mergeStyles(TAHOMA_BOLD, style({ italic: true, fontFamily: "Menlo", fontSizeCentipoints: 900 }));
    expect(merged?.font).toBe("italic 12px Menlo, system-ui, sans-serif");
    expect(merged?.bold).toBeUndefined();
  });
  it("a row with a font and a cell with only a color keeps the row font", () => {
    expect(mergeStyles(TAHOMA_BOLD, style({ text: "#00FF00" }))).toMatchObject({ bold: true, color: "#00FF00", font: "bold 11px Tahoma, system-ui, sans-serif" });
  });
  it("nothing set gives no style", () => {
    expect(mergeStyles(undefined, undefined)).toBeUndefined();
  });
});

describe("the format decorator", () => {
  const table = [style({}), style({ background: "#C6EFCE" }), TAHOMA_BOLD];
  // The page carries the table it was built with.
  const page = (row: number, cell: Record<string, number>, t: readonly StyleEntry[] = table): PageData =>
    ({ rowStyle: () => row, cellStyle: (c: string) => cell[c] ?? 0, styles: () => t }) as unknown as PageData;
  const ctx = (p: PageData, column: string): CellContext => ({ column, ty: "text", row: 0, page: p, i: 0, fileId: 77 });
  const text: CellModel = { kind: "text", text: "x", align: "left" };

  it("styles every column of a formatted row and only the named cell of a cell rule", () => {
    expect(formatDecorator(text, ctx(page(2, {}), "A"))).toMatchObject({ style: { bold: true, font: "bold 11px Tahoma, system-ui, sans-serif" } });
    expect(formatDecorator(text, ctx(page(0, { A: 1 }), "A"))).toMatchObject({ style: { background: "#C6EFCE" } });
    expect(formatDecorator(text, ctx(page(0, { A: 1 }), "B"))).toBe(text);
  });
  it("leaves unstyled rows and pages without a table alone", () => {
    expect(formatDecorator(text, ctx(page(0, {}), "A"))).toBe(text);
    expect(formatDecorator(text, ctx(page(2, {}, []), "A"))).toBe(text);
  });
  it("a style merged from several rules is found in the page's own table", () => {
    const merged = [...table, style({ background: "#00FF00", text: "#0000FF" })];
    expect(formatDecorator(text, ctx(page(3, {}, merged), "A"))).toMatchObject({ style: { background: "#00FF00", color: "#0000FF" } });
  });
  it("a bool cell under a row rule with no fill gets no background override (Glide throws on undefined)", () => {
    const bold: CellModel = { kind: "bool", value: true };
    const out = formatDecorator(bold, ctx(page(2, {}), "A"));
    expect(out).toMatchObject({ kind: "bool", style: { bold: true } });
    const g = toGlideCell(out) as { themeOverride?: unknown };
    expect(g.themeOverride).toBeUndefined();
    const filled = toGlideCell({ kind: "bool", value: false, style: { background: "#FFFF00" } }) as { themeOverride?: unknown };
    expect(filled.themeOverride).toEqual({ bgCell: "#FFFF00" });
  });
});

describe("criteria text", () => {
  it("builds the Highlight Cell Rules expressions with typed literals", () => {
    expect(highlightExpression("greaterThan", "Size", "int64", "5")).toBe("[Size] > 5");
    expect(highlightExpression("lessThan", "Size", "double", "2.5")).toBe("[Size] < 2.5");
    expect(highlightExpression("equalTo", "Name", "text", "it's")).toBe("[Name] = 'it''s'");
    expect(highlightExpression("between", "Size", "int64", "1", "9")).toBe("[Size] Between(1, 9)");
    expect(highlightExpression("contains", "Name", "text", "chrome")).toBe("Contains([Name], 'chrome')");
    expect(highlightExpression("custom", "Name", "text", "[A] = [B]")).toBe("[A] = [B]");
    expect(literal("2024-01-02 03:04:05", "ticks")).toBe("#2024-01-02 03:04:05#");
    expect(literal("abc", "int64")).toBe("'abc'");
    expect(highlightExpression("equalTo", "A]B", "text", "x")).toBe("[A]]B] = 'x'");
  });
  it("names new rules past the ones in use and puts them ahead of the global copies", () => {
    const r = (name: string, globalCopy: boolean): FormatRule => ({
      name, column: "A", columnApplyTo: null, applyToRow: false, enabled: true, kind: "expression", expression: "", globalCopy,
      appearance: { background: null, text: null, bold: false, font: null },
    });
    expect(nextRuleName([r("Format0", false), r("Format1", true)])).toBe("Format2");
    expect(insertOwn([r("a", false), r("g", true)], r("n", false)).map((x) => x.name)).toEqual(["a", "n", "g"]);
  });
});

describe("predefined appearances", () => {
  it("are the twelve of the dialog, in order, and every one carries Tahoma 8.25", () => {
    expect(PREDEFINED.map((p) => p.name)).toEqual([
      "Bold Text", "Green Bold Text", "Green Fill", "Green Fill with Green Text", "Green Text", "Italic Text",
      "Red Bold Text", "Red Fill", "Red Fill with Red Text", "Red Text", "Strikeout Text", "Yellow Fill with Yellow Text",
    ]);
    for (const p of PREDEFINED) expect(p.appearance.font === null ? p.appearance.bold : p.appearance.font.family === "Tahoma", p.name).toBe(true);
    expect(PREDEFINED[0]!.appearance).toEqual({ background: null, text: null, bold: true, font: null });
  });
});

describe("Conditional Formatting submenu", () => {
  it("has Highlight Cell Rules, Unique/Duplicate Rules, and Manage Rules, with the six glyphed items", () => {
    const top = conditionalFormattingChildren();
    const ctx = { column: "A", tab: null as never };
    expect(top.map((i) => i.label(ctx))).toEqual(["Highlight Cell Rules", "Unique/Duplicate Rules", "Manage Rules..."]);
    const items = top[0]!.children!(ctx);
    expect(items.map((i) => i.label(ctx))).toEqual([
      "Greater Than...", "Less Than...", "Between...", "Equal To...", "Text that Contains...", "Custom Condition...",
    ]);
    expect(items.map((i) => i.glyph)).toEqual([">", "<", "[ ]", "=", "ab", "⋯"]);
    expect(top.some((i) => /clear|data bars|color scales|icon sets|top/i.test(i.label(ctx)))).toBe(false);
  });

  it("opens two levels in the header menu and the Text that Contains item opens its dialog", async () => {
    const { store, id } = await openStore(50);
    registerBuiltinHeaderMenu();
    render(<HeaderMenu menu={{ column: "FileName", anchor: { x: 0, y: 0, width: 10, height: 10 }}} tab={store.tab(id)} onClose={() => {}} />);
    fireEvent.click(screen.getByTestId("menu-format.conditional"));
    fireEvent.click(screen.getByTestId("menu-format.highlight"));
    fireEvent.click(screen.getByTestId("menu-format.highlight.contains"));
    expect(formatUi.get()).toMatchObject({ kind: "highlight", variant: "contains", column: "FileName" });
    formatUi.close();
  });
});

describe("Text that Contains dialog", () => {
  it("shows the title, label, 12 appearances with Bold Text selected, and the entire-row box checked", async () => {
    const { store, id } = await openStore(50);
    render(<HighlightRuleDialog target={tabTarget(store.tab(id))} variant="contains" column="FileName" seed="chrome" onClose={() => {}} />);
    expect(screen.getByRole("dialog").getAttribute("aria-label")).toBe("Text that Contains");
    expect(screen.getByText("Format cells that contain the text:")).toBeTruthy();
    expect((screen.getByTestId("format-value") as HTMLInputElement).value).toBe("chrome");
    const sel = screen.getByTestId("format-appearance") as HTMLSelectElement;
    expect(sel.value).toBe("Bold Text");
    expect([...sel.options].map((o) => o.value)).toEqual(PREDEFINED.map((p) => p.name));
    expect((screen.getByTestId("format-row") as HTMLInputElement).checked).toBe(true);
    expect(screen.getByTestId("format-ok")).toBeTruthy();
    expect(screen.getByTestId("format-cancel")).toBeTruthy();
  });

  it("OK saves one expression rule behind the tab's own rules and restyles", async () => {
    const { store, id } = await openStore(50);
    const saved: unknown[] = [];
    const existing: FormatRule[] = [{
      name: "Format0", column: "A", columnApplyTo: null, applyToRow: false, enabled: true, kind: "expression", expression: "[A] = 1", globalCopy: true,
      appearance: { background: "#FF0000", text: null, bold: false, font: null },
    }];
    formatServices.native = {
      styleTable: async () => [style({})], formatRules: async () => existing,
      setFormatRules: async (_f: number, r: FormatRule[]) => { saved.push(r); },
      globalFormatRules: async () => [], saveGlobalFormatRules: async () => {},
    };
    let closed = false;
    render(<HighlightRuleDialog target={tabTarget(store.tab(id))} variant="contains" column="FileName" seed="chrome" onClose={() => { closed = true; }} />);
    await act(async () => { fireEvent.submit(screen.getByRole("dialog")); await tick(30); });
    expect(closed).toBe(true);
    const rules = saved[0] as FormatRule[];
    expect(rules.map((r) => r.name)).toEqual(["Format1", "Format0"]);
    expect(rules[0]).toMatchObject({ column: "FileName", applyToRow: true, kind: "expression", expression: "Contains([FileName], 'chrome')" });
    expect(rules[0]!.appearance).toEqual({ background: null, text: null, bold: true, font: null });
  });

  it("a rule on Tag colors the entire row: the box is checked and locked, and the rule names Tag", async () => {
    const { store, id } = await openStore(50);
    const saved: FormatRule[][] = [];
    formatServices.native = {
      styleTable: async () => [style({})], formatRules: async () => [],
      setFormatRules: async (_f: number, r: FormatRule[]) => { saved.push(r); },
      globalFormatRules: async () => [], saveGlobalFormatRules: async () => {},
    };
    render(<HighlightRuleDialog target={tabTarget(store.tab(id))} variant="equalTo" column={TAG} seed="True" onClose={() => {}} />);
    const box = screen.getByTestId("format-row") as HTMLInputElement;
    expect(box.checked && box.disabled).toBe(true);
    await act(async () => { fireEvent.submit(screen.getByRole("dialog")); await tick(30); });
    expect(saved[0]![0]).toMatchObject({ column: "Tag", applyToRow: true, expression: "[Tag] = True" });
  });
});

describe("Legend and Global format rules windows", () => {
  it("the legend lists the seven timeline colors, labeled as the original does", () => {
    render(<LegendWindow onClose={() => {}} />);
    expect(screen.getByRole("dialog").getAttribute("aria-label")).toBe(LEGEND_TITLE);
    expect(LEGEND.map((l) => [l.name, l.background, l.text])).toEqual([
      ["FILE OPENING", "#92D050", null], ["WEB HISTORY", "#FFC000", null], ["DELETED DATA", "#000000", "#FFFFFF"],
      ["EXECUTION", "#C00000", "#FFFFFF"], ["DEVICE or USB USAGE", "#0070C0", null], ["FOLDER OPENING", "#00B050", null], ["LOG FILE", "#EEECE1", null],
    ]);
  });

  it("Copy rules from the selected tab reports the count; Remove all asks first; Save writes the columns", async () => {
    const { store, id } = await openStore(50);
    const own: FormatRule = {
      name: "Format0", column: "FileName", columnApplyTo: null, applyToRow: true, enabled: true, kind: "expression", expression: "[FileName] = 'a'", globalCopy: false,
      appearance: { background: "#FF0000", text: null, bold: false, font: null },
    };
    const saves: Array<[FormatRule[], Array<[string, string]>]> = [];
    formatServices.native = {
      styleTable: async () => [], setFormatRules: async () => {},
      formatRules: async () => [own, { ...own, name: "G", globalCopy: true }],
      globalFormatRules: async () => [],
      saveGlobalFormatRules: async (r: FormatRule[], c: Array<[string, string]>) => { saves.push([r, c]); },
    } as never;
    render(<GlobalRulesWindow tabs={[store.tab(id)]} active={store.tab(id)} covered={false} onClose={() => {}} />);
    await act(async () => { await tick(10); });
    expect(screen.getByTestId("global-text").textContent).toContain("Right-click a column header below, then Conditional Formatting to add a rule");
    // The sample grid lists Tag, Line, and the open file's columns.
    expect(screen.getByTestId("global-col-Tag")).toBeTruthy();
    expect(screen.getByTestId("global-col-Line")).toBeTruthy();
    expect(screen.getByTestId("global-col-FileName")).toBeTruthy();
    await act(async () => { fireEvent.click(screen.getByTestId("global-copy")); await tick(10); });
    expect(screen.getByTestId("global-note").textContent).toBe("Rules copied: 1");
    fireEvent.click(screen.getByTestId("global-clear"));
    expect(screen.getByTestId("global-confirm").textContent).toContain("Remove all 1 global rules?");
    fireEvent.click(screen.getByTestId("global-confirm-no"));
    await act(async () => { fireEvent.submit(screen.getByRole("dialog")); await tick(10); });
    expect(saves).toHaveLength(1);
    expect(saves[0]![0].map((r) => r.name)).toEqual(["Format0"]);
    // Tag and Line go with every save, with the open files' columns.
    expect(saves[0]![1].map(([n]) => n)).toEqual(expect.arrayContaining(["Tag", "Line", "FileName"]));
  });

  it("right-clicking a sample header and choosing a rule writes it into the window's list, not a tab", async () => {
    const { store, id } = await openStore(50);
    formatServices.native = {
      styleTable: async () => [], setFormatRules: async () => {}, formatRules: async () => [], globalFormatRules: async () => [],
      saveGlobalFormatRules: async () => {},
    } as never;
    const { FormatHost } = await import("../../src/shell/format/FormatHost");
    formatUi.open({ kind: "global" });
    render(<FormatHost store={store} />);
    await act(async () => { await tick(10); });
    fireEvent.contextMenu(screen.getByTestId("global-col-Tag"));
    fireEvent.click(screen.getByTestId("menu-format.conditional"));
    fireEvent.click(screen.getByTestId("menu-format.highlight"));
    fireEvent.click(screen.getByTestId("menu-format.highlight.equalTo"));
    await act(async () => { await tick(10); });
    fireEvent.change(screen.getByTestId("format-value"), { target: { value: "True" } });
    await act(async () => { fireEvent.submit(screen.getByTestId("format-dialog")); await tick(30); });
    // The dialog closed; the window is back with its draft holding the Tag rule.
    expect(screen.queryByTestId("format-dialog")).toBeNull();
    expect(screen.getByTestId("global-list").textContent).toContain("[Tag] = True");
    expect(globalDraft.get()[0]).toMatchObject({ column: "Tag", applyToRow: true });
    formatUi.close();
  });

  it("a failed save shows the message", async () => {
    formatServices.native = {
      styleTable: async () => [], setFormatRules: async () => {}, formatRules: async () => [], globalFormatRules: async () => [],
      saveGlobalFormatRules: async () => { throw new Error("disk full"); },
    } as never;
    render(<GlobalRulesWindow tabs={[]} active={null} covered={false} onClose={() => {}} />);
    await act(async () => { await tick(10); });
    await act(async () => { fireEvent.submit(screen.getByRole("dialog")); await tick(10); });
    expect(screen.getByTestId("global-error").textContent).toBe("Could not save the global format rules: disk full");
  });
});
