// What the grid hands Rust when a layout saves (L-02, L-03): the data columns in display order with
// their visibility and widths, the Search options, and the first pinned column. Sort, groups, filter,
// and find text are Rust's (it holds the installed view).

import type { FindMode } from "../ipc/types";
import type { LayoutSnapshot } from "../backend/tauri";
import { LINE, TAG, dataColumns, titleOf, type ColumnState } from "../grid/columns";
import type { SearchOptions } from "./find/searchModel";

/** `layoutBehavior` is the Behavior the layout held (null: none). The snapshot names a Behavior only
 * when the tab's choice differs from what the layout showed, so an untouched default stays unset. */
export function buildLayoutSnapshot(
  columns: ColumnState,
  options: SearchOptions,
  layoutBehavior: FindMode | null,
): LayoutSnapshot {
  const isData = (n: string) => n !== LINE && n !== TAG;
  const shown = dataColumns(columns).filter(isData);
  const hidden = columns.order.filter((n) => isData(n) && !shown.includes(n));
  const width = (n: string) => {
    const w = columns.widths[n];
    return w === undefined ? null : Math.round(w);
  };
  const pinned = columns.order.filter((n) => isData(n) && columns.pinned.includes(n) && !columns.hidden.includes(n));
  const last = pinned.at(-1);
  return {
    columns: [
      // Line and Tag lead, shown, as the grid draws them; Rust keeps their layout visibility and
      // takes only their widths.
      { field: "Line", visible: true, width: width(LINE) },
      { field: "Tag", visible: true, width: width(TAG) },
      ...shown.map((field) => ({ field, visible: true, width: width(field) })),
      ...hidden.map((field) => ({ field, visible: false, width: width(field) })),
    ],
    behavior: options.mode !== (layoutBehavior ?? "filter") ? options.mode : layoutBehavior,
    condition: options.condition,
    parser: options.parser,
    firstPinned: last === undefined ? null : titleOf(last),
  };
}
