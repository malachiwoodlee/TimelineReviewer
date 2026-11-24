// XML text laid out one element per line, for the Details window's Long description and Extra boxes.
// An element that holds text keeps its content on its own line; an empty element is written `<a />`.
// Text that is not well-formed XML throws.

const esc = (s: string): string => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
const escAttr = (s: string): string => esc(s).replace(/"/g, "&quot;");

function kids(n: Node): Node[] {
  return [...n.childNodes].filter((c) => !(c.nodeType === 3 && !(c.nodeValue ?? "").trim()));
}

function write(n: Node, level: number, indent: string, nl: string): string {
  const pad = indent.repeat(level);
  switch (n.nodeType) {
    case 1: {
      const e = n as Element;
      const attrs = [...e.attributes].map((a) => ` ${a.name}="${escAttr(a.value)}"`).join("");
      const c = kids(e);
      if (c.length === 0) return `${pad}<${e.nodeName}${attrs} />`;
      if (c.some((x) => x.nodeType === 3 || x.nodeType === 4)) {
        const inner = c.map((x) => write(x, 0, "", "")).join("");
        return `${pad}<${e.nodeName}${attrs}>${inner}</${e.nodeName}>`;
      }
      const inner = c.map((x) => write(x, level + 1, indent, nl)).join(nl);
      return `${pad}<${e.nodeName}${attrs}>${nl}${inner}${nl}${pad}</${e.nodeName}>`;
    }
    case 3: return `${pad}${esc(n.nodeValue ?? "")}`;
    case 4: return `${pad}<![CDATA[${n.nodeValue ?? ""}]]>`;
    case 8: return `${pad}<!--${n.nodeValue ?? ""}-->`;
    case 7: return `${pad}<?${n.nodeName} ${n.nodeValue ?? ""}?>`;
    default: return "";
  }
}

/** The text of the XML document in `xml`, indented with `indent` per level and `nl` between lines. */
export function prettyXml(xml: string, indent: string, nl = "\n"): string {
  const doc = new DOMParser().parseFromString(xml.trim(), "application/xml");
  if (doc.getElementsByTagName("parsererror").length > 0 || !doc.documentElement) throw new Error("not XML");
  return [...doc.childNodes].filter((c) => c.nodeType !== 10).map((c) => write(c, 0, indent, nl)).join(nl);
}
