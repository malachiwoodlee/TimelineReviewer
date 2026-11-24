//! XLSX and grouped export, settings round trips, the X1 partial tab, the unmapped-zone line,
//! C-07 global format rules, and the Find text quirk.

mod common;

use common::*;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::{
    ColumnType, FindCondition, FindMode, FindParser, FindQuery, GroupSpec, MessageLevel, ViewState,
};
use timeline_reviewer_engine::{AppSettings, EngineConfig, EngineImpl};
use timeline_reviewer_filetypes::FILE_TYPES;
use timeline_reviewer_filetypes::csv::{CsvMode, decode_utf8, split_fields};

#[test]
fn xlsx_export_of_a_grouped_view_writes_group_rows_and_nested_outline_levels() {
    let e = env();
    let p = e.write("g.csv", b"K,V\r\na,1\r\nb,2\r\na,3\r\nb,4\r\nc,5\r\n");
    let (id, _) = e.open(&p);
    // Groups collapsed: the export still writes every data row (it walks the data, E-05).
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
    assert_eq!(r.row_count, 3);
    let out = e.dir.path().join("g.xlsx");
    let sum = e
        .engine
        .export(
            id,
            r.generation,
            timeline_reviewer_export::ExportKind::Xlsx,
            &out,
            &["K".into(), "V".into()],
            false,
            None,
            None,
        )
        .unwrap();
    // 3 group rows (level 0) ahead of their 5 data rows (level 1).
    assert_eq!(sum.rows, 8);
    let sheet = std::process::Command::new("unzip")
        .args(["-p", out.to_str().unwrap(), "xl/worksheets/sheet1.xml"])
        .output()
        .unwrap();
    let xml = String::from_utf8_lossy(&sheet.stdout);
    assert_eq!(xml.matches("outlineLevel=\"1\"").count(), 5, "{xml}");
    for label in ["K: a  (Count: 2)", "K: b  (Count: 2)", "K: c  (Count: 1)"] {
        assert!(xml.contains(label), "{label} in {xml}");
    }
    // Each group row comes before its data rows.
    let at = |s: &str| xml.find(s).unwrap();
    assert!(at("K: a  (Count: 2)") < at("K: b  (Count: 2)"));
    assert!(at("K: b  (Count: 2)") < at("K: c  (Count: 1)"));
    // The grouped column K is exported in every data row too (an export never drops a column): its
    // value stands alone in a cell at the column's own position, ahead of V's.
    let data_row = |n: u32| {
        let start = xml.find(&format!("<row r=\"{n}\"")).unwrap();
        let end = xml[start..].find("</row>").unwrap() + start;
        xml[start..end].to_string()
    };
    let r3 = data_row(3);
    assert!(
        r3.contains("outlineLevel=\"1\"") && r3.contains(">a<"),
        "{r3}"
    );
    assert!(r3.find(">a<").unwrap() < r3.find(">1<").unwrap(), "{r3}");
    // A flat view has no outline.
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let flat = e.dir.path().join("flat.xlsx");
    e.engine
        .export(
            id,
            r.generation,
            timeline_reviewer_export::ExportKind::Xlsx,
            &flat,
            &["K".into()],
            false,
            None,
            None,
        )
        .unwrap();
    let sheet = std::process::Command::new("unzip")
        .args(["-p", flat.to_str().unwrap(), "xl/worksheets/sheet1.xml"])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&sheet.stdout).contains("outlineLevel"));
    // Grouped CSV: rows in group order.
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
    let csv = e.dir.path().join("g.csv.out");
    e.engine
        .export(
            id,
            r.generation,
            timeline_reviewer_export::ExportKind::Csv,
            &csv,
            &["K".into(), "V".into()],
            false,
            None,
            None,
        )
        .unwrap();
    let t = std::fs::read_to_string(&csv).unwrap();
    let lines: Vec<&str> = t.trim_start_matches('\u{feff}').lines().collect();
    assert_eq!(lines, ["K,V", "a,1", "a,3", "b,2", "b,4", "c,5"]);
}

#[test]
fn xlsx_export_of_two_group_levels_nests_headers_under_headers() {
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
    let out = e.dir.path().join("n.xlsx");
    let sum = e
        .engine
        .export(
            id,
            r.generation,
            timeline_reviewer_export::ExportKind::Xlsx,
            &out,
            &["A".into(), "B".into()],
            false,
            None,
            None,
        )
        .unwrap();
    // 5 group rows (x, x/1, x/2, y, y/1) and 4 data rows.
    assert_eq!(sum.rows, 9);
    let sheet = std::process::Command::new("unzip")
        .args(["-p", out.to_str().unwrap(), "xl/worksheets/sheet1.xml"])
        .output()
        .unwrap();
    let xml = String::from_utf8_lossy(&sheet.stdout);
    // Row 1 is the header row; rows 2 and up follow the group order. The first-level group has no
    // outline level, the second-level groups sit at 1, the data rows at 2.
    let row = |n: u32| {
        let start = xml.find(&format!("<row r=\"{n}\"")).unwrap();
        let end = xml[start..].find("</row>").unwrap() + start;
        xml[start..end].to_string()
    };
    assert!(
        row(2).contains("A: x  (Count: 3)") && !row(2).contains("outlineLevel"),
        "{}",
        row(2)
    );
    assert!(
        row(3).contains("B: 1  (Count: 2)") && row(3).contains("outlineLevel=\"1\""),
        "{}",
        row(3)
    );
    assert!(row(4).contains("outlineLevel=\"2\""), "{}", row(4));
    assert!(
        row(6).contains("B: 2  (Count: 1)") && row(6).contains("outlineLevel=\"1\""),
        "{}",
        row(6)
    );
    assert!(
        row(8).contains("A: y  (Count: 1)") && !row(8).contains("outlineLevel"),
        "{}",
        row(8)
    );
    assert_eq!(xml.matches("outlineLevel=\"2\"").count(), 4);
}

#[test]
fn settings_files_round_trip_across_engines() {
    let dir = tempfile::tempdir().unwrap();
    let mk = |cache: &str| {
        let mut cfg = EngineConfig::new(dir.path().join(cache), dir.path().join("data"));
        cfg.page_threads = Some(1);
        EngineImpl::new(cfg).unwrap()
    };
    let a = mk("cache-a");
    let mut s = a.tle_settings();
    s.date_time_format = "dd MMM yyyy HH:mm".into();
    s.copy_column_headers = false;
    s.font_size = "14".into();
    s.theme = "Office 2019 Black".into();
    a.set_tle_settings(s.clone()).unwrap();
    assert_eq!(
        a.set_app_settings(AppSettings {
            store_memory_limit_mib: 100
        })
        .unwrap()
        .store_memory_limit_mib,
        512
    );
    drop(a);
    let b = mk("cache-b");
    let got = b.tle_settings();
    assert_eq!(got.date_time_format, "dd MMM yyyy HH:mm");
    assert!(!got.copy_column_headers);
    assert_eq!(got.font_size, "14");
    assert_eq!(got.theme, "Office 2019 Black");
    assert_eq!(b.app_settings().store_memory_limit_mib, 512);
}

#[test]
fn memory_limit_above_the_ceiling_starts_with_one_messages_warning() {
    let dir = tempfile::tempdir().unwrap();
    let settings = dir.path().join("data/Settings");
    std::fs::create_dir_all(&settings).unwrap();
    let json = settings.join("TimelineReviewer_settings.json");
    let saved = r#"{"storeMemoryLimitMiB": 2048}"#;
    std::fs::write(&json, saved).unwrap();
    let mut cfg = EngineConfig::new(dir.path().join("cache"), dir.path().join("data"));
    cfg.page_threads = Some(1);
    cfg.store_memory_limit_mib = Some(u64::MAX / (1024 * 1024));
    let e = EngineImpl::new(cfg).expect("an over-ceiling limit does not stop the engine");
    let startup = VecSink::default();
    e.init(&startup);
    e.init(&startup);
    let warns: Vec<_> = e
        .messages()
        .into_iter()
        .filter(|m| m.text.starts_with("storeMemoryLimitMiB"))
        .collect();
    assert_eq!(warns.len(), 1, "{warns:?}");
    assert_eq!(warns[0].level, MessageLevel::Warning);
    assert!(warns[0].text.contains("The saved setting is unchanged."));
    // The saved setting is unchanged on disk, also after the exit write.
    e.write_settings_at_exit().unwrap();
    assert_eq!(std::fs::read_to_string(&json).unwrap(), saved);
    assert_eq!(e.app_settings().store_memory_limit_mib, 2048);
}

#[test]
fn memory_clamp_is_info_for_a_setting_at_the_settings_minimum_and_warning_above() {
    use timeline_reviewer_engine::{MIN_STORE_MEMORY_LIMIT_MIB, memory_clamp_level};
    assert_eq!(
        memory_clamp_level(MIN_STORE_MEMORY_LIMIT_MIB),
        MessageLevel::Info
    );
    assert_eq!(memory_clamp_level(100), MessageLevel::Info);
    assert_eq!(
        memory_clamp_level(MIN_STORE_MEMORY_LIMIT_MIB + 1),
        MessageLevel::Warning
    );
    assert_eq!(memory_clamp_level(1024), MessageLevel::Warning);
}

fn synth_evtx_with_bad_third_row() -> (String, String) {
    let def = FILE_TYPES
        .iter()
        .find(|d| d.id.0 == "TLEFileEZTools.EvtxECmd")
        .unwrap();
    let header = def.exact_lines().next().unwrap();
    let names = split_fields(header.as_bytes(), b',', CsvMode::Standard, decode_utf8);
    let int_col = def
        .columns
        .iter()
        .find(|c| {
            matches!(c.ty, ColumnType::Int64 | ColumnType::UInt64)
                && !c.clr_nullable
                && c.clr == "int"
        })
        .or_else(|| {
            def.columns
                .iter()
                .find(|c| matches!(c.ty, ColumnType::Int64 | ColumnType::UInt64))
        })
        .unwrap();
    let mut text = format!("{header}\r\n");
    let mut raw3 = String::new();
    for row in 0..4 {
        let vals: Vec<String> = names
            .iter()
            .map(
                |h| match def.columns.iter().find(|c| c.name.eq_ignore_ascii_case(h)) {
                    Some(c) if c.name == int_col.name => {
                        if row == 2 {
                            "abc".into()
                        } else {
                            "7".to_string()
                        }
                    }
                    Some(c) if c.ty == ColumnType::Ticks => "2024-01-02 03:04:05".into(),
                    Some(c) if c.ty == ColumnType::Text => format!("t{row}"),
                    Some(c) if matches!(c.ty, ColumnType::Int64 | ColumnType::UInt64) => "1".into(),
                    Some(c) if c.ty == ColumnType::Bool => "True".into(),
                    Some(c) if c.ty == ColumnType::Double => "1.5".into(),
                    _ => String::new(),
                },
            )
            .collect();
        let line = vals.join(",");
        if row == 2 {
            raw3 = line.clone();
        }
        text.push_str(&line);
        text.push_str("\r\n");
    }
    (text, raw3)
}

#[test]
fn x1_partial_tab_keeps_rows_before_the_failure_and_logs_the_exact_text() {
    let e = env();
    let (text, raw3) = synth_evtx_with_bad_third_row();
    let p = e.write("evtx.csv", text.as_bytes());
    let (id, sink) = e.open(&p);
    // Rows 1 and 2 were read before the failing record 3; the tab opens with them.
    assert_eq!(e.engine.row_count(id).unwrap(), 2);
    let logs = sink.logs();
    let path = p.to_str().unwrap();
    let at = logs
        .iter()
        .position(|l| {
            l.starts_with(&format!(
                "Error processing \"{path}\": \"The conversion cannot be performed."
            ))
        })
        .unwrap_or_else(|| panic!("{logs:#?}"));
    let line = &logs[at];
    assert!(line.contains("Text: 'abc'"), "{line}");
    assert!(!line.contains("\r\n"), "CRLF pairs are removed by the sink");
    assert!(line.contains("IReader state:"), "{line}");
    // The raw record follows the message (with its line break dropped by the sink).
    assert!(line.contains(&raw3), "{line}");
    // The hint is the next line at Information level; Found plugin follows both.
    assert_eq!(
        logs[at + 1],
        timeline_reviewer_core::serilog::render_for_sink(
            timeline_reviewer_filetypes::loader::FAILURE_HINT,
            &[]
        )
    );
    assert!(
        logs[at + 2].starts_with("Found plugin with description "),
        "{logs:#?}"
    );
    let msgs = e.engine.messages();
    let err = msgs.iter().find(|m| m.text == *line).unwrap();
    assert_eq!(err.level, MessageLevel::Error);
}

#[test]
fn unmapped_zone_message_is_emitted_once() {
    let e = env();
    let sink = VecSink::default();
    assert!(!e.engine.note_host_zone(
        &sink,
        timeline_reviewer_core::FileId(1),
        true,
        Some("Europe/Paris")
    ));
    assert!(e.engine.note_host_zone(
        &sink,
        timeline_reviewer_core::FileId(1),
        false,
        Some("Mars/Olympus")
    ));
    assert!(!e.engine.note_host_zone(
        &sink,
        timeline_reviewer_core::FileId(2),
        false,
        Some("Mars/Olympus")
    ));
    assert_eq!(
        sink.logs(),
        ["Time zone \"Mars/Olympus\" has no Windows equivalent: local times use UTC"]
    );
}

#[test]
fn global_format_rules_append_after_layout_rules_and_never_reach_a_saved_layout() {
    let e = env();
    let id_ty = timeline_reviewer_core::FileTypeId("TLEFileTimelines.MacTime".into());
    // The global file: a layout document holding only rules, plus its column list.
    let mut model = timeline_reviewer_core::LayoutModel::plain(id_ty.clone());
    let rule = |name: &str, col: &str, expr: &str| timeline_reviewer_core::FormatRule {
        name: name.into(),
        column: col.into(),
        column_apply_to: None,
        apply_to_row: true,
        enabled: true,
        kind: "expression".into(),
        expression: Some(expr.into()),
        appearance: timeline_reviewer_core::Appearance {
            background: Some("#C00000".into()),
            text: None,
            bold: false,
            font: None,
        },
        global_copy: false,
    };
    model.format_rules = vec![
        rule("G1", "Color", "[Color] = 'GLOBAL_MARK'"),
        rule("G2", "NoSuchColumn", "[NoSuchColumn] = 'x'"),
        // CopyTo keeps a rule only when BOTH Column and ColumnApplyTo exist in the tab.
        timeline_reviewer_core::FormatRule {
            column_apply_to: Some("NoSuchColumn".into()),
            apply_to_row: false,
            ..rule("G3", "Color", "[Color] = 'x'")
        },
        timeline_reviewer_core::FormatRule {
            column_apply_to: Some("FileName".into()),
            apply_to_row: false,
            ..rule("G4", "Color", "[Color] = 'y'")
        },
    ];
    let mut doc = timeline_reviewer_layouts::blank_doc();
    timeline_reviewer_layouts::apply_model(&mut doc, &model);
    let settings = e.dir.path().join("data").join("Settings");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("GlobalFormatRules.xml"), doc.to_xml()).unwrap();
    std::fs::write(
        settings.join("GlobalFormatRules.columns.txt"),
        "Color\tSystem.String\nFileName\tSystem.String\nNoSuchColumn\tSystem.String\n",
    )
    .unwrap();

    let def = FILE_TYPES
        .iter()
        .find(|d| d.id.0 == "TLEFileTimelines.MacTime")
        .unwrap();
    let text = format!(
        "{}\nMon Apr 02 2012 00:46:02,1938,m...,r/rrwxrwxrwx,0,0,51206-128-4,C:/x.pf\n",
        def.exact_lines().next().unwrap()
    );
    let p = e.write("mac.csv", text.as_bytes());
    // TLE logs the count in TLE's startup, once at startup, not when a file opens.
    let startup = VecSink::default();
    e.engine.init(&startup);
    e.engine.init(&startup);
    assert_eq!(startup.logs(), ["Global format rules: 4"]);
    let (id, sink) = e.open(&p);
    assert!(
        !sink
            .logs()
            .iter()
            .any(|l| l.starts_with("Global format rules")),
        "{:?}",
        sink.logs()
    );
    assert!(
        e.engine
            .messages()
            .iter()
            .any(|m| m.text == "Global format rules: 4"),
        "the Messages log has the startup line"
    );
    let mut m = e.engine.layout(id).unwrap();
    let names: Vec<&str> = m.format_rules.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        ["G1", "G4"],
        "G2 and G3 skipped for a missing column"
    );
    assert_eq!(
        m.format_rules[1].column_apply_to.as_deref(),
        Some("FileName")
    );
    m.format_rules
        .insert(0, rule("Own", "FileName", "[FileName] = 'OWN_MARK'"));
    e.engine.set_layout(id, m).unwrap();
    let path = e
        .engine
        .save_layout(id)
        .unwrap()
        .expect("MacTime has a layout");
    let saved = std::fs::read_to_string(path).unwrap();
    assert!(saved.contains("OWN_MARK"), "own rule is saved");
    assert!(
        !saved.contains("GLOBAL_MARK"),
        "global rule must not reach the file"
    );
}

#[test]
fn exact_find_text_is_trimmed_like_the_devexpress_parser() {
    // Fidelity note: TLE passes the find panel text straight to `ApplyFindFilter` (with no
    // Trim), so any trim is DevExpress's. The M4 parser trims Exact text,
    // and the engine follows it: " PM" searches "PM".
    let e = env();
    let p = e.write("a.csv", b"X\r\nlunch pm\r\nPMX\r\nnone\r\n");
    let (id, _) = e.open(&p);
    let count = |text: &str| {
        e.engine
            .set_view_state(
                id,
                ViewState {
                    find: Some(FindQuery {
                        text: text.into(),
                        mode: FindMode::Filter,
                        condition: FindCondition::Contains,
                        parser: FindParser::Exact,
                    }),
                    ..ViewState::default()
                },
            )
            .unwrap()
            .row_count
    };
    assert_eq!(count(" PM"), count("PM"));
    assert_eq!(count("PM"), 2);
}

#[test]
fn a_rule_styles_its_apply_to_column() {
    use timeline_reviewer_engine::model::ColMeta;
    let col = |n: &str| ColMeta {
        name: n.into(),
        ty: ColumnType::Text,
        kind: timeline_reviewer_export::DateKind::Unspecified,
        zone: false,
    };
    let cols = [col("Color"), col("FileName")];
    let mut r = timeline_reviewer_core::FormatRule {
        name: "R".into(),
        column: "Color".into(),
        column_apply_to: Some("FileName".into()),
        apply_to_row: false,
        enabled: true,
        kind: "expression".into(),
        expression: Some("[Color] = 'x'".into()),
        appearance: timeline_reviewer_core::Appearance::default(),
        global_copy: false,
    };
    let (rules, _) = timeline_reviewer_engine::pages::compile_rules(&cols, &[r.clone()]);
    assert_eq!(rules[0].column, Some(1));
    r.column_apply_to = None;
    let (rules, _) = timeline_reviewer_engine::pages::compile_rules(&cols, &[r]);
    assert_eq!(rules[0].column, Some(0));
}

fn rule(name: &str, col: &str, expr: &str) -> timeline_reviewer_core::FormatRule {
    timeline_reviewer_core::FormatRule {
        name: name.into(),
        column: col.into(),
        column_apply_to: None,
        apply_to_row: true,
        enabled: true,
        kind: "expression".into(),
        expression: Some(expr.into()),
        appearance: timeline_reviewer_core::Appearance {
            background: Some("#C00000".into()),
            text: None,
            bold: false,
            font: None,
        },
        global_copy: false,
    }
}

const MAC_TYPE: &str = "TLEFileTimelines.MacTime";

/// Writes `GlobalFormatRules.xml` (and its column list), and a one-row MacTime file to open.
fn global_env(rules: Vec<timeline_reviewer_core::FormatRule>) -> (Env, std::path::PathBuf) {
    let e = env();
    let mut model = timeline_reviewer_core::LayoutModel::plain(timeline_reviewer_core::FileTypeId(
        MAC_TYPE.into(),
    ));
    model.format_rules = rules;
    let mut doc = timeline_reviewer_layouts::blank_doc();
    timeline_reviewer_layouts::apply_model(&mut doc, &model);
    let settings = e.dir.path().join("data").join("Settings");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("GlobalFormatRules.xml"), doc.to_xml()).unwrap();
    std::fs::write(
        settings.join("GlobalFormatRules.columns.txt"),
        "Color\tSystem.String\nFileName\tSystem.String\n",
    )
    .unwrap();
    let def = FILE_TYPES.iter().find(|d| d.id.0 == MAC_TYPE).unwrap();
    let text = format!(
        "{}\nMon Apr 02 2012 00:46:02,1938,m...,r/rrwxrwxrwx,0,0,51206-128-4,C:/x.pf\n",
        def.exact_lines().next().unwrap()
    );
    let p = e.write("mac.csv", text.as_bytes());
    (e, p)
}

/// The saved layout's rule names, read back from the file the engine wrote.
fn saved_rule_names(e: &Env, id: timeline_reviewer_core::FileId) -> Vec<String> {
    let path = e
        .engine
        .save_layout(id)
        .unwrap()
        .expect("MacTime has a layout");
    let saved = std::fs::read_to_string(path).unwrap();
    let doc = timeline_reviewer_layouts::XtraDoc::parse(&saved).unwrap();
    let model = timeline_reviewer_layouts::import_doc(
        &doc,
        timeline_reviewer_core::FileTypeId(MAC_TYPE.into()),
    )
    .model;
    model.format_rules.into_iter().map(|r| r.name).collect()
}

fn live_rule_names(e: &Env, id: timeline_reviewer_core::FileId) -> Vec<String> {
    e.engine
        .layout(id)
        .unwrap()
        .format_rules
        .into_iter()
        .map(|r| r.name)
        .collect()
}

fn marked(mut r: timeline_reviewer_core::FormatRule) -> timeline_reviewer_core::FormatRule {
    r.global_copy = true;
    r
}

#[test]
fn save_removes_global_rules_by_marker_not_by_value() {
    // RemoveFrom drops every rule tagged at CopyTo (`Tag == Marker`): the `global_copy` flag.
    let global = rule("G1", "Color", "[Color] = 'GLOBAL_MARK'");
    let (e, p) = global_env(vec![global.clone()]);
    let (id, _) = e.open(&p);
    let mut m = e.engine.layout(id).unwrap();
    assert_eq!(m.format_rules, [marked(global.clone())]);
    // The layout's own rule, equal in every field to the global one but unflagged, stays.
    m.format_rules.insert(0, global.clone());
    e.engine.set_layout(id, m.clone()).unwrap();
    let saved = std::fs::read_to_string(e.engine.save_layout(id).unwrap().unwrap()).unwrap();
    assert_eq!(
        saved.matches("GLOBAL_MARK").count(),
        1,
        "own copy kept, global removed"
    );
    // The user edits the global rule in the tab. The UI sends it back flagged: removed.
    m.format_rules = vec![marked(rule("G1", "Color", "[Color] = 'EDITED_MARK'"))];
    e.engine.set_layout(id, m).unwrap();
    let saved = std::fs::read_to_string(e.engine.save_layout(id).unwrap().unwrap()).unwrap();
    assert!(
        !saved.contains("EDITED_MARK"),
        "edited global rule is still removed"
    );
    assert!(!saved.contains("GLOBAL_MARK"));
}

#[test]
fn an_insert_in_front_of_a_global_rule_saves_the_new_rule_not_the_global_one() {
    // Old `[G]`, new `[N, G']`: N is the user's rule. The old LCS carry could not tell.
    let (e, p) = global_env(vec![rule("G", "Color", "[Color] = 'GLOBAL_MARK'")]);
    let (id, _) = e.open(&p);
    let mut m = e.engine.layout(id).unwrap();
    let g = m.format_rules[0].clone();
    assert!(g.global_copy);
    m.format_rules = vec![rule("N", "Color", "[Color] = 'NEW_MARK'"), g];
    e.engine.set_layout(id, m).unwrap();
    let saved = std::fs::read_to_string(e.engine.save_layout(id).unwrap().unwrap()).unwrap();
    assert!(saved.contains("NEW_MARK"), "N is saved");
    assert!(!saved.contains("GLOBAL_MARK"), "G' is not saved");
}

#[test]
fn deleting_own_rules_and_editing_the_global_one_saves_nothing_global() {
    // Old `[A, G]`, new `[G']` (A deleted, G edited): nothing global reaches the file.
    let (e, p) = global_env(vec![rule("G", "Color", "[Color] = 'GLOBAL_MARK'")]);
    let (id, _) = e.open(&p);
    let mut m = e.engine.layout(id).unwrap();
    let g = m.format_rules[0].clone();
    m.format_rules = vec![rule("A", "Color", "[Color] = 'OWN_MARK'"), g.clone()];
    e.engine.set_layout(id, m.clone()).unwrap();
    m.format_rules = vec![timeline_reviewer_core::FormatRule {
        expression: Some("[Color] = 'EDITED_MARK'".into()),
        ..g
    }];
    e.engine.set_layout(id, m).unwrap();
    let saved = std::fs::read_to_string(e.engine.save_layout(id).unwrap().unwrap()).unwrap();
    assert!(!saved.contains("GLOBAL_MARK") && !saved.contains("EDITED_MARK"));
    assert!(!saved.contains("OWN_MARK"), "A was deleted");
    assert!(saved_rule_names(&e, id).is_empty());
}

#[test]
fn an_edited_global_rule_moved_ahead_of_own_rules_is_still_removed_and_then_trails_them() {
    let (e, p) = global_env(vec![rule("G", "Color", "[Color] = 'GLOBAL_MARK'")]);
    let (id, _) = e.open(&p);
    let mut m = e.engine.layout(id).unwrap();
    let g = timeline_reviewer_core::FormatRule {
        name: "G2".into(),
        expression: Some("[Color] = 'EDITED_MARK'".into()),
        ..m.format_rules[0].clone()
    };
    m.format_rules = vec![g, rule("A", "Color", "[Color] = 'OWN_MARK'")];
    e.engine.set_layout(id, m).unwrap();
    assert_eq!(saved_rule_names(&e, id), ["A"]);
    // P3 (SaveLayout): the removed rules are added back at the end.
    assert_eq!(live_rule_names(&e, id), ["A", "G2"]);
    assert!(e.engine.layout(id).unwrap().format_rules[1].global_copy);
    // A second save behaves the same.
    assert_eq!(saved_rule_names(&e, id), ["A"]);
    assert_eq!(live_rule_names(&e, id), ["A", "G2"]);
}

#[test]
fn the_marker_never_reaches_a_layout_file() {
    let (e, p) = global_env(vec![rule("G", "Color", "[Color] = 'GLOBAL_MARK'")]);
    let (id, _) = e.open(&p);
    let mut m = e.engine.layout(id).unwrap();
    // A flagged rule that is somehow not removed still writes no marker element.
    let mut own = rule("A", "Color", "[Color] = 'OWN_MARK'");
    own.global_copy = false;
    m.format_rules.insert(0, own);
    e.engine.set_layout(id, m).unwrap();
    let saved = std::fs::read_to_string(e.engine.save_layout(id).unwrap().unwrap()).unwrap();
    assert!(!saved.to_lowercase().contains("globalcopy"));
}

#[test]
fn a_global_rule_with_no_column_is_kept_for_every_tab() {
    // CopyTo skips the column lookup when `Column` / `ColumnApplyTo` is
    // null, so the rule is copied.
    let (e, p) = global_env(vec![
        rule("NoCol", "", "[Color] = 'x'"),
        timeline_reviewer_core::FormatRule {
            column_apply_to: Some("NoSuchColumn".into()),
            ..rule("BadApply", "Color", "[Color] = 'y'")
        },
    ]);
    let (id, _) = e.open(&p);
    let names: Vec<String> = e
        .engine
        .layout(id)
        .unwrap()
        .format_rules
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(names, ["NoCol"]);
}

#[test]
fn session_read_errors_use_the_dotnet_text() {
    let e = env();
    let missing = e.dir.path().join("missing.tle_sess");
    let sink = VecSink::default();
    let err = e.engine.open_session(&missing, &sink).unwrap_err();
    let want = format!("Could not find file '{}'.", missing.display());
    assert_eq!(
        err,
        timeline_reviewer_engine::SessionFailure::Caught {
            message: want.clone()
        }
    );
    assert_eq!(
        sink.logs(),
        [timeline_reviewer_core::serilog::render_for_sink(
            "Could not open session {File}: {Message}",
            &[missing.display().to_string().into(), want.into()],
        )]
    );
    // A directory is an access error on .NET (Unix).
    let err = e
        .engine
        .open_session(e.dir.path(), &VecSink::default())
        .unwrap_err();
    assert_eq!(
        err,
        timeline_reviewer_engine::SessionFailure::Caught {
            message: format!("Access to the path '{}' is denied.", e.dir.path().display())
        }
    );
}

fn mactime_file(e: &Env) -> std::path::PathBuf {
    let def = FILE_TYPES
        .iter()
        .find(|d| d.id.0 == "TLEFileTimelines.MacTime")
        .unwrap();
    let text = format!(
        "{}\nMon Apr 02 2012 00:46:02,1938,m...,r/rrwxrwxrwx,0,0,51206-128-4,C:/x.pf\n",
        def.exact_lines().next().unwrap()
    );
    e.write("mac2.csv", text.as_bytes())
}

#[test]
fn an_uncaught_session_saves_every_layout_before_it_closes_the_tabs() {
    let e = env();
    let p = mactime_file(&e);
    let (id, _) = e.open(&p);
    let local = e
        .dir
        .path()
        .join("data/Layouts/TLEFileTimelines.MacTime.layout.local");
    assert!(!local.exists());
    let s = e.write("empty.tle_sess", b"");
    let err = e.engine.open_session(&s, &VecSink::default()).unwrap_err();
    assert!(matches!(
        err,
        timeline_reviewer_engine::SessionFailure::CrashReport { .. }
    ));
    assert!(local.exists(), "CloseAllTabs saves the layout (L-02)");
    assert_eq!(
        e.engine.row_count(id),
        Err(timeline_reviewer_core::ipc::IpcError::UnknownFile)
    );
}

#[test]
fn settings_reach_disk_only_at_exit() {
    let e = env();
    let xml = e.dir.path().join("data/Settings/TLE_settings.xml");
    let json = e
        .dir
        .path()
        .join("data/Settings/TimelineReviewer_settings.json");
    let mut s = e.engine.tle_settings();
    s.theme = "Office 2019 Black".into();
    e.engine.update_tle_settings(s);
    e.engine.update_app_settings(AppSettings {
        store_memory_limit_mib: 2048,
    });
    assert!(!xml.exists() && !json.exists(), "no write per change");
    e.engine.write_settings_at_exit().unwrap();
    assert!(
        std::fs::read_to_string(&xml)
            .unwrap()
            .contains("Office 2019 Black")
    );
    assert!(std::fs::read_to_string(&json).unwrap().contains("2048"));
}
