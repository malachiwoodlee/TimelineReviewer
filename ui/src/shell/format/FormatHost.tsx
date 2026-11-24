// Mounts whichever conditional-formatting dialog or window is open. The Global format rules window
// stays up (covered) while a dialog it opened is on top of it.

import { Fragment, useSyncExternalStore } from "react";
import type { AppStore } from "../store";
import { HighlightRuleDialog, UniqueDuplicateDialog } from "./HighlightRuleDialog";
import { ManageRulesSheet } from "./ManageRulesSheet";
import { GLOBAL_TAB, formatUi, type FormatDialog } from "./state";
import { targetFor } from "./target";
import { GlobalRulesWindow, LegendWindow } from "./windows";

export function FormatHost({ store }: { store: AppStore }) {
  const top = useSyncExternalStore(formatUi.subscribe, formatUi.get);
  const under = useSyncExternalStore(formatUi.subscribe, formatUi.under);
  const close = () => formatUi.close();
  const tabs = () => store.getSnapshot().tabs.map((t) => store.tab(t.id));
  const render = (d: FormatDialog, covered: boolean) => {
    if (d.kind === "legend") return <LegendWindow onClose={close} />;
    if (d.kind === "global") {
      const a = store.activeTab;
      return <GlobalRulesWindow tabs={tabs()} active={a ? store.tab(a.id) : null} covered={covered} onClose={close} />;
    }
    if (d.tabId !== GLOBAL_TAB && !store.getSnapshot().tabs.some((t) => t.id === d.tabId)) return null;
    const target = targetFor(d.tabId, () => store.tab(d.tabId));
    if (d.kind === "highlight") return <HighlightRuleDialog target={target} variant={d.variant} column={d.column} seed={d.seed} onClose={close} />;
    if (d.kind === "uniqueDuplicate") return <UniqueDuplicateDialog target={target} column={d.column} which={d.which} onClose={close} />;
    return <ManageRulesSheet target={target} onClose={close} />;
  };
  // Keyed by kind, so the Global format rules window keeps its draft when it moves between the
  // covered and the top slot.
  const shown = [under && { d: under, covered: true }, top && { d: top, covered: false }].filter(Boolean) as { d: FormatDialog; covered: boolean }[];
  return <>{shown.map(({ d, covered }) => <Fragment key={d.kind}>{render(d, covered)}</Fragment>)}</>;
}
