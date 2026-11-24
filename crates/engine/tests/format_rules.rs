//! M15: format-rule fonts in the style table, Unique/Duplicate rules, and Tag-reading rules.

mod common;

use common::*;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::{
    Appearance, FORMAT_RULE_KIND_DUPLICATE, FORMAT_RULE_KIND_EXPRESSION, FORMAT_RULE_KIND_UNIQUE,
    FormatRule, RuleFont, ViewState,
};

fn rule(name: &str, kind: &str, expr: Option<&str>, row: bool, ap: Appearance) -> FormatRule {
    FormatRule {
        name: name.into(),
        column: "K".into(),
        column_apply_to: None,
        apply_to_row: row,
        enabled: true,
        kind: kind.into(),
        expression: expr.map(str::to_string),
        appearance: ap,
        global_copy: false,
    }
}

fn fill(c: &str) -> Appearance {
    Appearance {
        background: Some(c.into()),
        ..Appearance::default()
    }
}

#[test]
fn duplicate_and_unique_rules_match_by_whole_column_occurrence() {
    let e = env();
    let p = e.write("d.csv", b"K,V\r\na,1\r\nb,2\r\na,3\r\nc,4\r\n");
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let mut m = e.engine.layout(id).unwrap();
    m.format_rules = vec![
        rule(
            "Dup",
            FORMAT_RULE_KIND_DUPLICATE,
            None,
            true,
            fill("#FF0000"),
        ),
        rule("Uniq", FORMAT_RULE_KIND_UNIQUE, None, true, fill("#00FF00")),
    ];
    e.engine.set_layout(id, m).unwrap();
    assert!(e.engine.wait_aggregates(id, WAIT));
    let pg = page(&e.engine, id, r.generation, 0, 10, &["K"]);
    // Style 1 is the Duplicate rule, style 2 the Unique rule.
    assert_eq!(pg.row_styles, [1, 2, 1, 2]);
}

const WAIT: std::time::Duration = std::time::Duration::from_secs(30);

#[test]
fn a_set_builds_in_the_background_then_style_changed_goes_out_and_later_rule_edits_reuse_it() {
    use timeline_reviewer_core::ipc::StreamEvent;
    let e = env();
    let p = e.write("bg.csv", b"K,V\r\na,1\r\nb,2\r\na,3\r\n");
    let (id, sink) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let mut m = e.engine.layout(id).unwrap();
    m.format_rules = vec![rule(
        "Dup",
        FORMAT_RULE_KIND_DUPLICATE,
        None,
        true,
        fill("#FF0000"),
    )];
    e.engine.set_layout(id, m.clone()).unwrap();
    assert!(e.engine.wait_aggregates(id, WAIT));
    let styled = |sink: &VecSink| {
        sink.0
            .lock()
            .unwrap()
            .iter()
            .filter(|ev| matches!(ev, StreamEvent::StyleChanged { file_id } if *file_id == id))
            .count()
    };
    // The event goes out right after the set is published; allow its emit a moment.
    for _ in 0..200 {
        if styled(&sink) == 1 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(styled(&sink), 1);
    assert_eq!(
        page(&e.engine, id, r.generation, 0, 10, &["K"]).row_styles,
        [1, 0, 1]
    );
    // The file has the set now: the same rule on the same column matches at once, with no new build or event.
    m.format_rules[0].name = "Dup again".into();
    e.engine.set_layout(id, m).unwrap();
    assert_eq!(
        page(&e.engine, id, r.generation, 0, 10, &["K"]).row_styles,
        [1, 0, 1]
    );
    assert!(e.engine.wait_aggregates(id, WAIT));
    assert_eq!(styled(&sink), 1);
}

#[test]
fn aggregate_keys_compare_stored_values_not_display_text() {
    use timeline_reviewer_core::{Ticks, Value};
    use timeline_reviewer_engine::pages::agg_key;
    // Two timestamps 100 ns apart display alike at second precision and stay two values.
    assert_ne!(
        agg_key(&Value::Ticks(Ticks(1))),
        agg_key(&Value::Ticks(Ticks(2)))
    );
    assert_ne!(agg_key(&Value::Text("1".into())), agg_key(&Value::Int64(1)));
    assert_ne!(
        agg_key(&Value::Ticks(Ticks(5))),
        agg_key(&Value::Duration(5))
    );
    assert_eq!(agg_key(&Value::Double(0.0)), agg_key(&Value::Double(-0.0)));
    assert_eq!(
        agg_key(&Value::Double(f64::NAN)),
        agg_key(&Value::Double(-f64::NAN))
    );
    assert_eq!(agg_key(&Value::Null), None);
}

#[test]
fn an_aggregate_rule_formats_only_its_own_column_cells() {
    let e = env();
    let p = e.write("n.csv", b"K,V\r\na,1\r\nb,2\r\n,3\r\na,4\r\n");
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let mut m = e.engine.layout(id).unwrap();
    m.format_rules = vec![rule(
        "Uniq",
        FORMAT_RULE_KIND_UNIQUE,
        None,
        false,
        fill("#00FF00"),
    )];
    e.engine.set_layout(id, m).unwrap();
    assert!(e.engine.wait_aggregates(id, WAIT));
    let pg = page(&e.engine, id, r.generation, 0, 10, &["K", "V"]);
    // A cell rule styles no row. Both `a` rows are duplicates; `b` and the empty text cell each
    // occur once, so they get the rule's style in column K, and V gets none.
    assert_eq!(pg.row_styles, [0, 0, 0, 0]);
    assert_eq!(
        pg.cell_styles,
        [[0, 0], [1, 0], [1, 0], [0, 0]],
        "K cells, then V cells"
    );
}

#[test]
fn an_aggregate_rule_matches_nothing_until_its_set_is_built() {
    let e = env();
    let p = e.write("u.csv", b"K,V\r\na,1\r\nb,2\r\n");
    let (id, _) = e.open(&p);
    let mut m = e.engine.layout(id).unwrap();
    m.format_rules = vec![rule(
        "Uniq",
        FORMAT_RULE_KIND_UNIQUE,
        None,
        true,
        fill("#00FF00"),
    )];
    let (rules, _) = timeline_reviewer_engine::pages::compile_rules(
        &[timeline_reviewer_engine::model::ColMeta {
            name: "K".into(),
            ty: timeline_reviewer_core::ColumnType::Text,
            kind: timeline_reviewer_export::DateKind::Unspecified,
            zone: false,
        }],
        &m.format_rules,
    );
    assert!(rules[0].agg.as_ref().is_some_and(|a| a.keys.is_none()));
}

#[test]
fn a_bold_rule_carries_tahoma_8_25_and_an_own_font_is_kept() {
    let e = env();
    let p = e.write("f.csv", b"K,V\r\na,1\r\n");
    let (id, _) = e.open(&p);
    e.engine.set_view_state(id, ViewState::default()).unwrap();
    let mut m = e.engine.layout(id).unwrap();
    m.format_rules = vec![
        rule(
            "Bold",
            FORMAT_RULE_KIND_EXPRESSION,
            Some("[K] = 'a'"),
            true,
            Appearance {
                bold: true,
                ..Appearance::default()
            },
        ),
        rule(
            "Own",
            FORMAT_RULE_KIND_EXPRESSION,
            Some("[K] = 'a'"),
            true,
            Appearance {
                font: Some(RuleFont {
                    family: Some("Segoe UI".into()),
                    size_centipoints: Some(1000),
                    italic: true,
                    strikeout: true,
                    underline: true,
                }),
                ..Appearance::default()
            },
        ),
        rule(
            "Plain",
            FORMAT_RULE_KIND_EXPRESSION,
            Some("[K] = 'a'"),
            true,
            fill("#112233"),
        ),
    ];
    e.engine.set_layout(id, m).unwrap();
    let t = e.engine.style_table(id).unwrap();
    assert_eq!(t[1].font_family.as_deref(), Some("Tahoma"));
    assert_eq!(t[1].font_size_centipoints, Some(825));
    assert!(t[1].bold);
    assert_eq!(t[2].font_family.as_deref(), Some("Segoe UI"));
    assert_eq!(t[2].font_size_centipoints, Some(1000));
    assert!(t[2].italic && t[2].strikeout && t[2].underline && !t[2].bold);
    // A colors-only rule leaves the grid font alone.
    assert_eq!(t[3].font_family, None);
    assert_eq!(t[3].font_size_centipoints, None);
}

#[test]
fn a_rule_reading_tag_colors_the_row_a_tag_change_reaches() {
    let e = env();
    let p = e.write("t.csv", b"K,V\r\na,1\r\nb,2\r\n");
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let mut m = e.engine.layout(id).unwrap();
    m.format_rules = vec![rule(
        "Tagged",
        FORMAT_RULE_KIND_EXPRESSION,
        Some("[Tag] = True And [K] <> 'z'"),
        true,
        fill("#FFC000"),
    )];
    e.engine.set_layout(id, m.clone()).unwrap();
    // Tagging a row changes which row the rule colors.
    assert_eq!(
        page(&e.engine, id, r.generation, 0, 10, &["K"]).row_styles,
        [0, 0]
    );
    e.engine.set_tags(id, &[2], true).unwrap();
    assert_eq!(
        page(&e.engine, id, r.generation, 0, 10, &["K"]).row_styles,
        [0, 1]
    );
    m.format_rules[0].enabled = false;
    e.engine.set_layout(id, m).unwrap();
    assert_eq!(
        page(&e.engine, id, r.generation, 0, 10, &["K"]).row_styles,
        [0, 0]
    );
}

#[test]
fn the_expressions_the_dialogs_write_all_parse_and_match() {
    let e = env();
    let p = e.write("x.csv", b"K,V\r\nchrome,1\r\nfirefox,2\r\nedge,3\r\n");
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    for (expr, want) in [
        ("Contains([K], 'rom')", [1, 0, 0]),
        ("[K] = 'edge'", [0, 0, 1]),
        ("[K] > 'e'", [0, 1, 1]),
        ("[K] < 'e'", [1, 0, 0]),
        ("[K] Between('d', 'g')", [0, 1, 1]),
        ("Contains([K], 'it''s')", [0, 0, 0]),
    ] {
        let mut m = e.engine.layout(id).unwrap();
        m.format_rules = vec![rule(
            "R",
            FORMAT_RULE_KIND_EXPRESSION,
            Some(expr),
            true,
            fill("#112233"),
        )];
        e.engine.set_layout(id, m).unwrap();
        assert_eq!(
            e.engine.style_table(id).unwrap().len(),
            2,
            "{expr} must parse"
        );
        let pg = page(&e.engine, id, r.generation, 0, 10, &["K"]);
        assert_eq!(pg.row_styles, want, "{expr}");
    }
}

fn styles_of(pg: &Page) -> Vec<timeline_reviewer_engine::StyleEntry> {
    // The page's own table; entries mirror `StyleEntry`'s camelCase JSON.
    let v: serde_json::Value = serde_json::from_str(&pg.styles_json).unwrap();
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| timeline_reviewer_engine::StyleEntry {
            background: e["background"].as_str().map(str::to_string),
            text: e["text"].as_str().map(str::to_string),
            bold: e["bold"].as_bool().unwrap(),
            italic: e["italic"].as_bool().unwrap(),
            font_family: e["fontFamily"].as_str().map(str::to_string),
            font_size_centipoints: e["fontSizeCentipoints"].as_u64().map(|n| n as u32),
            strikeout: e["strikeout"].as_bool().unwrap(),
            underline: e["underline"].as_bool().unwrap(),
        })
        .collect()
}

#[test]
fn matching_rules_merge_in_order_and_a_later_rule_wins_per_attribute() {
    let e = env();
    let p = e.write("m.csv", b"K,V\r\na,1\r\nb,2\r\n");
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let mut m = e.engine.layout(id).unwrap();
    let ap = |bg: Option<&str>, text: Option<&str>, bold: bool| Appearance {
        background: bg.map(str::to_string),
        text: text.map(str::to_string),
        bold,
        font: None,
    };
    m.format_rules = vec![
        rule(
            "R1",
            FORMAT_RULE_KIND_EXPRESSION,
            Some("[K] <> 'z'"),
            true,
            ap(Some("#FF0000"), None, false),
        ),
        rule(
            "R2",
            FORMAT_RULE_KIND_EXPRESSION,
            Some("[K] = 'a'"),
            true,
            ap(None, Some("#0000FF"), true),
        ),
        rule(
            "R3",
            FORMAT_RULE_KIND_EXPRESSION,
            Some("[K] = 'a'"),
            true,
            ap(Some("#00FF00"), None, false),
        ),
        // A cell rule on K: its text color beats the row merge's, and the row's fill stays.
        rule(
            "C1",
            FORMAT_RULE_KIND_EXPRESSION,
            Some("[K] = 'a'"),
            false,
            ap(None, Some("#FFFFFF"), false),
        ),
    ];
    e.engine.set_layout(id, m).unwrap();
    let pg = page(&e.engine, id, r.generation, 0, 10, &["K"]);
    let styles = styles_of(&pg);
    let row_a = &styles[pg.row_styles[0] as usize];
    // Row a: fill from R3 (later than R1), text and font from R2, as nothing later sets them.
    assert_eq!(row_a.background.as_deref(), Some("#00FF00"));
    assert_eq!(row_a.text.as_deref(), Some("#0000FF"));
    assert!(row_a.bold);
    assert_eq!(row_a.font_family.as_deref(), Some("Tahoma"));
    // Row b: only R1.
    assert_eq!(
        styles[pg.row_styles[1] as usize].background.as_deref(),
        Some("#FF0000")
    );
    assert!(!styles[pg.row_styles[1] as usize].bold);
    // The cell rule on row a, column K.
    let cell = &styles[pg.cell_styles[0][0] as usize];
    assert_eq!(cell.text.as_deref(), Some("#FFFFFF"));
    assert_eq!(pg.cell_styles[1][0], 0);
    // The engine's table is the same pool.
    assert_eq!(e.engine.style_table(id).unwrap(), styles);
}

#[test]
fn the_bundled_forensic_timeline_rules_color_chainsaw_and_hayabusa_rows_by_the_later_rule() {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../filetypes/assets/layouts/Default/TLEFileTimelines.ForensicTimeline.layout");
    let text = String::from_utf8(std::fs::read(path).unwrap()).unwrap();
    let imported = timeline_reviewer_layouts::import_dx_layout(
        &text,
        timeline_reviewer_core::FileTypeId("TLEFileTimelines.ForensicTimeline".into()),
    )
    .unwrap();
    let e = env();
    let p = e.write(
        "ft.csv",
        b"ArtifactName,Tool,Message\r\nEvent Logs,Chainsaw,a\r\nEvent Logs,Hayabusa,b\r\nEvent Logs,Other,c\r\nPrefetch,Other,d\r\n",
    );
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let mut m = e.engine.layout(id).unwrap();
    m.format_rules = imported.model.format_rules;
    e.engine.set_layout(id, m).unwrap();
    let pg = page(
        &e.engine,
        id,
        r.generation,
        0,
        10,
        &["ArtifactName", "Tool"],
    );
    let styles = styles_of(&pg);
    let bg = |row: usize| styles[pg.row_styles[row] as usize].background.clone();
    assert_eq!(
        bg(0).as_deref(),
        Some("#F00000"),
        "Chainsaw: red wins over olive"
    );
    assert_eq!(bg(1).as_deref(), Some("#7030A0"), "Hayabusa: purple wins");
    assert_eq!(
        bg(2).as_deref(),
        Some("#938953"),
        "other Event Logs rows: olive"
    );
}

#[test]
fn a_rule_on_the_tag_column_colors_the_whole_row() {
    let e = env();
    let p = e.write("tg.csv", b"K,V\r\na,1\r\nb,2\r\n");
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let mut m = e.engine.layout(id).unwrap();
    let mut tag_rule = rule(
        "T",
        FORMAT_RULE_KIND_EXPRESSION,
        Some("[Tag] = True"),
        true,
        fill("#FFFF00"),
    );
    tag_rule.column = "Tag".into();
    m.format_rules = vec![tag_rule];
    e.engine.set_layout(id, m).unwrap();
    e.engine.set_tags(id, &[2], true).unwrap();
    let pg = page(&e.engine, id, r.generation, 0, 10, &["K"]);
    assert_eq!(pg.row_styles, [0, 1]);
}

#[test]
fn saving_global_rules_keeps_earlier_columns_and_re_applies_to_open_tabs() {
    let e = env();
    let alpha = e.write("alpha.csv", b"AlphaCol,V\r\nx,1\r\n");
    let (alpha_id, _) = e.open(&alpha);
    let mut g = rule(
        "G",
        FORMAT_RULE_KIND_EXPRESSION,
        Some("[AlphaCol] = 'x'"),
        true,
        fill("#112233"),
    );
    g.column = "AlphaCol".into();
    // Save 1, from a session that has AlphaCol open: the open tab takes the rule at once.
    e.engine
        .save_global_format_rules(
            vec![g.clone()],
            vec![("AlphaCol".into(), timeline_reviewer_core::ColumnType::Text)],
        )
        .unwrap();
    let copies = |id| {
        e.engine
            .layout(id)
            .unwrap()
            .format_rules
            .iter()
            .filter(|r| r.global_copy)
            .count()
    };
    assert_eq!(copies(alpha_id), 1, "re-applied to the open tab");
    // Save 2, from a session that lists only BetaCol: the rule for AlphaCol still copies.
    e.engine
        .save_global_format_rules(
            vec![g],
            vec![("BetaCol".into(), timeline_reviewer_core::ColumnType::Text)],
        )
        .unwrap();
    let cols = std::fs::read_to_string(
        e.dir
            .path()
            .join("data")
            .join("Settings")
            .join("GlobalFormatRules.columns.txt"),
    )
    .unwrap();
    for name in ["AlphaCol", "BetaCol", "Tag", "Line"] {
        assert!(
            cols.lines().any(|l| l.starts_with(&format!("{name}\t"))),
            "{name}: {cols}"
        );
    }
    let again = e.write("alpha2.csv", b"AlphaCol,V\r\ny,2\r\n");
    let (id2, _) = e.open(&again);
    assert_eq!(
        copies(id2),
        1,
        "a later tab with AlphaCol still copies the rule"
    );
    // An empty save removes the copies from the open tabs.
    e.engine.save_global_format_rules(vec![], vec![]).unwrap();
    assert_eq!(copies(alpha_id), 0);
    assert_eq!(copies(id2), 0);
}

/// Cost of rules on a large file: run with `--ignored --nocapture`. Rows are two columns, the first
/// repeating every 1000 lines so the Duplicate set stays small and every value repeats.
#[test]
#[ignore = "timing run; prints the numbers"]
fn rule_cost_on_a_large_file() {
    let rows: usize = std::env::var("TLR_FORMAT_PERF_ROWS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(500_000);
    let mut data = String::from("K,V\r\n");
    for i in 0..rows {
        data.push_str(&format!("key{},{}\r\n", i % 1000, i));
    }
    let e = env();
    let p = e.write("big.csv", data.as_bytes());
    let (id, _) = e.open(&p);
    let r = e.engine.set_view_state(id, ViewState::default()).unwrap();
    let time_pages = |label: &str| {
        let t = std::time::Instant::now();
        for start in (0..rows as u64).step_by(rows / 40) {
            page(&e.engine, id, r.generation, start, 256, &["K", "V"]);
        }
        println!("{label}: 40 pages of 256 rows in {:?}", t.elapsed());
    };
    time_pages("no rules");
    let mut m = e.engine.layout(id).unwrap();
    m.format_rules = (0..10)
        .map(|i| {
            rule(
                &format!("R{i}"),
                FORMAT_RULE_KIND_EXPRESSION,
                Some(&format!("Contains([K], 'zz{i}') Or [V] = 'x{i}'")),
                i % 2 == 0,
                fill("#112233"),
            )
        })
        .collect();
    e.engine.set_layout(id, m.clone()).unwrap();
    time_pages("10 expression rules");
    m.format_rules.push(rule(
        "D",
        FORMAT_RULE_KIND_DUPLICATE,
        None,
        false,
        fill("#FF0000"),
    ));
    let t = std::time::Instant::now();
    e.engine.set_layout(id, m).unwrap();
    println!(
        "set_layout with a Duplicate rule over {rows} rows: {:?}",
        t.elapsed()
    );
    assert!(e.engine.wait_aggregates(id, WAIT));
    println!("Duplicate set ready after {:?}", t.elapsed());
    time_pages("10 expression rules + Duplicate rule");
}
