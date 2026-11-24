//! Group order and label vectors from the real Timeline Explorer v2026.10.0, grouped ascending
//! by a text column, adjusted for departure D-30: digits inside a value compare by number, so
//! `00250861-0827` (250861) now follows `004668-M` and `003-...` and `005-...` precede
//! `004572-m`. Synthetic values only.

mod common;

use common::*;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::{GroupSpec, ViewState};

/// (value, rows) in TLE's group order. The empty value comes first; "004668-m" and
/// "004668-M" are separate groups.
const VECTORS: [(&str, usize); 13] = [
    ("", 2535),
    (" abc-fso-008", 2),
    ("'--Lenovo-PC", 1),
    ("'-016869515053", 3),
    ("000aaa2a1aaa", 1),
    ("001-000-4abcd9v.example.org", 4),
    ("001-000-idu1udv.example.org", 1),
    ("003-000-altlbrd.example.org", 2),
    ("005-000-4iq05rp.example.org", 1),
    ("004572-m", 1),
    ("004668-m", 5),
    ("004668-M", 2),
    ("00250861-0827", 1),
];

#[test]
fn grouping_matches_tle_order_labels_and_counts() {
    let e = env();
    let mut csv = String::from("Host_Name,V\r\n");
    // Interleave and reverse so the order cannot come from file order.
    let mut rows: Vec<&str> = Vec::new();
    for (v, n) in VECTORS.iter().rev() {
        rows.extend(std::iter::repeat_n(*v, *n));
    }
    rows.sort_by_key(|v| v.len() % 7);
    for v in rows {
        let q = if v.is_empty() {
            String::new()
        } else {
            format!("\"{v}\"")
        };
        csv.push_str(&format!("{q},1\r\n"));
    }
    let p = e.write("hosts.csv", csv.as_bytes());
    let (id, _) = e.open(&p);
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                groups: vec![GroupSpec("Host_Name".into())],
                ..ViewState::default()
            },
        )
        .unwrap();
    assert_eq!((r.row_count, r.group_count), (13, 13));
    let pg = page(&e.engine, id, r.generation, 0, 20, &["V"]);
    assert_eq!(pg.kinds, [1; 13]);
    let want: Vec<String> = VECTORS
        .iter()
        .map(|(v, n)| {
            let c = if *n >= 1000 {
                format!("{},{:03}", n / 1000, n % 1000)
            } else {
                n.to_string()
            };
            format!("Host_Name: {v}  (Count: {c})")
        })
        .collect();
    assert_eq!(pg.labels, want);
    assert_eq!(pg.labels[0], "Host_Name:   (Count: 2,535)");
}
