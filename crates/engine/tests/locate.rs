//! `locate_line` (Go to line #, G-16 and X10) and `log_message` (the shell's own Messages lines).

mod common;

use common::*;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::{GroupSpec, MessageLevel, SortDirection, SortSpec, ViewState};

fn sorted_desc() -> ViewState {
    ViewState {
        sort: vec![SortSpec {
            field: "V".into(),
            direction: SortDirection::Descending,
        }],
        ..ViewState::default()
    }
}

#[test]
fn locate_line_follows_the_sort_and_reports_hidden_lines() {
    let e = env();
    let p = e.write("l.csv", b"K,V\r\na,1\r\nb,2\r\na,3\r\nb,4\r\n");
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    assert_eq!(e.engine.locate_line(id, r.generation, 3).unwrap(), Some(2));
    assert_eq!(e.engine.locate_line(id, r.generation, 99).unwrap(), None);
    // V descending: Line 4 (V=4) is the first row, Line 1 the last.
    let r = e.engine.set_view_state(id, sorted_desc()).unwrap();
    assert_eq!(e.engine.locate_line(id, r.generation, 4).unwrap(), Some(0));
    assert_eq!(e.engine.locate_line(id, r.generation, 1).unwrap(), Some(3));
    // An old generation is stale.
    let old = r.generation;
    let r2 = e.engine.set_view_state(id, ViewState::default()).unwrap();
    assert!(r2.generation > old);
    assert!(e.engine.locate_line(id, old, 1).is_err());
}

#[test]
fn locate_line_under_a_collapsed_group_is_none() {
    let e = env();
    let p = e.write("g.csv", b"K,V\r\na,1\r\nb,2\r\na,3\r\n");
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
    // Collapsed groups: two group rows, no data rows.
    assert_eq!(r.row_count, 2);
    assert_eq!(e.engine.locate_line(id, r.generation, 1).unwrap(), None);
    let r = e
        .engine
        .set_all_groups_expanded(id, r.generation, true)
        .unwrap();
    // Group a (Lines 1 and 3) first, then group b: rows are a, 1, 3, b, 2.
    assert_eq!(e.engine.locate_line(id, r.generation, 1).unwrap(), Some(1));
    assert_eq!(e.engine.locate_line(id, r.generation, 3).unwrap(), Some(2));
    assert_eq!(e.engine.locate_line(id, r.generation, 2).unwrap(), Some(4));
}

#[test]
fn log_message_reaches_the_window_text_and_the_sink() {
    let e = env();
    let sink = VecSink::default();
    e.engine.log_message(
        &sink,
        MessageLevel::Info,
        "TimelineReviewer v0 ready!".into(),
    );
    let text = e.engine.flush_messages();
    assert!(
        text.contains("[Information]: TimelineReviewer v0 ready!"),
        "{text}"
    );
    assert_eq!(sink.logs().len(), 1);
}

#[test]
fn next_tagged_wraps_skips_groups_and_follows_sort_and_filter() {
    use timeline_reviewer_core::{CompareOp, FilterNode, Value};
    let e = env();
    let p = e.write("t.csv", b"K,V\r\na,1\r\nb,2\r\na,3\r\nb,4\r\na,5\r\n");
    let (id, _) = e.open(&p);
    let next = |g: u64, after: Option<u64>| e.engine.next_tagged(id, g, after).unwrap();
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    // Nothing tagged: no move.
    assert_eq!(next(r.generation, None), None);
    assert_eq!(next(r.generation, Some(2)), None);
    e.engine.set_tags(id, &[2, 4], true).unwrap();
    // Rows are Lines - 1: tagged rows 1 and 3.
    assert_eq!(next(r.generation, None), Some(1));
    assert_eq!(next(r.generation, Some(1)), Some(3));
    assert_eq!(next(r.generation, Some(3)), Some(1)); // wraps to the top
    assert_eq!(next(r.generation, Some(99)), Some(1)); // past the end wraps too
    // Only the focused row is tagged: the wrap returns it.
    e.engine.set_tags(id, &[4], false).unwrap();
    assert_eq!(next(r.generation, Some(1)), Some(1));
    e.engine.set_tags(id, &[4], true).unwrap();
    // V descending: Lines 5, 4, 3, 2, 1, so the tagged Lines 4 and 2 sit at rows 1 and 3.
    let r = e.engine.set_view_state(id, sorted_desc()).unwrap();
    e.engine.set_tags(id, &[2], false).unwrap();
    e.engine.set_tags(id, &[1], true).unwrap();
    // Tagged Lines 4 and 1 are rows 1 and 4.
    assert_eq!(next(r.generation, None), Some(1));
    assert_eq!(next(r.generation, Some(1)), Some(4));
    assert_eq!(next(r.generation, Some(4)), Some(1));
    // A filter hides Line 4 (V > 4 keeps only Line 5): its view has no tagged row.
    let v = ViewState {
        filter: Some(FilterNode::Compare {
            cmp: CompareOp::Gt,
            left: Box::new(FilterNode::Column {
                name: "__line".into(),
            }),
            right: Box::new(FilterNode::Literal {
                value: Value::Int64(3),
            }),
        }),
        ..ViewState::default()
    };
    let r = e.engine.set_view_state(id, v).unwrap();
    // Lines 4 and 5 show at rows 0 and 1; Line 4 is tagged.
    assert_eq!(next(r.generation, None), Some(0));
    assert_eq!(next(r.generation, Some(0)), Some(0));
    // Stale generation.
    let old = r.generation;
    e.engine.set_view_state(id, ViewState::default()).unwrap();
    assert!(e.engine.next_tagged(id, old, None).is_err());
}

#[test]
fn next_tagged_skips_group_rows() {
    let e = env();
    let p = e.write("g2.csv", b"K,V\r\na,1\r\nb,2\r\na,3\r\n");
    let (id, _) = e.open(&p);
    e.engine.set_tags(id, &[3], true).unwrap();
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
    // Collapsed: only group rows, so nothing matches.
    assert_eq!(e.engine.next_tagged(id, r.generation, None).unwrap(), None);
    let r = e
        .engine
        .set_all_groups_expanded(id, r.generation, true)
        .unwrap();
    // Rows: a, 1, 3, b, 2: Line 3 is row 2; the group row at 0 never matches.
    assert_eq!(
        e.engine.next_tagged(id, r.generation, None).unwrap(),
        Some(2)
    );
    assert_eq!(
        e.engine.next_tagged(id, r.generation, Some(2)).unwrap(),
        Some(2)
    );
}

#[test]
fn next_tagged_on_a_large_view_returns_at_the_first_hit() {
    // 300k rows; the next tagged row is 7 rows after the focus. The scan is O(distance), so the
    // cost does not depend on the file size; the worst case (nothing tagged) is timed too.
    let e = env();
    let mut csv = String::from("K,V\r\n");
    let n = 300_000u32;
    for i in 1..=n {
        csv.push_str(&format!("a,{i}\r\n"));
    }
    let p = e.write("big.csv", csv.as_bytes());
    let (id, _) = e.open(&p);
    let by_line_desc = ViewState {
        sort: vec![SortSpec {
            field: "Line".into(),
            direction: SortDirection::Descending,
        }],
        ..ViewState::default()
    };
    let r = e.engine.set_view_state(id, by_line_desc).unwrap();
    // Descending by Line: row r shows Line n - r. Tag the Lines at rows 150_000 and 150_007.
    e.engine
        .set_tags(id, &[n - 150_000, n - 150_007], true)
        .unwrap();
    let t = std::time::Instant::now();
    let near = e
        .engine
        .next_tagged(id, r.generation, Some(150_000))
        .unwrap();
    let near_t = t.elapsed();
    assert_eq!(near, Some(150_007));
    e.engine
        .set_tags(id, &[n - 150_000, n - 150_007], false)
        .unwrap();
    let t = std::time::Instant::now();
    let none = e
        .engine
        .next_tagged(id, r.generation, Some(150_000))
        .unwrap();
    let worst_t = t.elapsed();
    assert_eq!(none, None);
    eprintln!("next_tagged on {n} rows: 7 rows away {near_t:?}, nothing tagged {worst_t:?}");
    assert!(near_t.as_millis() < 100 && worst_t.as_millis() < 1000);
}
