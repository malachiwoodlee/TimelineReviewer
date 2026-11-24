// The Search options flyout's find sections (S-02): Behavior (Filter, Search), Condition (Contains,
// Starts with, Like, Equals), and Match criteria (Mixed, Or, And, Exact). Condition is disabled while
// Match criteria is Mixed. A change re-runs an applied search under the new options.

import type { FindCondition, FindMode, FindParser } from "../../ipc/types";
import { registerSearchOptionsSection } from "../StatusBar";
import type { TabApi } from "../store";
import { setSearchOption, useTabSearch } from "./searchModel";

interface RadiosProps<T extends string> {
  tab: TabApi;
  legend: string;
  field: "mode" | "condition" | "parser";
  choices: readonly (readonly [T, string])[];
  disabled?: boolean;
}

function Radios<T extends string>({ tab, legend, field, choices, disabled }: RadiosProps<T>) {
  const search = useTabSearch(tab.id);
  return (
    <fieldset disabled={disabled} data-testid={`search-${field}`} style={{ margin: "6px 0 0", padding: "2px 6px", border: "1px solid var(--border)" }}>
      <legend>{legend}</legend>
      {choices.map(([value, label]) => (
        <label key={value} style={{ marginRight: 12 }}>
          <input
            type="radio"
            name={`search-${field}-${tab.id}`}
            data-testid={`search-${field}-${value}`}
            checked={search.options[field] === value}
            onChange={() => void setSearchOption(tab, { [field]: value })}
          />{" "}
          {label}
        </label>
      ))}
    </fieldset>
  );
}

const BEHAVIOR: readonly (readonly [FindMode, string])[] = [["filter", "Filter"], ["highlight", "Search"]];
const CONDITION: readonly (readonly [FindCondition, string])[] = [
  ["contains", "Contains"], ["startsWith", "Starts with"], ["like", "Like"], ["equals", "Equals"],
];
const MATCH: readonly (readonly [FindParser, string])[] = [["mixed", "Mixed"], ["or", "Or"], ["and", "And"], ["exact", "Exact"]];

function Behavior({ tab }: { tab: TabApi }) {
  return <Radios tab={tab} legend="Behavior" field="mode" choices={BEHAVIOR} />;
}
function Condition({ tab }: { tab: TabApi }) {
  const search = useTabSearch(tab.id);
  return <Radios tab={tab} legend="Condition" field="condition" choices={CONDITION} disabled={search.options.parser === "mixed"} />;
}
function MatchCriteria({ tab }: { tab: TabApi }) {
  return <Radios tab={tab} legend="Match criteria" field="parser" choices={MATCH} />;
}

export function registerFindOptionSections(): void {
  registerSearchOptionsSection({ id: "find.behavior", order: 100, Component: Behavior });
  registerSearchOptionsSection({ id: "find.condition", order: 200, Component: Condition });
  registerSearchOptionsSection({ id: "find.match", order: 300, Component: MatchCriteria });
}
