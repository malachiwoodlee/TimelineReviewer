//! Engine behavior on small files: load, schema, views, pages, search, groups, tags, tall
//! rows, export, messages, and one fixture per file family.

mod common;

use common::*;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::ipc::{FetchTallRowsRequest, IpcError, decode_tall_rows};
use timeline_reviewer_core::{
    FindCondition, FindMode, FindParser, FindQuery, GroupSpec, SortDirection, SortSpec, ViewState,
};

const GENERIC: &str = "Name,Count,Zone Notes\r\nbeta,10,\"a\nb\nc\"\r\nAlpha,2,x\r\ngamma,33,\"p\nq\"\r\nalpha,4,y\r\n";

fn sort(field: &str, direction: SortDirection) -> SortSpec {
    SortSpec {
        field: field.into(),
        direction,
    }
}

#[test]
fn generic_csv_loads_pages_sorts_and_filters() {
    let e = env();
    let p = e.write("a.csv", GENERIC.as_bytes());
    let (id, sink) = e.open(&p);
    let schema = e.engine.schema(id).unwrap();
    assert_eq!(schema.file_type, "TLEFileGenericCsv.GenericCsv");
    let names: Vec<&str> = schema.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Line", "Tag", "Name", "Count", "Zone Notes"]);
    let logs = sink.logs();
    // A time-zone note may precede the Loading line when TZ is unset (Linux containers). Skip
    // that one note; any other message before Loading fails the test.
    let first = logs.iter().find(|l| !l.starts_with("Time zone "));
    assert!(first.is_some_and(|l| l.starts_with("Loading ")), "{logs:?}");
    assert!(
        logs.iter()
            .any(|l| l.starts_with("Found plugin with description ")),
        "{logs:?}"
    );

    let ready = e.engine.set_view_state(id, ViewState::default()).unwrap();
    assert_eq!((ready.row_count, ready.group_count), (4, 0));
    let pg = page(
        &e.engine,
        id,
        ready.generation,
        0,
        256,
        &["Line", "Name", "Count"],
    );
    assert_eq!(pg.cells[1], ["beta", "Alpha", "gamma", "alpha"]);
    assert_eq!(pg.cells[0], ["1", "2", "3", "4"]);

    // Text sort: collation order, Alpha before alpha (key build runs on first use).
    let v = ViewState {
        sort: vec![sort("Name", SortDirection::Ascending)],
        ..ViewState::default()
    };
    let r = e.engine.set_view_state(id, v).unwrap();
    let pg = page(&e.engine, id, r.generation, 0, 10, &["Name"]);
    assert_eq!(
        pg.cells[0]
            .iter()
            .map(|s| s.to_lowercase())
            .collect::<Vec<_>>(),
        ["alpha", "alpha", "beta", "gamma"]
    );

    // A stale generation is rejected.
    let stale = e
        .engine
        .fetch_page(timeline_reviewer_core::ipc::FetchPageRequest {
            file_id: id,
            generation: ready.generation,
            start: 0,
            count: 1,
            columns: vec![],
        });
    assert_eq!(stale, Err(IpcError::StaleGeneration));
}

#[test]
fn filter_mode_search_and_highlight() {
    let e = env();
    let p = e.write("a.csv", GENERIC.as_bytes());
    let (id, _) = e.open(&p);
    let find = |mode| FindQuery {
        text: "ALPHA".into(),
        mode,
        condition: FindCondition::Contains,
        parser: FindParser::Exact,
    };
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                find: Some(find(FindMode::Filter)),
                ..ViewState::default()
            },
        )
        .unwrap();
    assert_eq!(r.row_count, 2);
    let pg = page(&e.engine, id, r.generation, 0, 10, &["Name"]);
    assert_eq!(pg.cells[0], ["Alpha", "alpha"]);
    // Filter mode marks the matched span in the rows it keeps (S-14).
    assert_eq!(pg.highlights[0].len(), 10);
    assert_eq!(pg.highlights[1].len(), 10);
    // Highlight mode keeps every row and reports spans (column 0, start 0, length 5).
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                find: Some(find(FindMode::Highlight)),
                ..ViewState::default()
            },
        )
        .unwrap();
    assert_eq!(r.row_count, 4);
    let pg = page(&e.engine, id, r.generation, 0, 10, &["Name"]);
    let span = |h: &Vec<u8>| {
        h.chunks(10)
            .map(|c| {
                (
                    u16::from_le_bytes([c[0], c[1]]),
                    u32::from_le_bytes(c[2..6].try_into().unwrap()),
                    u32::from_le_bytes(c[6..10].try_into().unwrap()),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(span(&pg.highlights[1]), [(0, 0, 5)]);
    assert!(pg.highlights[0].is_empty());
}

/// S-05: search covers the visible columns, so showing or hiding a column changes the hits.
#[test]
fn search_follows_the_visible_columns() {
    let e = env();
    let p = e.write("a.csv", GENERIC.as_bytes());
    let (id, _) = e.open(&p);
    let rows = |e: &common::Env| {
        e.engine
            .set_view_state(
                id,
                ViewState {
                    find: Some(FindQuery {
                        text: "q".into(),
                        mode: FindMode::Filter,
                        condition: FindCondition::Contains,
                        parser: FindParser::Mixed,
                    }),
                    ..ViewState::default()
                },
            )
            .unwrap()
            .row_count
    };
    let names = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(rows(&e), 1, "the Zone Notes cell of one row holds a q");
    e.engine
        .set_visible_columns(id, &names(&["Name", "Count"]))
        .unwrap();
    assert_eq!(rows(&e), 0, "hidden columns are not searched");
    e.engine
        .set_visible_columns(id, &names(&["name", "ZONE NOTES"]))
        .unwrap();
    assert_eq!(rows(&e), 1, "a shown column is searched again");
}

/// S-03: F3 and Shift+F3 step through the matching rows of a Search-mode view and wrap.
#[test]
fn next_match_steps_through_highlight_hits() {
    let e = env();
    let p = e.write("a.csv", GENERIC.as_bytes());
    let (id, _) = e.open(&p);
    let find = |mode| FindQuery {
        text: "ALPHA".into(),
        mode,
        condition: FindCondition::Contains,
        parser: FindParser::Exact,
    };
    let view = |mode| ViewState {
        find: Some(find(mode)),
        ..ViewState::default()
    };
    let g = e
        .engine
        .set_view_state(id, view(FindMode::Highlight))
        .unwrap()
        .generation;
    let next = |from: Option<u64>, back: bool| e.engine.next_match(id, g, from, back).unwrap();
    // Matches sit on view rows 1 and 3.
    assert_eq!(next(None, false), Some(1));
    assert_eq!(next(Some(1), false), Some(3));
    assert_eq!(next(Some(3), false), Some(1), "wraps to the first hit");
    assert_eq!(next(None, true), Some(3));
    assert_eq!(next(Some(3), true), Some(1));
    assert_eq!(next(Some(1), true), Some(3), "wraps to the last hit");
    // A Filter-mode view has nothing to step through.
    let g = e
        .engine
        .set_view_state(id, view(FindMode::Filter))
        .unwrap()
        .generation;
    assert_eq!(e.engine.next_match(id, g, None, false).unwrap(), None);
    // A stale generation is refused.
    assert_eq!(
        e.engine.next_match(id, g - 1, None, false),
        Err(IpcError::StaleGeneration)
    );
}

#[test]
fn groups_flatten_and_expand() {
    let e = env();
    let p = e.write("g.csv", b"K,V\r\na,1\r\nb,2\r\na,3\r\nb,4\r\nc,5\r\n");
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
    // Three collapsed groups.
    assert_eq!((r.row_count, r.group_count), (3, 3));
    let pg = page(&e.engine, id, r.generation, 0, 10, &["V"]);
    assert_eq!(pg.kinds, [1, 1, 1]);
    assert_eq!(
        pg.labels,
        ["K: a  (Count: 2)", "K: b  (Count: 2)", "K: c  (Count: 1)"]
    );
    let r2 = e
        .engine
        .set_all_groups_expanded(id, r.generation, true)
        .unwrap();
    assert_eq!(r2.row_count, 8);
    assert!(r2.generation > r.generation);
    let pg = page(&e.engine, id, r2.generation, 0, 10, &["V"]);
    assert_eq!(pg.kinds, [1, 0, 0, 1, 0, 0, 1, 0]);
    assert_eq!(pg.cells[0], ["", "1", "3", "", "2", "4", "", "5"]);
    // Closing one group removes its rows.
    let r3 = e
        .engine
        .set_group_expanded(id, r2.generation, 0, false)
        .unwrap();
    assert_eq!(r3.row_count, 6);
    // A new view keeps the open groups that still exist.
    let r4 = e
        .engine
        .set_view_state(
            id,
            ViewState {
                groups: vec![GroupSpec("K".into())],
                ..ViewState::default()
            },
        )
        .unwrap();
    assert_eq!(r4.row_count, 6);
}

#[test]
fn nested_groups() {
    let e = env();
    let p = e.write("n.csv", b"A,B\r\nx,1\r\nx,2\r\ny,1\r\nx,1\r\n");
    let (id, _) = e.open(&p);
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                groups: vec![GroupSpec("A".into()), GroupSpec("B".into())],
                ..ViewState::default()
            },
        )
        .unwrap();
    assert_eq!(r.group_count, 5); // x, y, and x/1, x/2, y/1
    let r = e
        .engine
        .set_all_groups_expanded(id, r.generation, true)
        .unwrap();
    assert_eq!(r.row_count, 5 + 4);
    let pg = page(&e.engine, id, r.generation, 0, 20, &["B"]);
    assert_eq!(pg.depths[0], 0);
    assert_eq!(pg.depths[1], 1);
    assert_eq!(pg.depths[2], 2); // data rows sit at the group depth
}

#[test]
fn a_group_row_opens_and_closes_by_its_view_row() {
    let e = env();
    let p = e.write("g.csv", b"K,V\r\na,1\r\nb,2\r\na,3\r\nb,4\r\nc,5\r\n");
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
    // Open group b (view row 1): a, b, its two rows, c.
    let open = e
        .engine
        .set_group_expanded_at(id, r.generation, 1, true)
        .unwrap();
    assert_eq!(open.row_count, 5);
    let pg = page(&e.engine, id, open.generation, 0, 10, &["V"]);
    assert_eq!(pg.kinds, [1, 1, 0, 0, 1]);
    assert_eq!(pg.cells[0], ["", "", "2", "4", ""]);
    // A data row is not a group row, and a stale generation is refused.
    assert!(
        e.engine
            .set_group_expanded_at(id, open.generation, 2, false)
            .is_err()
    );
    assert_eq!(
        e.engine.set_group_expanded_at(id, r.generation, 0, true),
        Err(IpcError::StaleGeneration)
    );
    // Close it again from its row.
    let closed = e
        .engine
        .set_group_expanded_at(id, open.generation, 1, false)
        .unwrap();
    assert_eq!(closed.row_count, 3);
}

#[test]
fn groups_sort_by_their_count_summary() {
    use timeline_reviewer_core::SummarySort;
    let e = env();
    // a x4, b x1, c x2; under a: x 3, y 1.
    let p = e.write(
        "s.csv",
        b"K,L\r\nb,x\r\na,x\r\na,x\r\nc,x\r\na,y\r\na,x\r\nc,y\r\n",
    );
    let (id, _) = e.open(&p);
    let view = |dir: Option<SortDirection>, groups: &[&str]| ViewState {
        groups: groups.iter().map(|g| GroupSpec((*g).into())).collect(),
        group_summary_sort: dir
            .map(|direction| SummarySort {
                field: "K".into(),
                direction,
            })
            .into_iter()
            .collect(),
        ..ViewState::default()
    };
    let labels = |generation: u64, n: u32| page(&e.engine, id, generation, 0, n, &["K"]).labels;
    // By value: a, b, c.
    let r = e.engine.set_view_state(id, view(None, &["K"])).unwrap();
    assert_eq!(
        labels(r.generation, 3),
        ["K: a  (Count: 4)", "K: b  (Count: 1)", "K: c  (Count: 2)"]
    );
    // Count descending: a (4), c (2), b (1). Ascending: b, c, a.
    let r = e
        .engine
        .set_view_state(id, view(Some(SortDirection::Descending), &["K"]))
        .unwrap();
    assert_eq!(
        labels(r.generation, 3),
        ["K: a  (Count: 4)", "K: c  (Count: 2)", "K: b  (Count: 1)"]
    );
    let r = e
        .engine
        .set_view_state(id, view(Some(SortDirection::Ascending), &["K"]))
        .unwrap();
    assert_eq!(
        labels(r.generation, 3),
        ["K: b  (Count: 1)", "K: c  (Count: 2)", "K: a  (Count: 4)"]
    );
    // With a second level, the data rows follow the same group order.
    let r = e
        .engine
        .set_view_state(id, view(Some(SortDirection::Descending), &["K", "L"]))
        .unwrap();
    let r = e
        .engine
        .set_all_groups_expanded(id, r.generation, true)
        .unwrap();
    let pg = page(&e.engine, id, r.generation, 0, 30, &["K", "L"]);
    let heads: Vec<&str> = pg
        .labels
        .iter()
        .zip(&pg.kinds)
        .filter(|(_, k)| **k == 1)
        .map(|(l, _)| l.as_str())
        .collect();
    assert_eq!(
        heads,
        [
            "K: a  (Count: 4)",
            "L: x  (Count: 3)",
            "L: y  (Count: 1)",
            "K: c  (Count: 2)",
            "L: x  (Count: 1)",
            "L: y  (Count: 1)",
            "K: b  (Count: 1)",
            "L: x  (Count: 1)",
        ]
    );
    // Every data row sits under a group of its own value.
    let data: Vec<(&String, &String)> = pg.cells[0]
        .iter()
        .zip(&pg.cells[1])
        .zip(&pg.kinds)
        .filter(|(_, k)| **k == 0)
        .map(|(c, _)| c)
        .collect();
    assert_eq!(data.len(), 7);
    assert_eq!(data[0].0, "a");
    assert_eq!(data[6].0, "b");
}

#[test]
fn tags_and_tagged_only() {
    let e = env();
    let p = e.write("a.csv", GENERIC.as_bytes());
    let (id, _) = e.open(&p);
    e.engine.set_tags(id, &[2, 4], true).unwrap();
    assert_eq!(e.engine.tagged_lines(id).unwrap(), [2, 4]);
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                tagged_only: true,
                ..ViewState::default()
            },
        )
        .unwrap();
    assert_eq!(r.row_count, 2);
    let pg = page(&e.engine, id, r.generation, 0, 10, &["Line"]);
    assert_eq!(pg.lines, [2, 4]);
    assert_eq!(pg.tags, [true, true]);
    e.engine.set_tags(id, &[2], false).unwrap();
    assert_eq!(e.engine.tagged_lines(id).unwrap(), [4]);
}

#[test]
fn tall_rows_for_zone_columns() {
    let e = env();
    let p = e.write("a.csv", GENERIC.as_bytes());
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let bytes = e
        .engine
        .fetch_tall_rows(FetchTallRowsRequest {
            file_id: id,
            generation: r.generation,
            columns: vec!["Zone Notes".into(), "Name".into()],
        })
        .unwrap();
    let cols = decode_tall_rows(&bytes).unwrap();
    assert_eq!(cols[0].rows, [0, 2]);
    assert_eq!(cols[0].lines, [3, 2]);
    assert!(cols[1].rows.is_empty(), "Name is not a Zone column");
    // Sorted descending by Count, positions follow the view.
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                sort: vec![sort("Count", SortDirection::Descending)],
                ..ViewState::default()
            },
        )
        .unwrap();
    let bytes = e
        .engine
        .fetch_tall_rows(FetchTallRowsRequest {
            file_id: id,
            generation: r.generation,
            columns: vec!["Zone Notes".into()],
        })
        .unwrap();
    // Counts are text in generic CSV; numbers inside text compare by value (D-30), so the
    // descending order is 33, 10, 4, 2.
    assert_eq!(decode_tall_rows(&bytes).unwrap()[0].rows.len(), 2);
}

#[test]
fn export_csv_matches_the_view() {
    let e = env();
    let p = e.write("a.csv", GENERIC.as_bytes());
    let (id, _) = e.open(&p);
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                sort: vec![sort("Name", SortDirection::Descending)],
                ..ViewState::default()
            },
        )
        .unwrap();
    let out = e.dir.path().join("out.csv");
    let sum = e
        .engine
        .export(
            id,
            r.generation,
            timeline_reviewer_export::ExportKind::Csv,
            &out,
            &["Name".into(), "Count".into()],
            false,
            None,
            None,
        )
        .unwrap();
    assert_eq!(sum.rows, 4);
    let text = std::fs::read_to_string(&out).unwrap();
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
    assert_eq!(lines[0], "Name,Count");
    assert_eq!(lines[1], "gamma,33");
    // Tagged only.
    e.engine.set_tags(id, &[1], true).unwrap();
    let sum = e
        .engine
        .export(
            id,
            r.generation,
            timeline_reviewer_export::ExportKind::Csv,
            &out,
            &["Line".into(), "Name".into()],
            true,
            None,
            None,
        )
        .unwrap();
    assert_eq!(sum.rows, 1);
}

#[test]
fn find_across_files_counts_rows_per_term() {
    let e = env();
    let a = e.write("a.csv", GENERIC.as_bytes());
    let b = e.write("b.csv", b"X\r\nalpha beta\r\nzzz\r\n");
    let (ia, _) = e.open(&a);
    let (ib, _) = e.open(&b);
    let res =
        e.engine
            .find_across_files(&["alpha".into(), " BETA ".into(), "alpha".into(), "".into()]);
    assert_eq!(res.len(), 2);
    assert_eq!(res[0].file, ia);
    assert_eq!(res[0].terms, ["alpha", "BETA"]);
    // Generic rows search "value value ..." text: alpha in rows 2 and 4, beta in row 1.
    assert_eq!(res[0].hits, Some(vec![2, 1]));
    assert_eq!(res[1].file, ib);
    assert_eq!(res[1].hits, Some(vec![1, 1]));
}

#[test]
fn first_line_read_failure_and_empty_files_open_no_tab() {
    let e = env();
    let p = e.write("empty.csv", b"");
    let sink = std::sync::Arc::new(VecSink::default());
    let err = e
        .engine
        .open_file(p.to_str().unwrap(), sink.clone())
        .unwrap_err();
    assert!(matches!(err, IpcError::Failed { .. }));
    assert!(
        sink.logs()
            .iter()
            .any(|l| l == "0 byte file detected. Skipping..."),
        "{:?}",
        sink.logs()
    );
    let p = e.write("one.csv", b"only,a,header\r\n");
    let sink = std::sync::Arc::new(VecSink::default());
    assert!(
        e.engine
            .open_file(p.to_str().unwrap(), sink.clone())
            .is_err()
    );
    assert!(
        sink.logs()
            .iter()
            .any(|l| l.starts_with("No content found in ")),
        "{:?}",
        sink.logs()
    );
}

#[test]
fn close_file_drops_tables_and_rejects_later_calls() {
    let e = env();
    let p = e.write("a.csv", GENERIC.as_bytes());
    let (id, _) = e.open(&p);
    e.engine.close_file(id).unwrap();
    assert_eq!(e.engine.close_file(id), Err(IpcError::UnknownFile));
    assert_eq!(
        e.engine.set_view_state(id, ViewState::default()),
        Err(IpcError::UnknownFile)
    );
}

#[test]
fn layout_visibility_and_unknown_layout_columns() {
    let e = env();
    let p = e.write("a.csv", GENERIC.as_bytes());
    let (id, _) = e.open(&p);
    let mut m = e.engine.layout(id).unwrap();
    m.columns.push(timeline_reviewer_core::ColumnLayout {
        field: "NoSuchColumn".into(),
        visible: false,
        index: 9,
        width: None,
        pinned: false,
    });
    m.columns.push(timeline_reviewer_core::ColumnLayout {
        field: "Count".into(),
        visible: false,
        index: 1,
        width: None,
        pinned: false,
    });
    e.engine.set_layout(id, m).unwrap();
    let schema = e.engine.schema(id).unwrap();
    let count = schema.columns.iter().find(|c| c.name == "Count").unwrap();
    assert!(!count.visible);
    assert!(schema.columns.iter().all(|c| c.name != "NoSuchColumn"));
    // Generic CSV has no layout to save (X2).
    assert_eq!(e.engine.save_layout(id).unwrap(), None);
    // Search scope is the visible columns: "10" lives only in the hidden Count column.
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                find: Some(FindQuery {
                    text: "10".into(),
                    mode: FindMode::Filter,
                    condition: FindCondition::Contains,
                    parser: FindParser::Exact,
                }),
                ..ViewState::default()
            },
        )
        .unwrap();
    assert_eq!(r.row_count, 0);
}

#[test]
fn copy_text_is_tab_separated() {
    let e = env();
    let p = e.write("a.csv", GENERIC.as_bytes());
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let t = e
        .engine
        .copy_text(
            id,
            r.generation,
            0..2,
            &["Name".into(), "Count".into()],
            true,
        )
        .unwrap();
    assert_eq!(t, "Name\tCount\nbeta\t10\nAlpha\t2\n");
}

#[test]
fn two_opens_queue_and_both_finish() {
    let e = env();
    let a = e.write("a.csv", GENERIC.as_bytes());
    let b = e.write("b.csv", b"X\r\n1\r\n2\r\n");
    let eng = e.engine.clone();
    let (a2, b2) = (a.clone(), b.clone());
    let h1 = std::thread::spawn({
        let eng = eng.clone();
        move || {
            eng.open_file(
                a2.to_str().unwrap(),
                std::sync::Arc::new(VecSink::default()),
            )
            .unwrap()
            .file_id
        }
    });
    let h2 = std::thread::spawn(move || {
        eng.open_file(
            b2.to_str().unwrap(),
            std::sync::Arc::new(VecSink::default()),
        )
        .unwrap()
        .file_id
    });
    let (i1, i2) = (h1.join().unwrap(), h2.join().unwrap());
    assert_ne!(i1, i2);
    assert_eq!(
        e.engine.row_count(i1).unwrap() + e.engine.row_count(i2).unwrap(),
        6
    );
    assert_eq!(e.engine.waiting(), 0);
}

#[test]
fn sort_issued_during_the_key_build_waits_and_returns_the_right_order() {
    let e = env();
    // 30,000 rows of lowercase words over three text columns: the background build starts the
    // moment the tab opens, and the first sort arrives right behind it (M9 item 8).
    let mut csv = String::from("A,B,C\r\n");
    let mut x: u64 = 12345;
    let mut words = Vec::new();
    for _ in 0..30_000 {
        let mut w = String::new();
        for _ in 0..6 {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            w.push((b'a' + ((x >> 33) % 26) as u8) as char);
        }
        csv.push_str(&format!("{w},{},{w}\r\n", words.len()));
        words.push(w);
    }
    let p = e.write("big.csv", csv.as_bytes());
    let (id, _) = e.open(&p);
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                sort: vec![sort("A", SortDirection::Ascending)],
                ..ViewState::default()
            },
        )
        .unwrap();
    let pg = page(&e.engine, id, r.generation, 0, 256, &["A"]);
    let mut want = words.clone();
    want.sort();
    assert_eq!(pg.cells[0], want[..256]);
    // The build finishes; a repeat sort and the grouped-text path still return the right rows.
    assert!(
        e.engine
            .wait_sort_keys(id, std::time::Duration::from_secs(60))
    );
    let r = e
        .engine
        .set_view_state(
            id,
            ViewState {
                sort: vec![sort("C", SortDirection::Descending)],
                ..ViewState::default()
            },
        )
        .unwrap();
    let pg = page(&e.engine, id, r.generation, 0, 4, &["C"]);
    let mut desc = words.clone();
    desc.sort_by(|a, b| b.cmp(a));
    assert_eq!(pg.cells[0], desc[..4]);
}

#[test]
fn session_errors_follow_load_project() {
    use timeline_reviewer_engine::SessionFailure;
    let e = env();
    let a = e.write("a.csv", GENERIC.as_bytes());
    let (id, _) = e.open(&a);
    let nre = "Object reference not set to an instance of an object.".to_string();
    // Uncaught: an empty file and a null SessionFiles both reset state, then crash-report.
    for (name, body) in [
        ("empty.tle_sess", ""),
        ("bom.tle_sess", "\u{feff}"),
        ("null.tle_sess", r#"{"SessionFiles": null}"#),
    ] {
        let (id, _) = e.open(&a);
        let s = e.write(name, body.as_bytes());
        let sink = VecSink::default();
        let err = e.engine.open_session(&s, &sink).unwrap_err();
        assert_eq!(
            err,
            SessionFailure::CrashReport {
                message: nre.clone()
            },
            "{name}"
        );
        assert!(sink.logs().is_empty(), "no Messages line for the crash");
        assert_eq!(
            e.engine.row_count(id),
            Err(IpcError::UnknownFile),
            "tabs closed"
        );
        assert_eq!(e.engine.waiting(), 0);
        assert_eq!(e.engine.active_project_file(), Some(s));
    }
    // Caught: nothing changes, one Error line in Messages.
    let (id2, _) = e.open(&a);
    let before = e.engine.active_project_file();
    let _ = id;
    let cases: [(&str, &str, &str); 2] = [
        ("trunc.tle_sess", r#"{"\u12"}"#, ""),
        (
            "nullitem.tle_sess",
            "[null]",
            "Value cannot be null. (Parameter 'key')",
        ),
    ];
    for (name, body, want) in cases {
        let s = e.write(name, body.as_bytes());
        let sink = VecSink::default();
        let err = e.engine.open_session(&s, &sink).unwrap_err();
        let SessionFailure::Caught { message } = err else {
            panic!("{name}: expected Caught");
        };
        if !want.is_empty() {
            assert_eq!(message, want);
        }
        let logs = sink.logs();
        assert_eq!(logs.len(), 1, "{logs:?}");
        assert_eq!(
            logs[0],
            timeline_reviewer_core::serilog::render_for_sink(
                "Could not open session {File}: {Message}",
                &[s.display().to_string().into(), message.clone().into()],
            )
        );
        assert_eq!(e.engine.row_count(id2), Ok(4), "tabs stay open");
        assert_eq!(e.engine.active_project_file(), before);
    }
    // An I/O error on the read is Caught too.
    let missing = e.dir.path().join("missing.tle_sess");
    let sink = VecSink::default();
    assert!(matches!(
        e.engine.open_session(&missing, &sink),
        Err(SessionFailure::Caught { .. })
    ));
    assert_eq!(sink.logs().len(), 1);
    assert_eq!(e.engine.row_count(id2), Ok(4));
    // A valid session opens.
    let x = e.write("x.csv", b"K\r\n1\r\n");
    let ok = e.write(
        "ok.tle_sess",
        format!(
            "{{\"SessionFiles\": {{{:?}: [1, 2]}}}}",
            x.to_str().unwrap()
        )
        .as_bytes(),
    );
    let s = e.engine.open_session(&ok, &VecSink::default()).unwrap();
    assert_eq!(s.files.len(), 1);
    // A file the session lists that is not there is filtered out with a warning (N-05).
    let gone = e.write(
        "gone.tle_sess",
        br#"{"SessionFiles": {"/no/such/x.csv": [1, 2]}}"#,
    );
    let sink = VecSink::default();
    assert!(
        e.engine
            .open_session(&gone, &sink)
            .unwrap()
            .files
            .is_empty()
    );
    assert_eq!(
        sink.logs(),
        vec![r#"File in session not found: "/no/such/x.csv""#.to_string()]
    );
}
