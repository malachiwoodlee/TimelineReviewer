// Find across files, the pure parts (S-07 to S-09, S-12): the terms from the Terms box, the status line,
// and the results grid's filter and sort.

import type { FindResponse, FindRow } from "../../backend/tauri";

/** One term per line, trimmed, blanks dropped, repeats dropped ignoring case (S-09). The engine cleans
 * again; this is what the window shows and sends. */
export function termsOf(text: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const line of text.split(/\r\n|\r|\n/)) {
    const t = line.trim();
    if (t === "" || seen.has(t.toUpperCase())) continue;
    seen.add(t.toUpperCase());
    out.push(t);
  }
  return out;
}

const n0 = (n: number): string => n.toLocaleString("en-US");

/** S-08: "Found N result[s] in S.SSSSS seconds", then " (not searched: a.xlsx, b.xls: Excel files
 * can't be searched)" when Excel files were open. N is the sum of the Hits column. */
export function statusLine(r: FindResponse): string {
  const total = r.rows.reduce((a, x) => a + x.hits, 0);
  const skipped = r.notSearched.length ? ` (not searched: ${r.notSearched.join(", ")}: Excel files can't be searched)` : "";
  // A tab that stopped (R-C, R-D) is not an Excel file: its Messages Error holds the cause.
  const stopped = r.stopped.length ? ` (not searched: ${r.stopped.join(", ")}: its rows can't be shown, see Messages)` : "";
  return `Found ${n0(total)} result${total === 1 ? "" : "s"} in ${r.seconds.toFixed(5)} seconds${skipped}${stopped}`;
}

export type FindColumn = "fileName" | "term" | "hits";
export const FIND_COLUMNS: readonly { id: FindColumn; title: string }[] = [
  { id: "fileName", title: "File Name" },
  { id: "term", title: "Term" },
  { id: "hits", title: "Hits" },
];

export type FindFilters = Partial<Record<FindColumn, string>>;
export interface FindSort { column: FindColumn; descending: boolean }

/** The rows that pass the per-column filters (a case-insensitive substring of the shown text), in
 * `sort` order. */
export function visibleRows(rows: readonly FindRow[], filters: FindFilters, sort: FindSort | null): FindRow[] {
  const shown = (r: FindRow, c: FindColumn): string => (c === "hits" ? n0(r.hits) : r[c]);
  const out = rows.filter((r) =>
    FIND_COLUMNS.every(({ id }) => {
      const f = (filters[id] ?? "").trim().toUpperCase();
      return f === "" || shown(r, id).toUpperCase().includes(f);
    }),
  );
  if (!sort) return out;
  const dir = sort.descending ? -1 : 1;
  return out
    .map((r, i) => [r, i] as const)
    .sort(([a, i], [b, j]) => {
      const c = sort.column === "hits" ? a.hits - b.hits : a[sort.column].localeCompare(b[sort.column], "en", { sensitivity: "base" });
      return c * dir || i - j;
    })
    .map(([r]) => r);
}

/** One line of the grouped results: a group header (`{Column}: {value}  (Count: N0)`) or a result row.
 * `index` is the row's place in the returned `rows`, which the window opens by. */
export type FindEntry =
  | { kind: "group"; key: string; level: number; label: string; count: number; expanded: boolean }
  | { kind: "row"; index: number; row: FindRow; depth: number };

const collator = new Intl.Collator("en", { caseFirst: "lower" });

/** `rows` ordered by the group columns (case-sensitive values, lowercase first; Hits by number), and the lines
 * to draw: each group header, with the rows of a group only while its key is in `open` (groups start closed). */
export function groupFindRows(
  rows: readonly FindRow[], groups: readonly FindColumn[], open: ReadonlySet<string>,
): { rows: FindRow[]; entries: FindEntry[] } {
  if (groups.length === 0) return { rows: [...rows], entries: rows.map((row, index) => ({ kind: "row", index, row, depth: 0 })) };
  const value = (r: FindRow, c: FindColumn): string => (c === "hits" ? n0(r.hits) : r[c]);
  const cmp = (a: FindRow, b: FindRow): number => {
    for (const c of groups) {
      const d = c === "hits" ? a.hits - b.hits : collator.compare(a[c], b[c]) || (a[c] < b[c] ? -1 : a[c] > b[c] ? 1 : 0);
      if (d !== 0) return d;
    }
    return 0;
  };
  const ordered = rows.map((r, i) => [r, i] as const).sort(([a, i], [b, j]) => cmp(a, b) || i - j).map(([r]) => r);
  const entries: FindEntry[] = [];
  const walk = (from: number, to: number, level: number, parent: string): void => {
    if (level === groups.length) {
      for (let i = from; i < to; i++) entries.push({ kind: "row", index: i, row: ordered[i]!, depth: level });
      return;
    }
    const col = groups[level]!;
    const title = FIND_COLUMNS.find((c) => c.id === col)?.title ?? col;
    let i = from;
    while (i < to) {
      let j = i + 1;
      // The rows of one group share the value of every group column down to this level.
      while (j < to && groups.slice(0, level + 1).every((g) => ordered[j]![g] === ordered[i]![g])) j++;
      const key = `${parent}/${col}=${value(ordered[i]!, col)}`;
      const expanded = open.has(key);
      entries.push({ kind: "group", key, level, label: `${title}: ${value(ordered[i]!, col)}  (Count: ${n0(j - i)})`, count: j - i, expanded });
      if (expanded) walk(i, j, level + 1, key);
      i = j;
    }
  };
  walk(0, ordered.length, 0, "");
  return { rows: ordered, entries };
}
