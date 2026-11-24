// The Filter Editor's visual tree (F-07): groups (And, Or, Not And, Not Or) holding conditions (a
// column, an operator, and the typed texts) and, for anything the visual form cannot show, the
// original node kept as is. The tree keeps what a person typed (a number column's "abc" stays in its
// box and is flagged); converting back to a `FilterNode` drops a condition that has no value yet,
// as an unfinished row filters nothing.

import type { ColumnType, FilterNode } from "../../ipc/types";
import { LINE } from "../../grid/columns";
import {
  AUTO_OPS, autoNode, col, columnId, criteriaName, lit, opNeedsValue, parseLiteral, readAuto, valueText, type AutoOp,
} from "./model";

export type EdOp = AutoOp | "anyOf" | "noneOf" | "between";

/** The editor's operators: the auto row's, then the list and range tests. */
export const ED_OPS: ReadonlyArray<{ op: EdOp; label: string; values: 0 | 1 | 2 | "list" }> = [
  ...AUTO_OPS.map((o) => ({ op: o.op as EdOp, label: o.label, values: (o.needsValue ? 1 : 0) as 0 | 1 })),
  { op: "anyOf", label: "Is Any Of", values: "list" },
  { op: "noneOf", label: "Is None Of", values: "list" },
  { op: "between", label: "Is Between", values: 2 },
];

export const edArity = (op: EdOp): 0 | 1 | 2 | "list" => ED_OPS.find((o) => o.op === op)?.values ?? 1;

export interface EdCond { kind: "cond"; column: string; op: EdOp; values: string[] }
export interface EdRaw { kind: "raw"; node: FilterNode }
export interface EdGroup { kind: "group"; join: "and" | "or"; not: boolean; items: EdNode[] }
export type EdNode = EdGroup | EdCond | EdRaw;

export const emptyGroup = (): EdGroup => ({ kind: "group", join: "and", not: false, items: [] });

/** A comma-separated list as the separate texts it holds (blanks dropped). */
export const splitList = (s: string): string[] => s.split(",").map((x) => x.trim()).filter((x) => x !== "");

function readCond(n: FilterNode): EdCond | null {
  const auto = readAuto(n);
  if (auto) return { kind: "cond", column: criteriaName(auto.column), op: auto.op, values: opNeedsValue(auto.op) ? [auto.text] : [] };
  const listOf = (x: FilterNode): { column: string; values: string[] } | null =>
    x.op === "in" && x.operand.op === "column" && x.values.every((v) => v.op === "literal")
      ? { column: x.operand.name, values: x.values.map((v) => valueText((v as { value: Parameters<typeof valueText>[0] }).value)) }
      : null;
  if (n.op === "in") {
    const l = listOf(n);
    return l ? { kind: "cond", column: l.column, op: "anyOf", values: [l.values.join(", ")] } : null;
  }
  if (n.op === "not") {
    const l = listOf(n.child);
    return l ? { kind: "cond", column: l.column, op: "noneOf", values: [l.values.join(", ")] } : null;
  }
  if (n.op === "between" && n.operand.op === "column" && n.low.op === "literal" && n.high.op === "literal") {
    return { kind: "cond", column: n.operand.name, op: "between", values: [valueText(n.low.value), valueText(n.high.value)] };
  }
  return null;
}

function fromChild(n: FilterNode): EdNode {
  if (n.op === "and" || n.op === "or") return { kind: "group", join: n.op, not: false, items: n.children.map(fromChild) };
  if (n.op === "not" && (n.child.op === "and" || n.child.op === "or")) {
    return { kind: "group", join: n.child.op, not: true, items: n.child.children.map(fromChild) };
  }
  return readCond(n) ?? { kind: "raw", node: n };
}

/** The editor's tree for a filter: the root is always a group. */
export function fromFilter(node: FilterNode | null): EdGroup {
  if (!node) return emptyGroup();
  const top = fromChild(node);
  return top.kind === "group" && !top.not ? top : { kind: "group", join: "and", not: false, items: [top] };
}

/** The node for one condition; null while it has no value to filter with. */
export function condNode(c: EdCond, typeOf: (column: string) => ColumnType): FilterNode | null {
  const id = columnId(c.column);
  const ty = typeOf(id);
  if (c.op === "anyOf" || c.op === "noneOf") {
    const vals = splitList(c.values[0] ?? "").map((t) => parseLiteral(t, id === LINE ? "uInt64" : ty)).filter((v) => v !== null);
    if (vals.length === 0) return null;
    const node: FilterNode = { op: "in", operand: col(id), values: vals.map((v) => lit(v)) };
    return c.op === "anyOf" ? node : { op: "not", child: node };
  }
  if (c.op === "between") {
    const lo = parseLiteral(c.values[0] ?? "", ty);
    const hi = parseLiteral(c.values[1] ?? "", ty);
    return lo && hi ? { op: "between", operand: col(id), low: lit(lo), high: lit(hi) } : null;
  }
  return autoNode(c.op, id, ty, c.values[0] ?? "");
}

/** The filter for a tree; null when nothing in it filters. Empty groups and unfinished rows drop out. */
export function toFilter(g: EdGroup, typeOf: (column: string) => ColumnType): FilterNode | null {
  const kids: FilterNode[] = [];
  for (const it of g.items) {
    const n = it.kind === "group" ? toFilter(it, typeOf) : it.kind === "raw" ? it.node : condNode(it, typeOf);
    if (n) kids.push(n);
  }
  if (kids.length === 0) return null;
  const body: FilterNode = kids.length === 1 ? kids[0]! : { op: g.join, children: kids };
  return g.not ? { op: "not", child: body } : body;
}

// ---- immutable edits by path ---------------------------------------------------------------------

export type Path = readonly number[];

/** The node at `path` (root for an empty path). */
export function nodeAt(root: EdGroup, path: Path): EdNode | undefined {
  let cur: EdNode = root;
  for (const i of path) {
    if (cur.kind !== "group") return undefined;
    const next: EdNode | undefined = cur.items[i];
    if (!next) return undefined;
    cur = next;
  }
  return cur;
}

/** `root` with the node at `path` replaced by `f(node)`. */
export function update(root: EdGroup, path: Path, f: (n: EdNode) => EdNode): EdGroup {
  if (path.length === 0) return f(root) as EdGroup;
  const [i, ...rest] = path as [number, ...number[]];
  return { ...root, items: root.items.map((it, k) => (k === i ? (rest.length === 0 ? f(it) : update(it as EdGroup, rest, f)) : it)) };
}

/** `root` without the node at `path` (the root itself cannot go). */
export function remove(root: EdGroup, path: Path): EdGroup {
  if (path.length === 0) return root;
  const parent = path.slice(0, -1);
  const at = path[path.length - 1]!;
  return update(root, parent, (g) => ({ ...(g as EdGroup), items: (g as EdGroup).items.filter((_, k) => k !== at) }));
}

/** `root` with `child` added at the end of the group at `path`. */
export function add(root: EdGroup, path: Path, child: EdNode): EdGroup {
  return update(root, path, (g) => ({ ...(g as EdGroup), items: [...(g as EdGroup).items, child] }));
}

/** A new empty-valued condition on `column` (it filters nothing until a value is typed). */
export const newCond = (column: string): EdCond => ({ kind: "cond", column, op: "contains", values: [""] });
