import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { MockBackend } from "../../src/backend/mock";
import { App } from "../../src/shell/App";
import { CHIP_MENU, chipMenuFor } from "../../src/shell/chipMenuItems";
import { HEADER_MENU } from "../../src/shell/headerMenuItems";
import { groupMenuItems, headerMenuFor, type HeaderMenuItem } from "../../src/shell/extensions";
import { LINE, TAG } from "../../src/grid/columns";
import { viewOptions } from "../../src/shell/viewOptions";
import { seedFromLayout } from "../../src/shell/filter/actions";
import { filterUi } from "../../src/shell/filter/state";
import { FakeGrid, openStore, tick, waitFor } from "./helpers";

afterEach(cleanup);

/** Labels with "—" where a separator falls, as the captured TLE menus are written. */
const C = { column: "A", tab: null as never };
const shape = (items: HeaderMenuItem[]) =>
  items.flatMap((i, n) => (i.separatorBefore && n > 0 ? ["—", i.label(C)] : [i.label(C)])).join(" | ");

describe("menu structures match the captured Timeline Explorer menus", () => {
  it("column header menu", () => {
    expect(shape(HEADER_MENU)).toBe(
      "Sort Ascending | Sort Descending | Clear Sorting | Clear All Sorting | — | Group By This Column | Hide Group By Box | — | " +
        "Hide This Column | Column Chooser | Best Fit | Best Fit (all columns) | — | Filter Editor... | Hide Auto Filter Row | — | Conditional Formatting",
    );
    expect(HEADER_MENU.some((i) => /pin/i.test(i.label(C)))).toBe(false);
  });

  it("group-panel chip menu", () => {
    expect(shape(chipMenuFor(C))).toBe(
      "Full Expand | Full Collapse | — | Sort Ascending | Sort Descending | Sort by Summary | — | UnGroup | Hide Group By Box | — | " +
        "Hide This Column | Column Chooser | Best Fit (all columns) | — | Filter Editor... | Hide Auto Filter Row | — | Conditional Formatting",
    );
    expect(CHIP_MENU.some((i) => /pin/i.test(i.label(C)))).toBe(false);
  });

  it("Conditional Formatting is live in both menus; submenus are marked", () => {
    const ctx = { column: "A", tab: null as never };
    const off = (items: typeof HEADER_MENU, label: string) => items.find((i) => i.label(ctx) === label)!;
    for (const l of ["Conditional Formatting"]) expect(off(HEADER_MENU, l).enabled?.(ctx) ?? true).toBe(true);
    // M11: the Filter Editor and the auto filter row toggle are live.
    for (const l of ["Filter Editor...", "Hide Auto Filter Row"]) expect(off(HEADER_MENU, l).enabled?.(ctx) ?? true).toBe(true);
    expect(off(CHIP_MENU, "Conditional Formatting").enabled?.(ctx) ?? true).toBe(true);
    // M13: the group items are live.
    for (const l of ["Full Expand", "Full Collapse", "Sort by Summary", "UnGroup", "Hide Group By Box"]) {
      expect(off(CHIP_MENU, l).enabled?.(ctx) ?? true, l).toBe(true);
    }
    expect(off(HEADER_MENU, "Conditional Formatting").submenu).toBe(true);
    expect(off(CHIP_MENU, "Sort by Summary").submenu).toBe(true);
  });

  it("icons sit on the items TLE shows them for", () => {
    const has = (items: typeof HEADER_MENU) => items.filter((i) => i.icon).map((i) => i.label({ column: "A", tab: null as never }));
    expect(has(HEADER_MENU)).toEqual([
      "Sort Ascending", "Sort Descending", "Group By This Column", "Hide Group By Box", "Column Chooser", "Best Fit", "Filter Editor...", "Conditional Formatting",
    ]);
    expect(has(CHIP_MENU)).not.toContain("Best Fit (all columns)");
    expect(has(CHIP_MENU)).toContain("Full Expand");
    expect(has(CHIP_MENU)).toContain("UnGroup");
  });

  it("G-28: every separator group survives when a group's first item is hidden (Line and Tag headers)", () => {
    const fake = { state: { view: { sort: [] } } } as never;
    const labels = (column: string) =>
      groupMenuItems(HEADER_MENU, { column, tab: fake }).map((g) => g.map((i) => i.label({ column, tab: fake })).join(", "));
    expect(labels("FileName")).toEqual([
      "Sort Ascending, Sort Descending, Clear All Sorting",
      "Group By This Column, Hide Group By Box",
      "Hide This Column, Column Chooser, Best Fit, Best Fit (all columns)",
      "Filter Editor..., Hide Auto Filter Row",
      "Conditional Formatting",
    ]);
    // Line: "Group By This Column" and "Hide This Column" are hidden, yet all five groups (four dividers) stay.
    for (const col of [LINE, TAG]) {
      expect(labels(col)).toEqual([
        "Sort Ascending, Sort Descending, Clear All Sorting",
        "Hide Group By Box",
        "Column Chooser, Best Fit, Best Fit (all columns)",
        "Filter Editor..., Hide Auto Filter Row",
        "Conditional Formatting",
      ]);
    }
  });

  it("the rendered menu draws a divider before each group, hidden first items included", async () => {
    const { store, id } = await openStore(50);
    const api = store.tab(id);
    const { HeaderMenu } = await import("../../src/shell/HeaderMenu");
    const { registerBuiltinHeaderMenu } = await import("../../src/shell/headerMenuItems");
    registerBuiltinHeaderMenu();
    render(<HeaderMenu menu={{ column: LINE, anchor: { x: 0, y: 0, width: 10, height: 10 } }} tab={api} onClose={() => {}} />);
    const items = screen.getAllByRole("menuitem").map((b) => b.parentElement!);
    expect(items.filter((li) => li.style.borderTop !== "").length).toBe(4);
    expect(screen.queryByTestId("menu-group.by")).toBeNull();
  });

  it("Hide Group By Box and Hide Auto Filter Row toggle their labels", () => {
    viewOptions.reset();
    const label = (id: string) => HEADER_MENU.find((i) => i.id === id)!.label({ column: "A", tab: null as never });
    expect(label("group.box")).toBe("Hide Group By Box");
    viewOptions.toggleGroupBox();
    expect(label("group.box")).toBe("Show Group By Box");
    viewOptions.reset();
  });

  it("Hide Auto Filter Row is per tab (G-23): hiding it on one tab leaves another tab's row, and a layout load turns it back on", async () => {
    const { store, id } = await openStore(20);
    const other = await store.openFile("mock:20");
    const a = store.tab(id);
    const b = store.tab(other);
    const item = HEADER_MENU.find((i) => i.id === "filter.autorow")!;
    item.run({ column: "FileName", tab: a });
    expect(item.label({ column: "FileName", tab: a })).toBe("Show Auto Filter Row");
    expect(item.label({ column: "FileName", tab: b })).toBe("Hide Auto Filter Row");
    expect(filterUi.tab(id).autoRow).toBe(false);
    expect(filterUi.tab(other).autoRow).toBe(true);
    await seedFromLayout(a); // opening a layout turns the row on
    expect(filterUi.tab(id).autoRow).toBe(true);
    filterUi.reset();
  });

  it("Clear Sorting clears one column; Group By and UnGroup edit the view's groups", async () => {
    const { store, id } = await openStore(100);
    const api = store.tab(id);
    const ctx = { column: "FileName", tab: api };
    const run = async (item: string) => { await HEADER_MENU.find((i) => i.id === item)!.run(ctx); };
    await api.dispatchView({ type: "sort.set", field: "FileName", direction: "ascending" });
    const clearCol = HEADER_MENU.find((i) => i.id === "sort.clearColumn")!;
    expect(clearCol.visible?.(ctx)).toBe(true);
    expect(clearCol.visible?.({ column: "FileSize", tab: api })).toBe(false);
    await run("sort.clearColumn");
    await new Promise((r) => setTimeout(r, 20));
    expect(api.state.view.sort).toEqual([]);
    expect(clearCol.visible?.(ctx)).toBe(false); // gone once the column is unsorted
    await run("group.by");
    await new Promise((r) => setTimeout(r, 20));
    expect(api.state.view.groups).toEqual(["FileName"]);
    await CHIP_MENU.find((i) => i.id === "chip.ungroup")!.run(ctx);
    await new Promise((r) => setTimeout(r, 20));
    expect(api.state.view.groups).toEqual([]);
    expect(headerMenuFor({ column: LINE, tab: api }).map((i) => i.id)).not.toContain("col.hide");
  });
});

describe("menu enablement", () => {
  const ctx = { column: "A", tab: null as never };
  const on = (items: HeaderMenuItem[], id: string) => items.find((i) => i.id === id)!.enabled?.(ctx) ?? true;

  it("the header menu enables Conditional Formatting and the group items", () => {
    expect(on(HEADER_MENU, "format.conditional")).toBe(true);
    for (const id of ["group.by", "group.box"]) expect(on(HEADER_MENU, id), id).toBe(true);
    // M11: the Filter Editor and the auto filter row toggle work.
    for (const id of ["filter.editor", "filter.autorow"]) expect(on(HEADER_MENU, id), id).toBe(true);
    // The rest stays enabled (Clear All Sorting needs a sort, so it is checked in its own test).
    for (const id of ["sort.asc", "sort.desc", "col.hide", "col.chooser", "col.bestfit", "col.bestfitall"]) {
      expect(on(HEADER_MENU, id), id).toBe(true);
    }
  });

  it("the group-panel chip menu's group, filter, and Conditional Formatting items are live", () => {
    for (const id of ["chip.ungroup", "chip.groupbox", "chip.expand", "chip.collapse", "chip.sort.summary"]) expect(on(CHIP_MENU, id), id).toBe(true);
    for (const id of ["chip.filter.editor", "chip.autorow"]) expect(on(CHIP_MENU, id), id).toBe(true);
    expect(on(CHIP_MENU, "chip.format")).toBe(true);
  });

  it("the rendered header menu shows the group and filter items live, in G-28 order", async () => {
    const { store, id } = await openStore(50);
    const { HeaderMenu } = await import("../../src/shell/HeaderMenu");
    const { registerBuiltinHeaderMenu } = await import("../../src/shell/headerMenuItems");
    registerBuiltinHeaderMenu();
    render(<HeaderMenu menu={{ column: "FileName", anchor: { x: 0, y: 0, width: 10, height: 10 } }} tab={store.tab(id)} onClose={() => {}} />);
    for (const id of ["group.by", "group.box", "filter.editor", "filter.autorow"]) {
      expect((screen.getByTestId(`menu-${id}`) as HTMLButtonElement).disabled, id).toBe(false);
    }
    const order = ["group.by", "group.box", "col.hide", "filter.editor", "filter.autorow", "format.conditional"]
      .map((id) => screen.getByTestId(`menu-${id}`));
    order.slice(1).forEach((el, i) => expect(order[i]!.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy());
  });
});

describe("right-click on a data cell (X4)", () => {
  it("shows no WebKit context menu; text fields keep theirs", async () => {
    render(<App backend={new MockBackend()} Grid={FakeGrid} />);
    await act(async () => {
      (window as unknown as { __tle: { open(p: string): Promise<string> } }).__tle.open("mock:100");
      await waitFor(() => !!screen.queryByTestId("fake-grid"));
      await tick(20);
    });
    const cell = screen.getAllByRole("gridcell")[0]!;
    expect(fireEvent.contextMenu(cell)).toBe(false); // false: preventDefault was called
    const input = document.createElement("input");
    document.body.appendChild(input);
    expect(fireEvent.contextMenu(input)).toBe(true);
    input.remove();
  });
});
