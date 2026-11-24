import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MockBackend } from "../../src/backend/mock";
import type { ExportEvent, ExportOutcome, ExportRequest, Native } from "../../src/backend/tauri";
import { Controller, type ControllerHooks } from "../../src/shell/controller";
import { ExportRunner, type ExportProgress } from "../../src/shell/export/ExportRunner";
import { ExportSheet, exportText } from "../../src/shell/export/ExportSheet";
import { AppStore, setMeasure } from "../../src/shell/store";
import { waitFor } from "./helpers";

afterEach(() => { cleanup(); vi.useRealTimers(); });

async function storeWithTab(path = "mock:50") {
  setMeasure((t) => t.length * 7);
  const store = new AppStore(new MockBackend());
  await store.openFile(path);
  return store;
}

function nativeWith(exportView: Native["exportView"]) {
  return { native: { exportView } as unknown as Native };
}

const done: ExportOutcome = { kind: "done", path: "/tmp/x.csv", rows: 50 };

describe("ExportRunner (E-01)", () => {
  it("sends the active tab's visible columns in display order, its generation, and its row count", async () => {
    const store = await storeWithTab();
    const t = store.activeTab!;
    const seen: ExportRequest[] = [];
    const { native } = nativeWith(async (req) => { seen.push(req); return done; });
    const out = await new ExportRunner(store, native, () => {}, () => {}).run("csv");
    expect(out).toEqual(done);
    expect(seen).toHaveLength(1);
    expect(seen[0]).toMatchObject({ fileId: t.fileId, generation: t.generation, format: "csv", visibleRows: t.rowCount });
    expect(seen[0]!.columns.slice(0, 2)).toEqual(["Line", "Tag"]);
  });

  it("leaves hidden columns out and follows the display order after a move (export of what is visible)", async () => {
    const store = await storeWithTab();
    const api = store.tab(store.activeTab!.id);
    const data = () => store.activeTab!.columns.order.filter((n) => n !== "__line" && n !== "__tag");
    const [first, second, third] = data();
    api.hideColumn(first!);
    // Display order now: Line, Tag, second, third, ...; move `third` in front of `second`.
    api.moveColumn(3, 2);
    const seen: ExportRequest[] = [];
    const { native } = nativeWith(async (req) => { seen.push(req); return done; });
    await new ExportRunner(store, native, () => {}, () => {}).run("xlsx");
    const cols = seen[0]!.columns;
    expect(seen[0]!.format).toBe("xlsx");
    expect(cols).not.toContain(first);
    expect(cols.slice(0, 4)).toEqual(["Line", "Tag", third, second]);
  });

  it("keeps a grouped column in the export, at the place it has when nothing is grouped (never drops data)", async () => {
    const store = await storeWithTab();
    const api = store.tab(store.activeTab!.id);
    const before = (await (async () => {
      const seen: ExportRequest[] = [];
      const { native } = nativeWith(async (req) => { seen.push(req); return done; });
      await new ExportRunner(store, native, () => {}, () => {}).run("csv");
      return seen[0]!.columns;
    })());
    const grouped = before[3]!; // a data column in the middle of the list
    await api.dispatchView({ type: "group.add", field: grouped });
    const seen: ExportRequest[] = [];
    const { native } = nativeWith(async (req) => { seen.push(req); return done; });
    await new ExportRunner(store, native, () => {}, () => {}).run("csv");
    expect(seen[0]!.columns).toEqual(before);
  });

  it("does nothing with no tab", async () => {
    const store = new AppStore(new MockBackend());
    const { native } = nativeWith(async () => done);
    expect(await new ExportRunner(store, native, () => {}, () => {}).run("csv")).toBeNull();
  });

  it("runs one export at a time", async () => {
    const store = await storeWithTab();
    let release: (o: ExportOutcome) => void = () => {};
    let n = 0;
    const { native } = nativeWith(() => { n++; return new Promise<ExportOutcome>((r) => { release = r; }); });
    const r = new ExportRunner(store, native, () => {}, () => {});
    const first = r.run("csv");
    expect(r.running).toBe(true);
    expect(await r.run("xlsx")).toBeNull();
    release(done);
    await first;
    expect(n).toBe(1);
    expect(r.running).toBe(false);
  });

  it("a quick export never shows the sheet, and time in the save panel does not count", async () => {
    const store = await storeWithTab();
    const states: Array<ExportProgress | null> = [];
    const { native } = nativeWith(async (_r, onEvent) => {
      await new Promise((r) => setTimeout(r, 120)); // the user is in the panel, longer than the delay
      onEvent({ event: "started", total: 50 });
      onEvent({ event: "rows", rows: 50 });
      return done;
    });
    await new ExportRunner(store, native, (p) => states.push(p), () => {}, 50).run("csv");
    expect(states).toEqual([]);
  });

  it("a panel Cancel never shows the sheet", async () => {
    const store = await storeWithTab();
    const states: Array<ExportProgress | null> = [];
    const { native } = nativeWith(async () => {
      await new Promise((r) => setTimeout(r, 120));
      return { kind: "cancelled" };
    });
    expect(await new ExportRunner(store, native, (p) => states.push(p), () => {}, 50).run("csv")).toEqual({ kind: "cancelled" });
    expect(states).toEqual([]);
  });

  it("a long export shows Rust's total and the rows written after the delay, then clears the sheet", async () => {
    const store = await storeWithTab();
    const states: Array<ExportProgress | null> = [];
    let emit: (e: ExportEvent) => void = () => {};
    let release: (o: ExportOutcome) => void = () => {};
    const { native } = nativeWith((_r, onEvent) => { emit = onEvent; return new Promise((r) => { release = r; }); });
    const runner = new ExportRunner(store, native, (p) => states.push(p), () => {}, 5);
    const p = runner.run("csv");
    emit({ event: "started", total: 1234 }); // not the view's flat row count
    await waitFor(() => states.length > 0);
    emit({ event: "rows", rows: 8192 });
    expect(states.at(-1)).toEqual({ rows: 8192, total: 1234 });
    release(done);
    await p;
    expect(states.at(-1)).toBeNull();
  });

  it("a rejected command surfaces its message and ends", async () => {
    const store = await storeWithTab();
    const errors: string[] = [];
    const { native } = nativeWith(async () => { throw new Error("boom"); });
    const r = new ExportRunner(store, native, () => {}, (m) => errors.push(m));
    expect(await r.run("csv")).toBeNull();
    expect(errors).toEqual(["boom"]);
    expect(r.running).toBe(false);
  });
});

describe("ExportSheet", () => {
  it("shows thousands-separated counts and has no Cancel button (TLE's export has none)", () => {
    render(<ExportSheet progress={{ rows: 8192, total: 1_000_000 }} />);
    expect(screen.getByTestId("export-sheet-text").textContent).toBe("Exporting 8,192 of 1,000,000 rows...");
    expect(screen.queryByRole("button")).toBeNull();
    expect(exportText({ rows: 5, total: 0 })).toBe("Exporting 5 rows...");
  });
});

describe("File ▸ Export menu items", () => {
  it("run the export in the matching format", async () => {
    const store = await storeWithTab();
    const seen: string[] = [];
    const { native } = nativeWith(async (req) => { seen.push(req.format); return done; });
    const hooks: ControllerHooks = {
      onMessages() {}, openMessages() {}, onToggleMessages() {}, onOpenFilesList() {}, onFormatPanel() {}, scrollTo() {}, onError() {},
    };
    const c = new Controller(store, native, new MockBackend(), hooks);
    await c.onMenu("file.export_excel");
    await c.onMenu("file.export_csv");
    expect(seen).toEqual(["xlsx", "csv"]);
  });

  it("view-changing menu commands do nothing while the save panel is up, so the export keeps its view", async () => {
    const store = await storeWithTab();
    let release!: (o: ExportOutcome) => void;
    const panel = new Promise<ExportOutcome>((r) => (release = r));
    const { native } = nativeWith(() => panel);
    const hooks: ControllerHooks = {
      onMessages() {}, openMessages() {}, onToggleMessages() {}, onOpenFilesList() {}, onFormatPanel() {}, scrollTo() {}, onError() {},
    };
    const c = new Controller(store, native, new MockBackend(), hooks);
    const gen = store.activeTab!.generation;
    const running = c.onMenu("file.export_csv");
    await c.onMenu("tools.clear_groups");
    await c.onMenu("tabs.close_tab");
    expect(store.getSnapshot().tabs).toHaveLength(1);
    expect(store.activeTab!.generation).toBe(gen);
    release(done);
    await running;
    await c.onMenu("tabs.close_tab"); // the panel is gone: menu commands run again
    expect(store.getSnapshot().tabs).toHaveLength(0);
  });
});
