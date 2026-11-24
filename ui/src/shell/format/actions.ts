// Format-rule actions: fetch a tab's style table and add a rule. The controller wires
// `formatServices.native` once; the dialogs and windows call these through a `RuleTarget`.

import type { Native } from "../../backend/tauri";
import { setStyleTable } from "../../grid/formatStyles";
import type { FormatRule } from "../../ipc/types";
import { insertOwn } from "./criteria";
import type { RuleTarget } from "./target";

export const formatServices: { native: Pick<Native, "styleTable" | "formatRules" | "setFormatRules" | "globalFormatRules" | "saveGlobalFormatRules"> | null } = {
  native: null,
};

/** Fetches the file's style table (for callers that hold no page; cells read the table their page carries). */
export async function loadStyles(fileId: number): Promise<void> {
  const n = formatServices.native;
  if (!n) throw new Error("format rules are not available");
  setStyleTable(fileId, await n.styleTable(fileId));
}

/** Adds one rule behind the target's own rules. */
export async function addRule(target: RuleTarget, rule: FormatRule): Promise<void> {
  await target.save(insertOwn(await target.rules(), rule));
}
