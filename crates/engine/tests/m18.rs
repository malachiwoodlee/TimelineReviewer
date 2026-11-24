//! M18: layouts saved from the grid's state, reopened with it; column visibility as one source
//! of truth across layout load, save, and rule edits; sessions that set the active project; the
//! startup layout cleanup; pinned columns in `TLE_settings.xml`.

mod common;

use common::*;
use timeline_reviewer_core::engine::Engine;
use timeline_reviewer_core::{
    FindCondition, FindMode, FindParser, FindQuery, GroupSpec, LayoutSnapshot, SnapshotColumn,
    SortDirection, SortSpec, ViewState,
};
use timeline_reviewer_filetypes::FILE_TYPES;

const MAC_TYPE: &str = "TLEFileTimelines.MacTime";

/// The layouts the app ships (its `Layouts/Default`): every save here starts from a real TLE
/// template, as a user's first save does.
fn bundled_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../filetypes/assets/layouts/Default")
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = timeline_reviewer_engine::EngineConfig::new(
        dir.path().join("cache"),
        dir.path().join("data"),
    );
    cfg.page_threads = Some(2);
    cfg.bundled_layouts_dir = bundled_dir();
    let engine = timeline_reviewer_engine::EngineImpl::new(cfg).unwrap();
    Env { dir, engine }
}

/// The snapshot the grid builds for a tab nobody touched: Line and Tag first (their layout widths),
/// the shown data columns in order with the layout's widths, then the hidden ones.
fn ui_snapshot(e: &Env, id: timeline_reviewer_core::FileId) -> LayoutSnapshot {
    let layout = e.engine.layout(id).unwrap();
    let width = |f: &str| {
        layout
            .columns
            .iter()
            .find(|c| c.field.eq_ignore_ascii_case(f))
            .and_then(|c| c.width)
    };
    let col = |f: &str, visible: bool| SnapshotColumn {
        field: f.to_string(),
        visible,
        width: width(f),
    };
    // The grid orders columns by the layout's VisibleIndex, which is not always the schema order.
    let mut data = data_columns(e, id);
    data.sort_by_key(|c| {
        layout
            .columns
            .iter()
            .find(|l| l.field == c.0)
            .map_or(u32::MAX, |l| l.index)
    });
    let mut columns = vec![col("Line", true), col("Tag", true)];
    columns.extend(data.iter().filter(|c| c.1).map(|c| col(&c.0, true)));
    columns.extend(data.iter().filter(|c| !c.1).map(|c| col(&c.0, false)));
    LayoutSnapshot {
        columns,
        behavior: None,
        condition: layout.find.condition,
        parser: layout.find.parser,
        first_pinned: None,
    }
}

fn saved_columns(path: &std::path::Path) -> Vec<timeline_reviewer_core::ColumnLayout> {
    let text = std::fs::read_to_string(path).unwrap();
    timeline_reviewer_layouts::import_dx_layout(
        &text,
        timeline_reviewer_core::FileTypeId(MAC_TYPE.into()),
    )
    .unwrap()
    .model
    .columns
}

fn mac_file(e: &Env, name: &str) -> std::path::PathBuf {
    let def = FILE_TYPES.iter().find(|d| d.id.0 == MAC_TYPE).unwrap();
    let text = format!(
        "{}\nMon Apr 02 2012 00:46:02,1938,m...,r/rrwxrwxrwx,0,0,51206-128-4,C:/x.pf\n",
        def.exact_lines().next().unwrap()
    );
    e.write(name, text.as_bytes())
}

fn data_columns(e: &Env, id: timeline_reviewer_core::FileId) -> Vec<(String, bool)> {
    e.engine
        .schema(id)
        .unwrap()
        .columns
        .into_iter()
        .filter(|c| c.name != "Line" && c.name != "Tag")
        .map(|c| (c.name, c.visible))
        .collect()
}

fn snapshot(cols: &[(String, bool)], width: Option<(&str, u32)>) -> LayoutSnapshot {
    LayoutSnapshot {
        columns: cols
            .iter()
            .map(|(n, v)| SnapshotColumn {
                field: n.clone(),
                visible: *v,
                width: width.and_then(|(w, px)| (w == n).then_some(px)),
            })
            .collect(),
        behavior: None,
        condition: FindCondition::Contains,
        parser: FindParser::Mixed,
        first_pinned: None,
    }
}

fn user_layout(e: &Env) -> std::path::PathBuf {
    e.dir
        .path()
        .join("data")
        .join("Layouts")
        .join(format!("{MAC_TYPE}.layout.local"))
}

#[test]
fn a_layout_saved_from_the_grid_reopens_with_its_order_visibility_widths_and_sort() {
    let e = env();
    let p = mac_file(&e, "mac.csv");
    let (id, _) = e.open(&p);
    let mut cols = data_columns(&e, id);
    assert!(cols.len() >= 3);
    cols.reverse();
    let hidden = cols[1].0.clone();
    cols[1].1 = false;
    let widest = cols[0].0.clone();
    let sort_col = cols[2].0.clone();
    e.engine
        .set_view_state(
            id,
            ViewState {
                sort: vec![SortSpec {
                    field: sort_col.clone(),
                    direction: SortDirection::Descending,
                }],
                ..ViewState::default()
            },
        )
        .unwrap();
    let path = e
        .engine
        .save_layout_with(id, Some(&snapshot(&cols, Some((&widest, 321)))))
        .unwrap()
        .expect("MacTime has a layout");
    assert_eq!(path, user_layout(&e));
    e.engine.close_file(id).unwrap();

    let (id2, _) = e.open(&p);
    let got = data_columns(&e, id2);
    let shown: Vec<&str> = cols.iter().filter(|c| c.1).map(|c| c.0.as_str()).collect();
    let got_shown: Vec<&str> = got.iter().filter(|c| c.1).map(|c| c.0.as_str()).collect();
    assert_eq!(got_shown, shown, "order and visibility come back");
    assert!(got.iter().any(|c| c.0 == hidden && !c.1));
    let m = e.engine.layout(id2).unwrap();
    assert_eq!(
        m.columns.iter().find(|c| c.field == widest).unwrap().width,
        Some(321)
    );
    assert_eq!(
        e.engine.initial_view(id2).unwrap().sort,
        vec![SortSpec {
            field: sort_col,
            direction: SortDirection::Descending
        }]
    );
}

#[test]
fn search_scope_follows_the_grid_through_a_rule_edit_save_and_reopen() {
    let e = env();
    let p = mac_file(&e, "mac.csv");
    let (id, _) = e.open(&p);
    let all = data_columns(&e, id);
    let find = |id| {
        e.engine
            .set_view_state(
                id,
                ViewState {
                    find: Some(FindQuery {
                        text: "x.pf".into(),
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
    let names = |only: &dyn Fn(&str) -> bool| -> Vec<String> {
        all.iter()
            .filter(|c| only(&c.0))
            .map(|c| c.0.clone())
            .collect()
    };
    // The match lives in FileName only: hide it and the search finds nothing.
    e.engine
        .set_visible_columns(id, &names(&|n| n != "FileName"))
        .unwrap();
    assert_eq!(find(id), 0);
    // A rule edit rebuilds the layout model; it must not bring the loaded visibility back.
    e.engine.set_format_rules(id, Vec::new()).unwrap();
    assert_eq!(find(id), 0, "set_layout keeps the screen's visibility");
    // Show it again, save, reopen: the search finds the value.
    e.engine.set_visible_columns(id, &names(&|_| true)).unwrap();
    assert_eq!(find(id), 1);
    let snap = snapshot(
        &all.iter().map(|c| (c.0.clone(), true)).collect::<Vec<_>>(),
        None,
    );
    e.engine.save_layout_with(id, Some(&snap)).unwrap();
    e.engine.close_file(id).unwrap();
    let (id2, _) = e.open(&p);
    assert!(data_columns(&e, id2).iter().all(|c| c.1));
    assert_eq!(find(id2), 1);
}

#[test]
fn a_hidden_column_stays_hidden_after_save_and_reopen() {
    let e = env();
    let p = mac_file(&e, "mac.csv");
    let (id, _) = e.open(&p);
    let mut cols = data_columns(&e, id);
    for c in &mut cols {
        c.1 = c.0 != "FileName";
    }
    e.engine
        .save_layout_with(id, Some(&snapshot(&cols, None)))
        .unwrap();
    e.engine.close_file(id).unwrap();
    let (id2, _) = e.open(&p);
    let got = data_columns(&e, id2);
    assert!(got.iter().any(|c| c.0 == "FileName" && !c.1));
}

#[test]
fn groups_and_search_options_save_and_the_unset_behavior_stays_unset() {
    let e = env();
    let p = mac_file(&e, "mac.csv");
    let (id, _) = e.open(&p);
    let cols = data_columns(&e, id);
    let group = cols[0].0.clone();
    e.engine
        .set_view_state(
            id,
            ViewState {
                groups: vec![GroupSpec(group.clone())],
                ..ViewState::default()
            },
        )
        .unwrap();
    // No Behavior named: the layout file gets none.
    let mut snap = snapshot(&cols, None);
    snap.condition = FindCondition::StartsWith;
    snap.parser = FindParser::And;
    let path = e.engine.save_layout_with(id, Some(&snap)).unwrap().unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        !text.contains("name=\"Behavior\""),
        "unset Behavior stays unset"
    );
    e.engine.close_file(id).unwrap();
    let (id2, _) = e.open(&p);
    let m = e.engine.layout(id2).unwrap();
    assert_eq!(m.find_behavior, None);
    assert_eq!(m.find.condition, FindCondition::StartsWith);
    assert_eq!(m.find.parser, FindParser::And);
    assert_eq!(
        e.engine.initial_view(id2).unwrap().groups,
        vec![GroupSpec(group)]
    );

    // A tab that chose Search writes it.
    let mut snap = snapshot(&cols, None);
    snap.behavior = Some(FindMode::Highlight);
    e.engine.save_layout_with(id2, Some(&snap)).unwrap();
    e.engine.close_file(id2).unwrap();
    let (id3, _) = e.open(&p);
    assert_eq!(
        e.engine.layout(id3).unwrap().find_behavior,
        Some(FindMode::Highlight)
    );
}

#[test]
fn the_pinned_column_goes_to_the_settings_not_the_layout() {
    let e = env();
    let p = mac_file(&e, "mac.csv");
    let (id, _) = e.open(&p);
    let cols = data_columns(&e, id);
    let mut snap = snapshot(&cols, None);
    snap.first_pinned = Some("FileName".into());
    let layout = e.engine.save_layout_with(id, Some(&snap)).unwrap().unwrap();
    assert!(
        !std::fs::read_to_string(layout)
            .unwrap()
            .contains("FirstPinned")
    );
    assert_eq!(
        e.engine.first_pinned(id).unwrap().as_deref(),
        Some("FileName")
    );
    e.engine.write_settings_at_exit().unwrap();
    let xml = std::fs::read_to_string(e.dir.path().join("data/Settings/TLE_settings.xml")).unwrap();
    assert!(xml.contains(MAC_TYPE) && xml.contains("<d2p1:Value>FileName</d2p1:Value>"));
    // A new run reads it back.
    let again = timeline_reviewer_engine::EngineImpl::new({
        let mut c = timeline_reviewer_engine::EngineConfig::new(
            e.dir.path().join("cache2"),
            e.dir.path().join("data"),
        );
        c.page_threads = Some(1);
        c
    })
    .unwrap();
    assert_eq!(
        again.tle_settings().first_pinned_columns,
        vec![(MAC_TYPE.to_string(), "FileName".to_string())]
    );
    // Unpinning removes the entry.
    e.engine
        .save_layout_with(id, Some(&snapshot(&cols, None)))
        .unwrap();
    assert_eq!(e.engine.first_pinned(id).unwrap(), None);
}

#[test]
fn a_valid_session_sets_the_active_project_and_clears_the_queue() {
    let e = env();
    assert_eq!(e.engine.active_project_file(), None);
    let a = e.write("a.csv", b"K\r\n1\r\n");
    let sess = e.write(
        "s.tle_sess",
        format!("{{\"SessionFiles\":{{{:?}:[1]}}}}", a.to_str().unwrap()).as_bytes(),
    );
    let sink = VecSink::default();
    let s = e.engine.open_session(&sess, &sink).unwrap();
    assert_eq!(s.files.len(), 1);
    assert_eq!(e.engine.active_project_file(), Some(sess.clone()));
    // A caught failure changes nothing.
    let missing = e.dir.path().join("missing.tle_sess");
    assert!(e.engine.open_session(&missing, &sink).is_err());
    assert_eq!(e.engine.active_project_file(), Some(sess));
}

#[test]
fn a_session_with_twenty_files_keeps_every_tag() {
    let e = env();
    let mut files = Vec::new();
    for i in 0..20 {
        let p = e.write(&format!("f{i}.csv"), b"K\r\na\r\nb\r\nc\r\n");
        files.push((p, i % 3 + 1));
    }
    let entries: Vec<String> = files
        .iter()
        .map(|(p, n)| format!("{:?}:[{n}]", p.to_str().unwrap()))
        .collect();
    let sess = e.write(
        "twenty.tle_sess",
        format!("{{\"SessionFiles\":{{{}}}}}", entries.join(",")).as_bytes(),
    );
    let sink = VecSink::default();
    let s = e.engine.open_session(&sess, &sink).unwrap();
    assert_eq!(s.files.len(), 20);
    for (f, (p, n)) in s.files.iter().zip(&files) {
        assert_eq!(f.path, p.to_str().unwrap());
        assert_eq!(f.tagged_lines, vec![*n]);
    }
}

#[test]
fn missing_session_files_warn_and_are_skipped_and_the_session_does_not_end_changed() {
    // N-05 and LoadProject's order: warn per missing file, close the old tabs, then clear the flag.
    let e = env();
    let old = e.write("old.csv", b"K\r\n1\r\n");
    let (old_id, _) = e.open(&old);
    let here = e.write("here.csv", b"K\r\n1\r\n2\r\n");
    let gone = e.dir.path().join("gone.csv");
    let sess = e.write(
        "mixed.tle_sess",
        format!(
            "{{\"SessionFiles\":{{{:?}:[2],{:?}:[1]}}}}",
            gone.to_str().unwrap(),
            here.to_str().unwrap()
        )
        .as_bytes(),
    );
    let sink = VecSink::default();
    let s = e.engine.open_session(&sess, &sink).unwrap();
    assert_eq!(e.engine.waiting(), 0, "the load queue is cleared");
    assert_eq!(s.files.len(), 1, "the missing file is filtered out");
    assert_eq!(s.files[0].path, here.to_str().unwrap());
    assert_eq!(s.files[0].tagged_lines, vec![1], "tags pass by line number");
    let want = format!("File in session not found: \"{}\"", gone.display());
    assert!(
        sink.logs().iter().any(|l| l == &want),
        "{:?} should hold {want:?}",
        sink.logs()
    );
    // The shell closes the old tabs (which marks the session changed), then clears the flag.
    e.engine.close_file(old_id).unwrap();
    assert!(e.engine.session_dirty());
    e.engine.set_session_dirty(false);
    assert!(!e.engine.session_dirty(), "no file loaded: not changed");

    // All files missing: nothing to open, one warning each.
    let sess2 = e.write(
        "none.tle_sess",
        format!("{{\"SessionFiles\":{{{:?}:[]}}}}", gone.to_str().unwrap()).as_bytes(),
    );
    let sink2 = VecSink::default();
    assert!(
        e.engine
            .open_session(&sess2, &sink2)
            .unwrap()
            .files
            .is_empty()
    );
    assert_eq!(sink2.logs().len(), 1);
}

#[test]
fn a_layout_save_from_a_real_template_keeps_line_and_tag_first_and_shown() {
    // The shipped MacTime layout names colLine (VisibleIndex 0) and colTag (1), as all 190 do.
    let e = env();
    let p = mac_file(&e, "mac.csv");
    let (id, _) = e.open(&p);
    let was = e.engine.layout(id).unwrap().columns;
    let line = was.iter().find(|c| c.field == "Line").unwrap();
    assert!(line.visible && line.index == 0, "{line:?}");

    // An untouched tab saves exactly what the engine's own save of the loaded layout writes.
    let baseline = e.engine.save_layout(id).unwrap().unwrap();
    let baseline_text = std::fs::read_to_string(&baseline).unwrap();
    std::fs::remove_file(&baseline).unwrap();
    e.engine
        .save_layout_with(id, Some(&ui_snapshot(&e, id)))
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(user_layout(&e)).unwrap(),
        baseline_text,
        "an untouched save from the grid changes nothing the loaded layout did not"
    );
    let cols = saved_columns(&user_layout(&e));
    let at = |f: &str| cols.iter().find(|c| c.field == f).unwrap().clone();
    assert_eq!((at("Line").index, at("Line").visible), (0, true));
    assert_eq!((at("Tag").index, at("Tag").visible), (1, true));
    assert_eq!(cols.len(), was.len());
    for c in &was {
        let s = cols.iter().find(|x| x.field == c.field).unwrap();
        assert_eq!(
            (s.visible, s.index, s.width),
            (c.visible, c.index, c.width),
            "{}",
            c.field
        );
    }

    // Hide a data column the way the grid does (set_visible_columns, then the save).
    let data = data_columns(&e, id);
    let victim = data.iter().find(|c| c.1).unwrap().0.clone();
    let keep: Vec<String> = data
        .iter()
        .filter(|c| c.1 && c.0 != victim)
        .map(|c| c.0.clone())
        .collect();
    e.engine.set_visible_columns(id, &keep).unwrap();
    let mut snap = ui_snapshot(&e, id);
    for c in &mut snap.columns {
        c.visible = c.visible && c.field != victim;
    }
    // The grid lists shown columns first, hidden ones last.
    snap.columns.sort_by_key(|c| !c.visible);
    e.engine.save_layout_with(id, Some(&snap)).unwrap();
    let cols = saved_columns(&user_layout(&e));
    let at = |f: &str| cols.iter().find(|c| c.field == f).unwrap().clone();
    assert_eq!(
        (at("Line").index, at("Line").visible),
        (0, true),
        "Line stays first and shown"
    );
    assert_eq!(
        (at("Tag").index, at("Tag").visible),
        (1, true),
        "Tag stays second and shown"
    );
    assert!(!at(&victim).visible);
}

/// A one-row file the matcher claims for `def`, or `None` for a type with no usable header line.
fn synthetic_file(
    e: &Env,
    def: &timeline_reviewer_filetypes::model::FileTypeDef,
) -> Option<std::path::PathBuf> {
    let header = def.exact_lines().next()?;
    let delim = if header.contains('\t') && !header.contains(',') {
        "\t"
    } else {
        ","
    };
    let row = vec!["x"; header.split(delim).count()].join(delim);
    let text = format!("{header}\n{row}\n");
    Some(e.write(&format!("{}.csv", def.id.0), text.as_bytes()))
}

/// Property names TLE forces on a live grid after a layout load (the list on
/// `write_forced_options`), plus the group summary and meta-column sort it adds.
const FORCED_NAMES: &[&str] = &[
    "OptionsBehavior",
    "OptionsSelection",
    "OptionsView",
    "OptionsMenu",
    "OptionsFilter",
    "OptionsFind",
    "AllowIncrementalSearch",
    "AllowDeleteRows",
    "EditorShowMode",
    "Editable",
    "ReadOnly",
    "MultiSelect",
    "MultiSelectMode",
    "BestFitMaxRowCount",
    "EnableAppearanceEvenRow",
    "EnableAppearanceOddRow",
    "ShowAutoFilterRow",
    "HeaderFilterButtonShowMode",
    "FilterCriteriaDisplayStyle",
    "ColumnAutoWidth",
    "RowAutoHeight",
    "ShowConditionalFormattingItem",
    "DefaultFilterEditorView",
    "ColumnFilterPopupMode",
    "MRUFilterListCount",
    "MRUFilterListPopupCount",
    "AllowFindPanel",
    "ShowCloseButton",
    "AlwaysVisible",
    "FindDelay",
    "FindFilterText",
    "GroupSummary",
    "SortMode",
];

/// The lines of `a` that `b` lacks, and the reverse, as a multiset difference (a save may move
/// a node, so order is not compared).
fn changed_lines(a: &str, b: &str) -> Vec<String> {
    let norm = |s: &str| -> Vec<String> {
        s.trim_start_matches('\u{feff}')
            .replace("\r\n", "\n")
            .lines()
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (mut left, right) = (norm(a), norm(b));
    let mut only_right = Vec::new();
    for l in right {
        match left.iter().position(|x| *x == l) {
            Some(i) => {
                left.remove(i);
            }
            None => only_right.push(l),
        }
    }
    left.extend(only_right);
    left
}

#[test]
fn every_bundled_layout_keeps_line_and_tag_first_and_shown_through_a_grid_save() {
    let mut checked = 0;
    let mut skipped = Vec::new();
    let mut stray = Vec::new();
    for def in FILE_TYPES.iter().filter(|d| d.default_layout.is_some()) {
        let e = env();
        let Some(p) = synthetic_file(&e, def) else {
            skipped.push(def.id.0.to_string());
            continue;
        };
        let (id, _) = e.open(&p);
        let bundled_name = def.default_layout.unwrap();
        let bundled = std::fs::read_to_string(bundled_dir().join(bundled_name)).unwrap();
        assert_eq!(
            e.engine.schema(id).unwrap().file_type,
            def.id.0,
            "the synthetic file opens as {}",
            def.id.0
        );

        // Unchanged: Line and Tag first and shown; only forced options differ from the shipped file.
        let was = e.engine.layout(id).unwrap().columns;
        // A shipped layout can name a column its type does not have (the BrowsingHistoryView
        // 250-and-older layout carries VisitTimeUtc); the grid has no such column, so it
        // is not in the snapshot, and the save keeps it but moves it after the real columns.
        // Compare order and display state over the columns the file has.
        let real: Vec<String> = ui_snapshot(&e, id)
            .columns
            .into_iter()
            .map(|c| c.field)
            .collect();
        e.engine
            .save_layout_with(id, Some(&ui_snapshot(&e, id)))
            .unwrap();
        let path = user_layout_for(&e, def.id.0);
        let saved = std::fs::read_to_string(&path).unwrap();
        let cols = saved_columns_as(&path, def.id.0);
        let order = |cs: &[timeline_reviewer_core::ColumnLayout]| -> Vec<String> {
            let mut v: Vec<_> = cs.iter().filter(|c| real.contains(&c.field)).collect();
            v.sort_by_key(|c| c.index);
            v.into_iter().map(|c| c.field.clone()).collect()
        };
        assert_eq!(order(&cols), order(&was), "{}: column order", def.id.0);
        assert_eq!(cols.len(), was.len(), "{}", def.id.0);
        for c in was.iter().filter(|c| real.contains(&c.field)) {
            let s = cols.iter().find(|x| x.field == c.field).unwrap();
            assert_eq!(
                (s.visible, s.width),
                (c.visible, c.width),
                "{}: {}",
                def.id.0,
                c.field
            );
        }
        let at = |f: &str| cols.iter().find(|c| c.field == f).unwrap().clone();
        assert_eq!(
            (at("Line").index, at("Line").visible),
            (0, true),
            "{}",
            def.id.0
        );
        assert_eq!(
            (at("Tag").index, at("Tag").visible),
            (1, true),
            "{}",
            def.id.0
        );
        // A layout saved at a DPI scale other than 1 is written back at scale 1 (D-24), so its
        // widths and the scale line change by design.
        let rescaled = !bundled.contains("@1,Width=1@1,Height=1");
        // The two BrowsingHistoryView layouts each name one column their type lacks, which
        // the save moves after the real columns (checked above), so its VisibleIndex changes.
        let has_phantom = def.id.0.contains("BrowsingHistoryView");
        for l in changed_lines(&bundled, &saved) {
            let forced = l == "</property>"
                || (has_phantom && l.contains("\"VisibleIndex\""))
                || (rescaled
                    && [
                        "\"Width\"",
                        "\"MinWidth\"",
                        "\"MaxWidth\"",
                        "PopupEditFormWidth",
                        "#LayoutScaleFactor",
                    ]
                    .iter()
                    .any(|n| l.contains(n)))
                || FORCED_NAMES
                    .iter()
                    .any(|n| l.contains(&format!("name=\"{n}\"")) || l.contains(&format!("<{n}")));
            if !forced {
                stray.push(format!("{}: {l}", def.id.0));
            }
        }

        // One data column hidden the way the grid does it.
        let data = data_columns(&e, id);
        if let Some(victim) = data.iter().find(|c| c.1).map(|c| c.0.clone()) {
            let keep: Vec<String> = data
                .iter()
                .filter(|c| c.1 && c.0 != victim)
                .map(|c| c.0.clone())
                .collect();
            e.engine.set_visible_columns(id, &keep).unwrap();
            let mut snap = ui_snapshot(&e, id);
            for c in &mut snap.columns {
                c.visible = c.visible && c.field != victim;
            }
            snap.columns.sort_by_key(|c| !c.visible);
            e.engine.save_layout_with(id, Some(&snap)).unwrap();
            let cols = saved_columns_as(&path, def.id.0);
            let at = |f: &str| cols.iter().find(|c| c.field == f).unwrap().clone();
            assert_eq!(
                (at("Line").index, at("Line").visible),
                (0, true),
                "{}: Line after hiding {victim}",
                def.id.0
            );
            assert_eq!(
                (at("Tag").index, at("Tag").visible),
                (1, true),
                "{}: Tag after hiding {victim}",
                def.id.0
            );
            assert!(!at(&victim).visible, "{}: {victim} stays hidden", def.id.0);
        }
        checked += 1;
    }
    assert!(skipped.is_empty(), "no usable header for {skipped:?}");
    assert!(
        stray.is_empty(),
        "saves differ from the shipped file beyond forced options:\n{}",
        stray.join("\n")
    );
    assert_eq!(checked, 190);
}

fn user_layout_for(e: &Env, type_id: &str) -> std::path::PathBuf {
    e.dir
        .path()
        .join("data")
        .join("Layouts")
        .join(format!("{type_id}.layout.local"))
}

fn saved_columns_as(
    path: &std::path::Path,
    type_id: &str,
) -> Vec<timeline_reviewer_core::ColumnLayout> {
    let text = std::fs::read_to_string(path).unwrap();
    timeline_reviewer_layouts::import_dx_layout(
        &text,
        timeline_reviewer_core::FileTypeId(type_id.into()),
    )
    .unwrap()
    .model
    .columns
}

#[test]
fn a_descending_group_is_written_once_and_read_back_descending() {
    let e = env();
    let p = mac_file(&e, "mac.csv");
    let (mut id, _) = e.open(&p);
    let group = data_columns(&e, id)[0].0.clone();
    for dir in [SortDirection::Descending, SortDirection::Ascending] {
        e.engine
            .set_view_state(
                id,
                ViewState {
                    groups: vec![GroupSpec(group.clone())],
                    sort: vec![SortSpec {
                        field: group.clone(),
                        direction: dir,
                    }],
                    ..ViewState::default()
                },
            )
            .unwrap();
        let path = e
            .engine
            .save_layout_with(id, Some(&ui_snapshot(&e, id)))
            .unwrap()
            .unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        let state = &text[text.find("SortInfoState").unwrap()..];
        let state = &state[..state.find("GroupSummary").unwrap_or(state.len())];
        assert_eq!(state.matches(&format!("col{group}")).count(), 1, "{state}");
        assert!(state.contains(if dir == SortDirection::Descending {
            "Descending"
        } else {
            "Ascending"
        }));
        e.engine.close_file(id).unwrap();
        let (id2, _) = e.open(&p);
        id = id2;
        let v = e.engine.initial_view(id2).unwrap();
        assert_eq!(v.groups, vec![GroupSpec(group.clone())]);
        // Descending comes back as the group's sort entry; ascending needs none.
        let want: Vec<SortSpec> = if dir == SortDirection::Descending {
            vec![SortSpec {
                field: group.clone(),
                direction: dir,
            }]
        } else {
            vec![]
        };
        assert_eq!(v.sort, want);
    }
}

#[test]
fn a_filter_or_sort_that_could_not_be_applied_survives_a_save() {
    // A layout whose filter the criteria parser rejects, and whose sort names a column the file
    // does not have: neither is applied, and neither may be erased from the user's file.
    let e = env();
    let id_type = timeline_reviewer_core::FileTypeId(MAC_TYPE.into());
    let shipped =
        bundled_dir().join(timeline_reviewer_layouts::default_layout_file_name(&id_type).unwrap());
    let text = std::fs::read_to_string(&shipped).unwrap();
    let mut model = timeline_reviewer_layouts::import_dx_layout(&text, id_type.clone())
        .unwrap()
        .model;
    model.filter = Some(timeline_reviewer_core::LayoutFilter {
        criteria: "[[[ not criteria".into(),
        enabled: true,
    });
    model.sort = vec![SortSpec {
        field: "NoSuchColumn".into(),
        direction: SortDirection::Ascending,
    }];
    let mut doc = timeline_reviewer_layouts::XtraDoc::parse(&text).unwrap();
    timeline_reviewer_layouts::apply_model(&mut doc, &model);
    let dir = e.dir.path().join("data").join("Layouts");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(user_layout(&e), doc.to_xml()).unwrap();
    let before = timeline_reviewer_layouts::import_dx_layout(
        &std::fs::read_to_string(user_layout(&e)).unwrap(),
        id_type.clone(),
    )
    .unwrap()
    .model;
    let p = mac_file(&e, "mac.csv");
    let (id, _) = e.open(&p);
    // The grid applied nothing (the engine refuses the sort; the filter did not parse).
    e.engine.set_view_state(id, ViewState::default()).unwrap();
    let saved = e
        .engine
        .save_layout_with(id, Some(&ui_snapshot(&e, id)))
        .unwrap()
        .unwrap();
    let back = timeline_reviewer_layouts::import_dx_layout(
        &std::fs::read_to_string(saved).unwrap(),
        id_type,
    )
    .unwrap()
    .model;
    assert_eq!(back.filter, model.filter, "the rejected filter text stays");
    // The sort is what the user's file held (an unknown column keeps its raw name on read).
    assert_eq!(back.sort, before.sort, "the refused sort stays");
    assert_eq!(back.sort.len(), 1);
}

#[test]
fn a_layout_sort_on_line_survives_open_and_save() {
    // PeScan's shipped layout sorts by Line.
    let e = env();
    let def = FILE_TYPES
        .iter()
        .find(|d| d.id.0.ends_with("PeScan"))
        .unwrap();
    let header = def.exact_lines().next().unwrap();
    let row = vec!["x"; header.split(',').count()].join(",");
    let text = format!("{header}\n{row}\n");
    let p = e.write("pe.csv", text.as_bytes());
    let (id, _) = e.open(&p);
    let v = e.engine.initial_view(id).unwrap();
    assert_eq!(v.sort.first().map(|s| s.field.as_str()), Some("Line"));
    // The grid applies it under the wire name and the engine reads it back as Line.
    e.engine
        .set_view_state(
            id,
            ViewState {
                sort: vec![SortSpec {
                    field: "__line".into(),
                    direction: v.sort[0].direction,
                }],
                ..ViewState::default()
            },
        )
        .unwrap();
    let saved = e
        .engine
        .save_layout_with(id, Some(&ui_snapshot(&e, id)))
        .unwrap()
        .unwrap();
    let text = std::fs::read_to_string(saved).unwrap();
    assert!(text.contains("colLine"));
    let back = timeline_reviewer_layouts::import_dx_layout(&text, def.id.to_core())
        .unwrap()
        .model;
    assert_eq!(back.sort, v.sort);
}

#[test]
fn session_changes_follow_tab_opens_and_closes() {
    let e = env();
    assert!(!e.engine.session_dirty());
    let p = e.write("a.csv", b"K\r\n1\r\n");
    let (id, _) = e.open(&p);
    assert!(e.engine.session_dirty(), "a tab opened");
    e.engine.set_session_dirty(false);
    e.engine.close_file(id).unwrap();
    assert!(e.engine.session_dirty(), "a tab closed");
}

#[test]
fn startup_deletes_top_level_layout_files_only() {
    let e = env();
    let dir = e.dir.path().join("data").join("Layouts");
    std::fs::create_dir_all(dir.join("Default")).unwrap();
    std::fs::write(dir.join("Old.layout"), "x").unwrap();
    std::fs::write(dir.join("Mine.layout.local"), "x").unwrap();
    std::fs::write(dir.join("Default").join("Keep.layout"), "x").unwrap();
    e.engine.init(&VecSink::default());
    assert!(!dir.join("Old.layout").exists());
    assert!(dir.join("Mine.layout.local").exists());
    assert!(dir.join("Default").join("Keep.layout").exists());
}

#[test]
fn a_corrupt_user_layout_is_logged_with_its_path_and_deleted() {
    let e = env();
    let dir = e.dir.path().join("data").join("Layouts");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(user_layout(&e), "<XtraSerializer><oops").unwrap();
    let p = mac_file(&e, "mac.csv");
    let (_, sink) = e.open(&p);
    let want = format!("Could not use layout \"{}\"", user_layout(&e).display());
    assert!(
        sink.logs().iter().any(|l| l.contains(&want)),
        "{:?}",
        sink.logs()
    );
    assert!(!user_layout(&e).exists());
}

#[test]
fn a_tle_layout_local_copied_in_is_used_as_is_and_generic_csv_never_writes_one() {
    // L-07: the same reader, so a layout file TLE wrote loads with no import step. The file here
    // is a real shipped TLE layout whose widths and order differ from the plain defaults.
    let e = env();
    let id_type = timeline_reviewer_core::FileTypeId(MAC_TYPE.into());
    let shipped =
        bundled_dir().join(timeline_reviewer_layouts::default_layout_file_name(&id_type).unwrap());
    let dir = e.dir.path().join("data").join("Layouts");
    std::fs::create_dir_all(&dir).unwrap();
    // A user layout that differs from the bundled one: the shipped file with one width changed.
    let mut model = timeline_reviewer_layouts::import_dx_layout(
        &std::fs::read_to_string(&shipped).unwrap(),
        id_type.clone(),
    )
    .unwrap()
    .model;
    let probe = model
        .columns
        .iter()
        .position(|c| c.visible && c.width.is_some())
        .unwrap();
    model.columns[probe].width = Some(model.columns[probe].width.unwrap() + 111);
    let mut doc =
        timeline_reviewer_layouts::XtraDoc::parse(&std::fs::read_to_string(&shipped).unwrap())
            .unwrap();
    timeline_reviewer_layouts::apply_model(&mut doc, &model);
    std::fs::write(user_layout(&e), doc.to_xml()).unwrap();
    let p = mac_file(&e, "mac.csv");
    let (id2, _) = e.open(&p);
    let got = e.engine.layout(id2).unwrap();
    let field = &model.columns[probe].field;
    assert_eq!(
        got.columns
            .iter()
            .find(|c| &c.field == field)
            .unwrap()
            .width,
        model.columns[probe].width,
        "the copied file's width is used, not the bundled default's"
    );
    // L-08: a generic CSV has no layout file.
    let g = e.write("g.csv", b"K,V\r\na,1\r\n");
    let (gid, _) = e.open(&g);
    assert_eq!(
        e.engine
            .save_layout_with(gid, Some(&snapshot(&[("K".into(), true)], None)))
            .unwrap(),
        None
    );
}
