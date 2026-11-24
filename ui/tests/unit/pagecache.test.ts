import { describe, expect, it } from "vitest";
import { IpcRejection } from "../../src/backend/backend";
import { MockBackend } from "../../src/backend/mock";
import { PageCache } from "../../src/grid/pageCache";
import { PAGE_COLUMNS } from "../../src/ipc/types";
import { tableFromIPC } from "apache-arrow";
import { tick, waitFor } from "./helpers";

async function cacheFor(rows: number, opts = {}) {
  const backend = new MockBackend(opts);
  const schema = await backend.openFile({ path: `mock:${rows}` });
  const ready = await backend.setViewState({ fileId: schema.fileId, view: { filter: null, sort: [], groups: [], find: null, taggedOnly: false } });
  const cache = new PageCache({ backend, fileId: schema.fileId });
  cache.setColumns(["FileName", "FileSize"]);
  cache.reset(ready.generation, ready.rowCount);
  return { backend, cache, fileId: schema.fileId, ready };
}

describe("dropPages (R-C, R-D: a stopped tab shows no cached rows)", () => {
  it("clears the cache, drops a reply still in flight, and repaints", async () => {
    const painted: number[] = [];
    const backend = new MockBackend();
    const schema = await backend.openFile({ path: "mock:2000" });
    const ready = await backend.setViewState({ fileId: schema.fileId, view: { filter: null, sort: [], groups: [], find: null, taggedOnly: false } });
    const cache = new PageCache({ backend, fileId: schema.fileId, onPage: (p) => painted.push(p) });
    cache.setColumns(["FileName"]);
    cache.reset(ready.generation, ready.rowCount);
    await cache.ensure(0);
    expect(cache.has(0)).toBe(true);
    const slow = cache.ensure(3); // in flight when the stop lands
    cache.dropPages();
    await slow;
    expect(cache.size).toBe(0);
    expect(cache.has(3)).toBe(false);
    expect(cache.page(0)).toBeUndefined();
    expect(painted.at(-1)).toBe(-1);
  });
});

describe("mock backend pages (SPEC 3.14 page format)", () => {
  it("serves Arrow IPC with every PAGE_COLUMNS field plus one Utf8 column per requested column", async () => {
    const { backend, fileId, ready } = await cacheFor(1000);
    const buf = await backend.fetchPage({ fileId, generation: ready.generation, start: 256, count: 256, columns: ["FileName", "Score"] });
    const t = tableFromIPC(buf);
    expect(t.numRows).toBe(256);
    expect(t.schema.fields.map((f) => f.name).sort()).toEqual([...Object.values(PAGE_COLUMNS), "FileName", "Score"].sort());
    expect(t.getChild(PAGE_COLUMNS.line)!.get(0)).toBe(257);
  });
  it("rejects a stale generation", async () => {
    const { backend, fileId, ready } = await cacheFor(1000);
    await backend.setViewState({ fileId, view: { filter: null, sort: [{ field: "FileSize", direction: "ascending" }], groups: [], find: null, taggedOnly: false } });
    await expect(backend.fetchPage({ fileId, generation: ready.generation, start: 0, count: 10, columns: [] })).rejects.toBeInstanceOf(IpcRejection);
  });
  it("sorts small files for real", async () => {
    const { backend, fileId } = await cacheFor(500);
    const r = await backend.setViewState({ fileId, view: { filter: null, sort: [{ field: "FileSize", direction: "descending" }], groups: [], find: null, taggedOnly: false } });
    const t = tableFromIPC(await backend.fetchPage({ fileId, generation: r.generation, start: 0, count: 500, columns: ["FileSize"] }));
    const sizes = Array.from({ length: 500 }, (_, i) => Number(t.getChild("FileSize")!.get(i)));
    expect(sizes).toEqual([...sizes].sort((a, b) => b - a));
  });
});

describe("page cache refresh", () => {
  it("an older refresh whose reply lands after a newer one does not store old tags over the new", async () => {
    const { backend, cache, fileId } = await cacheFor(1000);
    await cache.ensure(0);
    expect(cache.page(0)!.tag(0)).toBe(false);
    const real = backend.fetchPage.bind(backend);
    let release!: () => void;
    const gate = new Promise<void>((r) => { release = r; });
    let calls = 0;
    backend.fetchPage = async (req) => {
      const n = ++calls;
      const buf = await real(req); // read now: the first refresh sees the tags as they were
      if (n === 1) await gate;
      return buf;
    };
    const style = cache.refresh(); // a style refresh reads page 0, then waits
    backend.setTags(fileId, [1], true);
    await cache.refresh(); // the tag refresh reads the new tags and lands first
    expect(cache.page(0)!.tag(0)).toBe(true);
    release();
    await style;
    expect(cache.page(0)!.tag(0)).toBe(true);
  });
});

describe("page cache", () => {
  it("fetches visible pages and prefetches 2 in the scroll direction", async () => {
    const { cache } = await cacheFor(100_000);
    cache.visibleChanged(0, 40); // page 0 on screen, scrolling down
    await waitFor(() => cache.size === 3);
    expect(cache.cachedPages().sort((a, b) => a - b)).toEqual([0, 1, 2]);
    cache.visibleChanged(256 * 50, 256 * 50 + 40);
    cache.visibleChanged(256 * 49, 256 * 49 + 40); // scrolling up: prefetch 48, 47
    await waitFor(() => cache.has(47) && cache.has(48) && cache.has(49));
    expect(cache.has(50)).toBe(true);
  });
  it("keeps at most 64 pages, evicting the least recently used", async () => {
    const { cache } = await cacheFor(256 * 200);
    for (let p = 0; p < 80; p++) await cache.ensure(p);
    expect(cache.size).toBe(64);
    expect(cache.has(0)).toBe(false);
    expect(cache.has(79)).toBe(true);
    await cache.ensure(16); // refresh page 16, then add more: 16 survives
    for (let p = 80; p < 90; p++) await cache.ensure(p);
    expect(cache.has(16)).toBe(true);
    expect(cache.has(17)).toBe(false);
  });
  it("does not refetch cached or in-flight pages", async () => {
    const { cache, backend } = await cacheFor(10_000, { pageLatencyMs: 10 });
    await Promise.all([cache.ensure(3), cache.ensure(3)]);
    await cache.ensure(3);
    expect(backend.fetchLog.filter((f) => f.start === 3 * 256)).toHaveLength(1);
  });
  it("drops a reply that lands after a new generation, and the backend's stale rejection", async () => {
    const { cache, backend, fileId } = await cacheFor(10_000, { pageLatencyMs: 20 });
    const slow = cache.ensure(0);
    const next = await backend.setViewState({ fileId, view: { filter: null, sort: [{ field: "Score", direction: "ascending" }], groups: [], find: null, taggedOnly: false } });
    cache.reset(next.generation, next.rowCount);
    await slow; // rejected as stale by the mock; must not throw or store
    expect(cache.has(0)).toBe(false);
    await cache.ensure(0);
    expect(cache.has(0)).toBe(true);
    expect(backend.fetchLog.at(-1)!.generation).toBe(next.generation);
  });
  it("drops a stale-generation reply the backend served without rejecting it (request-time check)", async () => {
    // The mock validates the generation on arrival, then replies late with the page it built: only the
    // client's own tag check can stop it. Deleting the generation guard in ensure fails this test.
    const { cache, backend, fileId } = await cacheFor(10_000, { pageLatencyMs: 20, checkGenerationAt: "request" });
    const slow = cache.ensure(0);
    const next = await backend.setViewState({ fileId, view: { filter: null, sort: [{ field: "Score", direction: "ascending" }], groups: [], find: null, taggedOnly: false } });
    cache.reset(next.generation, next.rowCount);
    await slow; // resolved with a valid-looking buffer from the old generation
    expect(cache.has(0)).toBe(false);
    expect(cache.size).toBe(0);
    await cache.ensure(0);
    expect(cache.has(0)).toBe(true);
    expect(backend.fetchLog.map((f) => f.generation)).toEqual([next.generation - 1, next.generation]);
  });
  it("drops a page fetched before a column was added, and refetches it with the new column", async () => {
    // Column Chooser "show" while page 0 is in flight: the old reply lacks the column. Deleting the
    // column-epoch check in ensure stores it and leaves the slot stuck (has(0) blocks a refetch).
    const { cache, backend } = await cacheFor(10_000, { pageLatencyMs: 20, checkGenerationAt: "request" });
    const slow = cache.ensure(0);
    cache.setColumns(["FileName", "FileSize", "Score"]);
    await slow;
    expect(cache.has(0)).toBe(false);
    await cache.ensure(0);
    expect(cache.has(0)).toBe(true);
    expect(cache.locate(0)!.page.text("Score", 0)).toBe("0.31");
    expect(backend.fetchLog.map((f) => f.columns.length)).toEqual([2, 3]);
  });
  it("a stale reply does not clear the in-flight entry of the request that replaced it", async () => {
    const { cache, backend } = await cacheFor(10_000, { pageLatencyMs: 20, checkGenerationAt: "request" });
    const stale = cache.ensure(0);
    cache.setColumns(["FileName", "FileSize", "Score"]);
    const fresh = cache.ensure(0); // a new request for the same page, under the new epoch
    await stale; // lands first; must leave the fresh entry alone
    await cache.ensure(0); // still in flight: no third fetch
    await fresh;
    expect(cache.locate(0)!.page.text("Score", 0)).toBe("0.31");
    expect(backend.fetchLog).toHaveLength(2);
  });
  it("sample() drops pages fetched before a column was added", async () => {
    const { cache } = await cacheFor(256 * 8, { pageLatencyMs: 10, checkGenerationAt: "request" });
    const sampling = cache.sample(256);
    cache.setColumns(["FileName", "FileSize", "Score"]);
    expect(await sampling).toEqual([]);
  });
  it("sends the generation and the requested columns with every fetch", async () => {
    const { cache, backend, ready } = await cacheFor(1000);
    await cache.ensure(1);
    expect(backend.fetchLog[0]).toMatchObject({ generation: ready.generation, start: 256, count: 256, columns: ["FileName", "FileSize"] });
  });
  it("drops the cache when a column is added, keeps it when one is removed", async () => {
    const { cache } = await cacheFor(1000);
    await cache.ensure(0);
    cache.setColumns(["FileName"]);
    expect(cache.size).toBe(1);
    cache.setColumns(["FileName", "Score"]);
    expect(cache.size).toBe(0);
  });
  it("samples up to 1000 rows from evenly spaced pages without caching them", async () => {
    const { cache } = await cacheFor(256 * 100);
    const pages = await cache.sample(1000);
    expect(pages.length).toBe(4);
    expect(pages.reduce((n, p) => n + p.count, 0)).toBeLessThanOrEqual(1024);
    expect(cache.size).toBe(0);
    void tick;
  });
});

describe("mock data (D-12, D-4)", () => {
  it("timestamps use yyyy-MM-dd HH:mm:ss", async () => {
    const { mockCellText } = await import("../../src/backend/mock");
    expect(mockCellText("Created", 12345)).toMatch(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/);
  });
  it("a mock Excel path opens as an Excel file", async () => {
    const b = new MockBackend();
    expect((await b.openFile({ path: "mock:excel:100" })).fileType).toBe("Excel");
    const f = await b.openFile({ path: "mock:100" });
    expect(f.fileType).toBe("Mock");
  });
});
