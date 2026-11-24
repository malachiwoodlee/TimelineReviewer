// Which group row wears the hover outline, and which cells to repaint when that changes. Glide tracks
// hover only for cells that ask for it, so the row is remembered here and its cells repainted by hand.

/** A cell to repaint: `[column, row]`, the shape of Glide's `updateCells` damage list. */
export interface DamagedCell { cell: [number, number] }

/**
 * The cells to repaint when the outlined row goes from `before` to `row` (-1: none). A group row is
 * one band over the data columns (1 to `lastCol`; column 0 is Line), or two bands when columns are
 * pinned, so every data column of both rows is listed: Glide redraws a band from any of its cells.
 */
export function hoverDamage(before: number, row: number, lastCol: number): DamagedCell[] {
  const out: DamagedCell[] = [];
  for (const r of before === row ? [row] : [before, row]) {
    if (r < 0) continue;
    for (let c = 1; c <= lastCol; c++) out.push({ cell: [c, r] });
  }
  return out;
}

/** The outlined group row: at most one, set from the pointer, cleared when the pointer or the rows move. */
export class GroupHover {
  /** The outlined row, or -1. */
  row = -1;
  /** The last data column; the grid keeps it current on every render. */
  lastCol = 0;
  constructor(private readonly repaint: (cells: DamagedCell[]) => void) {}

  /** Outlines `row` (or nothing for -1) and repaints the row it leaves and the row it takes. */
  set(row: number): void {
    const before = this.row;
    if (row === before) return;
    this.row = row;
    const damaged = hoverDamage(before, row, this.lastCol);
    if (damaged.length > 0) this.repaint(damaged);
  }

  /** The pointer left the grid, or the rows moved under it (scroll, new data): no row is outlined. */
  clear(): void {
    this.set(-1);
  }
}
