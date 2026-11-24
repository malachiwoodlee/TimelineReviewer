// The super timeline Details window's content (SPEC D-04): which fields it shows, and how the Long
// description and Extra boxes read.

import { LINE } from "../grid/columns";
import { prettyXml } from "./xml";

/** One field of the window: its caption, and the grid column that supplies it. */
export const SUPER_FIELDS: readonly { label: string; column: string }[] = [
  { label: "Line #", column: LINE },
  { label: "Timestamp", column: "Timestamp" },
  { label: "Time zone", column: "TimeZone" },
  { label: "macb", column: "Macb" },
  { label: "Source name", column: "SourceName" },
  { label: "Source description", column: "SourceDescription" },
  { label: "Type", column: "Type" },
  { label: "User name", column: "Username" },
  { label: "Host name", column: "HostName" },
  { label: "Short description", column: "ShortDescription" },
  { label: "Long description", column: "LongDescription" },
  { label: "Version", column: "Version" },
  { label: "File name", column: "FileName" },
  { label: "Inode", column: "Inode" },
  { label: "Notes", column: "Notes" },
  { label: "Format", column: "Format" },
  { label: "Extra", column: "Extra" },
];

/** The window title for an entry. */
export function detailsTitle(values: Record<string, string>): string {
  return `Details for super timeline entry. Line # ${values[LINE] ?? ""}, Inode: ${values.Inode ?? ""}`;
}

const NL = "\r\n";
const XML_DECLARATION = '<?xml version="1.0" encoding="utf-16"?>';

/** The Long description as it shows when formatted: the literal two-character sequences `\n\n`,
 * `\n\t`, and `\t` become a line break, a line break and four spaces, and four spaces. When the text
 * has none of `\n` or `\t` and Extra holds `; xml_string: `, the XML after that marker replaces it,
 * laid out with two spaces per level (text that is not XML leaves the replaced text). */
export function formatLongDesc(raw: string | undefined, extra: string | undefined): string {
  if (!raw) return "";
  let out = raw.split("\\n\\n").join(NL).split("\\n\\t").join(NL + "    ").split("\\t").join("    ");
  if (!raw.includes("\\n") && !raw.includes("\\t") && extra) {
    const at = extra.indexOf("; xml_string: ", 4);
    if (at > 0) {
      try {
        out = prettyXml(extra.slice(at + 13).split(">-").join(">").split("\t").join(" "), "  ", NL);
      } catch {
        /* not XML: keep the replaced text */
      }
    }
  }
  return out;
}

/** The Extra box: an Extra holding `-  sha256_hash:` shows its leading XML laid out with a tab per
 * level behind an XML declaration line (`<?xml version="1.0" encoding="utf-16"?>`), then a blank
 * line, then the hash text; any other Extra shows as it is. */
export function formatExtra(extra: string | undefined): string {
  if (!extra) return "";
  const marker = "-  sha256_hash:";
  if (!extra.includes(marker)) return extra;
  const at = extra.indexOf(marker, 2);
  if (at < 0) return extra;
  try {
    return XML_DECLARATION + NL + prettyXml(extra.slice(0, at).slice(12), "\t", NL) + NL + NL + extra.slice(at);
  } catch {
    return extra;
  }
}
