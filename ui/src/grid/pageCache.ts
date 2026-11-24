// Page cache with prefetch (SPEC section 3.14 paging rules): 256-row pages, an LRU of up to 64
// pages per tab, 2 pages prefetched in the scroll direction, and every request tagged with the
// view generation and the column epoch. A reply whose tag is no longer current is dropped, never
// stored, and never marks its slot as present.

import { tableFromIPC, type Table, type Vector } from "apache-arrow";
import { isStaleGeneration, type Backend } from "../backend/backend";
import type { StyleEntry } from "../backend/tauri";
import { DEFAULT_PAGE_SIZE, PAGE_COLUMNS } from "../ipc/types";

export const MAX_PAGES = 64;
export const PREFETCH_PAGES = 2;
/** Rows per request when scanning tags (Tools ▸ Tag, next tagged). */
const SCAN_CHUNK = 4096;

/** One decoded page. Cell text is the display text Rust already formatted. */
export class PageData {
  constructor(
    readonly start: number,
    readonly table: Table,
  ) {}
  get count(): number { return this.table.numRows; }
  private col(name: string): Vector | null { return this.table.getChild(name); }
  line(i: number): number { return Number(this.col(PAGE_COLUMNS.line)?.get(i) ?? 0); }
  /** Optimistic tag values by index in this page, shown until the page is replaced by fresh data. */
  private readonly tagPatch = new Map<number, boolean>();
  tag(i: number): boolean { return this.tagPatch.get(i) ?? Boolean(this.col(PAGE_COLUMNS.tag)?.get(i)); }
  /** Sets the shown tag of row `i` (`undefined` removes the patch); returns the previous patch. */
  patchTag(i: number, v: boolean | undefined): boolean | undefined {
    const prev = this.tagPatch.get(i);
    if (v === undefined) this.tagPatch.delete(i);
    else this.tagPatch.set(i, v);
    return prev;
  }
  kind(i: number): number { return Number(this.col(PAGE_COLUMNS.kind)?.get(i) ?? 0); }
  /** Group nesting: a group row's level (0 is the top), or the number of group levels for a data row. */
  depth(i: number): number { return Number(this.col(PAGE_COLUMNS.depth)?.get(i) ?? 0); }
  /** A group row's text, `{Field}: {value}  (Count: N0)`. */
  groupLabel(i: number): string { return String(this.col(PAGE_COLUMNS.groupLabel)?.get(i) ?? ""); }
  /** Whether a group row is open. */
  expanded(i: number): boolean { return Boolean(this.col(PAGE_COLUMNS.expanded)?.get(i)); }
  /** Match spans (S-14) of `column` on row `i`: (start, length) in UTF-16 units of the display text, or
   * undefined for none. The engine packs them per row as (column position u16, start u32, length u32)
   * little-endian; the position is the column's place among the requested columns, which are the
   * table's leading fields. */
  highlights(column: string, i: number): { start: number; length: number }[] | undefined {
    const raw = this.col(PAGE_COLUMNS.highlights)?.get(i) as Uint8Array | null | undefined;
    if (!raw || raw.length < 10) return undefined;
    const pos = this.table.schema.fields.findIndex((f) => f.name === column);
    if (pos < 0) return undefined;
    const dv = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
    let out: { start: number; length: number }[] | undefined;
    for (let o = 0; o + 10 <= raw.length; o += 10) {
      if (dv.getUint16(o, true) !== pos) continue;
      (out ??= []).push({ start: dv.getUint32(o + 2, true), length: dv.getUint32(o + 6, true) });
    }
    return out;
  }
  private styleTable: readonly StyleEntry[] | undefined;
  /** The format-rule style table this page was built with (schema metadata `styles`, JSON): the rules'
   * styles, then the merged styles of rows where several rules matched. Index 0 is "no style". */
  styles(): readonly StyleEntry[] {
    if (this.styleTable) return this.styleTable;
    const raw = this.table.schema.metadata.get("styles");
    let parsed: StyleEntry[] = [];
    try {
      if (raw) parsed = JSON.parse(raw) as StyleEntry[];
    } catch { /* a page without a readable table draws unstyled */ }
    return (this.styleTable = parsed);
  }
  /** Format-rule style index of row `i` (an index into `styles()`; 0 is none). */
  rowStyle(i: number): number { return Number(this.col(PAGE_COLUMNS.rowStyle)?.get(i) ?? 0); }
  /** Style index of `column` on row `i`: the engine packs one little-endian u16 per requested column,
   * in the order the columns were requested (the table's leading fields). 0 is none. */
  cellStyle(column: string, i: number): number {
    const raw = this.col(PAGE_COLUMNS.cellStyle)?.get(i) as Uint8Array | null | undefined;
    if (!raw || raw.length < 2) return 0;
    const pos = this.table.schema.fields.findIndex((f) => f.name === column);
    if (pos < 0 || pos * 2 + 2 > raw.length) return 0;
    return raw[pos * 2]! | (raw[pos * 2 + 1]! << 8);
  }
  /** Display text, or undefined when the column was not requested for this page. */
  text(column: string, i: number): string | undefined {
    const v = this.col(column);
    if (!v) return undefined;
    const s = v.get(i);
    return s == null ? "" : String(s);
  }
}

export interface PageCacheOptions {
  backend: Backend;
  fileId: number;
  pageSize?: number;
  maxPages?: number;
  /** Called after a page lands, so the grid can repaint its cells. */
  onPage?: (pageIndex: number) => void;
  /** A fetch failed for a reason other than a stale generation. */
  onError?: (e: unknown) => void;
}

export class PageCache {
  readonly pageSize: number;
  readonly maxPages: number;
  private readonly pages = new Map<number, PageData>(); // insertion order = LRU order
  private readonly inflight = new Set<number>();
  private generation = 0;
  /** Bumped whenever the requested column set grows: a page fetched before that lacks a column. */
  private columnEpoch = 0;
  private rowCount = 0;
  private columns: string[] = [];
  private lastFirst = 0;
  /** Pages ever requested from the backend, for tests and the status line. */
  requested: number[] = [];

  constructor(private readonly o: PageCacheOptions) {
    this.pageSize = o.pageSize ?? DEFAULT_PAGE_SIZE;
    this.maxPages = o.maxPages ?? MAX_PAGES;
  }

  get size(): number { return this.pages.size; }
  get currentGeneration(): number { return this.generation; }
  get rows(): number { return this.rowCount; }
  has(pageIndex: number): boolean { return this.pages.has(pageIndex); }
  cachedPages(): number[] { return [...this.pages.keys()]; }

  /** A new view generation: every cached and in-flight page belongs to the old one. */
  reset(generation: number, rowCount: number): void {
    this.generation = generation;
    this.rowCount = rowCount;
    this.pages.clear();
    this.inflight.clear();
    this.lastFirst = 0;
  }

  /** The tab's source stopped (the file changed on disk or could not be read): the engine shows no
   * row of it from now on, so the cached pages go too, in-flight replies are dropped, and the grid
   * repaints. Without this the grid keeps drawing the rows it fetched before the stop. */
  dropPages(): void {
    this.columnEpoch++;
    this.pages.clear();
    this.inflight.clear();
    this.o.onPage?.(-1);
  }

  /** The columns to request. Adding one that cached pages lack drops the cache; removing keeps it. */
  setColumns(columns: string[]): void {
    const have = new Set(this.columns);
    const grew = columns.some((c) => !have.has(c));
    this.columns = [...columns];
    if (grew) {
      this.columnEpoch++;
      this.pages.clear();
      this.inflight.clear();
    }
  }

  /** The page holding `row`, or undefined while it loads. */
  page(row: number): PageData | undefined {
    return this.pages.get(Math.floor(row / this.pageSize));
  }

  /** Row `row` as (page, index in page), or undefined while loading. */
  locate(row: number): { page: PageData; i: number } | undefined {
    const p = this.page(row);
    if (!p) return undefined;
    const i = row - p.start;
    return i < p.count ? { page: p, i } : undefined;
  }

  /** The visible rows changed: fetch what is on screen plus 2 pages ahead in the scroll direction. */
  visibleChanged(firstRow: number, lastRow: number): void {
    if (this.rowCount === 0) return;
    const lastPage = Math.floor((this.rowCount - 1) / this.pageSize);
    const first = Math.max(0, Math.floor(firstRow / this.pageSize));
    const last = Math.min(lastPage, Math.floor(lastRow / this.pageSize));
    const down = firstRow >= this.lastFirst;
    this.lastFirst = firstRow;
    const want: number[] = [];
    for (let p = first; p <= last; p++) want.push(p);
    for (let k = 1; k <= PREFETCH_PAGES; k++) want.push(down ? last + k : first - k);
    for (let p = first; p <= last; p++) this.touch(p);
    for (const p of want) this.ensure(p).catch((e) => this.o.onError?.(e));
  }

  /** G-09 sampling: up to `maxRows` rows from evenly spaced pages, fetched without entering the cache. */
  async sample(maxRows: number): Promise<PageData[]> {
    if (this.rowCount === 0) return [];
    const pagesTotal = Math.ceil(this.rowCount / this.pageSize);
    const n = Math.min(pagesTotal, Math.max(1, Math.ceil(maxRows / this.pageSize)));
    const gen = this.generation;
    const epoch = this.columnEpoch;
    const columns = this.columns;
    const out: PageData[] = [];
    for (let k = 0; k < n; k++) {
      const p = n === 1 ? 0 : Math.round((k * (pagesTotal - 1)) / (n - 1));
      const cached = this.pages.get(p);
      if (cached) {
        out.push(cached);
        continue;
      }
      const start = p * this.pageSize;
      try {
        const buf = await this.o.backend.fetchPage({
          fileId: this.o.fileId, generation: gen, start,
          count: Math.min(this.pageSize, this.rowCount - start), columns,
        });
        if (gen === this.generation && epoch === this.columnEpoch) out.push(new PageData(start, tableFromIPC(buf)));
      } catch (e) {
        if (!isStaleGeneration(e)) throw e;
      }
    }
    return out;
  }

  /** Tags and Lines of rows [first, last] of the current view, fetched without entering the cache (no
   * column asked for: the page still carries `__line`, `__tag`, and `__kind`). `data` is false for a
   * group row, which has no Line to tag. `generation` is the view the rows were picked in (the click's); the engine rejects with
   * `staleGeneration` when the view moved on since, so a row index never maps to another view's Line. */
  async scanTags(first: number, last: number, generation = this.generation): Promise<{ row: number; line: number; tag: boolean; data: boolean }[]> {
    const out: { row: number; line: number; tag: boolean; data: boolean }[] = [];
    const end = Math.min(last, this.rowCount - 1);
    for (let start = Math.max(0, first); start <= end; start += SCAN_CHUNK) {
      const buf = await this.o.backend.fetchPage({
        fileId: this.o.fileId, generation, start, count: Math.min(SCAN_CHUNK, end - start + 1), columns: [],
      });
      const p = new PageData(start, tableFromIPC(buf));
      for (let i = 0; i < p.count; i++) out.push({ row: start + i, line: p.line(i), tag: p.tag(i), data: p.kind(i) === 0 });
    }
    return out;
  }

  /** Optimistic Tag flip (T-01, T-02): flips the shown tag of every cached data row in `ranges` (inclusive
   * view rows) at once and repaints, before the engine confirms. Rows on pages not cached are left
   * alone. Returns the undo: it restores each row's previous shown value and repaints. A page replaced
   * since holds fresh data, so the undo does nothing to it. */
  patchTags(ranges: { first: number; last: number }[]): () => void {
    const undo: Array<() => void> = [];
    for (const idx of this.cachedPages()) {
      const pg = this.pages.get(idx)!;
      for (const r of ranges) {
        const lo = Math.max(r.first, pg.start);
        const hi = Math.min(r.last, pg.start + pg.count - 1);
        for (let row = lo; row <= hi; row++) {
          const i = row - pg.start;
          if (pg.kind(i) !== 0) continue;
          const prev = pg.patchTag(i, !pg.tag(i));
          undo.push(() => void pg.patchTag(i, prev));
        }
      }
    }
    if (undo.length) this.o.onPage?.(-1);
    return () => {
      for (const u of undo.reverse()) u();
      if (undo.length) this.o.onPage?.(-1);
    };
  }

  /** After a tag change: re-fetches the cached pages that hold rows [first, last] (all at once, swapped
   * in place so the cells keep drawing), then drops every other cached page so it re-fetches when
   * scrolled to. Without a visible range, every cached page refreshes. */
  async refresh(visible?: [number, number]): Promise<void> {
    const gen = this.generation;
    const epoch = this.columnEpoch;
    // A page being fetched now may have been read before the engine wrote the tags: its reply is
    // dropped, and a visible one is fetched again with the cached pages.
    // A later refresh (a tag change or a style change) bumps it again and supersedes this one: this
    // refresh's own replies are dropped then, so an older read cannot store old tags over a newer one.
    const tags = ++this.tagEpoch;
    const inView = (p: number): boolean => !visible
      || (p >= Math.floor(visible[0] / this.pageSize) && p <= Math.floor(visible[1] / this.pageSize));
    const fetching = [...this.inflight].filter((p) => !this.pages.has(p));
    this.inflight.clear();
    const all = this.cachedPages();
    const now = [...all.filter(inView), ...fetching.filter(inView)];
    await Promise.all(now.map(async (p) => {
      const start = p * this.pageSize;
      if (start >= this.rowCount) return;
      try {
        const buf = await this.o.backend.fetchPage({
          fileId: this.o.fileId, generation: gen, start, count: Math.min(this.pageSize, this.rowCount - start), columns: this.columns,
        });
        if (gen !== this.generation || epoch !== this.columnEpoch || tags !== this.tagEpoch) return;
        if (this.pages.has(p) || fetching.includes(p)) this.pages.set(p, new PageData(start, tableFromIPC(buf)));
        while (this.pages.size > this.maxPages) this.pages.delete(this.pages.keys().next().value as number);
        this.o.onPage?.(p);
      } catch (e) {
        if (!isStaleGeneration(e)) throw e;
      }
    }));
    if (gen !== this.generation || epoch !== this.columnEpoch || tags !== this.tagEpoch) return;
    for (const p of all) if (!now.includes(p)) this.pages.delete(p);
  }

  /** Bumped by `refresh`: a reply fetched before it may hold the old tags. */
  private tagEpoch = 0;

  private touch(p: number): void {
    const pg = this.pages.get(p);
    if (pg) {
      this.pages.delete(p);
      this.pages.set(p, pg);
    }
  }

  /** Fetch one page unless it is cached, in flight, or out of range. */
  async ensure(p: number): Promise<void> {
    const start = p * this.pageSize;
    if (p < 0 || start >= this.rowCount) return;
    if (this.pages.has(p)) return this.touch(p);
    if (this.inflight.has(p)) return;
    const gen = this.generation;
    const epoch = this.columnEpoch;
    const columns = this.columns;
    const tags = this.tagEpoch;
    const current = (): boolean => gen === this.generation && epoch === this.columnEpoch && tags === this.tagEpoch;
    this.inflight.add(p);
    this.requested.push(p);
    try {
      const buf = await this.o.backend.fetchPage({
        fileId: this.o.fileId,
        generation: gen,
        start,
        count: Math.min(this.pageSize, this.rowCount - start),
        columns,
      });
      if (!current()) return; // a newer view or column set arrived while this reply was in flight
      this.pages.set(p, new PageData(start, tableFromIPC(buf)));
      while (this.pages.size > this.maxPages) this.pages.delete(this.pages.keys().next().value as number);
      this.o.onPage?.(p);
    } catch (e) {
      if (isStaleGeneration(e)) return; // the UI drops stale-generation rejections
      throw e;
    } finally {
      if (current()) this.inflight.delete(p); // a stale reply must not clear its replacement's entry
    }
  }
}
