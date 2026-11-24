// The filter panel's readable text (F-08): `[Path] Contains 'x' And [Tag] Equals True`. The engine
// prints the exact criteria language (the Filter Editor's text view); this is the friendlier
// form the panel shows.

import type { FilterNode, Value } from "../../ipc/types";
import { ticksText } from "./ticks";

function literal(v: Value): string {
  switch (v.t) {
    case "null": return "Null";
    case "text": return `'${v.v.replace(/'/g, "''")}'`;
    case "int64": case "uInt64": return v.v;
    case "double": return String(v.v);
    case "bool": return v.v ? "True" : "False";
    case "ticks": return `#${ticksText(BigInt(v.v))}#`;
    case "duration": return `#!${v.v}!#`;
  }
}

const COMPARE_WORDS = {
  eq: "Equals", ne: "Does not equal", lt: "Is less than", le: "Is less than or equal to",
  gt: "Is greater than", ge: "Is greater than or equal to",
} as const;
const ARITH = { add: "+", sub: "-", mul: "*", div: "/", mod: "%" } as const;

/** `n` readable; a group nested in a tighter one is parenthesized. */
export function visualText(n: FilterNode, outer = 0): string {
  const paren = (s: string, own: number) => (own < outer ? `(${s})` : s);
  const v = (x: FilterNode) => visualText(x, 3);
  switch (n.op) {
    case "literal": return literal(n.value);
    case "column": return `[${n.name}]`;
    case "and": return paren(n.children.map((c) => visualText(c, 2)).join(" And "), 2);
    case "or": return paren(n.children.map((c) => visualText(c, 1)).join(" Or "), 1);
    case "not": {
      // Negated tests read in their own words.
      const c = n.child;
      if (c.op === "in") return `${v(c.operand)} Is none of (${c.values.map(v).join(", ")})`;
      if (c.op === "like") return `${v(c.operand)} Not like ${v(c.pattern)}`;
      if (c.op === "between") return `${v(c.operand)} Is not between ${v(c.low)} and ${v(c.high)}`;
      if (c.op === "isNull") return `${v(c.operand)} Is not null`;
      if (c.op === "function") {
        const f = c.name.toLowerCase();
        if (f === "contains" && c.args.length === 2) return `${v(c.args[0]!)} Does not contain ${v(c.args[1]!)}`;
        if (f === "isnullorempty" && c.args.length === 1) return `${v(c.args[0]!)} Is not blank`;
      }
      return `Not (${visualText(c, 0)})`;
    }
    case "compare": return `${v(n.left)} ${COMPARE_WORDS[n.cmp]} ${v(n.right)}`;
    case "in": return `${v(n.operand)} Is any of (${n.values.map(v).join(", ")})`;
    case "between": return `${v(n.operand)} Is between ${v(n.low)} and ${v(n.high)}`;
    case "like": return `${v(n.operand)} Like ${v(n.pattern)}`;
    case "isNull": return `${v(n.operand)} Is null`;
    case "arithmetic": return `(${v(n.left)} ${ARITH[n.arith]} ${v(n.right)})`;
    case "function": {
      const f = n.name.toLowerCase();
      if (n.args.length === 2 && f === "contains") return `${v(n.args[0]!)} Contains ${v(n.args[1]!)}`;
      if (n.args.length === 2 && f === "startswith") return `${v(n.args[0]!)} Begins with ${v(n.args[1]!)}`;
      if (n.args.length === 2 && f === "endswith") return `${v(n.args[0]!)} Ends with ${v(n.args[1]!)}`;
      if (n.args.length >= 2 && f === "exactin") return `${v(n.args[0]!)} Is exactly any of (${n.args.slice(1).map(v).join(", ")})`;
      if (n.args.length === 1 && f === "isnullorempty") return `${v(n.args[0]!)} Is blank`;
      return `${n.name}(${n.args.map(v).join(", ")})`;
    }
    case "unsupported": return n.text;
  }
}

/** Every unsupported fragment in the tree (the panel shows them in red). */
export function unsupportedTexts(n: FilterNode | null, out: string[] = []): string[] {
  if (!n) return out;
  switch (n.op) {
    case "unsupported": out.push(n.text); break;
    case "and": case "or": n.children.forEach((c) => unsupportedTexts(c, out)); break;
    case "not": unsupportedTexts(n.child, out); break;
    case "compare": case "arithmetic": unsupportedTexts(n.left, out); unsupportedTexts(n.right, out); break;
    case "in": unsupportedTexts(n.operand, out); n.values.forEach((c) => unsupportedTexts(c, out)); break;
    case "between": unsupportedTexts(n.operand, out); unsupportedTexts(n.low, out); unsupportedTexts(n.high, out); break;
    case "like": unsupportedTexts(n.operand, out); unsupportedTexts(n.pattern, out); break;
    case "isNull": unsupportedTexts(n.operand, out); break;
    case "function": n.args.forEach((c) => unsupportedTexts(c, out)); break;
    default: break;
  }
  return out;
}
