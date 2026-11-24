//! tle-kbu.65.10: what tab search and `Contains()` do with the Line and Tag columns today. These
//! tests pin the decision, so changing it is deliberate.
//!
//! Decision (M20): the search matcher reads typed store columns. Line and Tag are page columns the
//! engine adds, with no value in the materialized row and no entry in the query schema, so neither is
//! searched, and `Contains([Line], ...)` matches nothing; `[Line] = 5` and the Tag filter work through
//! SQL. TLE's find panel is a DevExpress find panel over the visible columns' display text, so it very
//! likely matches Line (HIGH for the mechanism, not byte-verified) and may match Tag as "True"/"False"
//! (LOW: `RE-FINDINGS.md` item on check-box display text). That is a departure to close in v0.2 with a
//! planner schema that carries Line and Tag and their layout visibility; the Q8 Windows run settles Tag.

mod common;

use common::*;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::{
    CompareOp, FilterNode, FindCondition, FindMode, FindParser, FindQuery, Value, ViewState,
};

fn csv() -> Vec<u8> {
    // No cell holds a 5 or the word false; Line 5 is the fifth data row.
    b"K,V\r\naa,1\r\nbb,2\r\ncc,3\r\ndd,4\r\nee,6\r\nff,7\r\n".to_vec()
}

fn find(text: &str) -> ViewState {
    ViewState {
        find: Some(FindQuery {
            text: text.into(),
            mode: FindMode::Filter,
            condition: FindCondition::Contains,
            parser: FindParser::Exact,
        }),
        ..ViewState::default()
    }
}

#[test]
fn tab_search_does_not_match_the_line_or_tag_columns_yet() {
    let e = env();
    let p = e.write("t.csv", &csv());
    let (id, _) = e.open(&p);
    assert_eq!(e.engine.set_view_state(id, find("5")).unwrap().row_count, 0);
    assert_eq!(
        e.engine
            .set_view_state(id, find("false"))
            .unwrap()
            .row_count,
        0
    );
    // A typed cell still matches, so the zero above is the Line and Tag columns, not the search.
    assert_eq!(e.engine.set_view_state(id, find("6")).unwrap().row_count, 1);
}

#[test]
fn contains_on_line_matches_nothing_but_equals_on_line_works() {
    let e = env();
    let p = e.write("t.csv", &csv());
    let (id, _) = e.open(&p);
    let col = || {
        Box::new(FilterNode::Column {
            name: "Line".into(),
        })
    };
    let contains = ViewState {
        filter: Some(FilterNode::Function {
            name: "Contains".into(),
            args: vec![
                FilterNode::Column {
                    name: "Line".into(),
                },
                FilterNode::Literal {
                    value: Value::Text("5".into()),
                },
            ],
        }),
        ..ViewState::default()
    };
    assert_eq!(e.engine.set_view_state(id, contains).unwrap().row_count, 0);
    let equals = ViewState {
        filter: Some(FilterNode::Compare {
            cmp: CompareOp::Eq,
            left: col(),
            right: Box::new(FilterNode::Literal {
                value: Value::Int64(5),
            }),
        }),
        ..ViewState::default()
    };
    assert_eq!(e.engine.set_view_state(id, equals).unwrap().row_count, 1);
}
