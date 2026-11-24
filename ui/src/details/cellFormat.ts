// Provenance: the object dump below is written from black-box measurements only (test vectors made by
// running the ServiceStack.Text DLL on inputs we chose, in tests/unit/cell-json-cases.json). No
// ServiceStack source code was copied, and the DLL is not in this repository. ServiceStack.Text's
// license terms are at https://servicestack.net/terms; see THIRD-PARTY-NOTICES.md.
//
// The Cell contents viewer's text rules (SPEC D-05): the "Replace:" choice a text starts with, and
// what Format does. Format never alters the original text: it either replaces the chosen separator
// in the text now showing, or (when the original holds a `{` and reads as a JSON object) rebuilds the
// text as an indented dump of that object.

export type ReplaceChoice = "crlf" | "cr" | "lf" | "comma" | "tab";

/** The radio buttons, left to right. */
export const REPLACE_CHOICES: { id: ReplaceChoice; label: string }[] = [
  { id: "crlf", label: "CRLF" },
  { id: "cr", label: "CR" },
  { id: "lf", label: "LF" },
  { id: "comma", label: "Comma" },
  { id: "tab", label: "Tab" },
];

const SEPARATOR: Record<ReplaceChoice, string> = { crlf: "\r\n", cr: "\r", lf: "\n", comma: ",", tab: "\t" };
export const separatorOf = (c: ReplaceChoice): string => SEPARATOR[c];

/** Line break Format writes. */
const BREAK = "\r\n";

/** The choice a viewer opens with: a comma wins, then CRLF, CR, LF; a tab or a `{` picks Tab, and so
 * does a text with none of them. */
export function presetFor(content: string): ReplaceChoice {
  if (content.includes(",")) return "comma";
  if (content.includes("\r\n")) return "crlf";
  if (content.includes("\r")) return "cr";
  if (content.includes("\n")) return "lf";
  return "tab";
}

/** The Format button: `original` is the cell's text, `current` what the box shows now. */
export function formatContent(original: string, current: string, choice: ReplaceChoice): string {
  if (original.includes("{")) {
    const dumped = dumpJsonObject(original);
    if (dumped !== null) return dumped;
  }
  return current.split(SEPARATOR[choice]).join(BREAK);
}

// ---- the JSON object dump -------------------------------------------------------------------

type Node = string | null | Node[] | Map<string, Node>;

class Reader {
  i = 0;
  constructor(readonly s: string) {}
  ws(): void {
    while (this.i < this.s.length && /\s/.test(this.s[this.i]!)) this.i++;
  }
  peek(): string | undefined {
    return this.s[this.i];
  }
}

const fail = (): never => {
  throw new SyntaxError("not an object");
};

function readString(r: Reader): string {
  r.i++; // opening quote
  let out = "";
  for (;;) {
    const c = r.s[r.i++];
    if (c === undefined) return fail();
    if (c === '"') return out;
    if (c !== "\\") {
      out += c;
      continue;
    }
    const e = r.s[r.i++];
    switch (e) {
      case "n": out += "\n"; break;
      case "r": out += "\r"; break;
      case "t": out += "\t"; break;
      case "b": out += "\b"; break;
      case "f": out += "\f"; break;
      case "u": {
        const hex = r.s.slice(r.i, r.i + 4);
        if (!/^[0-9a-fA-F]{4}$/.test(hex)) return fail();
        out += String.fromCharCode(parseInt(hex, 16));
        r.i += 4;
        break;
      }
      case '"': case "\\": case "/": out += e; break;
      default: return fail();
    }
  }
}

/** A scalar written bare (number, true, false, null): kept as its text; null stays null. */
function readBare(r: Reader): string | null {
  const start = r.i;
  while (r.i < r.s.length && !/[\s,}\]:{["]/.test(r.s[r.i]!)) r.i++;
  if (r.i === start) return /[,}\]]/.test(r.s[r.i] ?? "") ? null : fail();
  const t = r.s.slice(start, r.i);
  return t === "null" ? null : t;
}

function readValue(r: Reader): Read {
  r.ws();
  const c = r.peek();
  if (c === "{") return readObject(r);
  if (c === "[") return readList(r);
  if (c === '"') return readString(r);
  return readBare(r);
}

/** An object with no entries. It is not a dictionary: as an entry's value it makes the entry vanish,
 * as a list item it reads as the text "{}", and on its own the whole text is not an object. */
const EMPTY = Symbol("empty object");
type Read = Node | typeof EMPTY;

function readObject(r: Reader): Read {
  r.i++;
  const m = new Map<string, Node>();
  const done = (): Read => (m.size === 0 ? EMPTY : m);
  r.ws();
  if (r.peek() === "}") {
    r.i++;
    return EMPTY;
  }
  for (;;) {
    r.ws();
    if (r.peek() === "}") {
      r.i++; // a trailing comma
      return done();
    }
    if (r.peek() !== '"') return fail();
    const k = readString(r);
    if (k === "") return fail();
    r.ws();
    if (r.s[r.i++] !== ":") return fail();
    const v = readValue(r);
    if (v !== EMPTY) m.set(k, v);
    r.ws();
    const d = r.s[r.i++];
    if (d === "}") return done();
    if (d !== ",") return fail();
  }
}

function readList(r: Reader): Node {
  r.i++;
  const out: Node[] = [];
  r.ws();
  if (r.peek() === "]") {
    r.i++;
    return out;
  }
  for (;;) {
    const v = readValue(r);
    out.push(v === EMPTY ? "{}" : v);
    r.ws();
    const d = r.s[r.i++];
    if (d === "]") return out;
    if (d !== ",") return fail();
  }
}

/** A string is wrapped in quotes (with inner quotes doubled) when empty or when it holds a quote,
 * colon, comma, brace, bracket, or line break. */
function quote(s: string): string {
  return s === "" || /[":,{}[\]\r\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s;
}

/** A null or empty string prints as nothing in a list; in an object a null prints as an empty string. */
function compact(n: Node, inList = false): string {
  if (n === null || (inList && n === "")) return inList ? "" : '""';
  if (typeof n === "string") return quote(n);
  if (Array.isArray(n)) {
    // An empty string reads as nothing, except right after a nested object, where it keeps its quotes.
    return `[${n.map((x, i) => (x === "" && n[i - 1] instanceof Map ? '""' : compact(x, true))).join(",")}]`;
  }
  return `{${[...n].map(([k, v]) => `${quote(k)}:${compact(v)}`).join(",")}}`;
}

const NL = "\n";

/** Lays the compact text out one item per line, a tab per level, with ": " after the first colon of
 * each item. Bracket and colon characters inside quoted text count too; a comma inside quotes does
 * not (a quote toggles that state). An empty `{}` or `[]` right after a colon stays on the line (any closing bracket after the opening one counts). */
function layout(t: string): string {
  const tabs = (n: number) => "\t".repeat(Math.max(0, n));
  let out = "";
  let depth = 0;
  let firstColon = true;
  let quoted = false;
  for (let i = 0; i < t.length; i++) {
    const c = t[i]!;
    const prev = t[i - 1];
    if (c === '"') {
      quoted = !quoted;
      out += c;
    } else if (c === "{" || c === "[") {
      if (prev === ":") {
        const next = t[i + 1];
        if (next === "}" || next === "]") {
          out += c + next;
          i++;
          continue;
        }
        out += NL + tabs(depth);
      }
      out += c + NL;
      depth++;
      out += tabs(depth);
      firstColon = true;
    } else if (c === "}" || c === "]") {
      depth--;
      out += NL + tabs(depth) + c;
      firstColon = true;
    } else if (c === "," && !quoted) {
      out += c + NL + tabs(depth);
      firstColon = true;
    } else if (c === ":") {
      if (firstColon) {
        out += ": ";
        firstColon = false;
      } else out += c;
    } else out += c;
  }
  return out;
}

/** The text of a JSON object laid out as an indented dump (two spaces per level), or null when `text`
 * does not read as an object: it must start with `{` and end with `}`, and an empty object or a
 * list on its own is not one. */
export function dumpJsonObject(text: string): string | null {
  if (!text.startsWith("{") || !text.endsWith("}")) return null;
  try {
    const r = new Reader(text);
    const n = readObject(r);
    if (r.i !== text.length || !(n instanceof Map)) return null;
    return layout(compact(n)).replace(/\t/g, "  ");
  } catch {
    return null;
  }
}
