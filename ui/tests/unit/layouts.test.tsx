// M18: what a layout save takes from the grid, what a tab starts from, the Search options Behavior,
// the grid font setting, and the Settings window.

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { LayoutOpen } from "../../src/backend/backend";
import { MockBackend } from "../../src/backend/mock";
import { LINE, TAG, initColumns } from "../../src/grid/columns";
import {
  GRID_FONT, gridFont, gridRowHeight, ptToPx, setGridFont, subscribeGridFont,
} from "../../src/grid/font";
import { fontDrawsPerChar, resetFontAdvances } from "../../src/grid/textDraw";
import { SettingsWindow, type SettingsHost } from "../../src/shell/SettingsWindow";
import { searchModel } from "../../src/shell/find/searchModel";
import { buildLayoutSnapshot } from "../../src/shell/layoutSnapshot";
import { auxWindowKind } from "../../src/details/auxHost";
import { AppStore, setMeasure } from "../../src/shell/store";
import { MOCK_COLUMNS } from "../../src/backend/mock";
import { tick, waitFor } from "./helpers";

afterEach(() => {
  cleanup();
  setGridFont("Consolas", 12);
});

const schema = () => initColumns({ fileId: 1, fileType: "Mock", columns: MOCK_COLUMNS });
const opts = { mode: "filter", condition: "contains", parser: "mixed" } as const;

describe("the layout snapshot (L-02, L-03)", () => {
  it("leads with Line and Tag, then shown columns in display order, then hidden ones, with widths", () => {
    let c = schema();
    c = { ...c, hidden: [...c.hidden, "FileName"], widths: { ...c.widths, Extension: 123.4 }, pinned: ["EntryNumber"] };
    const s = buildLayoutSnapshot(c, opts, null);
    expect(s.columns.slice(0, 2).map((x) => [x.field, x.visible, x.width])).toEqual([["Line", true, 80], ["Tag", true, 44]]);
    expect(s.columns.some((x) => x.field === LINE || x.field === TAG)).toBe(false); // wire names never go out
    const shown = s.columns.slice(2).filter((x) => x.visible).map((x) => x.field);
    const hidden = s.columns.filter((x) => !x.visible).map((x) => x.field);
    expect(shown[0]).toBe("EntryNumber");
    expect(hidden).toContain("FileName");
    expect(hidden).toContain("SecurityId");
    // Hidden columns come last.
    expect(s.columns.findIndex((x) => !x.visible)).toBe(shown.length + 2);
    expect(s.columns.find((x) => x.field === "Extension")!.width).toBe(123);
    expect(s.firstPinned).toBe("EntryNumber");
  });

  it("pinned columns lead and the first pinned caption is the last one pinned", () => {
    let c = schema();
    c = { ...c, pinned: ["EntryNumber", "FileName"] };
    const s = buildLayoutSnapshot(c, opts, null);
    expect(s.columns.slice(2, 4).map((x) => x.field)).toEqual(["EntryNumber", "FileName"]);
    expect(s.firstPinned).toBe("FileName");
    expect(buildLayoutSnapshot(schema(), opts, null).firstPinned).toBeNull();
  });

  it("names a Behavior only when the tab's choice differs from what the layout showed", () => {
    const c = schema();
    expect(buildLayoutSnapshot(c, opts, null).behavior).toBeNull();
    expect(buildLayoutSnapshot(c, { ...opts, mode: "highlight" }, null).behavior).toBe("highlight");
    expect(buildLayoutSnapshot(c, { ...opts, mode: "highlight" }, "highlight").behavior).toBe("highlight");
    expect(buildLayoutSnapshot(c, opts, "highlight").behavior).toBe("filter");
    expect(buildLayoutSnapshot(c, { ...opts, condition: "like", parser: "or" }, null)).toMatchObject({ condition: "like", parser: "or" });
  });
});

describe("a tab starts from its layout (L-01, L-03, L-04, G-11)", () => {
  const open = (lo: LayoutOpen | null) => {
    setMeasure((t) => t.length * 7);
    const backend = new MockBackend();
    if (lo) backend.layoutOpen = async () => lo;
    const store = new AppStore(backend);
    return { backend, store };
  };
  const plainView = { filter: null, sort: [], groups: [], find: null, taggedOnly: false };

  it("applies named widths, the pinned column, sort, and groups, and best-fits the rest", async () => {
    const { backend, store } = open({
      view: { ...plainView, sort: [{ field: "filename", direction: "descending" }], groups: ["Extension", "Nope"] },
      widths: { entrynumber: 321, Nope: 5 },
      firstPinned: "FileName",
    });
    const id = await store.openFile("mock:50");
    const t = store.getSnapshot().tabs.find((x) => x.id === id)!;
    expect(t.columns.widths.EntryNumber).toBe(321);
    expect(t.columns.pinned).toEqual([LINE, TAG, "EntryNumber", "FileName"]); // through the named column
    expect(t.view.sort).toEqual([{ field: "FileName", direction: "descending" }]);
    expect(t.view.groups).toEqual(["Extension"]);
    expect(t.columns.grouped).toEqual(["Extension"]);
    expect(backend.viewLog[0]!.sort[0]!.field).toBe("FileName");
    // Best Fit for the columns the layout gave no width: their widths come from the text.
    await waitFor(() => store.getSnapshot().tabs[0]!.columns.widths.FileName !== 180); // 180 is the text default
    expect(store.getSnapshot().tabs[0]!.columns.widths.EntryNumber).toBe(321);
  });

  it("with no layout every column gets Best Fit, Line and Tag included; a layout leaves those two to its widths", async () => {
    const fitted: string[][] = [];
    const watch = (s: AppStore) => {
      const t = s.tab.bind(s);
      s.tab = (id) => { const api = t(id); const b = api.bestFit.bind(api); api.bestFit = (n) => { fitted.push(Array.isArray(n) ? n : []); return b(n); }; return api; };
    };
    const none = open({ view: plainView, widths: {}, firstPinned: null });
    watch(none.store);
    await none.store.openFile("mock:50");
    expect(fitted[0]).toContain(LINE);
    expect(fitted[0]).toContain(TAG);

    fitted.length = 0;
    const named = open({ view: plainView, widths: { entrynumber: 321 }, firstPinned: null });
    watch(named.store);
    await named.store.openFile("mock:50");
    expect(fitted[0]).toContain("FileName");
    expect(fitted[0]).not.toContain(LINE);
    expect(fitted[0]).not.toContain(TAG);
  });

  it("opens unsorted when the engine refuses the layout's view", async () => {
    const { backend, store } = open({ view: { ...plainView, sort: [{ field: "FileName", direction: "ascending" }] }, widths: {}, firstPinned: null });
    const real = backend.setViewState.bind(backend);
    let calls = 0;
    backend.setViewState = async (r) => {
      if (calls++ === 0) throw new Error("bad sort");
      return real(r);
    };
    const id = await store.openFile("mock:20");
    expect(store.getSnapshot().tabs.find((x) => x.id === id)!.view.sort).toEqual([]);
  });

  it("a layout sort on Line or Tag applies under the grid's names (PeScan sorts by Line)", async () => {
    const { backend, store } = open({
      view: { ...plainView, sort: [{ field: "Line", direction: "ascending" }, { field: "Tag", direction: "descending" }] },
      widths: {}, firstPinned: null,
    });
    const id = await store.openFile("mock:20");
    const sort = store.getSnapshot().tabs.find((x) => x.id === id)!.view.sort;
    expect(sort).toEqual([{ field: LINE, direction: "ascending" }, { field: TAG, direction: "descending" }]);
    expect(backend.viewLog[0]!.sort).toHaveLength(2);
  });

  it("a backend without layoutOpen keeps the plain start", async () => {
    const { store } = open(null);
    const id = await store.openFile("mock:20");
    const t = store.getSnapshot().tabs.find((x) => x.id === id)!;
    expect(t.view.sort).toEqual([]);
    expect(t.columns.pinned).toEqual([]);
  });
});

describe("Search options Behavior (S-02)", () => {
  const q = { text: "", mode: "filter", condition: "like", parser: "or" } as const;
  it("an unset layout Behavior opens as Filter; a named one is used", () => {
    searchModel.prune([]);
    searchModel.seed("b1", { ...q, mode: "highlight", behavior: null });
    expect(searchModel.get("b1").options.mode).toBe("filter");
    expect(searchModel.get("b1").layoutBehavior).toBeNull();
    searchModel.seed("b2", { ...q, behavior: "highlight" });
    expect(searchModel.get("b2").options.mode).toBe("highlight");
    expect(searchModel.get("b2").layoutBehavior).toBe("highlight");
    searchModel.prune([]);
  });
});

describe("the grid font (G-24)", () => {
  it("follows the settings name and size, scales the row height, and notifies", () => {
    expect(gridFont()).toBe(GRID_FONT);
    expect(gridRowHeight()).toBe(24);
    let n = 0;
    const off = subscribeGridFont(() => n++);
    setGridFont("Menlo", 18);
    expect(gridFont()).toBe(`${ptToPx(18)}px "Menlo", ui-monospace, Menlo, monospace`);
    expect(gridRowHeight()).toBe(36);
    expect(n).toBe(1);
    setGridFont("Menlo", 18);
    expect(n).toBe(1); // no change, no repaint
    setGridFont("Menlo", 0);
    setGridFont("Menlo", -4);
    setGridFont("Menlo", Number.NaN);
    expect(gridFont()).toContain(`${ptToPx(18)}px`); // a size that is not above zero is ignored (as TLE)
    setGridFont('Bad"; x', 12);
    expect(gridFont()).toBe(GRID_FONT); // an unusable name falls back to the default stops
    off();
  });

  it("the per-character probe runs once per font, however often the grid draws", () => {
    resetFontAdvances();
    let measures = 0;
    const ctx = {
      font: "16px Mono",
      measureText: (s: string) => { measures++; return { width: s.length * 9 }; },
    } as unknown as CanvasRenderingContext2D;
    fontDrawsPerChar(ctx);
    const first = measures;
    expect(first).toBeGreaterThan(0);
    for (let i = 0; i < 50; i++) fontDrawsPerChar(ctx);
    expect(measures).toBe(first);
    ctx.font = "24px Mono";
    fontDrawsPerChar(ctx);
    const second = measures;
    expect(second).toBeGreaterThan(first);
    for (let i = 0; i < 50; i++) fontDrawsPerChar(ctx);
    expect(measures).toBe(second);
    resetFontAdvances();
  });
});

describe("the Settings window", () => {
  const aux = { onCopy: () => () => {}, writeClipboard: async () => {} };
  it("shows the app-only setting, applies the floor on commit, and says it applies at the next start", async () => {
    const sent: number[] = [];
    const host: SettingsHost = {
      get: async () => ({ storeMemoryLimitMib: 1024, minimum: 512 }),
      set: async (s) => { sent.push(s.storeMemoryLimitMib); return { ...s, storeMemoryLimitMib: Math.max(s.storeMemoryLimitMib, 512) }; },
    };
    render(<SettingsWindow host={host} aux={aux} />);
    await waitFor(() => screen.queryByTestId("settings-memory") !== null);
    const input = screen.getByTestId("settings-memory") as HTMLInputElement;
    expect(input.value).toBe("1024");
    expect(screen.getByTestId("settings-note").textContent).toContain("next time the app starts");
    fireEvent.change(input, { target: { value: "100" } });
    fireEvent.blur(input);
    await tick(5);
    expect(sent).toEqual([100]);
    await waitFor(() => (screen.getByTestId("settings-memory") as HTMLInputElement).value === "512");
  });

  it("is a window of its own", () => {
    expect(auxWindowKind("?window=settings")).toBe("settings");
  });
});
