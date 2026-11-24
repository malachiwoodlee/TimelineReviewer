// Per-window view toggles that two menus share: the Group By box and the Auto Filter row. Both
// default to shown (the layout's ShowGroupPanel and ShowAutoFilterRow); the auto filter row itself
// arrives in M11, the group box content in M13.

type Listener = () => void;
const listeners = new Set<Listener>();
let snap = { groupBox: true, autoFilterRow: true };

export const viewOptions = {
  get: () => snap,
  subscribe(fn: Listener): () => void {
    listeners.add(fn);
    return () => listeners.delete(fn);
  },
  toggleGroupBox: () => set({ groupBox: !snap.groupBox }),
  toggleAutoFilterRow: () => set({ autoFilterRow: !snap.autoFilterRow }),
  reset: () => set({ groupBox: true, autoFilterRow: true }),
};

function set(p: Partial<typeof snap>): void {
  snap = { ...snap, ...p };
  for (const l of [...listeners]) l();
}
