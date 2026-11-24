import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { GlideGrid, headerTitle } from "../../src/grid/GlideGrid";

afterEach(cleanup);

class RO { observe() {} unobserve() {} disconnect() {} }
(globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = RO;

it("headerTitle shows the sort arrow only, with no order number (G-04)", () => {
  const c = { id: "A", title: "A", width: 100, ty: "text" as const };
  expect(headerTitle(c)).toBe("A");
  expect(headerTitle({ ...c, sort: { direction: "ascending", order: null } })).toBe("A ▲");
  expect(headerTitle({ ...c, sort: { direction: "descending", order: null } })).toBe("A ▼");
});

it("mounts behind the adapter props", () => {
  const { getByTestId } = render(
    <GlideGrid
      columns={[{ id: "A", title: "A", width: 100, ty: "text" }]}
      pinnedCount={0} rowCount={10} rowHeight={22} headerHeight={26} width={400} height={300} dark={false}
      getCell={() => ({ kind: "text", text: "x", align: "left" })}
      selection={{ focus: null, edge: null, ranges: [] }}
      onSelectionChange={() => {}} onKey={() => undefined} onVisibleRows={() => {}} onHeaderClick={() => {}}
      onHeaderMenu={() => {}} onHeaderFilter={() => {}} tooltip={() => undefined} onColumnResize={() => {}} onColumnMove={() => {}}
    />,
  );
  expect(getByTestId("grid")).toBeTruthy();
});

it("keeps Glide's scroll-to-active-cell off: it overshoots about 2x after a selection change", async () => {
  // jsdom has no layout, so the scroll itself is checked by tests/e2e/nextTagged.e2e.ts; this pins the prop.
  const { readFileSync } = await import("node:fs");
  const src = readFileSync("src/grid/GlideGrid.tsx", "utf8");
  expect(src).toMatch(/scrollToActiveCell=\{false\}/);
});
