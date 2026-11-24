// A double click on a Find result (S-07) reaches the main window as a `find-open-result` event: that
// file's tab becomes active, its column filters clear, and the term goes into its find panel under the
// panel's current options.

import type { AppStore } from "../store";
import type { Unsubscribe } from "../nativeEvents";
import { listenOwn } from "../ownListen";
import { resetFilterUi } from "../filter/actions";
import { applySearch } from "./searchModel";

export const FIND_OPEN_RESULT_EVENT = "find-open-result";

export interface FindOpenResult { fileId: number; term: string }

/** Opens the tab of `fileId` on `term`. A file that is no longer open does nothing. */
export async function openFindResult(store: AppStore, r: FindOpenResult): Promise<boolean> {
  const t = store.getSnapshot().tabs.find((x) => x.fileId === r.fileId);
  if (!t) return false;
  store.activate(t.id);
  resetFilterUi(t.id); // the column filters clear, the panel's switched-off one included
  await applySearch(store.tab(t.id), r.term, "find.openResult");
  return true;
}

export const FIND_OPEN_RESULT_DONE_EVENT = "find-open-result-done";

/** Tells Rust the term is applied, so the Find window's wait overlay can close. Outside Tauri there
 * is no Find window to tell. */
export async function ackOpenResult(): Promise<void> {
  if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) return;
  try {
    const { emit } = await import("@tauri-apps/api/event");
    await emit(FIND_OPEN_RESULT_DONE_EVENT);
  } catch { /* the Find window stops waiting after its own timeout */ }
}

/** Listens for the event on the Tauri channel; outside Tauri (tests, the browser) there is none. */
export function subscribeFindOpenResult(fn: (r: FindOpenResult) => void): Unsubscribe {
  let unlisten: (() => void) | null = null;
  let gone = false;
  let registered: Promise<void> = Promise.resolve();
  if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
    registered = listenOwn<FindOpenResult>(FIND_OPEN_RESULT_EVENT, (e) => fn(e.payload))
      .then((u) => { if (gone) u(); else unlisten = u; })
      .catch(() => {});
  }
  return Object.assign(() => {
    gone = true;
    unlisten?.();
  }, { registered });
}
