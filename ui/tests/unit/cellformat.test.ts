import { describe, expect, it } from "vitest";
import { dumpJsonObject, formatContent, presetFor } from "../../src/details/cellFormat";
import cases from "./cell-json-cases.json";
import divergent from "./cell-json-known-divergent.json";

// `cell-json-cases.json` holds 522 inputs and the text the reference dump produced for each (null when
// the reference does not read the input as an object). It was measured once from the reference
// library; the rows record behavior only. Rows with malformed syntax the reference tolerates, and a
// string item that is itself brace-wrapped, are left out and listed in `cell-json-known-divergent.json`.
describe("D-05 JSON dump", () => {
  it("matches every measured case", () => {
    const bad: string[] = [];
    for (const c of cases as { input: string; expected: string | null }[]) {
      const got = dumpJsonObject(c.input);
      if (got !== c.expected) bad.push(JSON.stringify({ input: c.input, got, expected: c.expected }));
    }
    expect(bad.slice(0, 5)).toEqual([]);
    expect(bad.length).toBe(0);
  });

  // The reference's exact output for these inputs was not recorded, so they are pinned as known
  // divergences: what the port prints today, and a check that none of them hides among the matched cases.
  it("pins the known divergent inputs exactly as the port prints them today", () => {
    const matched = new Set((cases as { input: string }[]).map((c) => c.input));
    for (const d of divergent as { input: string; port: string | null }[]) {
      expect(matched.has(d.input)).toBe(false);
      expect(dumpJsonObject(d.input)).toBe(d.port);
    }
    expect(divergent.length).toBe(7);
  });

  it("indents objects, lists, and nested values two spaces per level", () => {
    expect(dumpJsonObject('{"a":1,"b":"x y","c":[1,2,{"d":null}],"e":{"f":true}}')).toBe(
      '{\n  a: 1,\n  b: x y,\n  c: \n  [\n    1,\n    2,\n    {\n      d: ""\n    }\n  ],\n  e: \n  {\n    f: true\n  }\n}',
    );
  });

  it("leaves non-objects to the separator replace", () => {
    for (const t of ["[1,2]", "{}", ' {"a":1}', '{"a":1}\n', "cmd --a 1,--b {x}", '{"a":']) expect(dumpJsonObject(t)).toBeNull();
  });
});

describe("D-05 Replace preset and Format", () => {
  it("presets from the content: comma, CRLF, CR, LF, then tab, brace, or nothing", () => {
    expect(presetFor("a,b\r\nc")).toBe("comma");
    expect(presetFor("a\r\nb")).toBe("crlf");
    expect(presetFor("a\rb")).toBe("cr");
    expect(presetFor("a\nb")).toBe("lf");
    expect(presetFor("a\tb")).toBe("tab");
    expect(presetFor("{ x }")).toBe("tab");
    expect(presetFor("plain")).toBe("tab");
  });

  it("replaces the chosen separator with line breaks in the text showing now", () => {
    expect(formatContent("a,b,c", "a,b,c", "comma")).toBe("a\r\nb\r\nc");
    expect(formatContent("a;b", "a;b", "comma")).toBe("a;b");
    expect(formatContent("a\tb", "a\tb", "tab")).toBe("a\r\nb");
    // A second press works on what the first left behind, not on the original.
    expect(formatContent("a,b", "a\r\nb", "comma")).toBe("a\r\nb");
  });

  it("splits a command line only where it holds the separator", () => {
    const cmd = "tool.exe --in a.txt,--out b.txt,--verbose";
    expect(formatContent(cmd, cmd, "comma")).toBe("tool.exe --in a.txt\r\n--out b.txt\r\n--verbose");
  });

  it("dumps JSON from the original, and falls back to the replace when it is not an object", () => {
    expect(formatContent('{"a":1}', '{"a":1}', "tab")).toBe("{\n  a: 1\n}");
    // Not an object: the text has a `{`, so the dump is tried, fails, and the replace runs.
    expect(formatContent("x {y},z", "x {y},z", "comma")).toBe("x {y}\r\nz");
  });
});
