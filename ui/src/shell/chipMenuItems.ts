// The group-panel chip menu (right-click a grouped column's chip), in the order and wording of the
// real Timeline Explorer menu (right-click a chip in the group panel). Conditional Formatting opens
// the same submenu as the header menu, on the chip's column. No pin item. Full Expand and Full Collapse act on every group. Sort by Summary
// orders the groups of that chip's level by their Count summary; its submenu is a stand-in until the
// real one is captured: Count ascending, Count descending, and none.

import type { HeaderMenuContext, HeaderMenuItem } from "./extensions";
import { filterUi } from "./filter/state";
import { conditionalFormattingChildren } from "./format/menu";
import { viewOptions } from "./viewOptions";

const summaryItem = (id: string, label: string, direction: "ascending" | "descending" | null): HeaderMenuItem => ({
  id, order: 0, label: () => label,
  run: ({ column, tab }) => void tab.dispatchView({ type: "group.summarySort", field: column, direction }),
});

export const CHIP_MENU: HeaderMenuItem[] = [
  { id: "chip.expand", order: 100, icon: "arrow.up.left.and.arrow.down.right", label: () => "Full Expand", run: ({ tab }) => void tab.setAllGroupsExpanded(true) },
  { id: "chip.collapse", order: 110, icon: "arrow.down.right.and.arrow.up.left", label: () => "Full Collapse", run: ({ tab }) => void tab.setAllGroupsExpanded(false) },
  {
    id: "chip.sort.asc", order: 200, separatorBefore: true, icon: "arrow.up", label: () => "Sort Ascending",
    run: ({ column, tab }) => void tab.dispatchView({ type: "group.sortSet", field: column, direction: "ascending" }),
  },
  {
    id: "chip.sort.desc", order: 210, icon: "arrow.down", label: () => "Sort Descending",
    run: ({ column, tab }) => void tab.dispatchView({ type: "group.sortSet", field: column, direction: "descending" }),
  },
  {
    id: "chip.sort.summary", order: 220, submenu: true, label: () => "Sort by Summary", run: () => {},
    children: () => [
      summaryItem("chip.summary.asc", "Count Ascending", "ascending"),
      summaryItem("chip.summary.desc", "Count Descending", "descending"),
      summaryItem("chip.summary.none", "None", null),
    ],
  },
  {
    id: "chip.ungroup", order: 300, separatorBefore: true, icon: "rectangle.3.group.fill", label: () => "UnGroup",
    run: ({ column, tab }) => void tab.dispatchView({ type: "group.remove", field: column }),
  },
  {
    id: "chip.groupbox", order: 310, icon: "rectangle.compress.vertical",
    label: () => (viewOptions.get().groupBox ? "Hide Group By Box" : "Show Group By Box"),
    run: () => viewOptions.toggleGroupBox(),
  },
  {
    id: "chip.hide", order: 400, separatorBefore: true, label: () => "Hide This Column",
    run: ({ column, tab }) => tab.hideColumn(column),
  },
  { id: "chip.chooser", order: 410, icon: "list.bullet.rectangle", label: () => "Column Chooser", run: ({ tab }) => tab.togglePane("columnChooser") },
  { id: "chip.bestfitall", order: 420, label: () => "Best Fit (all columns)", run: ({ tab }) => void tab.bestFit(null) },
  { id: "chip.filter.editor", order: 500, separatorBefore: true, icon: "line.3.horizontal.decrease.circle", label: () => "Filter Editor...", run: ({ tab }) => filterUi.openEditor(tab.id) },
  {
    id: "chip.autorow", order: 510,
    label: ({ tab }) => (tab && !filterUi.tab(tab.id).autoRow ? "Show Auto Filter Row" : "Hide Auto Filter Row"),
    run: ({ tab }) => filterUi.setAutoRow(tab.id, !filterUi.tab(tab.id).autoRow),
  },
  {
    id: "chip.format", order: 600, separatorBefore: true, icon: "paintpalette", submenu: true, label: () => "Conditional Formatting",
    run: () => {}, children: () => conditionalFormattingChildren(),
  },
];

export const chipMenuFor = (ctx: HeaderMenuContext): HeaderMenuItem[] => [...CHIP_MENU].sort((a, b) => a.order - b.order).filter((i) => i.visible?.(ctx) ?? true);
