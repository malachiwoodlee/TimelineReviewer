// Files opened from outside the webview (the open panel, Finder, the Dock, drops, the command line)
// arrive as `NativeEvent::FilesOpened { paths, sessions }` on the `native-event` channel. Outside Tauri,
// tests call `emitFilesOpened` themselves. Menu clicks use ./nativeMenu.ts.

import { NATIVE_EVENT_NAME, type NativeEvent } from "../ipc/types";
import { listenOwn } from "./ownListen";

/** An unsubscribe function that also says when the Tauri listener is registered. An emit before
 * that moment reaches no one, so the controller awaits `registered` before it calls `ui_ready`
 * (Rust queues every open until then). Resolves at once outside Tauri. */
export type Unsubscribe = (() => void) & { registered: Promise<void> };

function withRegistered(off: () => void, registered: Promise<void>): Unsubscribe {
  return Object.assign(off, { registered });
}

/** `paths` are data files; `sessions` go to session open (command line, Finder, Dock). */
type Handler = (paths: string[], sessions: string[]) => void;
const handlers = new Set<Handler>();

export function emitFilesOpened(paths: string[], sessions: string[] = []): void {
  for (const h of [...handlers]) h(paths, sessions);
}

export function subscribeFilesOpened(fn: Handler): Unsubscribe {
  handlers.add(fn);
  let unlisten: (() => void) | null = null;
  let gone = false;
  let registered: Promise<void> = Promise.resolve();
  if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
    registered = listenOwn<NativeEvent>(NATIVE_EVENT_NAME, (e) => {
      if (e.payload.event === "filesOpened") fn(e.payload.paths, e.payload.sessions);
    })
      .then((u) => { if (gone) u(); else unlisten = u; })
      .catch(() => {});
  }
  return withRegistered(() => {
    gone = true;
    handlers.delete(fn);
    unlisten?.();
  }, registered);
}

// The shell sends `app-closing` before the app quits (window close, ⌘Q): the webview saves every
// tab's layout and then calls `quit_app` (L-02).
const closing = new Set<() => void>();

export function emitAppClosing(): void {
  for (const h of [...closing]) h();
}

export function subscribeAppClosing(fn: () => void): Unsubscribe {
  closing.add(fn);
  let unlisten: (() => void) | null = null;
  let gone = false;
  let registered: Promise<void> = Promise.resolve();
  if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
    registered = listenOwn<null>("app-closing", () => fn())
      .then((u) => { if (gone) u(); else unlisten = u; })
      .catch(() => {});
  }
  return withRegistered(() => {
    gone = true;
    closing.delete(fn);
    unlisten?.();
  }, registered);
}
