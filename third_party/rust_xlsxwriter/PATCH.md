# rust_xlsxwriter 0.102.0, patched

Upstream: https://github.com/jmcnamara/rust_xlsxwriter, crates.io `rust_xlsxwriter` 0.102.0
(MIT OR Apache-2.0; `LICENSE_MIT` and `LICENSE_Apache2.0` are kept unchanged).
The root `Cargo.toml` points at this directory through `[patch.crates-io]`, so
`crates/export` keeps `rust_xlsxwriter = "=0.102.0"` and builds against this copy.

## What this copy changes

Two edits in `src/worksheet.rs`, 12 added lines, nothing removed. Each is marked
`PATCH(timeline-reviewer)`.

1. `write_constant_table_row` (the `<row>` writer used in `constant_memory` mode) now writes
   `outlineLevel` and `collapsed`. The standard writer (`write_table_row`) already did.
2. `flush_data_row` removes a row's `RowOptions` from `changed_rows` once the row is written.
   `group_rows` stores one `RowOptions` per grouped row in `changed_rows`, and constant-memory
   mode never dropped them, so a 1M-row grouped export kept 1M entries (each holds an
   `Option<Format>`). The writer itself never reads a flushed row's options again, but three
   other readers still look rows up in `changed_rows` by number: `row_pixel_height` (sizes an image
   or chart anchored at a row), `unhide_row`, and `row_col_format` (merges a row format with a
   column format). For a row that is already flushed, they now see no options: the default
   height, no hidden flag, no row format. The export crate calls none of them on a flushed
   row (it writes rows in order and inserts no images or charts), and the grouped-export test
   below checks the output. A caller that inserts an object at an earlier row after flushing it
   would get a default-height anchor, so keep the patch's reach in mind before using this copy
   for anything else.

Other changes to the copy, none to library code: `Cargo.toml` lost its 565 `[[example]]`
targets (the `examples/` directory is not vendored, 2.8 MB), and `tests/` was already excluded
from the published crate. `src/`, `benches/`, `CHANGELOG.md`, and `README.md` are as published.

## Why

SPEC E-05: a grouped view exports as XLSX outline groups (`outlineLevel` on each row), and
SPEC P14 and the M7 memory bar need exports to stream. Upstream's constant-memory mode
computes the row's outline level in `set_grouped_row` and then leaves it out of the XML, so
before this patch the only way to get outlines was the in-memory worksheet (hundreds of MB at
1M rows).

Measured with `crates/export/tests/export.rs::grouped_1m_rows_x_10_streams_under_100_mib`
(release, 1M rows x 10 columns, levels 0,1,2,3,3 repeating): 4.1 MiB peak RSS, 6.7 s. The same
test checks 200,000 / 200,000 / 400,000 rows at levels 1 / 2 / 3 and `outlineLevelRow="3"`.

## Upstream PR candidate

Yes, as one small PR with two commits: (a) "constant_memory: write outlineLevel and collapsed
on `<row>`", plus a test comparing a grouped constant-memory file with the standard one;
(b) "constant_memory: release row options after flushing a row". Not yet filed. When upstream
releases both, delete this directory, the `[patch.crates-io]` entry in the root `Cargo.toml`,
and bump the pinned version in `crates/export/Cargo.toml`.

## Re-vendoring

```
cp -R ~/.cargo/registry/src/*/rust_xlsxwriter-<version>/{src,benches,LICENSE_MIT,LICENSE_Apache2.0,README.md,CHANGELOG.md} third_party/rust_xlsxwriter/
```

Strip the `[[example]]` blocks from the copied `Cargo.toml`, then re-apply the two edits by
searching for `PATCH(timeline-reviewer)` in the old copy.

## License of this copy

`rust_xlsxwriter` is dual licensed `MIT OR Apache-2.0` (Copyright John McNamara). `LICENSE_MIT` and
`LICENSE_Apache2.0` stay in this directory unchanged, and both ship in the app's notices
(`THIRD-PARTY-NOTICES.md`). This copy is **modified**: the two `PATCH(timeline-reviewer)` edits in
`src/worksheet.rs` described above, and the removed `[[example]]` targets in `Cargo.toml`. Per
Apache-2.0 section 4(b), that is the prominent notice that the files were changed. Any further change
to this directory belongs in the list above.
