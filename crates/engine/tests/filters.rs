//! The filter UI's engine side (M11): the popup's value lists (F-06, P11), the criteria the
//! popup and auto filter row write, the Tag filter (F-05, T-05), and the layout's filter state.

mod common;

use common::*;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::{
    ColumnType, FileId, FilterNode, LayoutFilter, SortDirection, SortSpec, Value, ViewState,
};
use timeline_reviewer_filetypes::csv::{CsvMode, decode_utf8, split_fields};
use timeline_reviewer_filetypes::model::{FileTypeDef, LoaderKind};
use timeline_reviewer_filetypes::{FILE_TYPES, matcher};
use timeline_reviewer_query::parse;

const PATHS: &str = "Path,N\r\n/applications/x,1\r\n/Applications/x,2\r\n/applications/x,3\r\nbeta,4\r\n,5\r\nAlpha,6\r\n";

fn view(criteria: &str) -> ViewState {
    ViewState {
        filter: Some(parse(criteria).unwrap_or_else(|e| panic!("{criteria}: {e}"))),
        ..ViewState::default()
    }
}

fn lines(e: &Env, id: FileId, v: ViewState) -> Vec<String> {
    let r = e.engine.set_view_state(id, v).unwrap();
    page(&e.engine, id, r.generation, 0, 256, &["Line"]).cells[0].clone()
}

/// A CSV an earlier export wrote carries its own `Line` and `Tag` columns; they open as
/// `Line_2` and `Tag_2` (O-16), and filter, sort, and export on those names reach the source
/// values, not the app's Line and Tag.
#[test]
fn source_line_and_tag_columns_open_as_line_2_and_tag_2() {
    let e = env();
    let p = e.write(
        "exported.csv",
        b"Line,Tag,Name\r\n7,True,beta\r\n3,False,alpha\r\n5,True,gamma\r\n",
    );
    let (id, _) = e.open(&p);
    let schema = e.engine.schema(id).unwrap();
    let names: Vec<&str> = schema.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Line", "Tag", "Line_2", "Tag_2", "Name"]);

    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let pg = page(
        &e.engine,
        id,
        r.generation,
        0,
        10,
        &["Line_2", "Tag_2", "Name"],
    );
    assert_eq!(pg.cells[0], ["7", "3", "5"]);
    assert_eq!(pg.cells[1], ["True", "False", "True"]);
    assert_eq!(pg.tags, [false, false, false], "the app's Tag is untouched");

    assert_eq!(lines(&e, id, view("[Tag_2] In ('True')")), ["1", "3"]);
    let sorted = |field: &str| {
        lines(
            &e,
            id,
            ViewState {
                sort: vec![SortSpec {
                    field: field.into(),
                    direction: SortDirection::Ascending,
                }],
                ..ViewState::default()
            },
        )
    };
    assert_eq!(sorted("Line_2"), ["2", "3", "1"]);
    assert_eq!(sorted("Tag_2"), ["2", "1", "3"]);

    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let out = e.dir.path().join("out.csv");
    e.engine
        .export(
            id,
            r.generation,
            timeline_reviewer_export::ExportKind::Csv,
            &out,
            &["Tag_2".into(), "Line_2".into()],
            false,
            None,
            None,
        )
        .unwrap();
    let text = std::fs::read_to_string(&out).unwrap();
    let rows: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
    assert_eq!(rows, ["Tag_2,Line_2", "True,7", "False,3", "True,5"]);
}

#[test]
fn text_values_are_case_sensitive_sorted_without_counts_and_blanks_are_apart() {
    let e = env();
    let p = e.write("p.csv", PATHS.as_bytes());
    let (id, _) = e.open(&p);
    let v = e.engine.column_values(id, "Path", None, 100).unwrap();
    let texts: Vec<&str> = v.items.iter().map(|i| i.text.as_str()).collect();
    // Lowercase before uppercase for the pair; the rest in collation order.
    assert_eq!(
        texts,
        ["/applications/x", "/Applications/x", "Alpha", "beta"]
    );
    assert_eq!(v.total, 4);
    assert!(v.has_blanks);
    assert_eq!(v.ty, ColumnType::Text);
}

#[test]
fn a_search_ignores_case_and_the_cap_keeps_the_total() {
    let e = env();
    let p = e.write("p.csv", PATHS.as_bytes());
    let (id, _) = e.open(&p);
    let v = e
        .engine
        .column_values(id, "Path", Some("APPLIC"), 100)
        .unwrap();
    assert_eq!(v.items.len(), 2);
    assert!(v.has_blanks, "the blank flag does not follow the search");
    let v = e.engine.column_values(id, "path", None, 2).unwrap();
    assert_eq!((v.items.len(), v.total), (2, 4));
    // A quote in the search is a bound value, not SQL.
    let v = e
        .engine
        .column_values(id, "Path", Some("'; DROP"), 10)
        .unwrap();
    assert!(v.items.is_empty());
    assert!(e.engine.column_values(id, "Nope", None, 10).is_err());
}

#[test]
fn a_file_without_blanks_says_so() {
    let e = env();
    let p = e.write("q.csv", b"A\r\nx\r\ny\r\n");
    let (id, _) = e.open(&p);
    assert!(
        !e.engine
            .column_values(id, "A", None, 10)
            .unwrap()
            .has_blanks
    );
}

#[test]
fn the_popup_criteria_select_what_the_list_shows() {
    let e = env();
    let p = e.write("p.csv", PATHS.as_bytes());
    let (id, _) = e.open(&p);
    // The typed-text operators ignore case (F-13): In still matches both spellings.
    assert_eq!(
        lines(&e, id, view("[Path] In ('/applications/x')")),
        ["1", "2", "3"]
    );
    // The popup's checkboxes are exact: one spelling never brings or hides the other's rows.
    assert_eq!(
        lines(&e, id, view("ExactIn([Path], 'beta', 'Alpha')")),
        ["4", "6"]
    );
    assert_eq!(
        lines(&e, id, view("ExactIn([Path], '/applications/x')")),
        ["1", "3"]
    );
    assert_eq!(
        lines(&e, id, view("ExactIn([Path], '/Applications/x')")),
        ["2"]
    );
    // Blanks alone and with values.
    assert_eq!(lines(&e, id, view("IsNullOrEmpty([Path])")), ["5"]);
    assert_eq!(
        lines(
            &e,
            id,
            view("ExactIn([Path], 'beta') Or IsNullOrEmpty([Path])")
        ),
        ["4", "5"]
    );
    // Unticking one spelling hides only that spelling (the unchecked-few shape), blanks kept.
    assert_eq!(
        lines(&e, id, view("Not ExactIn([Path], '/applications/x')")),
        ["2", "4", "5", "6"]
    );
    assert_eq!(
        lines(
            &e,
            id,
            view("Not (ExactIn([Path], 'beta', 'Alpha') Or IsNullOrEmpty([Path]))")
        ),
        ["1", "2", "3"]
    );
}

#[test]
fn nothing_checked_shows_no_rows() {
    let e = env();
    let p = e.write("p.csv", PATHS.as_bytes());
    let (id, _) = e.open(&p);
    // The UI's shape: blank or not blank, negated, which names the column.
    assert!(
        lines(
            &e,
            id,
            view("Not (IsNullOrEmpty([Path]) Or Not IsNullOrEmpty([Path]))")
        )
        .is_empty()
    );
    let bare = ViewState {
        filter: Some(FilterNode::Literal {
            value: Value::Bool(false),
        }),
        ..ViewState::default()
    };
    assert!(lines(&e, id, bare).is_empty());
}

#[test]
fn the_auto_row_operators_compile_to_row_sets() {
    let e = env();
    let p = e.write("p.csv", PATHS.as_bytes());
    let (id, _) = e.open(&p);
    assert_eq!(
        lines(&e, id, view("Contains([Path], 'PPLIC')")),
        ["1", "2", "3"]
    );
    assert_eq!(lines(&e, id, view("StartsWith([Path], 'al')")), ["6"]);
    assert_eq!(lines(&e, id, view("EndsWith([Path], 'ta')")), ["4"]);
    assert_eq!(lines(&e, id, view("Not Contains([Path], 'a')")), ["5"]);
    assert_eq!(lines(&e, id, view("[Path] Like 'be%'")), ["4"]);
    assert_eq!(lines(&e, id, view("[Path] Not Like '%a%'")), ["5"]);
    // Line is not a schema column, so the auto row compares its text through ToStr.
    assert_eq!(lines(&e, id, view("Contains(ToStr([Line]), '6')")), ["6"]);
}

#[test]
fn the_tag_filter_has_three_states() {
    let e = env();
    let p = e.write("p.csv", PATHS.as_bytes());
    let (id, _) = e.open(&p);
    e.engine.set_tags(id, &[2, 5], true).unwrap();
    assert_eq!(lines(&e, id, ViewState::default()).len(), 6);
    assert_eq!(lines(&e, id, view("[Tag] = True")), ["2", "5"]);
    assert_eq!(lines(&e, id, view("[Tag] = False")), ["1", "3", "4", "6"]);
    // Combined with another column filter, and a tag change reaches the next view.
    assert_eq!(
        lines(&e, id, view("[Tag] = True And Contains([Path], 'app')")),
        ["2"]
    );
    e.engine.set_tags(id, &[1], true).unwrap();
    assert_eq!(lines(&e, id, view("[Tag] = True")), ["1", "2", "5"]);
}

#[test]
fn a_filter_keeps_the_sort() {
    let e = env();
    let p = e.write("p.csv", PATHS.as_bytes());
    let (id, _) = e.open(&p);
    let mut v = view("[Path] In ('beta', 'Alpha')");
    v.sort = vec![SortSpec {
        field: "Path".into(),
        direction: SortDirection::Descending,
    }];
    assert_eq!(lines(&e, id, v), ["4", "6"]);
}

#[test]
fn the_layout_follows_the_filter_ui() {
    let e = env();
    let p = e.write("p.csv", PATHS.as_bytes());
    let (id, _) = e.open(&p);
    e.engine
        .set_filter_state(
            id,
            Some(LayoutFilter {
                criteria: "[Path] = 'beta'".into(),
                enabled: false,
            }),
            vec!["[N] > 1".into()],
        )
        .unwrap();
    let l = e.engine.layout(id).unwrap();
    assert_eq!(l.filter.unwrap().criteria, "[Path] = 'beta'");
    assert_eq!(l.recent_filters, ["[N] > 1"]);
    assert!(
        e.engine
            .set_filter_state(FileId(9999), None, vec![])
            .is_err()
    );
}

// ---- a timestamp column lists days ----

fn synth(def: &FileTypeDef, h: &str, row: usize) -> String {
    let Some(c) = def
        .columns
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(h.trim()))
    else {
        return String::new();
    };
    match c.ty {
        ColumnType::Text => format!("v{row}"),
        ColumnType::Bool => if row.is_multiple_of(2) {
            "True"
        } else {
            "False"
        }
        .to_string(),
        // Rows 0 and 1 share a day.
        ColumnType::Ticks => format!("2024-01-0{} 0{}:04:05", 1 + row / 2, 1 + row % 2),
        ColumnType::Double => format!("{row}.5"),
        _ => format!("{}", row + 1),
    }
}

#[test]
fn a_timestamp_column_lists_distinct_days() {
    let found = FILE_TYPES.iter().find_map(|d| match d.loader {
        LoaderKind::Shared(o) => d
            .exact_lines()
            .next()
            .filter(|l| matcher::builtin().match_first_line(l).id == d.id)
            .filter(|_| d.columns.iter().any(|c| c.ty == ColumnType::Ticks))
            .map(|l| (d, l, o.delimiter)),
        _ => None,
    });
    let (def, header, delim) = found.expect("a shared type with a timestamp column");
    let cols = split_fields(header.as_bytes(), delim, CsvMode::Standard, decode_utf8);
    let ts = def
        .columns
        .iter()
        .find(|c| c.ty == ColumnType::Ticks)
        .unwrap()
        .name;
    let d = (delim as char).to_string();
    let mut out = format!("{header}\r\n");
    for row in 0..4 {
        let vals: Vec<String> = cols.iter().map(|h| synth(def, h, row)).collect();
        out.push_str(&vals.join(&d));
        out.push_str("\r\n");
    }
    let e = env();
    let p = e.write("t.csv", out.as_bytes());
    let (id, _) = e.open(&p);
    let v = e.engine.column_values(id, ts, None, 100).unwrap();
    let texts: Vec<&str> = v.items.iter().map(|i| i.text.as_str()).collect();
    assert_eq!(texts, ["2024-01-01", "2024-01-02"], "{ts}");
    assert_eq!(v.ty, ColumnType::Ticks);
    let found = e.engine.column_values(id, ts, Some("01-02"), 100).unwrap();
    assert_eq!(found.items.len(), 1);
    // One day's range as a filter selects the two rows of that day.
    let (Value::Ticks(a), Value::Ticks(b)) = (&v.items[0].value, &v.items[1].value) else {
        panic!("days are ticks")
    };
    assert_eq!(b.0 - a.0, 864_000_000_000);
    let f = view(&format!(
        "[{ts}] Between (#2024-01-01 00:00:00#, #2024-01-01 23:59:59.9999999#)"
    ));
    assert_eq!(lines(&e, id, f).len(), 2);
}

/// P11 on the shipped popup path: first open (builds the cached sorted list), then a keystroke.
/// `TLR_FIXTURE=<2M MFT csv> cargo xtask heavy -- cargo test -p timeline-reviewer-engine --release
/// --test filters -- --ignored --nocapture`.
#[test]
#[ignore = "needs the 2M-row MFT fixture in TLR_FIXTURE"]
fn p11_column_values_on_the_2m_fixture() {
    let path = std::path::PathBuf::from(std::env::var_os("TLR_FIXTURE").expect("TLR_FIXTURE"));
    let e = env();
    let t = std::time::Instant::now();
    let (id, _) = e.open(&path);
    println!("open: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    let schema = e.engine.schema(id).unwrap();
    for want in ["FullPath", "ParentPath", "FileName", "Extension"] {
        let Some(c) = schema
            .columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(want))
        else {
            continue;
        };
        let t = std::time::Instant::now();
        let v = e.engine.column_values(id, &c.name, None, 2000).unwrap();
        println!(
            "P11 {want} first open: {:.0} ms ({} distinct)",
            t.elapsed().as_secs_f64() * 1000.0,
            v.total
        );
        for needle in ["exe", "windows"] {
            let t = std::time::Instant::now();
            let v = e
                .engine
                .column_values(id, &c.name, Some(needle), 2000)
                .unwrap();
            println!(
                "P11 {want} keystroke '{needle}': {:.0} ms ({} match)",
                t.elapsed().as_secs_f64() * 1000.0,
                v.total
            );
        }
    }
}
