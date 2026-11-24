// Every window listens for menu and native events through its OWN webview-window handle. A listener
// made with the global `listen()` has target "any" and receives events sent to other windows with
// `emit_to(label, ...)`; a webview-window listener receives only events sent to its label and broadcasts.

/** Listens on the current window only. Resolves to the unlisten function. */
export async function listenOwn<T>(event: string, handler: (e: { payload: T }) => void): Promise<() => void> {
  const { getCurrentWebviewWindow } = await import("@tauri-apps/api/webviewWindow");
  return getCurrentWebviewWindow().listen<T>(event, handler);
}
