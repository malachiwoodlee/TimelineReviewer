// The "Search help" window (S-13), opened from the Search options header's button. Text on Mixed
// matching, column prefixes, "+" and "-", and the Or, And, and Exact criteria.

import { useState } from "react";

export const SEARCH_HELP_TEXT = [
  'When Match criteria is set to "Mixed" filtering works as follows. In its simplest form, a filter criterion consists of a single word. If you want to filter for a string containing a space character, specify this string in quotation marks. Without quotation marks, words separated by the space character are treated as individual conditions.',
  "You can filter against a specific column by preceding a filter string with the column's display name plus a colon character.\nColumnDisplayName:FilterString",
  "Instead of the complete name, it is possible to partially specify the display name, using the initial characters of a column's display name. A filter will be performed against the first column whose display name starts with the specified substring. If you want to filter against a column whose display caption contains space characters, specify the column's display caption in quotation marks.",
  "If the filter string contains multiple conditions separated by space characters, and at least one condition defines a filter against a specific column, only records that match all of these conditions are shown (i.e., the conditions are combined by the AND logical operator). If there is no column specification, records that match at least one of these conditions are shown (i.e., the conditions are combined by the OR logical operator).",
  'Precede a condition with "+" to display only records that match this condition. The "+" specifier allows you to implement the logical AND operator. There should be no space character between the "+" sign and the condition.',
  'Precede a condition with "-" to exclude records that match this condition from the result set. There should be no space between the "-" sign and the condition.',
  "Changing the Match criteria to Or, And, or Exact negate the need to use - or + for these types of operations.",
].join("\n\n");

/** The header button of the Search options flyout, with the window it opens. */
export function SearchHelpButton() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        data-testid="search-help"
        aria-label="Search help"
        title={"Power filter\nClick here for filter syntax and general usage"}
        onClick={() => setOpen(true)}
        style={{ marginLeft: 8 }}
      >
        ?
      </button>
      {open ? (
        <section
          role="dialog"
          aria-label="Search help"
          aria-modal="true"
          data-testid="search-help-window"
          style={{
            position: "fixed", left: "50%", top: "50%", transform: "translate(-50%, -50%)", width: 520, maxWidth: "90vw", maxHeight: "80vh",
            display: "flex", flexDirection: "column", background: "var(--menu-bg)", border: "1px solid var(--border)", borderRadius: 6,
            boxShadow: "0 6px 20px rgba(0,0,0,.25)", zIndex: 40,
          }}
        >
          <header style={{ display: "flex", padding: "4px 8px", borderBottom: "1px solid var(--border)" }}>
            <strong>Search help</strong>
            <button style={{ marginLeft: "auto" }} onClick={() => setOpen(false)} aria-label="Close Search help">×</button>
          </header>
          <div data-testid="search-help-text" style={{ padding: 12, overflow: "auto", whiteSpace: "pre-wrap", userSelect: "text" }}>{SEARCH_HELP_TEXT}</div>
        </section>
      ) : null}
    </>
  );
}
