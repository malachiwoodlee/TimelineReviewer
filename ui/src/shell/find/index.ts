// M12 search: importing this module registers the match highlight decorator, the find reducers, and
// the Search options sections. The shell imports it once.

import { registerHighlightDecorator } from "./highlight";
import { registerFindOptionSections } from "./SearchOptions";
import "./searchModel";

export { searchModel } from "./searchModel";

registerHighlightDecorator();
registerFindOptionSections();

export { FindPanel, stepMatch } from "./FindPanel";
export { FindWindow, type FindApi } from "./FindWindow";
export { ackOpenResult, openFindResult, subscribeFindOpenResult } from "./openResult";
export { SearchHelpButton } from "./SearchHelp";

/** The webview that shows the Find across files window loads this bundle with `?window=find`; the
 * window's label is the fallback when the query is lost. */
export function isFindWindow(): boolean {
  if (typeof window === "undefined") return false;
  if (new URLSearchParams(window.location.search).get("window") === "find") return true;
  const meta = (window as { __TAURI_INTERNALS__?: { metadata?: { currentWindow?: { label?: string } } } }).__TAURI_INTERNALS__?.metadata;
  return meta?.currentWindow?.label === "find";
}
