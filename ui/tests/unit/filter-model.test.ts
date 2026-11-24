// M11 and M14 pure pieces: the nodes the auto filter row, the popup, and the Tag checkbox write and read
// back (F-02, F-05, F-06), the readable panel text (F-08), the Filter Editor's tree (F-07), and the date
// helpers. The engine's own compile of these nodes is covered in crates/engine/tests/filters.rs.
import { describe, expect, it } from "vitest";
import { LINE, TAG } from "../../src/grid/columns";
import type { ColumnType, FilterNode, Value } from "../../src/ipc/types";
import {
  add, condNode, fromFilter, newCond, remove, splitList, toFilter, update, type EdGroup,
} from "../../src/shell/filter/editorModel";
import {
  ALL_VALUES, AUTO_OPS, autoNode, columnConjunct, columnsOf, conjuncts, dateTree, hasUnsupported, joinAnd, lit,
  mentionsTag, nextTagFilter, noRowsFor, opNeedsValue, parseLiteral, readAuto, readSelection, readTag, selectionNode, tagNode,
  valueKey, valueText, withColumnFilter, type AutoOp,
} from "../../src/shell/filter/model";
import { civilFromDays, dayText, daysFromCivil, parseTicks, ticksText } from "../../src/shell/filter/ticks";
import { visualText } from "../../src/shell/filter/visual";
import { tokenize } from "../../src/shell/filter/FilterEditor";

const text = (v: string): FilterNode => ({ op: "literal", value: { t: "text", v } });
const col = (name: string): FilterNode => ({ op: "column", name });
const contains = (c: string, v: string): FilterNode => ({ op: "function", name: "Contains", args: [col(c), text(v)] });

describe("F-02: the auto filter row's operators", () => {
  it("lists the operators in the spec's order and wording", () => {
    expect(AUTO_OPS.map((o) => o.label)).toEqual([
      "Contains", "Equals", "Does Not Equal", "Begins With", "Ends With", "Like", "Not Like", "Does Not Contain",
      "Less", "Less or Equal", "Greater", "Greater or Equal", "Is Blank", "Is Not Blank",
    ]);
    expect(AUTO_OPS.filter((o) => !o.needsValue).map((o) => o.op)).toEqual(["isBlank", "isNotBlank"]);
  });

  it("Contains is a Contains function, begins and ends are StartsWith and EndsWith", () => {
    expect(autoNode("contains", "Path", "text", "ab")).toEqual(contains("Path", "ab"));
    expect(autoNode("beginsWith", "Path", "text", "a")).toEqual({ op: "function", name: "StartsWith", args: [col("Path"), text("a")] });
    expect(autoNode("endsWith", "Path", "text", "z")).toEqual({ op: "function", name: "EndsWith", args: [col("Path"), text("z")] });
    expect(autoNode("like", "Path", "text", "a%")).toEqual({ op: "like", operand: col("Path"), pattern: text("a%") });
    expect(autoNode("doesNotContain", "Path", "text", "x")).toEqual({ op: "not", child: contains("Path", "x") });
  });

  it("an operator that needs a value and gets none writes no filter", () => {
    for (const o of AUTO_OPS.filter((x) => x.needsValue)) expect(autoNode(o.op, "Path", "text", "")).toBeNull();
    expect(autoNode("isBlank", "Path", "text", "")).not.toBeNull();
    expect(opNeedsValue("isNotBlank")).toBe(false);
  });

  it("comparisons are typed, and a value that does not parse as the column's type matches no rows", () => {
    expect(autoNode("greater", "Size", "int64", "10")).toEqual({
      op: "compare", cmp: "gt", left: col("Size"), right: lit({ t: "int64", v: "10" }),
    });
    expect(autoNode("less", "When", "ticks", "2024-01-02 03:04:05")).toMatchObject({
      right: { value: { t: "ticks" } },
    });
    expect(autoNode("equals", "Size", "int64", "abc")).toEqual(noRowsFor("Size"));
    expect(autoNode("lessOrEqual", "When", "ticks", "yesterday")).toEqual(noRowsFor("When"));
    // It names its column, so it is that column's own filter and the next edit replaces it.
    const stuck = withColumnFilter(null, "Size", noRowsFor("Size"));
    expect(columnConjunct(stuck, "Size")).toEqual(noRowsFor("Size"));
    expect(withColumnFilter(stuck, "Size", null)).toBeNull();
  });

  it("the Line column compares its text through ToStr, and its comparisons as numbers", () => {
    expect(autoNode("contains", LINE, "uInt64", "12")).toEqual({
      op: "function", name: "Contains", args: [{ op: "function", name: "ToStr", args: [col("Line")] }, text("12")],
    });
    expect(autoNode("equals", LINE, "uInt64", "12")).toEqual({
      op: "compare", cmp: "eq", left: col("Line"), right: lit({ t: "uInt64", v: "12" }),
    });
  });

  it("every operator reads back as the cell it came from", () => {
    for (const o of AUTO_OPS) {
      const ty: ColumnType = ["less", "lessOrEqual", "greater", "greaterOrEqual"].includes(o.op) ? "int64" : "text";
      const value = ty === "int64" ? "7" : "abc";
      const node = autoNode(o.op, "C", ty, o.needsValue ? value : "");
      expect(node, o.op).not.toBeNull();
      expect(readAuto(node!), o.op).toEqual({ column: "C", op: o.op, text: o.needsValue ? value : "" });
    }
    expect(readAuto(autoNode("contains", LINE, "uInt64", "9")!)).toEqual({ column: LINE, op: "contains", text: "9" });
    expect(readAuto(noRowsFor("Size"))).toBeNull();
    expect(readAuto({ op: "and", children: [] })).toBeNull();
  });

  it("a typed Equals reads back as its text, timestamps in the display form", () => {
    const n = autoNode("equals", "When", "ticks", "2024-01-02 03:04:05")!;
    expect(readAuto(n)).toEqual({ column: "When", op: "equals", text: "2024-01-02 03:04:05" });
  });
});

describe("a column's own filter is the top-level conjunct that names only it", () => {
  const a = contains("A", "x");
  const b = contains("B", "y");
  const both: FilterNode = { op: "or", children: [contains("A", "1"), contains("B", "2")] };

  it("joins, splits, and replaces conjuncts in place", () => {
    expect(joinAnd([])).toBeNull();
    expect(joinAnd([a])).toBe(a);
    const f = joinAnd([a, b])!;
    expect(conjuncts(f)).toEqual([a, b]);
    expect(conjuncts(null)).toEqual([]);
    const next = contains("A", "z");
    expect(withColumnFilter(f, "A", next)).toEqual({ op: "and", children: [next, b] });
    expect(withColumnFilter(f, "B", null)).toEqual(a);
    expect(withColumnFilter(null, "A", a)).toBe(a);
    expect(withColumnFilter(a, "A", null)).toBeNull();
  });

  it("column names match ignoring case, and Line and Tag use their criteria names", () => {
    expect(columnConjunct(a, "a")).toBe(a);
    expect(columnConjunct(joinAnd([a, tagNode("tagged")!]), TAG)).toEqual(tagNode("tagged"));
    expect(columnsOf(autoNode("contains", LINE, "uInt64", "1")!)).toEqual(new Set(["line"]));
  });

  it("a conjunct that names two columns belongs to no column, and an editor filter keeps its place", () => {
    expect(columnConjunct(both, "A")).toBeNull();
    const f = joinAnd([both, a])!;
    expect(columnConjunct(f, "A")).toBe(a);
    expect(withColumnFilter(f, "A", null)).toBe(both);
    expect(withColumnFilter(f, "C", contains("C", "q"))).toEqual({ op: "and", children: [both, a, contains("C", "q")] });
  });

  it("flags unsupported fragments and Tag mentions", () => {
    expect(hasUnsupported(joinAnd([a, { op: "unsupported", text: "Foo()" }]))).toBe(true);
    expect(hasUnsupported(a)).toBe(false);
    expect(mentionsTag(joinAnd([a, tagNode("tagged")!]))).toBe(true);
    expect(mentionsTag(a)).toBe(false);
  });
});

describe("F-05, T-05: the Tag filter has three states", () => {
  it("cycles any, tagged, untagged, any, and each state reads back", () => {
    expect(nextTagFilter("any")).toBe("tagged");
    expect(nextTagFilter("tagged")).toBe("untagged");
    expect(nextTagFilter("untagged")).toBe("any");
    expect(tagNode("any")).toBeNull();
    expect(tagNode("tagged")).toEqual({ op: "compare", cmp: "eq", left: col("Tag"), right: lit({ t: "bool", v: true }) });
    for (const s of ["tagged", "untagged"] as const) expect(readTag(tagNode(s))).toBe(s);
    expect(readTag(null)).toBe("any");
    expect(readTag(contains("A", "x"))).toBe("any");
  });

  it("sits beside other column filters without disturbing them", () => {
    const f = withColumnFilter(contains("A", "x"), TAG, tagNode("tagged"));
    expect(readTag(f)).toBe("tagged");
    expect(columnConjunct(f, "A")).toEqual(contains("A", "x"));
    expect(withColumnFilter(f, TAG, null)).toEqual(contains("A", "x"));
  });
});

describe("F-06: the popup's value selection", () => {
  const vals = new Map<string, Value>();
  const t = (v: string): Value => ({ t: "text", v });
  for (const v of ["a", "A", "b"]) vals.set(valueKey(t(v)), t(v));

  it("all checked is no filter; nothing checked matches no rows", () => {
    expect(selectionNode("P", "text", ALL_VALUES, vals)).toBeNull();
    expect(selectionNode("P", "text", { mode: "include", keys: [], blanks: false }, vals)).toEqual(noRowsFor("P"));
    expect(readSelection(null, "P")).toEqual(ALL_VALUES);
    expect(readSelection(noRowsFor("P"), "P")).toEqual({ mode: "include", keys: [], blanks: false });
  });

  it("checked text values are an exact (case-sensitive) ExactIn, blanks are IsNullOrEmpty", () => {
    const keys = [valueKey(t("a")), valueKey(t("b"))];
    const n = selectionNode("P", "text", { mode: "include", keys, blanks: true }, vals)!;
    expect(n).toMatchObject({ op: "or" });
    expect(readSelection(n, "P")).toEqual({ mode: "include", keys, blanks: true });
    const one = selectionNode("P", "text", { mode: "include", keys: [keys[0]!], blanks: false }, vals)!;
    expect(one).toEqual({ op: "function", name: "ExactIn", args: [col("P"), { op: "literal", value: t("a") }] });
    expect(visualText(one)).toBe("[P] Is exactly any of ('a')");
    expect(readSelection(one, "P")).toEqual({ mode: "include", keys: [keys[0]], blanks: false });
  });

  it("unchecked values are a Not over the unchecked ones, so a long list stays short", () => {
    const sel = { mode: "exclude" as const, keys: [valueKey(t("a"))], blanks: true };
    const n = selectionNode("P", "text", sel, vals)!;
    expect(n.op).toBe("not");
    expect(readSelection(n, "P")).toEqual(sel);
  });

  it("a filter in some other shape is not a selection", () => {
    expect(readSelection(contains("P", "x"), "P")).toBeNull();
    expect(readSelection({ op: "not", child: contains("P", "x") }, "P")).toBeNull();
  });

  it("two spellings differing in case are two keys", () => {
    expect(valueKey(t("a"))).not.toBe(valueKey(t("A")));
  });

  it("a timestamp column's days become ranges of one day and read back", () => {
    const day = parseTicks("2024-01-02")!;
    const v: Value = { t: "ticks", v: String(day) };
    const map = new Map([[valueKey(v), v]]);
    const n = selectionNode("When", "ticks", { mode: "include", keys: [valueKey(v)], blanks: false }, map)!;
    expect(n).toMatchObject({ op: "between" });
    const hi = (n as { high: { value: { v: string } } }).high.value.v;
    expect(BigInt(hi) - day).toBe(864_000_000_000n - 1n); // through the day's last tick
    expect(readSelection(n, "When")).toEqual({ mode: "include", keys: [valueKey(v)], blanks: false });
  });

  it("builds the year, month, day tree in order", () => {
    const days = ["2023-12-31", "2024-01-01", "2024-01-15", "2024-02-01"].map((d) => ({ key: d, ticks: parseTicks(d)! }));
    const tree = dateTree(days);
    expect(tree.map((y) => y.year)).toEqual([2023, 2024]);
    expect(tree[1]!.months.map((m) => [m.month, m.days.map((d) => d.day)])).toEqual([[1, ["2024-01-01", "2024-01-15"]], [2, ["2024-02-01"]]]);
  });

  it("literal text and value text", () => {
    expect(parseLiteral("12", "int64")).toEqual({ t: "int64", v: "12" });
    expect(parseLiteral("-3", "uInt64")).toBeNull();
    expect(parseLiteral("1.5", "double")).toEqual({ t: "double", v: 1.5 });
    expect(parseLiteral("TRUE", "bool")).toEqual({ t: "bool", v: true });
    expect(parseLiteral(" x ", "text")).toEqual({ t: "text", v: " x " });
    expect(parseLiteral("5", "duration")).toBeNull();
    expect(valueText({ t: "bool", v: false })).toBe("False");
    expect(valueText({ t: "null" })).toBe("");
  });
});

describe("dates", () => {
  it("civil days agree with the Date object, from year 1 on", () => {
    for (const [y, m, d] of [[1, 1, 1], [1601, 1, 1], [1970, 1, 1], [2000, 2, 29], [2024, 12, 31], [9999, 12, 31]] as const) {
      const days = daysFromCivil(y, m, d);
      expect(civilFromDays(days)).toEqual({ y, m, d });
    }
    expect(daysFromCivil(1, 1, 1)).toBe(0);
    expect(daysFromCivil(1970, 1, 1)).toBe(719162);
  });

  it("parses and prints ticks, with fractions only when present", () => {
    const t = parseTicks("2021-03-04 05:06:07.1234567")!;
    expect(t).toBe(637_504_311_671_234_567n);
    expect(ticksText(t)).toBe("2021-03-04 05:06:07.1234567");
    expect(ticksText(parseTicks("2021-03-04 05:06:07")!)).toBe("2021-03-04 05:06:07");
    expect(ticksText(parseTicks("2021-03-04")!)).toBe("2021-03-04 00:00:00");
    expect(dayText(t)).toBe("2021-03-04");
    expect(parseTicks("2021-03-04T05:06")).not.toBeNull();
  });

  it("rejects what is not a date", () => {
    for (const bad of ["", "2024-02-31", "2024-13-01", "tomorrow", "2024-01-01 25:00:00", "0000-01-01"]) expect(parseTicks(bad), bad).toBeNull();
  });
});

describe("F-08: the panel's readable text", () => {
  it("writes each column filter in words", () => {
    expect(visualText(contains("Path", "it's"))).toBe("[Path] Contains 'it''s'");
    expect(visualText(autoNode("beginsWith", "Path", "text", "a")!)).toBe("[Path] Begins with 'a'");
    expect(visualText(autoNode("greaterOrEqual", "Size", "int64", "5")!)).toBe("[Size] Is greater than or equal to 5");
    expect(visualText(autoNode("isNotBlank", "Path", "text", "")!)).toBe("[Path] Is not blank");
    expect(visualText(autoNode("doesNotContain", "Path", "text", "x")!)).toBe("[Path] Does not contain 'x'");
    expect(visualText(tagNode("tagged")!)).toBe("[Tag] Equals True");
    expect(visualText({ op: "in", operand: col("P"), values: [text("a"), text("b")] })).toBe("[P] Is any of ('a', 'b')");
    expect(visualText({ op: "not", child: { op: "in", operand: col("P"), values: [text("a")] } })).toBe("[P] Is none of ('a')");
  });

  it("parenthesizes a group inside a tighter one and shows an unsupported fragment as written", () => {
    const f: FilterNode = { op: "and", children: [{ op: "or", children: [contains("A", "1"), contains("B", "2")] }, contains("C", "3")] };
    expect(visualText(f)).toBe("([A] Contains '1' Or [B] Contains '2') And [C] Contains '3'");
    expect(visualText({ op: "unsupported", text: "Foo([A])" })).toBe("Foo([A])");
    expect(visualText({ op: "not", child: { op: "or", children: [contains("A", "1"), contains("B", "2")] } })).toBe("Not ([A] Contains '1' Or [B] Contains '2')");
  });
});

describe("F-07: the Filter Editor's tree", () => {
  const typeOf = (c: string): ColumnType => (c === "Size" ? "int64" : "text");

  it("a filter becomes a tree and back", () => {
    const f: FilterNode = {
      op: "and",
      children: [
        contains("Path", "x"),
        { op: "or", children: [autoNode("equals", "Size", "int64", "1")!, autoNode("equals", "Size", "int64", "2")!] },
        { op: "not", child: { op: "and", children: [contains("A", "1"), contains("B", "2")] } },
      ],
    };
    const g = fromFilter(f);
    expect(g.items.map((i) => i.kind)).toEqual(["cond", "group", "group"]);
    expect(toFilter(g, typeOf)).toEqual(f);
  });

  it("a lone condition sits in a root And group", () => {
    const g = fromFilter(contains("A", "x"));
    expect(g).toMatchObject({ kind: "group", join: "and", not: false });
    expect(toFilter(g, typeOf)).toEqual(contains("A", "x"));
    expect(fromFilter(null).items).toEqual([]);
    expect(toFilter(fromFilter(null), typeOf)).toBeNull();
  });

  it("In, Not In, and Between rows read back with their values", () => {
    const inn: FilterNode = { op: "in", operand: col("Size"), values: [lit({ t: "int64", v: "1" }), lit({ t: "int64", v: "2" })] };
    const g = fromFilter(joinAnd([inn, { op: "not", child: inn }, { op: "between", operand: col("Size"), low: lit({ t: "int64", v: "1" }), high: lit({ t: "int64", v: "9" }) }]));
    expect(g.items).toEqual([
      { kind: "cond", column: "Size", op: "anyOf", values: ["1, 2"] },
      { kind: "cond", column: "Size", op: "noneOf", values: ["1, 2"] },
      { kind: "cond", column: "Size", op: "between", values: ["1", "9"] },
    ]);
    expect(toFilter(g, typeOf)).toEqual(joinAnd([inn, { op: "not", child: inn }, { op: "between", operand: col("Size"), low: lit({ t: "int64", v: "1" }), high: lit({ t: "int64", v: "9" }) }]));
  });

  it("an expression the visual form cannot show stays as it is", () => {
    const odd: FilterNode = { op: "compare", cmp: "gt", left: { op: "function", name: "Len", args: [col("A")] }, right: lit({ t: "int64", v: "3" }) };
    const g = fromFilter(joinAnd([contains("A", "x"), odd]));
    expect(g.items[1]).toEqual({ kind: "raw", node: odd });
    expect(toFilter(g, typeOf)).toEqual(joinAnd([contains("A", "x"), odd]));
  });

  it("an unfinished row and an empty group filter nothing", () => {
    let g: EdGroup = fromFilter(null);
    g = add(g, [], newCond("Path"));
    g = add(g, [], { kind: "group", join: "or", not: false, items: [] });
    expect(toFilter(g, typeOf)).toBeNull();
    g = update(g, [0], (n) => ({ ...(n as { kind: "cond"; column: string; op: "contains"; values: string[] }), values: ["x"] }));
    expect(toFilter(g, typeOf)).toEqual(contains("Path", "x"));
    expect(condNode({ kind: "cond", column: "Size", op: "anyOf", values: ["a, b"] }, typeOf)).toBeNull();
    expect(condNode({ kind: "cond", column: "Size", op: "between", values: ["1", ""] }, typeOf)).toBeNull();
  });

  it("edits by path leave the rest alone", () => {
    let g = fromFilter(joinAnd([contains("A", "1"), contains("B", "2"), contains("C", "3")]));
    g = remove(g, [1]);
    expect(toFilter(g, typeOf)).toEqual(joinAnd([contains("A", "1"), contains("C", "3")]));
    expect(remove(g, [])).toBe(g);
    g = add(g, [], { kind: "group", join: "or", not: true, items: [newCond("D")] });
    g = update(g, [2], (n) => ({ ...(n as EdGroup), join: "and" }));
    expect((g.items[2] as EdGroup).join).toBe("and");
    expect(splitList(" a, b ,, c ")).toEqual(["a", "b", "c"]);
  });
});

describe("the text view's colors", () => {
  it("splits the text into pieces that join back to it", () => {
    const src = "[Path] Contains 'it''s' And [Size] > 10 Or Not StartsWith([A], 'x') And [T] >= #2024-01-01#";
    expect(tokenize(src).map((t) => t.text).join("")).toBe(src);
    const cls = (needle: string) => tokenize(src).find((t) => t.text === needle)?.cls;
    expect(cls("[Path]")).toBe("column");
    expect(cls("'it''s'")).toBe("string");
    expect(cls("And")).toBe("keyword");
    expect(cls("10")).toBe("number");
    expect(cls("StartsWith")).toBe("function");
    expect(cls("#2024-01-01#")).toBe("date");
  });

  it("an unfinished string or bracket is still one piece", () => {
    expect(tokenize("[Pa")).toEqual([{ text: "[Pa", cls: "column" }]);
    expect(tokenize("'abc")).toEqual([{ text: "'abc", cls: "string" }]);
    expect(tokenize("")).toEqual([]);
  });
});

describe("auto operators are all distinct", () => {
  it("has 14 symbols that differ", () => {
    const ops = AUTO_OPS.map((o) => o.op as AutoOp);
    expect(new Set(ops).size).toBe(14);
    expect(new Set(AUTO_OPS.map((o) => o.symbol)).size).toBe(14);
  });
});
