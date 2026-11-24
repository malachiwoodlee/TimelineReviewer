// Text selection during drags. WKWebView on macOS paints a blue selection across chip labels and header
// text unless the prefixed property is set, and a drag that starts on non-text chrome can still begin one.

/** The CSS declarations that stop selection; both spellings, since WKWebView honors the prefixed one. */
export const NO_SELECT_CSS = "-webkit-user-select:none;user-select:none";

/** The same pair as a React style object. */
export const NO_SELECT_STYLE = { WebkitUserSelect: "none", userSelect: "none" } as const;

/** Drops any selection a drag may have started. */
export function clearSelection(): void {
  try {
    window.getSelection?.()?.removeAllRanges();
  } catch {
    // No selection API in this host: nothing to clear.
  }
}
