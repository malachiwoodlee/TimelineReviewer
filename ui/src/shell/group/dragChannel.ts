// A header dragged out of the grid toward the group panel. The grid reports the pointer; the panel (the
// drop target) listens, shows where the level would go, and groups the column on release.

export type HeaderDragPhase = "move" | "drop" | "cancel";
export interface HeaderDrag {
  tabId: string;
  /** The dragged column. */
  field: string;
  clientX: number;
  clientY: number;
  phase: HeaderDragPhase;
}

type Listener = (e: HeaderDrag) => void;
const listeners = new Set<Listener>();

export const headerDrag = {
  emit(e: HeaderDrag): void {
    for (const l of [...listeners]) l(e);
  },
  subscribe(fn: Listener): () => void {
    listeners.add(fn);
    return () => listeners.delete(fn);
  },
};
