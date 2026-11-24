// The filter model (SPEC 3.6.2, F-02, F-05, F-06): every filter UI writes `FilterNode`s, and the
// top-level And of those nodes is the view's filter. A column's own filter is the top-level
// conjunct that names only that column; the Filter Editor works on the whole tree. The functions
// here are pure: they build the nodes the auto filter row, the popup, and the Tag checkbox write,
// and read them back so each surface shows what the others set.

import { LINE, TAG } from "../../grid/columns";
import type { ColumnType, CompareOp, FilterNode, Value } from "../../ipc/types";
import { dayText, parseTicks, ticksText, TICKS_PER_DAY } from "./ticks";

// ---- column names -----------------------------------------------------------------------------

/** The name criteria use for a grid column id (the page columns are `Line` and `Tag` in criteria). */
export const criteriaName = (id: string): string => (id === LINE ? "Line" : id === TAG ? "Tag" : id);
/** The grid column id for a criteria column name. */
export const columnId = (name: string): string =>
  name.toLowerCase() === "line" ? LINE : name.toLowerCase() === "tag" ? TAG : name;
const same = (a: string, b: string): boolean => a.toLowerCase() === b.toLowerCase();

// ---- the tree ----------------------------------------------------------------------------------

/** The top-level conjuncts of a filter. */
export function conjuncts(filter: FilterNode | null): FilterNode[] {
  if (!filter) return [];
  return filter.op === "and" ? filter.children : [filter];
}

/** The And of `nodes` (null for none, the node itself for one). */
export function joinAnd(nodes: FilterNode[]): FilterNode | null {
  if (nodes.length === 0) return null;
  return nodes.length === 1 ? nodes[0]! : { op: "and", children: nodes };
}

/** The column names a node mentions, lower-cased. */
export function columnsOf(node: FilterNode, out = new Set<string>()): Set<string> {
  switch (node.op) {
    case "column": out.add(node.name.toLowerCase()); break;
    case "and": case "or": node.children.forEach((c) => columnsOf(c, out)); break;
    case "not": columnsOf(node.child, out); break;
    case "compare": case "arithmetic": columnsOf(node.left, out); columnsOf(node.right, out); break;
    case "in": columnsOf(node.operand, out); node.values.forEach((c) => columnsOf(c, out)); break;
    case "between": columnsOf(node.operand, out); columnsOf(node.low, out); columnsOf(node.high, out); break;
    case "like": columnsOf(node.operand, out); columnsOf(node.pattern, out); break;
    case "isNull": columnsOf(node.operand, out); break;
    case "function": node.args.forEach((c) => columnsOf(c, out)); break;
    case "literal": case "unsupported": break;
  }
  return out;
}

/** The conjunct that names only `column` (a grid column id), or null. */
export function columnConjunct(filter: FilterNode | null, column: string): FilterNode | null {
  const name = criteriaName(column).toLowerCase();
  return conjuncts(filter).find((c) => {
    const cols = columnsOf(c);
    return cols.size === 1 && cols.has(name);
  }) ?? null;
}

/** `filter` with `column`'s own filter replaced by `node` (or removed when null). Other conjuncts keep their place. */
export function withColumnFilter(filter: FilterNode | null, column: string, node: FilterNode | null): FilterNode | null {
  const name = criteriaName(column).toLowerCase();
  const own = (c: FilterNode) => {
    const cols = columnsOf(c);
    return cols.size === 1 && cols.has(name);
  };
  const all = conjuncts(filter);
  const at = all.findIndex(own);
  const rest = all.filter((c) => !own(c));
  if (node === null) return joinAnd(rest);
  if (at < 0) return joinAnd([...rest, node]);
  // Replace the first own conjunct in place; drop any further ones.
  const out: FilterNode[] = [];
  all.forEach((c, i) => {
    if (i === at) out.push(node);
    else if (!own(c)) out.push(c);
  });
  return joinAnd(out);
}

/** Whether a filter mentions the Tag column (the view then rebuilds on a tag change, T-08). */
export const mentionsTag = (node: FilterNode | null): boolean => !!node && columnsOf(node).has("tag");

/** True when the tree holds a node the engine cannot run (it matches nothing; the panel shows it in red). */
export function hasUnsupported(node: FilterNode | null): boolean {
  if (!node) return false;
  switch (node.op) {
    case "unsupported": return true;
    case "and": case "or": return node.children.some(hasUnsupported);
    case "not": return hasUnsupported(node.child);
    case "compare": case "arithmetic": return hasUnsupported(node.left) || hasUnsupported(node.right);
    case "in": return hasUnsupported(node.operand) || node.values.some(hasUnsupported);
    case "between": return hasUnsupported(node.operand) || hasUnsupported(node.low) || hasUnsupported(node.high);
    case "like": return hasUnsupported(node.operand) || hasUnsupported(node.pattern);
    case "isNull": return hasUnsupported(node.operand);
    case "function": return node.args.some(hasUnsupported);
    default: return false;
  }
}

// ---- literals ----------------------------------------------------------------------------------

export const text = (v: string): FilterNode => ({ op: "literal", value: { t: "text", v } });
export const lit = (value: Value): FilterNode => ({ op: "literal", value });
export const col = (name: string): FilterNode => ({ op: "column", name: criteriaName(name) });
const fn = (name: string, ...args: FilterNode[]): FilterNode => ({ op: "function", name, args });
const blankOf = (column: string): FilterNode => fn("IsNullOrEmpty", column === LINE ? fn("ToStr", col(column)) : col(column));
/** A filter that matches no row. */
export const NO_ROWS: FilterNode = lit({ t: "bool", v: false });
/** A filter on `column` that matches no row: blank or not blank, negated. It names the column, so it is
 * that column's own filter (a bare `False` names none, and a later edit of the column would leave it
 * standing beside the new one), and it is not an And, which a lone filter would split into conjuncts. */
export const noRowsFor = (column: string): FilterNode => ({
  op: "not",
  child: { op: "or", children: [blankOf(column), { op: "not", child: blankOf(column) }] },
});
const isNoRows = (n: FilterNode, column: string): boolean => JSON.stringify(n) === JSON.stringify(noRowsFor(column));

/** The text a literal shows in a filter cell. */
export function valueText(v: Value): string {
  switch (v.t) {
    case "null": return "";
    case "text": case "int64": case "uInt64": case "duration": return v.v;
    case "double": return String(v.v);
    case "bool": return v.v ? "True" : "False";
    case "ticks": return ticksText(BigInt(v.v));
  }
}

/** A stable identity for a value, so two spellings of one value are one checkbox. */
export const valueKey = (v: Value): string => `${v.t}:${v.t === "null" ? "" : String(v.v)}`;

/** What `text` means as a literal of `ty`; null when it does not parse as one. */
export function parseLiteral(s: string, ty: ColumnType): Value | null {
  const t = s.trim();
  switch (ty) {
    case "text": return { t: "text", v: s };
    case "int64": return /^[+-]?\d+$/.test(t) ? { t: "int64", v: String(BigInt(t)) } : null;
    case "uInt64": return /^\+?\d+$/.test(t) ? { t: "uInt64", v: String(BigInt(t)) } : null;
    case "double": {
      if (t === "" || !Number.isFinite(Number(t))) return null;
      return { t: "double", v: Number(t) };
    }
    case "bool": {
      const l = t.toLowerCase();
      return l === "true" ? { t: "bool", v: true } : l === "false" ? { t: "bool", v: false } : null;
    }
    case "ticks": {
      const ticks = parseTicks(t);
      return ticks === null ? null : { t: "ticks", v: String(ticks) };
    }
    case "duration": return null;
  }
}

// ---- the auto filter row's operators (F-02) -----------------------------------------------------

export type AutoOp =
  | "contains" | "equals" | "notEquals" | "beginsWith" | "endsWith" | "like" | "notLike" | "doesNotContain"
  | "less" | "lessOrEqual" | "greater" | "greaterOrEqual" | "isBlank" | "isNotBlank";

/** The operator menu, in F-02's order and wording. */
export const AUTO_OPS: ReadonlyArray<{ op: AutoOp; label: string; symbol: string; needsValue: boolean }> = [
  { op: "contains", label: "Contains", symbol: "ab", needsValue: true },
  { op: "equals", label: "Equals", symbol: "=", needsValue: true },
  { op: "notEquals", label: "Does Not Equal", symbol: "≠", needsValue: true },
  { op: "beginsWith", label: "Begins With", symbol: "a…", needsValue: true },
  { op: "endsWith", label: "Ends With", symbol: "…a", needsValue: true },
  { op: "like", label: "Like", symbol: "%", needsValue: true },
  { op: "notLike", label: "Not Like", symbol: "!%", needsValue: true },
  { op: "doesNotContain", label: "Does Not Contain", symbol: "∌", needsValue: true },
  { op: "less", label: "Less", symbol: "<", needsValue: true },
  { op: "lessOrEqual", label: "Less or Equal", symbol: "≤", needsValue: true },
  { op: "greater", label: "Greater", symbol: ">", needsValue: true },
  { op: "greaterOrEqual", label: "Greater or Equal", symbol: "≥", needsValue: true },
  { op: "isBlank", label: "Is Blank", symbol: "∅", needsValue: false },
  { op: "isNotBlank", label: "Is Not Blank", symbol: "∃", needsValue: false },
];

export const opNeedsValue = (op: AutoOp): boolean => AUTO_OPS.find((o) => o.op === op)?.needsValue ?? true;

const COMPARE: Partial<Record<AutoOp, CompareOp>> = {
  equals: "eq", notEquals: "ne", less: "lt", lessOrEqual: "le", greater: "gt", greaterOrEqual: "ge",
};

/** The column as text operators see it: Line is not a schema column, so its text goes through ToStr. */
const textOperand = (column: string): FilterNode => (column === LINE ? fn("ToStr", col(column)) : col(column));

/** The node for `op` on `column` with the typed `value` text. Text operators compare the cell's text;
 * comparisons compare typed values, and a value that does not parse as the column's type matches no rows
 * (a number column asked to equal "abc"). Null when the operator needs a value and none was typed. */
export function autoNode(op: AutoOp, column: string, ty: ColumnType, valueText_: string): FilterNode | null {
  const blank = fn("IsNullOrEmpty", textOperand(column));
  if (op === "isBlank") return blank;
  if (op === "isNotBlank") return { op: "not", child: blank };
  if (valueText_ === "") return null;
  const operand = textOperand(column);
  switch (op) {
    case "contains": return fn("Contains", operand, text(valueText_));
    case "doesNotContain": return { op: "not", child: fn("Contains", operand, text(valueText_)) };
    case "beginsWith": return fn("StartsWith", operand, text(valueText_));
    case "endsWith": return fn("EndsWith", operand, text(valueText_));
    case "like": return { op: "like", operand, pattern: text(valueText_) };
    case "notLike": return { op: "not", child: { op: "like", operand, pattern: text(valueText_) } };
    default: {
      const cmp = COMPARE[op]!;
      const typed = parseLiteral(valueText_, column === LINE ? "uInt64" : ty);
      // `<>` on an unparsable value would match every row; the matching-nothing answer is the
      // grid's for a bad number in any comparison, so Does Not Equal keeps it too.
      if (!typed) return noRowsFor(column);
      return { op: "compare", cmp, left: col(column), right: lit(typed) };
    }
  }
}

const isCol = (n: FilterNode, column?: string): n is Extract<FilterNode, { op: "column" }> =>
  n.op === "column" && (column === undefined || same(n.name, criteriaName(column)));
/** `[Column]` or, for Line, `ToStr([Line])`. */
const operandColumn = (n: FilterNode): string | null => {
  if (n.op === "column") return columnId(n.name);
  if (n.op === "function" && n.name.toLowerCase() === "tostr" && n.args.length === 1 && isCol(n.args[0]!)) return columnId((n.args[0] as { name: string }).name);
  return null;
};

export interface AutoCell { column: string; op: AutoOp; text: string }

/** Reads a node back as an auto filter row cell, or null when it is not one of the row's shapes. */
export function readAuto(node: FilterNode): AutoCell | null {
  const strLit = (n: FilterNode): string | null => (n.op === "literal" && n.value.t === "text" ? n.value.v : null);
  if (node.op === "function") {
    const name = node.name.toLowerCase();
    if (name === "isnullorempty" && node.args.length === 1) {
      const c = operandColumn(node.args[0]!);
      return c ? { column: c, op: "isBlank", text: "" } : null;
    }
    const op = name === "contains" ? "contains" : name === "startswith" ? "beginsWith" : name === "endswith" ? "endsWith" : null;
    if (op && node.args.length === 2) {
      const c = operandColumn(node.args[0]!);
      const s = strLit(node.args[1]!);
      return c && s !== null ? { column: c, op, text: s } : null;
    }
    return null;
  }
  if (node.op === "like") {
    const c = operandColumn(node.operand);
    const s = strLit(node.pattern);
    return c && s !== null ? { column: c, op: "like", text: s } : null;
  }
  if (node.op === "compare" && node.left.op === "column" && node.right.op === "literal") {
    const op = (Object.keys(COMPARE) as AutoOp[]).find((k) => COMPARE[k] === node.cmp);
    return op ? { column: columnId(node.left.name), op, text: valueText(node.right.value) } : null;
  }
  if (node.op === "not") {
    const inner = readAuto(node.child);
    if (!inner) return null;
    if (inner.op === "contains") return { ...inner, op: "doesNotContain" };
    if (inner.op === "like") return { ...inner, op: "notLike" };
    if (inner.op === "isBlank") return { ...inner, op: "isNotBlank" };
  }
  return null;
}

// ---- the Tag column (F-05, T-05) ----------------------------------------------------------------

/** The Tag filter's three states: no filter, tagged rows, untagged rows. */
export type TagFilter = "any" | "tagged" | "untagged";

export const tagNode = (state: TagFilter): FilterNode | null =>
  state === "any" ? null : { op: "compare", cmp: "eq", left: col(TAG), right: lit({ t: "bool", v: state === "tagged" }) };

/** The Tag filter a filter holds. A conjunct on Tag in another shape reads as "any" for the checkbox. */
export function readTag(filter: FilterNode | null): TagFilter {
  const c = columnConjunct(filter, TAG);
  if (c && c.op === "compare" && c.cmp === "eq" && c.left.op === "column" && c.right.op === "literal" && c.right.value.t === "bool") {
    return c.right.value.v ? "tagged" : "untagged";
  }
  return "any";
}

/** The next state when the checkbox is clicked: any, tagged, untagged, any. */
export const nextTagFilter = (s: TagFilter): TagFilter => (s === "any" ? "tagged" : s === "tagged" ? "untagged" : "any");

// ---- the popup's value selection (F-06) ---------------------------------------------------------

/** What the Values tab shows as checked. In `include` mode only the listed values (and blanks, when
 * `blanks`) pass; in `exclude` mode everything passes except them. Empty `exclude` is no filter. */
export interface ValueSelection { mode: "include" | "exclude"; keys: string[]; blanks: boolean }
export const ALL_VALUES: ValueSelection = { mode: "exclude", keys: [], blanks: false };

const blankNode = (column: string): FilterNode => fn("IsNullOrEmpty", textOperand(column));

/** One value as a predicate on the column; a timestamp column's day value is that day's range. */
function valuePred(column: string, ty: ColumnType, v: Value): FilterNode {
  if (ty === "ticks" && v.t === "ticks") {
    // The day's first tick through its last: an inclusive range, so the filter is one node, not an And.
    const lo = BigInt(v.v);
    return { op: "between", operand: col(column), low: lit(v), high: lit({ t: "ticks", v: String(lo + TICKS_PER_DAY - 1n) }) };
  }
  return { op: "compare", cmp: "eq", left: col(column), right: lit(v) };
}

/** The filter for a value selection; `values` are the typed values the popup listed, by key. */
export function selectionNode(column: string, ty: ColumnType, sel: ValueSelection, values: ReadonlyMap<string, Value>): FilterNode | null {
  const picked = sel.keys.map((k) => values.get(k)).filter((v): v is Value => !!v);
  const parts: FilterNode[] = [];
  if (ty === "ticks") parts.push(...picked.map((v) => valuePred(column, ty, v)));
  else if (ty === "text" && picked.length > 0) {
    // The checkboxes mean exact values: `=` and `In` ignore case, so two spellings would move together.
    parts.push({ op: "function", name: "ExactIn", args: [col(column), ...picked.map(lit)] });
  } else if (picked.length === 1) parts.push(valuePred(column, ty, picked[0]!));
  else if (picked.length > 1) parts.push({ op: "in", operand: col(column), values: picked.map(lit) });
  if (sel.blanks) parts.push(blankNode(column));
  const any = parts.length === 0 ? null : parts.length === 1 ? parts[0]! : ({ op: "or", children: parts } satisfies FilterNode);
  if (sel.mode === "include") return any ?? noRowsFor(column);
  return any ? { op: "not", child: any } : null;
}

/** Reads a column's filter back as a value selection; null when it is not one of the popup's shapes. */
export function readSelection(node: FilterNode | null, column: string): ValueSelection | null {
  if (!node) return ALL_VALUES;
  if (isNoRows(node, column)) return { mode: "include", keys: [], blanks: false };
  const parts = (n: FilterNode): { keys: string[]; blanks: boolean } | null => {
    const keys: string[] = [];
    let blanks = false;
    const one = (p: FilterNode): boolean => {
      if (p.op === "function" && p.name.toLowerCase() === "exactin" && p.args.length >= 2 && isCol(p.args[0]!, column) && p.args.slice(1).every((v) => v.op === "literal")) {
        keys.push(...p.args.slice(1).map((v) => valueKey((v as { value: Value }).value)));
        return true;
      }
      if (p.op === "in" && isCol(p.operand, column) && p.values.every((v) => v.op === "literal")) {
        keys.push(...p.values.map((v) => valueKey((v as { value: Value }).value)));
        return true;
      }
      if (p.op === "function" && p.name.toLowerCase() === "isnullorempty" && p.args.length === 1 && operandColumn(p.args[0]!) === column) {
        blanks = true;
        return true;
      }
      if (p.op === "compare" && p.cmp === "eq" && isCol(p.left, column) && p.right.op === "literal") {
        keys.push(valueKey(p.right.value));
        return true;
      }
      // A day: [col] Between (its first tick, its last).
      if (p.op === "between" && isCol(p.operand, column) && p.low.op === "literal" && p.high.op === "literal") {
        keys.push(valueKey(p.low.value));
        return true;
      }
      return false;
    };
    const items = n.op === "or" ? n.children : [n];
    return items.every(one) ? { keys, blanks } : null;
  };
  if (node.op === "not") {
    const p = parts(node.child);
    return p ? { mode: "exclude", keys: p.keys, blanks: p.blanks } : null;
  }
  const p = parts(node);
  return p ? { mode: "include", keys: p.keys, blanks: p.blanks } : null;
}

/** The date tree of a timestamp column's days: year, then month, then day (F-06). */
export interface DayItem { key: string; ticks: bigint; day: string }
export interface MonthNode { month: number; days: DayItem[] }
export interface YearNode { year: number; months: MonthNode[] }
export function dateTree(days: Array<{ key: string; ticks: bigint }>): YearNode[] {
  const years: YearNode[] = [];
  for (const d of days) {
    const [y, m] = dayText(d.ticks).split("-").map(Number) as [number, number];
    let yn = years.find((x) => x.year === y);
    if (!yn) years.push((yn = { year: y, months: [] }));
    let mn = yn.months.find((x) => x.month === m);
    if (!mn) yn.months.push((mn = { month: m, days: [] }));
    mn.days.push({ ...d, day: dayText(d.ticks) });
  }
  return years;
}

/** Every literal value a node holds, so the popup can keep selections for values its list does not show. */
export function collectLiterals(node: FilterNode | null, out: Value[] = []): Value[] {
  if (!node) return out;
  switch (node.op) {
    case "literal": out.push(node.value); break;
    case "and": case "or": node.children.forEach((c) => collectLiterals(c, out)); break;
    case "not": collectLiterals(node.child, out); break;
    case "compare": case "arithmetic": collectLiterals(node.left, out); collectLiterals(node.right, out); break;
    case "in": collectLiterals(node.operand, out); node.values.forEach((c) => collectLiterals(c, out)); break;
    case "between": collectLiterals(node.operand, out); collectLiterals(node.low, out); collectLiterals(node.high, out); break;
    case "like": collectLiterals(node.operand, out); collectLiterals(node.pattern, out); break;
    case "isNull": collectLiterals(node.operand, out); break;
    case "function": node.args.forEach((c) => collectLiterals(c, out)); break;
    default: break;
  }
  return out;
}
