// Criteria text for the rules the Highlight Cell Rules dialogs author. Each rule is an expression
// rule (the one kind layouts carry), so the engine runs a single evaluator and a saved layout stays
// readable by the original.

import type { ColumnType, FormatRule } from "../../ipc/types";
import type { HighlightVariant } from "./state";

/** `[Column]`, with `]` doubled inside the name. */
export const columnRef = (column: string): string => `[${column.replace(/]/g, "]]")}]`;

const quote = (s: string): string => `'${s.replace(/'/g, "''")}'`;

/** A typed literal for what the user typed: numbers stay numbers, dates become `#...#`, the rest is text. */
export function literal(text: string, ty: ColumnType): string {
  const t = text.trim();
  switch (ty) {
    case "int64":
    case "uInt64":
    case "double":
      return /^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/.test(t) ? t : quote(text);
    case "bool":
      return /^true$/i.test(t) ? "True" : /^false$/i.test(t) ? "False" : quote(text);
    case "ticks":
      return `#${t}#`;
    default:
      return quote(text);
  }
}

/** The expression a Highlight Cell Rules variant makes. `second` is the upper bound of Between. */
export function highlightExpression(
  variant: HighlightVariant, column: string, ty: ColumnType, first: string, second = "",
): string {
  const c = columnRef(column);
  switch (variant) {
    case "greaterThan": return `${c} > ${literal(first, ty)}`;
    case "lessThan": return `${c} < ${literal(first, ty)}`;
    case "equalTo": return `${c} = ${literal(first, ty)}`;
    case "between": return `${c} Between(${literal(first, ty)}, ${literal(second, ty)})`;
    case "contains": return `Contains(${c}, ${quote(first)})`;
    case "custom": return first;
  }
}

/** Dialog titles and prompt labels, as the original words them. */
export const VARIANT_TEXT: Record<HighlightVariant, { title: string; label: string }> = {
  greaterThan: { title: "Greater Than", label: "Format cells that are GREATER THAN:" },
  lessThan: { title: "Less Than", label: "Format cells that are LESS THAN:" },
  between: { title: "Between", label: "Format cells that are BETWEEN:" },
  equalTo: { title: "Equal To", label: "Format cells that are EQUAL TO:" },
  contains: { title: "Text that Contains", label: "Format cells that contain the text:" },
  custom: { title: "Custom Condition", label: "Format cells where this condition is true:" },
};

/** The next free `FormatN` name among `rules`. */
export function nextRuleName(rules: readonly FormatRule[]): string {
  const used = new Set(rules.map((r) => r.name));
  for (let i = 0; ; i++) if (!used.has(`Format${i}`)) return `Format${i}`;
}

/** Where a new rule goes: after the tab's own rules, ahead of the global copies the rule copy appended. */
export function insertOwn(rules: readonly FormatRule[], rule: FormatRule): FormatRule[] {
  const at = rules.findIndex((r) => r.globalCopy);
  const out = [...rules];
  out.splice(at < 0 ? out.length : at, 0, rule);
  return out;
}
