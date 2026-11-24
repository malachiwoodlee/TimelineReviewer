//! Group order vectors from the real Timeline Explorer v2026.10.0 (grouped ascending by a text
//! column), adjusted for departure D-30: digits inside a value now compare by number, where
//! Timeline Explorer compares them as characters. TLE put `00250861-0827` before
//! `003-000-altlbrd.example.org` and `005-000-4iq05rp.example.org` last; here the leading
//! numbers order by value (0, 1, 1, 3, 5, 4572, 4668, 4668, 250861), and everything else (the
//! empty value first, punctuation, case, `004668-m` before `004668-M`) is unchanged. The
//! planner's group SQL must return these values in exactly this order. Synthetic values only.

mod common;

use common::*;
use timeline_reviewer_core::{ColumnType, FileId, GroupSpec, SortDirection, SortSpec, ViewState};
use timeline_reviewer_query::{Clock, ColumnDef, PlanContext, Schema, plan};

const TLE_ORDER: [&str; 13] = [
    "",
    " abc-fso-008",
    "'--Lenovo-PC",
    "'-016869515053",
    "000aaa2a1aaa",
    "001-000-4abcd9v.example.org",
    "001-000-idu1udv.example.org",
    "003-000-altlbrd.example.org",
    "005-000-4iq05rp.example.org",
    "004572-m",
    "004668-m",
    "004668-M",
    "00250861-0827",
];

fn groups(vals: &[Option<&str>], desc: bool) -> Vec<Option<String>> {
    let schema = Schema::new(vec![ColumnDef::new("Host_Name", ColumnType::Text)]);
    let conn = bare();
    conn.execute_batch("CREATE TABLE f1(line UINTEGER, \"Host_Name\" VARCHAR)")
        .unwrap();
    for (i, v) in vals.iter().enumerate() {
        conn.execute(
            "INSERT INTO f1 VALUES (?, ?)",
            duckdb::params![i as u32 + 1, v],
        )
        .unwrap();
    }
    let cx = PlanContext {
        file: FileId(1),
        generation: 1,
        schema: &schema,
        clock: Clock::new(now()),
        date_format: "yyyy-MM-dd HH:mm:ss.fffffff",
        custom_sort: &[],
        sort_keys: &[],
    };
    let view = ViewState {
        groups: vec![GroupSpec("Host_Name".into())],
        sort: if desc {
            vec![SortSpec {
                field: "Host_Name".into(),
                direction: SortDirection::Descending,
            }]
        } else {
            vec![]
        },
        ..ViewState::default()
    };
    let p = plan(&view, &cx).unwrap();
    let mut stmt = conn.prepare(&p.group_sql[0]).unwrap();
    stmt.query_map(duckdb::params_from_iter(p.duck_params()), |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn shuffled() -> Vec<Option<&'static str>> {
    // Deterministic scramble; every value twice so counts do not matter.
    let mut v: Vec<Option<&str>> = TLE_ORDER
        .iter()
        .chain(TLE_ORDER.iter())
        .map(|s| Some(*s))
        .collect();
    v.rotate_left(7);
    v.reverse();
    v
}

#[test]
fn ascending_group_sql_matches_tle_order() {
    let got = groups(&shuffled(), false);
    let want: Vec<Option<String>> = TLE_ORDER.iter().map(|s| Some(s.to_string())).collect();
    assert_eq!(got, want);
}

#[test]
fn descending_group_sql_is_the_exact_reverse() {
    let got = groups(&shuffled(), true);
    let want: Vec<Option<String>> = TLE_ORDER
        .iter()
        .rev()
        .map(|s| Some(s.to_string()))
        .collect();
    assert_eq!(got, want);
}

/// Report: where NULL lands relative to the empty string. NULLS FIRST ascending, NULLS LAST
/// descending; the empty string sorts as the lowest key and stays a separate group.
#[test]
fn null_and_empty_string_are_separate_groups() {
    let mut vals = shuffled();
    vals.push(None);
    let asc = groups(&vals, false);
    assert_eq!(asc[0], None);
    assert_eq!(asc[1], Some(String::new()));
    assert_eq!(asc.len(), 14);
    let desc = groups(&vals, true);
    assert_eq!(desc[13], None);
    assert_eq!(desc[12], Some(String::new()));
}
