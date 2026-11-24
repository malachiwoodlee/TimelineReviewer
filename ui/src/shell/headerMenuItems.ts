// The column header menu, in the order, wording, and grouping of the real Timeline Explorer menu
// (captured from the Windows original; DevExpress builds it). Separators: after Clear All Sorting, after
// Hide Group By Box, after Best Fit (all columns), after Hide Auto Filter Row. Clear Sorting shows
// only on a sorted column; Clear All Sorting always shows. Conditional Formatting's submenu (M15) is
// Highlight Cell Rules > (Greater Than..., Less Than..., Between..., Equal To..., Text that Contains...,
// Custom Condition...), Unique/Duplicate Rules >, Manage Rules... There is no pin item
// (pinning is the status bar Search options popover, G-11, X16). Wave D registers more with
// registerHeaderMenuItem from its own files.

import { LINE, TAG } from "../grid/columns";
import { registerHeaderMenuItem, type HeaderMenuContext, type HeaderMenuItem } from "./extensions";
import { filterUi } from "./filter/state";
import { conditionalFormattingChildren } from "./format/menu";
import { viewOptions } from "./viewOptions";

const sortOf = (ctx: HeaderMenuContext) => ctx.tab.state.view.sort;
const realColumn = ({ column }: HeaderMenuContext) => column !== LINE && column !== TAG;

export const HEADER_MENU: HeaderMenuItem[] = [
  {
    id: "sort.asc", order: 100, icon: "arrow.up", label: () => "Sort Ascending",
    run: ({ column, tab }) => void tab.dispatchView({ type: "sort.set", field: column, direction: "ascending" }),
  },
  {
    id: "sort.desc", order: 110, icon: "arrow.down", label: () => "Sort Descending",
    run: ({ column, tab }) => void tab.dispatchView({ type: "sort.set", field: column, direction: "descending" }),
  },
  {
    id: "sort.clearColumn", order: 120, label: () => "Clear Sorting",
    // Shown only while this column is sorted (captured from the Windows original).
    visible: (ctx) => sortOf(ctx).some((s) => s.field === ctx.column),
    run: ({ column, tab }) => void tab.dispatchView({ type: "sort.clearColumn", field: column }),
  },
  {
    id: "sort.clear", order: 130, label: () => "Clear All Sorting",
    enabled: (ctx) => sortOf(ctx).length > 0,
    run: ({ tab }) => void tab.dispatchView({ type: "sort.clear" }),
  },
  {
    id: "group.by", order: 200, separatorBefore: true, icon: "rectangle.3.group", label: () => "Group By This Column",
    visible: realColumn,
    run: ({ column, tab }) => void tab.dispatchView({ type: "group.add", field: column }),
  },
  {
    id: "group.box", order: 210, icon: "rectangle.compress.vertical",
    label: () => (viewOptions.get().groupBox ? "Hide Group By Box" : "Show Group By Box"),
    run: () => viewOptions.toggleGroupBox(),
  },
  {
    id: "col.hide", order: 300, separatorBefore: true, label: () => "Hide This Column",
    visible: realColumn,
    run: ({ column, tab }) => tab.hideColumn(column),
  },
  { id: "col.chooser", order: 310, icon: "list.bullet.rectangle", label: () => "Column Chooser", run: ({ tab }) => tab.togglePane("columnChooser") },
  { id: "col.bestfit", order: 320, icon: "arrow.left.and.right", label: () => "Best Fit", run: ({ column, tab }) => void tab.bestFit(column) },
  { id: "col.bestfitall", order: 330, label: () => "Best Fit (all columns)", run: ({ tab }) => void tab.bestFit(null) },
  { id: "filter.editor", order: 400, separatorBefore: true, icon: "line.3.horizontal.decrease.circle", label: () => "Filter Editor...", run: ({ tab }) => filterUi.openEditor(tab.id) },
  {
    id: "filter.autorow", order: 410,
    label: ({ tab }) => (tab && !filterUi.tab(tab.id).autoRow ? "Show Auto Filter Row" : "Hide Auto Filter Row"),
    run: ({ tab }) => filterUi.setAutoRow(tab.id, !filterUi.tab(tab.id).autoRow),
  },
  {
    id: "format.conditional", order: 500, separatorBefore: true, icon: "paintpalette", submenu: true, label: () => "Conditional Formatting",
    run: () => {}, children: () => conditionalFormattingChildren(),
  },
];

export function registerBuiltinHeaderMenu(): void {
  for (const item of HEADER_MENU) registerHeaderMenuItem(item);
}
