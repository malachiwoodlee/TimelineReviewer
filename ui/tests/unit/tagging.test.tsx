// M14 tagging: Tag checkbox click, Tools > Tag (X3: each row flips on its own), next tagged, grid
// refresh, and tags through Reopen last closed and session open. The mock backend plays the engine's
// `set_tags` and `tagged_lines`; every other native call is a stub.
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { forwardRef } from "react";
import type { GridAdapterProps, GridComponent, GridHandle } from "../../src/grid/adapter";
import { GridView } from "../../src/grid/Grid";
import { MockBackend } from "../../src/backend/mock";
import type { Native } from "../../src/backend/tauri";
import { BULK_TAG_ROWS, Controller, mergeRanges, type ControllerHooks } from "../../src/shell/controller";
import { registerViewReducer } from "../../src/shell/extensions";
import { AppStore, setMeasure, viewDependsOnTags } from "../../src/shell/store";
import { EMPTY_VIEW } from "../../src/shell/extensions";
import { TAG } from "../../src/grid/columns";
import { tick, waitFor } from "./helpers";

afterEach(() => cleanup());
registerViewReducer("test.tagged_only", (v) => ({ ...v, taggedOnly: true }));
registerViewReducer("test.line_desc", (v) => ({ ...v, sort: [{ field: "__line", direction: "descending" }] }));

function setup(latencyMs = 0) {
  setMeasure((t) => t.length * 7);
  const backend = new MockBackend({ pageLatencyMs: latencyMs });
  const store = new AppStore(backend);
  const calls: Array<[string, unknown[]]> = [];
  const fid = (id: number) => id;
  const native = {
    setTags: async (id: number, lines: number[], tagged: boolean) => { calls.push(["setTags", [id, lines, tagged]]); backend.setTags(fid(id), lines, tagged); },
    toggleTags: async (id: number, gen: number, ranges: unknown[]) => { calls.push(["toggleTags", [id, gen, ranges]]); return 1; },
    taggedLines: async (id: number) => backend.taggedLines(id),
    saveLayout: async () => null,
    showMessage: async (title: string, text: string) => { calls.push(["showMessage", [title, text]]); },
    setMenuState: async () => {},
    openSession: async () => ({ kind: "caught" }),
  } as unknown as Native;
  const seen = { errors: [] as string[], scrolled: [] as Array<{ col: number; row: number }> };
  const hooks: ControllerHooks = {
    onMessages() {}, openMessages() {}, onToggleMessages() {}, onOpenFilesList() {}, onFormatPanel() {},
    scrollTo: (c) => seen.scrolled.push(c), onError: (m) => seen.errors.push(m),
  };
  const c = new Controller(store, native, backend, hooks);
  return { c, store, backend, calls, seen };
}

async function openOne(s: ReturnType<typeof setup>, path = "mock:120") {
  await s.store.openFile(path);
  const t = s.store.activeTab!;
  const api = s.store.tab(t.id);
  api.visibleRows(0, 30);
  await waitFor(() => api.cache.has(0));
  return { t, api };
}

const select = (api: { setSelection(s: never): void }, first: number, last: number) =>
  api.setSelection({ focus: { col: 0, row: first }, edge: { col: 0, row: last }, ranges: [{ col: 0, row: first, width: 1, height: last - first + 1 }] } as never);

describe("Tag checkbox click (T-01)", () => {
  it("flips one row through set_tags, and a second click flips it back", async () => {
    const s = setup();
    const { t, api } = await openOne(s);
    await api.tagRows([{ first: 2, last: 2 }]);
    expect(s.calls).toEqual([["setTags", [t.fileId, [3], true]]]);
    expect(s.backend.taggedLines(t.fileId)).toEqual([3, 50, 100]);
    await api.tagRows([{ first: 2, last: 2 }]);
    expect(s.calls[1]).toEqual(["setTags", [t.fileId, [3], false]]);
    expect(s.backend.taggedLines(t.fileId)).toEqual([50, 100]);
  });
});

describe("a big selection (M20, select-all on 2M rows)", () => {
  it("flips in Rust from the row ranges: one toggle_tags call, no page scan, no Line list", async () => {
    const s = setup();
    const { t, api } = await openOne(s, "mock:10000");
    await api.tagRows([{ first: 0, last: 9999 }]);
    expect(s.calls).toEqual([["toggleTags", [t.fileId, t.generation, [{ first: 0, last: 9999 }]]]]);
  });
  it("a selection at the limit still scans, so a small tag keeps the per-Line path", async () => {
    const s = setup();
    const { t, api } = await openOne(s, "mock:10000");
    await api.tagRows([{ first: 0, last: BULK_TAG_ROWS - 1 }]);
    expect(s.calls.every(([n]) => n === "setTags")).toBe(true);
    expect(s.calls.length).toBeGreaterThan(0);
    expect(t.fileId).toBeDefined();
  });
});

describe("the grid wiring (T-01)", () => {
  it("a click on the Tag cell tags that row; a click on another cell does nothing", async () => {
    const s = setup();
    const { t, api } = await openOne(s);
    s.store.onTag = (id, ranges) => s.c.tagRows(id, ranges);
    let props!: GridAdapterProps;
    const Capture: GridComponent = forwardRef<GridHandle, GridAdapterProps>(function Capture(p) { props = p; return null; });
    render(<GridView tab={api} state={api.state} Component={Capture} width={800} height={400} dark={false} onHeaderMenu={() => {}} />);
    const tagCol = props.columns.findIndex((c) => c.id === TAG);
    expect(tagCol).toBeGreaterThan(0);
    props.onCellClick!(tagCol + 1, 2);
    await tick(20);
    expect(s.backend.taggedLines(t.fileId)).toEqual([50, 100]);
    props.onCellClick!(tagCol, 2);
    await waitFor(() => s.backend.taggedLines(t.fileId).includes(3));
  });
});

describe("Tools > Tag (T-02, X3)", () => {
  it("tags every selected row when none is tagged", async () => {
    const s = setup();
    const { t, api } = await openOne(s);
    select(api, 0, 4);
    await s.c.onMenu("tools.tag");
    expect(s.backend.taggedLines(t.fileId)).toEqual([1, 2, 3, 4, 5, 50, 100]);
  });

  it("untags every selected row when all are tagged", async () => {
    const s = setup();
    const { t, api } = await openOne(s);
    select(api, 0, 2);
    await s.c.onMenu("tools.tag");
    await s.c.onMenu("tools.tag");
    expect(s.backend.taggedLines(t.fileId)).toEqual([50, 100]);
  });

  it("a mixed selection flips each row on its own: the tagged row untags, the rest tag", async () => {
    const s = setup();
    const { t, api } = await openOne(s);
    select(api, 47, 51); // Lines 48 to 52; Line 50 starts tagged
    await s.c.onMenu("tools.tag");
    expect(s.backend.taggedLines(t.fileId)).toEqual([48, 49, 51, 52, 100]);
    expect(s.calls.map((c) => [c[1][1], c[1][2]])).toEqual([[[48, 49, 51, 52], true], [[50], false]]);
  });

  it("a multi-range selection reads each row once, even where the ranges overlap", async () => {
    expect(mergeRanges([{ first: 5, last: 9 }, { first: 0, last: 2 }, { first: 8, last: 12 }, { first: 3, last: 3 }])).toEqual([{ first: 0, last: 3 }, { first: 5, last: 12 }]);
    const s = setup();
    const { t, api } = await openOne(s);
    api.setSelection({
      focus: { col: 0, row: 0 }, edge: { col: 0, row: 3 },
      ranges: [{ col: 0, row: 0, width: 1, height: 3 }, { col: 1, row: 2, width: 1, height: 2 }],
    });
    await s.c.onMenu("tools.tag");
    expect(s.backend.taggedLines(t.fileId)).toEqual([1, 2, 3, 4, 50, 100]);
  });

  it("with no selection nothing changes", async () => {
    const s = setup();
    const { t } = await openOne(s);
    await s.c.onMenu("tools.tag");
    expect(s.calls).toEqual([]);
    expect(s.backend.taggedLines(t.fileId)).toEqual([50, 100]);
  });

  it("an Excel tab refuses with TLE's text (T-07)", async () => {
    const s = setup();
    const { api } = await openOne(s, "mock:excel:30");
    select(api, 0, 1);
    await s.c.onMenu("tools.tag");
    expect(s.calls).toEqual([["showMessage", ["Tag rows", "Rows can't be tagged in Excel files."]]]);
  });
});

describe("the grid reflects the change (T-08)", () => {
  it("the cached page shows the new tag without a new generation", async () => {
    const s = setup();
    const { t, api } = await openOne(s);
    const gen = api.state.generation;
    expect(api.cache.locate(2)!.page.tag(2)).toBe(false);
    await api.tagRows([{ first: 2, last: 2 }]);
    expect(api.cache.locate(2)!.page.tag(2)).toBe(true);
    expect(s.store.activeTab!.generation).toBe(gen);
    expect(t.rowCount).toBe(120);
  });

  it("the view rebuilds when tags can move rows", async () => {
    const s = setup();
    const { api } = await openOne(s);
    await api.dispatchView({ type: "test.tagged_only" });
    const gen = api.state.generation;
    await api.tagRows([{ first: 0, last: 0 }]); // Line 50, untagged here
    expect(api.state.generation).toBeGreaterThan(gen);
    expect(viewDependsOnTags(EMPTY_VIEW)).toBe(false);
    expect(viewDependsOnTags({ ...EMPTY_VIEW, sort: [{ field: TAG, direction: "descending" }] })).toBe(true);
    expect(viewDependsOnTags({ ...EMPTY_VIEW, sort: [{ field: "FileName", direction: "ascending" }] })).toBe(false);
  });

  it("rapid clicks on one row run in order", async () => {
    const s = setup();
    const { t, api } = await openOne(s);
    void api.tagRows([{ first: 2, last: 2 }]);
    void api.tagRows([{ first: 2, last: 2 }]);
    await api.tagRows([{ first: 2, last: 2 }]);
    await tick();
    expect(s.backend.taggedLines(t.fileId)).toEqual([3, 50, 100]);
  });
});

describe("a click queued behind a view rebuild never lands on another Line", () => {
  /** A tagged-only view of Lines 10, 20, 30, 50, 100; the replies lag so the order of events matters. */
  async function taggedOnlyView() {
    const s = setup(5);
    const { t, api } = await openOne(s);
    s.backend.setTags(t.fileId, [10, 20, 30], true);
    await api.dispatchView({ type: "test.tagged_only" });
    api.visibleRows(0, 10);
    await waitFor(() => api.cache.has(0) && api.cache.locate(0)?.page.line(0) === 10);
    return { s, t, api };
  }

  it("two unawaited clicks: each flips the Line it was clicked on, even after the first rebuilt the view", async () => {
    const { s, t, api } = await taggedOnlyView();
    expect(s.store.activeTab!.rowCount).toBe(5);
    const first = api.tagRows([{ first: 0, last: 0 }]); // Line 10
    const second = api.tagRows([{ first: 1, last: 1 }]); // Line 20 in the view the user saw
    await Promise.all([first, second]);
    expect(s.backend.taggedLines(t.fileId)).toEqual([30, 50, 100]);
    expect(s.seen.errors).toEqual([]);
  });

  it("Tools > Tag queued behind a rebuild is dropped; the same command after the rebuild acts on the new rows", async () => {
    const { s, t, api } = await taggedOnlyView();
    const first = api.tagRows([{ first: 0, last: 0 }]); // Line 10; the view rebuilds
    select(api, 1, 1);
    const queued = s.c.onMenu("tools.tag"); // row 1 of the old view
    await Promise.all([first, queued]);
    expect(s.backend.taggedLines(t.fileId)).toEqual([20, 30, 50, 100]);
    // The rebuilt view starts at Line 20: row 0 now means Line 20.
    api.visibleRows(0, 10);
    await waitFor(() => api.cache.locate(0)?.page.line(0) === 20);
    select(api, 0, 0);
    await s.c.onMenu("tools.tag");
    expect(s.backend.taggedLines(t.fileId)).toEqual([30, 50, 100]);
  });

  it("in a sorted view row + 1 is not the Line: the click flips the Line the row shows", async () => {
    const s = setup();
    const { t, api } = await openOne(s);
    await api.dispatchView({ type: "test.line_desc" });
    api.visibleRows(0, 10);
    await waitFor(() => api.cache.locate(0)?.page.line(0) === 120);
    await api.tagRows([{ first: 0, last: 0 }]);
    expect(s.backend.taggedLines(t.fileId)).toEqual([50, 100, 120]);
    select(api, 1, 2); // Lines 119 and 118
    await s.c.onMenu("tools.tag");
    expect(s.backend.taggedLines(t.fileId)).toEqual([50, 100, 118, 119, 120]);
  });
});

describe("the flip is optimistic", () => {
  const shown = (api: { cache: { locate(r: number): { page: { tag(i: number): boolean }; i: number } | undefined } }, row: number) => {
    const h = api.cache.locate(row)!;
    return h.page.tag(h.i);
  };

  it("the cell flips before set_tags resolves, and stays flipped after", async () => {
    const s = setup(5);
    const { t, api } = await openOne(s);
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const real = (s.c as unknown as { native: Native }).native.setTags.bind((s.c as unknown as { native: Native }).native);
    (s.c as unknown as { native: Native }).native.setTags = async (...a: Parameters<Native["setTags"]>) => { await gate; return real(...a); };
    const done = api.tagRows([{ first: 2, last: 2 }]);
    expect(shown(api, 2)).toBe(true); // immediately, synchronously
    expect(s.backend.taggedLines(t.fileId)).toEqual([50, 100]); // the engine has not been told yet
    release();
    await done;
    expect(shown(api, 2)).toBe(true);
    expect(s.backend.taggedLines(t.fileId)).toEqual([3, 50, 100]);
  });

  it("a failing set_tags reverts the cell and reports the error", async () => {
    const s = setup();
    const { api } = await openOne(s);
    (s.c as unknown as { native: Native }).native.setTags = async () => { throw new Error("disk full"); };
    const done = api.tagRows([{ first: 2, last: 2 }]);
    expect(shown(api, 2)).toBe(true);
    await done;
    expect(shown(api, 2)).toBe(false);
    expect(s.seen.errors[0]).toContain("disk full");
  });

  it("a selection dropped as stale reverts its patch", async () => {
    const s = setup(5);
    const { api } = await openOne(s);
    select(api, 0, 0);
    const first = s.c.onMenu("tools.tag");
    await api.dispatchView({ type: "test.line_desc" }); // a newer view lands before the job runs
    await first;
    api.visibleRows(0, 10);
    await waitFor(() => api.cache.locate(0)?.page.line(0) === 120);
    expect(shown(api, 0)).toBe(false);
    expect(s.backend.taggedLines(api.state.fileId)).toEqual([50, 100]);
  });

  it("Tools > Tag flips the selected cached rows at once, each on its own", async () => {
    const s = setup(5);
    const { api } = await openOne(s);
    select(api, 47, 51); // Line 50 starts tagged
    const done = s.c.onMenu("tools.tag");
    expect([47, 48, 49, 50, 51].map((r) => shown(api, r))).toEqual([true, true, false, true, true]);
    await done;
  });

  it("after the change only the visible pages re-fetch; the rest drop and load on scroll", async () => {
    const s = setup();
    const { t, api } = await openOne(s, "mock:2000");
    api.visibleRows(0, 10);
    for (const p of [1, 2, 3]) await api.cache.ensure(p);
    expect(api.cache.cachedPages().sort()).toEqual([0, 1, 2, 3, 4, 5].filter((p) => api.cache.has(p)));
    const before = s.backend.fetchLog.length;
    await api.tagRows([{ first: 2, last: 2 }]);
    const after = s.backend.fetchLog.slice(before).map((f) => f.start);
    // one scan (no columns) and one refresh of page 0; no other cached page is fetched
    expect(after.filter((x, i) => s.backend.fetchLog[before + i]!.columns.length > 0)).toEqual([0]);
    expect(api.cache.cachedPages()).toEqual([0]);
    expect(s.backend.taggedLines(t.fileId)).toContain(3);
  });
});

describe("Tools > Select next tagged row (T-03)", () => {
  it("searches from the focused row + 1, then wraps to the first row", async () => {
    const s = setup();
    const { api } = await openOne(s);
    select(api, 10, 10);
    await s.c.onMenu("tools.next_tagged");
    expect(s.store.activeTab!.selection.focus).toEqual({ col: 0, row: 49 });
    expect(s.seen.scrolled.at(-1)).toEqual({ col: 0, row: 49 });
    select(api, 99, 99); // Line 100 is the last tagged row
    await s.c.onMenu("tools.next_tagged");
    expect(s.store.activeTab!.selection.focus!.row).toBe(49);
  });

  it("on a 2M-row view the next tagged row a few rows below the focus is found without fetching rows", async () => {
    const s = setup();
    const { api } = await openOne(s, "mock:2000000");
    select(api, 1_050_217, 1_050_217); // Line 1050218; the next multiple of 50 is Line 1050250
    const fetched = s.backend.fetchLog.length;
    await s.c.onMenu("tools.next_tagged");
    expect(s.store.activeTab!.selection.focus!.row).toBe(1_050_249);
    expect(s.backend.nextTaggedScanned).toBeLessThanOrEqual(33);
    expect(s.backend.fetchLog.length).toBe(fetched); // no page crossed the boundary to find it
  });

  it("a view that changed under the request drops it (stale generation)", async () => {
    const s = setup(5);
    const { api } = await openOne(s);
    select(api, 10, 10);
    const moved = s.c.onMenu("tools.next_tagged");
    await api.dispatchView({ type: "test.line_desc" });
    await moved;
    expect(s.store.activeTab!.selection.focus!.row).toBe(10); // not moved by the old view's answer
    expect(s.seen.errors).toEqual([]);
  });

  it("an answer for an older generation is not applied, even when the request itself succeeded", async () => {
    const s = setup(5);
    const { api } = await openOne(s);
    select(api, 10, 10);
    // The engine answers for generation G; the view rebuilds before the UI applies it.
    const real = s.backend.nextTagged.bind(s.backend);
    s.backend.nextTagged = async (req) => {
      const row = await real(req);
      await api.dispatchView({ type: "test.line_desc" }); // G+1 lands between the answer and its use
      return row;
    };
    await s.c.onMenu("tools.next_tagged");
    expect(s.store.activeTab!.selection.focus!.row).toBe(10);
  });

  it("with nothing tagged the selection stays", async () => {
    const s = setup();
    const { t, api } = await openOne(s, "mock:30");
    expect(s.backend.taggedLines(t.fileId)).toEqual([]);
    select(api, 4, 4);
    await s.c.onMenu("tools.next_tagged");
    expect(s.store.activeTab!.selection.focus!.row).toBe(4);
  });
});

describe("tag refresh edge cases", () => {
  const shown = (api: { cache: { locate(r: number): { page: { tag(i: number): boolean }; i: number } | undefined } }, row: number) => {
    const h = api.cache.locate(row)!;
    return h.page.tag(h.i);
  };

  it("a page fetched before set_tags that lands after the refresh is dropped, not stored with the old tags", async () => {
    const s = setup();
    const { api } = await openOne(s, "mock:2000");
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    const real = s.backend.fetchPage.bind(s.backend);
    let held = false;
    s.backend.fetchPage = async (req) => {
      const buf = await real(req);
      if (req.start === 768 && req.columns.length > 0 && !held) { held = true; await gate; }
      return buf;
    };
    const fetching = api.cache.ensure(3); // reads Line 770 untagged, then waits
    await waitFor(() => held);
    await api.tagRows([{ first: 769, last: 769 }]); // set_tags + refresh while page 3 is in flight
    release();
    await fetching;
    expect(api.cache.has(3)).toBe(false);
  });

  it("a mixed selection whose second set_tags fails still rebuilds from the engine and reports the error", async () => {
    const s = setup();
    const { t, api } = await openOne(s);
    const native = (s.c as unknown as { native: Native }).native;
    const real = native.setTags.bind(native);
    native.setTags = async (id, lines, tagged) => {
      if (!tagged) throw new Error("disk full");
      return real(id, lines, tagged);
    };
    const gen = api.state.generation;
    select(api, 49, 50); // Line 50 is tagged, Line 51 is not
    await s.c.onMenu("tools.tag");
    expect(s.backend.taggedLines(t.fileId)).toEqual([50, 51, 100]);
    expect(s.seen.errors[0]).toContain("disk full");
    expect(api.state.generation).toBeGreaterThan(gen);
    api.visibleRows(0, 60);
    await waitFor(() => api.cache.has(0));
    expect(shown(api, 49)).toBe(true); // the untag never reached the engine
    expect(shown(api, 50)).toBe(true);
  });

  it("a page refresh that throws after a confirmed set_tags keeps the new tag, never the pre-click value", async () => {
    const s = setup();
    const { t, api } = await openOne(s);
    const native = (s.c as unknown as { native: Native }).native;
    const real = native.setTags.bind(native);
    let broken = false;
    const fetch = s.backend.fetchPage.bind(s.backend);
    s.backend.fetchPage = async (req) => {
      if (broken && req.columns.length > 0) { broken = false; throw new Error("fetch failed"); }
      return fetch(req);
    };
    native.setTags = async (id, lines, tagged) => { await real(id, lines, tagged); broken = true; };
    await api.tagRows([{ first: 2, last: 2 }]);
    expect(s.backend.taggedLines(t.fileId)).toContain(3);
    expect(s.seen.errors[0]).toContain("fetch failed");
    api.visibleRows(0, 30);
    await waitFor(() => api.cache.has(0));
    expect(shown(api, 2)).toBe(true);
  });
});

describe("tags persist (T-06)", () => {
  it("Reopen last closed brings back the tags set from the grid", async () => {
    const s = setup();
    const { t, api } = await openOne(s);
    await api.tagRows([{ first: 2, last: 3 }]);
    await s.store.closeTab(t.id);
    await s.c.reopenLast();
    const re = s.store.activeTab!;
    expect(re.fileId).not.toBe(t.fileId);
    expect(s.backend.taggedLines(re.fileId)).toEqual([3, 4, 50, 100]);
  });

  it("Session open applies the saved tags to the reopened file", async () => {
    const s = setup();
    (s.c as unknown as { native: Native }).native.openSession = async () => ({ kind: "opened", files: [{ path: "mock:120", taggedLines: [7, 9] }] });
    await s.c.openSession("/x/a.tle_sess");
    const t = s.store.activeTab!;
    expect(s.backend.taggedLines(t.fileId)).toEqual([7, 9, 50, 100]);
  });
});
