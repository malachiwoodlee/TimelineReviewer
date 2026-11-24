// Which Help or View dialog is open in the main window (About with its acknowledgements, or Plugins).

export type HelpDialog = "about" | "plugins";

type Listener = () => void;
const listeners = new Set<Listener>();
let current: HelpDialog | null = null;

export const helpUi = {
  get: (): HelpDialog | null => current,
  subscribe(fn: Listener): () => void {
    listeners.add(fn);
    return () => listeners.delete(fn);
  },
  open(d: HelpDialog): void {
    current = d;
    for (const l of [...listeners]) l();
  },
  close(): void {
    current = null;
    for (const l of [...listeners]) l();
  },
};
