//! M20: `toggle_tags` flips the tag of view rows by row range, in Rust (select-all on 2M rows).

mod common;

use common::*;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::ipc::IpcError;
use timeline_reviewer_core::{GroupSpec, SortDirection, SortSpec, ViewState};

fn csv(rows: usize) -> Vec<u8> {
    let mut s = String::from("K,V\r\n");
    for i in 0..rows {
        s.push_str(&format!("k{},{}\r\n", i % 7, i));
    }
    s.into_bytes()
}

#[test]
fn flips_each_row_on_its_own_and_merges_overlapping_ranges() {
    let e = env();
    let p = e.write("t.csv", &csv(10));
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    // Rows 0..=3 are Lines 1..=4.
    assert_eq!(
        e.engine.toggle_tags(id, r.generation, &[(0, 3)]).unwrap(),
        4
    );
    assert_eq!(e.engine.tagged_lines(id).unwrap(), [1, 2, 3, 4]);
    // A mixed selection swaps (X3): rows 2 and 3 untag, rows 4 and 5 tag. The overlapping ranges
    // are one run, so no row flips twice.
    assert_eq!(
        e.engine
            .toggle_tags(id, r.generation, &[(2, 4), (3, 5)])
            .unwrap(),
        4
    );
    assert_eq!(e.engine.tagged_lines(id).unwrap(), [1, 2, 5, 6]);
    // Rows past the end are clipped, and an empty range list changes nothing.
    assert_eq!(
        e.engine.toggle_tags(id, r.generation, &[(8, 99)]).unwrap(),
        2
    );
    assert_eq!(e.engine.toggle_tags(id, r.generation, &[]).unwrap(), 0);
    assert_eq!(e.engine.tagged_lines(id).unwrap(), [1, 2, 5, 6, 9, 10]);
}

#[test]
fn rows_resolve_through_the_views_sort_not_file_order() {
    let e = env();
    let p = e.write("t.csv", &csv(10));
    let (id, _) = e.open(&p);
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                sort: vec![SortSpec {
                    field: "__line".into(),
                    direction: SortDirection::Descending,
                }],
                ..ViewState::default()
            },
        )
        .unwrap();
    // The first two view rows are the last two Lines.
    e.engine.toggle_tags(id, r.generation, &[(0, 1)]).unwrap();
    assert_eq!(e.engine.tagged_lines(id).unwrap(), [9, 10]);
}

#[test]
fn a_stale_generation_changes_nothing() {
    let e = env();
    let p = e.write("t.csv", &csv(10));
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    e.engine
        .set_view_state(
            id,
            ViewState {
                tagged_only: false,
                sort: vec![SortSpec {
                    field: "__line".into(),
                    direction: SortDirection::Descending,
                }],
                ..ViewState::default()
            },
        )
        .unwrap();
    let err = e
        .engine
        .toggle_tags(id, r.generation, &[(0, 9)])
        .unwrap_err();
    assert!(matches!(err, IpcError::StaleGeneration), "{err:?}");
    assert!(e.engine.tagged_lines(id).unwrap().is_empty());
}

#[test]
fn group_rows_are_skipped() {
    let e = env();
    let p = e.write("t.csv", &csv(14));
    let (id, _) = e.open(&p);
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                groups: vec![GroupSpec("K".into())],
                ..ViewState::default()
            },
        )
        .unwrap();
    // Collapsed: 7 group rows and no data rows, so nothing can be tagged.
    assert_eq!(
        e.engine.toggle_tags(id, r.generation, &[(0, 6)]).unwrap(),
        0
    );
    let x = e
        .engine
        .set_all_groups_expanded(id, r.generation, true)
        .unwrap();
    let total = x.row_count;
    assert_eq!(total, 7 + 14);
    // Every data row tags; every group row stays as it is.
    assert_eq!(
        e.engine
            .toggle_tags(id, x.generation, &[(0, total - 1)])
            .unwrap(),
        14
    );
    assert_eq!(e.engine.tagged_lines(id).unwrap().len(), 14);
}

#[test]
fn a_big_flip_rewrites_the_store_table_and_the_tagged_only_view_agrees() {
    let e = env();
    let rows = 70_000;
    let p = e.write("big.csv", &csv(rows));
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    assert_eq!(
        e.engine
            .toggle_tags(id, r.generation, &[(0, rows as u64 - 1)])
            .unwrap(),
        rows as u64
    );
    let only = ViewState {
        tagged_only: true,
        ..ViewState::default()
    };
    // The tagged-only view reads the store's table, not the bitset.
    assert_eq!(
        e.engine.set_view_state(id, only.clone()).unwrap().row_count,
        rows as u64
    );
    // Select-all again: everything untags, and the store table is empty.
    let all = e.engine.set_view_state(id, ViewState::default()).unwrap();
    assert_eq!(
        e.engine
            .toggle_tags(id, all.generation, &[(0, rows as u64 - 1)])
            .unwrap(),
        rows as u64
    );
    assert!(e.engine.tagged_lines(id).unwrap().is_empty());
    assert_eq!(e.engine.set_view_state(id, only).unwrap().row_count, 0);
}

/// tle-kbu.65.3: a view with no rows has nothing to flip; a range at row 0 must not index into it.
#[test]
fn an_empty_view_changes_nothing_and_does_not_panic() {
    use timeline_reviewer_core::{FindCondition, FindMode, FindParser, FindQuery};
    let e = env();
    let p = e.write("t.csv", &csv(10));
    let (id, _) = e.open(&p);
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                find: Some(FindQuery {
                    text: "nomatchzzz".into(),
                    mode: FindMode::Filter,
                    condition: FindCondition::Contains,
                    parser: FindParser::Exact,
                }),
                ..ViewState::default()
            },
        )
        .unwrap();
    assert_eq!(r.row_count, 0);
    assert_eq!(
        e.engine.toggle_tags(id, r.generation, &[(0, 0)]).unwrap(),
        0
    );
    assert_eq!(
        e.engine.toggle_tags(id, r.generation, &[(0, 99)]).unwrap(),
        0
    );
    assert!(e.engine.tagged_lines(id).unwrap().is_empty());
}
