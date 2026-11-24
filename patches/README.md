# Vendored patch: Glide Data Grid row-height index

`@glideapps__glide-data-grid@6.0.4-alpha24.patch` is applied by pnpm through `patchedDependencies`
in `pnpm-workspace.yaml` (pnpm 12 reads it there; the lockfile records the patch hash). Glide Data
Grid is MIT licensed (Copyright (c) 2021 typeguard, Inc.). The patch edits no license file, so
`node_modules/@glideapps/glide-data-grid/LICENSE` ships unchanged. About lists Glide with the other
notices (SPEC M19).

## Why

Glide walks every row with the `rowHeight` function when heights vary: once per render for the
total scroll height, and on each scroll for the first visible row. At 25M rows that costs 97 to
598 ms per render (SPEC 3.13). TimelineReviewer's rows grow only where
a `*Zone*` column has line breaks, so a sorted list of the tall rows answers all of it in O(log n).

## What it does

The `rowHeight` function may carry an optional `.index` property:

```ts
interface RowHeightIndex {
  total: number;           // sum of every row height, px
  yOf(r: number): number;  // top of row r, px (yOf(rows) === total)
  rowAtY(y: number): number; // row containing y, clamped to [0, rows - 1]
  heightOf(r: number): number;
}
```

`ui/src/grid/rowHeightIndex.ts` builds it and `GlideGrid.tsx` attaches it. With `.index` present,
four loops use it. Each hunk is marked `PATCH(timeline-reviewer)`, and all four edit `dist/esm`,
the build the package `exports` map resolves for `import`:

| File (under `dist/esm/`) | Where | Replaces |
|--|--|--|
| `internal/scrolling-data-grid/scrolling-data-grid.js` (about line 18) | `GridScroller` | the per-row sum for total scroll height |
| `internal/scrolling-data-grid/scrolling-data-grid.js` (about line 87) | `processArgs` | the scan from row 0 to the first visible row; it now starts at `rowAtY(args.y)`, leaving `cellY`, `cellBottom`, and `y` where the full scan would |
| `internal/data-grid/render/data-grid-lib.js` (about line 612) | `computeBounds` | the walk from `cellYOffset` to the target row (`yOf(row) - yOf(cellYOffset)`) |
| `internal/data-grid/render/data-grid-render.blit.js` (about line 17) | `blitLastFrame` | the `deltaY` sum (`yOf(maxY) - yOf(minY)`) |

A fifth hunk is not about row heights (M20, tle-kbu.45.3). When content is taller than the browser's
33,554,400 px cap, `InfiniteScroller.onScroll` (`internal/scrolling-data-grid/infinite-scroller.js`)
re-syncs the virtual Y from the scroll percentage whenever one scroll event moves more than 2,000
px. In a fast wheel fling a late frame makes the next event carry two frames of delta, and the view
jumped by thousands of rows. The hunk records the time of the last `wheel` event (an `onWheel` on the
scroll region) and skips the percentage re-sync for large deltas while wheel events are arriving (150
ms window). Scrollbar drags and keys have no wheel event, so they re-sync as before. The app's own
`scrollTop` writes (`GlideGrid.scrollRowIntoView`: Go to Line, next match, selection moves) can land
while trackpad momentum is still delivering wheel events, so they mark the scroller with
`el.__tleProgrammaticAt = performance.now()` first, and a write within 250 ms of that mark always
re-syncs from the percentage (tle-kbu.65.4). The edge rule (`newY` at 0 or at the end) is unchanged. `ui/tests/unit/glide-scroller-patch.test.tsx`
covers it.

Without `.index`, every branch falls through to Glide's original code, so a plain `rowHeight`
number or function behaves as before. One behavior differs by design: for a target row above
`cellYOffset`, Glide's original `computeBounds` loop sums `rowHeight` over the wrong rows (it
starts at `cellYOffset` and stops before `row + 1`, an off-by-one that only shows with variable
heights). The index path returns the exact distance.

## Checks

- `ui/tests/unit/glide-rowheight.test.tsx` renders Glide at 2M rows, scrolls, and fails if the
  height function or index is called O(rows) times. It also asserts each patched file carries its
  hook, so a `pnpm install` that drops the patch fails the suite.
- `ui/tests/unit/rowheightindex.test.ts` checks the index against a naive model.
- `ui/tests/unit/glide-patch-results.test.tsx` compares each patched hunk's results with Glide's own
  loops over random sparse tall-row sets: `computeBounds` and `blitLastFrame` are called directly
  (plain row-height function versus one with `.index`, plus a naive sum); `processArgs` and the total
  height run through the real DataEditor, once with each, and every reported visible region, translate,
  and scroll height must match. Mutating a sign (`computeBounds`), zeroing the blit `deltaY`, or starting
  `processArgs` one row late each fail it (checked by hand-applied mutations).

## Upgrading Glide

Rebase the patch and run the M0 gates again (SPEC 3.13):

```sh
pnpm patch @glideapps/glide-data-grid@<new version> --edit-dir <dir>   # apply the four hunks by hand
pnpm patch-commit <dir>
```

Only `dist/esm` is patched. The CJS build (`dist/cjs`) is not loaded by Vite or Vitest.
