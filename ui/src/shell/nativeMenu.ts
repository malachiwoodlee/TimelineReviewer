// Native menu clicks reach the webview as `NativeEvent::Menu { id }` on the `native-event` channel
// (src-tauri/src/menu.rs). Outside Tauri (vitest, the browser dev server) there is no channel, so
// tests call `emitNativeMenu` themselves.

import { NATIVE_EVENT_NAME, type NativeEvent } from "../ipc/types";
import type { Unsubscribe } from "./nativeEvents";
import { listenOwn } from "./ownListen";

type Handler = (id: string) => void;
const handlers = new Set<Handler>();

/** Dispatches a menu id to every subscriber. The Tauri listener and tests both come through here. */
export function emitNativeMenu(id: string): void {
  for (const h of [...handlers]) h(id);
}

/** Subscribes to menu clicks; connects to the Tauri event channel when the app runs inside Tauri. */
export function subscribeNativeMenu(fn: Handler): Unsubscribe {
  handlers.add(fn);
  let unlisten: (() => void) | null = null;
  let gone = false;
  let registered: Promise<void> = Promise.resolve();
  if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
    registered = listenOwn<NativeEvent>(NATIVE_EVENT_NAME, (e) => {
      if (e.payload.event === "menu") fn(e.payload.id);
    })
      .then((u) => { if (gone) u(); else unlisten = u; })
      .catch(() => {});
  }
  return Object.assign(() => {
    gone = true;
    handlers.delete(fn);
    unlisten?.();
  }, { registered });
}
