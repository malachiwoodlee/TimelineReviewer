// The header menu's Conditional Formatting submenu: Highlight Cell Rules > (Greater Than..., Less Than...,
// Between..., Equal To..., Text that Contains..., Custom Condition...), Unique/Duplicate Rules >, and
// Manage Rules... There is no Clear Rules and no Data Bars, Color Scales, Icon Sets, or Top/Bottom.

import { LINE, TAG } from "../../grid/columns";
import type { HeaderMenuContext, HeaderMenuItem } from "../extensions";
import { searchModel } from "../find/searchModel";
import { VARIANT_TEXT } from "./criteria";
import { formatUi, type HighlightVariant } from "./state";

const GLYPH: Record<HighlightVariant, string> = {
  greaterThan: ">", lessThan: "<", between: "[ ]", equalTo: "=", contains: "ab", custom: "⋯",
};
const ORDER: HighlightVariant[] = ["greaterThan", "lessThan", "between", "equalTo", "contains", "custom"];

const highlightItem = (v: HighlightVariant): HeaderMenuItem => ({
  id: `format.highlight.${v}`,
  order: 0,
  glyph: GLYPH[v],
  // A rule on Tag or Line (the Tag example of the Global format rules window) colors the entire row.
  label: () => `${VARIANT_TEXT[v].title}...`,
  run: ({ column, tab }: HeaderMenuContext) =>
    formatUi.open({ kind: "highlight", variant: v, tabId: tab.id, column, seed: v === "contains" ? searchModel.get(tab.id).text : "" }),
});

export const HIGHLIGHT_ITEMS: HeaderMenuItem[] = ORDER.map(highlightItem);

export function conditionalFormattingChildren(): HeaderMenuItem[] {
  return [
    {
      id: "format.highlight", order: 0, icon: "paintpalette", submenu: true, label: () => "Highlight Cell Rules",
      run: () => {}, children: () => HIGHLIGHT_ITEMS,
    },
    {
      id: "format.uniqueDuplicate", order: 1, icon: "paintpalette", submenu: true, label: () => "Unique/Duplicate Rules",
      run: () => {},
      children: () => [
        {
          id: "format.uniqueDuplicate.duplicate", order: 0, label: () => "Duplicate Values...",
          enabled: ({ column }: HeaderMenuContext) => column !== LINE && column !== TAG,
          run: ({ column, tab }: HeaderMenuContext) => formatUi.open({ kind: "uniqueDuplicate", which: "duplicate", tabId: tab.id, column }),
        },
        {
          id: "format.uniqueDuplicate.unique", order: 1, label: () => "Unique Values...",
          enabled: ({ column }: HeaderMenuContext) => column !== LINE && column !== TAG,
          run: ({ column, tab }: HeaderMenuContext) => formatUi.open({ kind: "uniqueDuplicate", which: "unique", tabId: tab.id, column }),
        },
      ],
    },
    {
      id: "format.manage", order: 2, icon: "paintpalette", label: () => "Manage Rules...",
      run: ({ tab }: HeaderMenuContext) => formatUi.open({ kind: "manage", tabId: tab.id }),
    },
  ];
}
