// Help and View windows: Quick help (its own window), About with Acknowledgements, and Plugins.

import { useSyncExternalStore, createElement } from "react";
import { AboutDialog } from "./AboutDialog";
import { PluginsDialog } from "./PluginsDialog";
import { helpUi } from "./state";

export { helpUi } from "./state";
export { helpServices } from "./api";

/** Mounts whichever of About and Plugins is open. */
export function HelpHost() {
  const d = useSyncExternalStore(helpUi.subscribe, helpUi.get);
  if (d === "about") return createElement(AboutDialog, { onClose: () => helpUi.close() });
  if (d === "plugins") return createElement(PluginsDialog, { onClose: () => helpUi.close() });
  return null;
}
