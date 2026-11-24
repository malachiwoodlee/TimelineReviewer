// The Quick Help window (Help ▸ Quick help): its own window, like TLE's form, showing the text as
// plain read-only text. ⌘C copies the selected text through the menu (the page does not see the
// key); ⌘W closes the window from Rust.

import { useEffect } from "react";
import { AUX_STYLE, selectedText, type AuxHost } from "../../details/auxHost";
import { quickHelpText, QUICK_HELP_TITLE } from "./quickHelp";

export function QuickHelpWindow({ host }: { host: Pick<AuxHost, "onCopy" | "writeClipboard"> }) {
  useEffect(() => {
    document.title = QUICK_HELP_TITLE;
  }, []);
  // Copy arrives as a menu event sent to the focused window only, so this runs for this window's own ⌘C.
  useEffect(
    () => host.onCopy(() => { const t = selectedText(); if (t) void host.writeClipboard(t); }),
    [host],
  );
  return (
    <main data-testid="quick-help" style={{ height: "100%", overflowY: "auto", boxSizing: "border-box", padding: 12, userSelect: "text", cursor: "text" }}>
      <style>{AUX_STYLE}</style>
      <pre data-testid="quick-help-text" style={{ margin: 0, whiteSpace: "pre-wrap", font: "inherit" }}>{quickHelpText()}</pre>
    </main>
  );
}
