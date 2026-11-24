import { forwardRef, useEffect, useImperativeHandle } from "react";
import { AppStore } from "../../src/shell/store";
import { MockBackend } from "../../src/backend/mock";
import type { GridAdapterProps, GridComponent, GridHandle } from "../../src/grid/adapter";
import { setMeasure } from "../../src/shell/store";

/** A grid that renders plain DOM from the adapter props, so jsdom tests drive the shell without a canvas. */
export const FakeGrid: GridComponent = forwardRef<GridHandle, GridAdapterProps>(function FakeGrid(p, ref) {
  useImperativeHandle(ref, () => ({
    invalidate() {},
    invalidateRows() {},
    scrollToCell() {},
    scrollToRow() {},
    scrollToRowTop() {},
    scroller: () => null,
  }));
  useEffect(() => {
    p.onVisibleRows(0, Math.min(30, p.rowCount - 1));
  }, [p.rowCount, p.columns.length]); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <div data-testid="fake-grid" data-pinned={p.pinnedCount} data-rows={p.rowCount}>
      <div role="row">
        {p.columns.map((c, i) => (
          <span key={c.id} role="columnheader" data-testid={`hdr-${c.id}`} data-width={c.width} data-sort={c.sort ? `${c.sort.direction}${c.sort.order ?? ""}` : ""}>
            <button data-testid={`click-${c.id}`} onClick={(e) => p.onHeaderClick(i, { shift: e.shiftKey })}>{c.title}</button>
            <button data-testid={`menu-${c.id}`} onClick={(e) => p.onHeaderMenu(i, { x: e.clientX, y: e.clientY, width: 10, height: 10 })}>v</button>
          </span>
        ))}
      </div>
      {[0, 1, 2].map((r) => (
        <div role="row" key={r} data-testid={`row-${r}`}>
          {p.columns.map((_c, i) => {
            const cell = p.getCell(i, r);
            return (
              <span key={i} role="gridcell" data-kind={cell.kind} data-align={cell.kind === "text" ? cell.align : ""}>
                {cell.kind === "text" ? cell.text : cell.kind === "bool" ? String(cell.value) : "…"}
              </span>
            );
          })}
        </div>
      ))}
    </div>
  );
});

export const tick = (ms = 0) => new Promise((r) => setTimeout(r, ms));
export async function waitFor(f: () => boolean, ms = 2000): Promise<void> {
  const t0 = Date.now();
  while (!f()) {
    if (Date.now() - t0 > ms) throw new Error("waitFor timed out");
    await tick(5);
  }
}

export async function openStore(rows = 1000, opts = {}): Promise<{ store: AppStore; backend: MockBackend; id: string }> {
  setMeasure((t) => t.length * 7);
  const backend = new MockBackend(opts);
  const store = new AppStore(backend);
  const id = await store.openFile(`mock:${rows}`);
  return { store, backend, id };
}
