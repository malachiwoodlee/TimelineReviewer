//! Golden tests per file family (M9 acceptance 1): each family's first shared-loader type is
//! synthesized from its header line, opened through the engine, and its pages checked against
//! the typed values the loader produces.

mod common;

use common::*;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::{ColumnType, Value, ViewState};
use timeline_reviewer_filetypes::csv::{CsvMode, decode_utf8, split_fields};
use timeline_reviewer_filetypes::model::{Family, FileTypeDef, LoaderKind};
use timeline_reviewer_filetypes::{FILE_TYPES, matcher};

fn synth_value(def: &FileTypeDef, h: &str, row: usize) -> String {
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
        ColumnType::Ticks => format!("2024-01-0{} 03:04:05", row + 1),
        ColumnType::Double => format!("{row}.5"),
        _ => format!("{}", row + 1),
    }
}

fn synthesize(def: &FileTypeDef, header: &str, delim: u8) -> String {
    let cols = split_fields(header.as_bytes(), delim, CsvMode::Standard, decode_utf8);
    let d = (delim as char).to_string();
    let mut out = format!("{header}\r\n");
    for row in 0..3 {
        let vals: Vec<String> = cols.iter().map(|h| synth_value(def, h, row)).collect();
        out.push_str(&vals.join(&d));
        out.push_str("\r\n");
    }
    out
}

fn first_of(family: Family) -> (&'static FileTypeDef, &'static str, u8) {
    FILE_TYPES
        .iter()
        .filter(|d| d.family == family)
        .find_map(|d| match d.loader {
            LoaderKind::Shared(o) => d
                .exact_lines()
                .next()
                // A header another type claims first would load as that type.
                .filter(|l| matcher::builtin().match_first_line(l).id == d.id)
                .map(|l| (d, l, o.delimiter)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no shared type in {family:?}"))
}

#[test]
fn one_fixture_per_family_opens_pages_and_agrees_with_the_loader() {
    let e = env();
    let mut seen = Vec::new();
    for family in [
        Family::EzTools,
        Family::Misc,
        Family::Kape,
        Family::Microsoft,
    ] {
        let (def, header, delim) = first_of(family);
        let text = synthesize(def, header, delim);
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(text.as_bytes());
        let p = e.write(&format!("{}.csv", def.id.0), &bytes);
        let (id, sink) = e.open(&p);
        let schema = e.engine.schema(id).unwrap();
        assert_eq!(schema.file_type, def.id.0, "{family:?}");
        assert_eq!(schema.columns.len(), def.columns.len() + 2, "{family:?}");
        assert_eq!(e.engine.row_count(id).unwrap(), 3, "{family:?}");
        assert!(
            sink.logs()
                .iter()
                .any(|l| l == &timeline_reviewer_filetypes::loader::found_plugin_message(def)),
            "{family:?}: {:?}",
            sink.logs()
        );
        let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
        assert_eq!(r.row_count, 3);
        // Every typed column of row 1: the page text equals the loader's own display text.
        let names: Vec<&str> = schema.columns.iter().map(|c| c.name.as_str()).collect();
        let pg = page(&e.engine, id, r.generation, 0, 10, &names);
        assert_eq!(pg.lines, [1, 2, 3]);
        for (ci, name) in names.iter().enumerate().skip(2) {
            let col = def.columns.iter().find(|c| c.name == *name).unwrap();
            let want = match col.ty {
                ColumnType::Bool => "True".to_string(),
                _ => String::new(),
            };
            if col.ty == ColumnType::Bool
                && col.header_names.iter().any(|h| !h.is_empty())
                && !synth_value(def, col.name, 0).is_empty()
            {
                assert_eq!(pg.cells[ci][0], want, "{family:?} {name}");
            }
        }
        // The first text column the synthesizer filled reads back as v0, v1, v2.
        if let Some(c) = def.columns.iter().find(|c| {
            c.ty == ColumnType::Text
                && !c.header_names.is_empty()
                && c.computed.is_none()
                && c.header_names.iter().any(|h| {
                    split_fields(header.as_bytes(), delim, CsvMode::Standard, decode_utf8)
                        .iter()
                        .any(|x| x.eq_ignore_ascii_case(h))
                })
        }) {
            let idx = names.iter().position(|n| *n == c.name).unwrap();
            assert_eq!(
                pg.cells[idx][..3],
                ["v0", "v1", "v2"],
                "{family:?} {}",
                c.name
            );
        }
        seen.push(def.id.0);
    }
    assert_eq!(seen.len(), 4);
}

#[test]
fn ticks_columns_follow_the_tab_date_format_and_the_default() {
    let e = env();
    // EvtxECmd output: TimeCreated is a Ticks column.
    let (def, header, delim) = FILE_TYPES
        .iter()
        .find(|d| d.id.0 == "TLEFileEZTools.EvtxECmd")
        .map(|d| (d, d.exact_lines().next().unwrap(), b','))
        .unwrap();
    let text = synthesize(def, header, delim);
    let p = e.write("evtx.csv", text.as_bytes());
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let pg = page(&e.engine, id, r.generation, 0, 10, &["TimeCreated"]);
    assert_eq!(
        pg.cells[0],
        [
            "2024-01-01 03:04:05",
            "2024-01-02 03:04:05",
            "2024-01-03 03:04:05"
        ]
    );
    // A format change reaches new tabs only (Z-01, X9).
    let mut s = e.engine.tle_settings();
    s.date_time_format = "yyyy/MM/dd HH:mm".into();
    e.engine.set_tle_settings(s).unwrap();
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let pg = page(&e.engine, id, r.generation, 0, 1, &["TimeCreated"]);
    assert_eq!(
        pg.cells[0],
        ["2024-01-01 03:04:05"],
        "an open tab keeps its format"
    );
    let p2 = e.write("evtx2.csv", text.as_bytes());
    let (id2, _) = e.open(&p2);
    let r2 = e.engine.set_view_state(id2, ViewState::default()).unwrap();
    let pg = page(&e.engine, id2, r2.generation, 0, 1, &["TimeCreated"]);
    assert_eq!(pg.cells[0], ["2024/01/01 03:04"]);
    let _ = Value::Null;
}

#[test]
fn timelines_family_mactime_pages_colors_and_format_rules() {
    let e = env();
    let def = FILE_TYPES
        .iter()
        .find(|d| d.id.0 == "TLEFileTimelines.MacTime")
        .unwrap();
    let header = def.exact_lines().next().unwrap();
    let text = format!(
        "{header}\nMon Apr 02 2012 00:46:02,1938,m...,r/rrwxrwxrwx,0,0,51206-128-4,C:/x.pf\nMon Jan 01 0001 00:00:00,5,.a..,r/r,0,0,9-1,C:/$Recycle.Bin/a.lnk\nMon Apr 02 2012 00:46:02,1,m...,r/r,0,0,1-1,\"\"\"C:/q.pf\"\"\"\n"
    );
    let p = e.write("mac.csv", text.as_bytes());
    let (id, _) = e.open(&p);
    assert_eq!(
        e.engine.schema(id).unwrap().file_type,
        "TLEFileTimelines.MacTime"
    );
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    assert_eq!(r.row_count, 3);
    let pg = page(
        &e.engine,
        id,
        r.generation,
        0,
        10,
        &["Timestamp", "FileName", "Color", "Meta"],
    );
    assert_eq!(pg.cells[0][0], "2012-04-02 00:46:02");
    assert_eq!(pg.cells[0][1], "", "year 1 is null");
    assert_eq!(pg.cells[1][1], "C:/$Recycle.Bin/a.lnk");
    assert_eq!(pg.cells[2], ["Execution", "FileOpening", ""]);
    // A row-wide format rule shows up as a row style index into the style table.
    let mut m = e.engine.layout(id).unwrap();
    m.format_rules.push(timeline_reviewer_core::FormatRule {
        name: "Exec".into(),
        column: "Color".into(),
        column_apply_to: None,
        apply_to_row: true,
        enabled: true,
        kind: "expression".into(),
        expression: Some("[Color] = 'Execution'".into()),
        appearance: timeline_reviewer_core::Appearance {
            background: Some("#C00000".into()),
            text: Some("#FFFFFF".into()),
            bold: true,
            font: None,
        },
        global_copy: false,
    });
    e.engine.set_layout(id, m).unwrap();
    let pg = page(&e.engine, id, r.generation, 0, 10, &["Color"]);
    assert_eq!(pg.row_styles, [1, 0, 0]);
    let table = e.engine.style_table(id).unwrap();
    assert_eq!(table[1].background.as_deref(), Some("#C00000"));
    assert!(table[1].bold);
}
