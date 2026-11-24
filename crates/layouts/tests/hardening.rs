//! M5 review follow-ups: nesting-depth limit, D-24 pixel scaling, id checks, and the
//! forced options a save writes (X8).

use std::path::PathBuf;
use timeline_reviewer_core::FileTypeId;
use timeline_reviewer_layouts::xtra::{MAX_XML_DEPTH, xml_depth};
use timeline_reviewer_layouts::{
    BundledLayouts, ImportError, SettingsError, StoreError, TleSettings, XtraDoc,
    default_layout_file_name, import_dx_layout, import_layouts_dir, normalize_scale_factor,
    resolve_layout, save_layout, user_layout_file_name, write_forced_options,
};

fn bundled_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../filetypes/assets/layouts/Default")
}

/// Run `f` on a 2 MB stack, as a Tauri worker thread has.
fn small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .expect("no stack overflow or panic")
}

fn nested(depth: usize) -> String {
    let mut s = String::from("<XtraSerializer version=\"1.0\" application=\"View\">");
    for _ in 1..depth {
        s.push_str("<property name=\"a\">");
    }
    for _ in 1..depth {
        s.push_str("</property>");
    }
    s.push_str("</XtraSerializer>");
    s
}

#[test]
fn depth_scan_counts_levels_and_skips_comments_cdata_pis_and_quoted_gt() {
    assert_eq!(xml_depth("<a><b/><b></b></a>", 99), 2);
    assert_eq!(xml_depth("<a/>", 99), 1);
    assert_eq!(
        xml_depth("<?xml version=\"1.0\"?><!-- <x><x><x> --><a>x</a>", 99),
        1
    );
    assert_eq!(xml_depth("<a><![CDATA[<b><b><b></b></b></b>]]></a>", 99), 1);
    assert_eq!(xml_depth("<a t=\"1>2\"><b u='</b>'/></a>", 99), 2);
    assert_eq!(
        xml_depth("<!DOCTYPE a [<!ENTITY e \"<x>\">]><a><b/></a>", 99),
        2
    );
    // Stops early past the limit.
    assert_eq!(xml_depth(&nested(50), 10), 11);
    assert_eq!(
        xml_depth(&nested(MAX_XML_DEPTH), MAX_XML_DEPTH),
        MAX_XML_DEPTH
    );
}

#[test]
fn bundled_layouts_nest_far_below_the_limit() {
    let mut max = 0;
    for e in std::fs::read_dir(bundled_dir()).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "layout") {
            let t = String::from_utf8(std::fs::read(&p).unwrap()).unwrap();
            max = max.max(xml_depth(t.trim_start_matches('\u{feff}'), MAX_XML_DEPTH));
        }
    }
    let s = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/TLE_settings.xml"),
    )
    .unwrap();
    assert!(xml_depth(&s, MAX_XML_DEPTH) <= max);
    eprintln!("max bundled depth = {max}");
    assert!(max <= 8, "bundled max depth {max}");
    assert!(max * 8 <= MAX_XML_DEPTH);
}

#[test]
fn deeply_nested_layout_is_an_import_error_not_a_stack_overflow() {
    // About 1,500 levels, about 30 KB.
    let xml = nested(1500);
    assert!(xml.len() < 60_000);
    small_stack(move || {
        assert!(matches!(
            XtraDoc::parse(&xml),
            Err(ImportError::TooDeep { .. })
        ));
        assert!(matches!(
            import_dx_layout(&xml, FileTypeId("T.T".into())),
            Err(ImportError::TooDeep { .. })
        ));
        // Far deeper still: one scan, no recursion.
        assert!(XtraDoc::parse(&nested(200_000)).is_err());
    });
}

#[test]
fn a_document_at_the_limit_still_parses_and_writes_on_a_small_stack() {
    small_stack(|| {
        let xml = nested(MAX_XML_DEPTH);
        let doc = XtraDoc::parse(&xml).unwrap();
        let out = doc.to_xml();
        assert_eq!(xml_depth(&out, MAX_XML_DEPTH + 1), MAX_XML_DEPTH);
        assert!(XtraDoc::parse(&nested(MAX_XML_DEPTH + 1)).is_err());
        // The importer's own recursion (audit) runs inside the limit too.
        let imp = import_dx_layout(&xml, FileTypeId("T.T".into())).unwrap();
        assert!(!imp.messages.is_empty());
    });
}

#[test]
fn deeply_nested_settings_are_rejected() {
    let mut s = String::from("<Settings>");
    for _ in 0..1500 {
        s.push_str("<X>");
    }
    for _ in 0..1500 {
        s.push_str("</X>");
    }
    s.push_str("</Settings>");
    small_stack(move || {
        assert!(matches!(
            TleSettings::parse(&s),
            Err(SettingsError::TooDeep { .. })
        ));
    });
}

#[test]
fn a_too_deep_local_is_logged_and_deleted_and_the_default_loads() {
    let user = tempfile::tempdir().unwrap();
    let id = FileTypeId("TLEFileEZTools.EvtxECmd".into());
    let local = user.path().join(user_layout_file_name(&id).unwrap());
    std::fs::write(&local, nested(1500)).unwrap();
    let u = user.path().to_path_buf();
    let r = small_stack(move || {
        let bundled = BundledLayouts::new(bundled_dir());
        resolve_layout(&u, &bundled, &id, &[]).unwrap()
    });
    assert!(!local.exists(), "the corrupt .local is deleted");
    assert_eq!(r.source, timeline_reviewer_layouts::LayoutSource::Bundled);
    assert!(
        r.messages
            .iter()
            .any(|m| m.starts_with("Could not use layout") && m.contains("nests deeper")),
        "{:?}",
        r.messages
    );
    // save_layout replaces a too-deep copy too.
    std::fs::write(&local, nested(1500)).unwrap();
    let bundled = BundledLayouts::new(bundled_dir());
    let m = r.model;
    small_stack(move || {
        let u2 = tempfile::tempdir().unwrap();
        std::fs::write(
            u2.path().join("TLEFileEZTools.EvtxECmd.layout.local"),
            nested(1500),
        )
        .unwrap();
        save_layout(u2.path(), &bundled, &m).unwrap().unwrap();
        XtraDoc::parse(
            &std::fs::read_to_string(u2.path().join("TLEFileEZTools.EvtxECmd.layout.local"))
                .unwrap(),
        )
        .unwrap();
    });
}

#[test]
fn import_layouts_dir_reports_a_too_deep_file_as_an_entry_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("A.B.layout.local"), nested(1500)).unwrap();
    std::fs::write(
        dir.path().join("C.D.layout"),
        std::fs::read(bundled_dir().join("TLEFileEZTools.Boot.layout")).unwrap(),
    )
    .unwrap();
    let d = dir.path().to_path_buf();
    let res = small_stack(move || import_layouts_dir(&d).unwrap());
    assert_eq!(res.len(), 2);
    assert!(matches!(res[0].result, Err(ImportError::TooDeep { .. })));
    assert!(res[1].result.is_ok());
}

// D-24 (item 2): the exact scaled pixel values, so round -> floor would fail.
#[test]
fn scale_rewrite_rounds_widths_min_max_and_popup_width() {
    // Factor 1.1666666: 157 -> 134.57 -> 135 (floor 134); 23 -> 19.71 -> 20 (floor 19);
    // 350 -> 300.0000; 933 -> 799.7 -> 800 (floor 799); 0 stays 0.
    let xml = r##"<XtraSerializer version="1.0" application="View">
  <property name="#LayoutScaleFactor">@9,Width=1.1666666@9,Height=1.2307693</property>
  <property name="OptionsEditForm" isnull="true" iskey="true">
    <property name="PopupEditFormWidth">933</property>
  </property>
  <property name="RowHeight">-1</property>
  <property name="DetailHeight">350</property>
  <property name="Columns" iskey="true" value="1">
    <property name="Item1" isnull="true" iskey="true">
      <property name="Name">colA</property>
      <property name="Width">157</property>
      <property name="MinWidth">23</property>
      <property name="MaxWidth">350</property>
    </property>
  </property>
</XtraSerializer>"##;
    let mut doc = XtraDoc::parse(xml).unwrap();
    normalize_scale_factor(&mut doc);
    let item = doc.root.child("Columns").unwrap().child("Item1").unwrap();
    assert_eq!(item.value("Width"), Some("135"));
    assert_eq!(item.value("MinWidth"), Some("20"));
    assert_eq!(item.value("MaxWidth"), Some("300"));
    let popup = doc
        .root
        .child("OptionsEditForm")
        .unwrap()
        .value("PopupEditFormWidth");
    assert_eq!(popup, Some("800"));
    // Not pixel-scaled.
    assert_eq!(doc.root.value("RowHeight"), Some("-1"));
    assert_eq!(doc.root.value("DetailHeight"), Some("350"));
    assert_eq!(
        doc.root.value("#LayoutScaleFactor"),
        Some("@1,Width=1@1,Height=1")
    );
    // Idempotent once at factor 1.
    let before = doc.clone();
    normalize_scale_factor(&mut doc);
    assert_eq!(doc, before);
}

#[test]
fn saving_a_scale_9_default_rewrites_popup_width_in_the_file() {
    let user = tempfile::tempdir().unwrap();
    let bundled = BundledLayouts::new(bundled_dir());
    let id = FileTypeId("TLEFileEZTools.Boot".into());
    let imp = bundled.load(&id).unwrap().unwrap();
    let (p, _) = save_layout(user.path(), &bundled, &imp.model)
        .unwrap()
        .unwrap();
    let text = std::fs::read_to_string(p).unwrap();
    assert!(text.contains("<property name=\"PopupEditFormWidth\">800</property>"));
    assert!(!text.contains("933"));
    // Boot Item1 EntryPoint: Width 157 -> 135, MinWidth 23 -> 20 (see the importer test).
    assert!(text.contains("<property name=\"Width\">135</property>"));
    assert!(text.contains("<property name=\"MinWidth\">20</property>"));
}

// Item 3: id checks that do not lean on the leading-dot rule.
#[test]
fn ids_with_separators_are_refused_whatever_they_start_with() {
    for bad in ["a/../../x", "a/b", "a\\b", "a\0b", ""] {
        let id = FileTypeId(bad.into());
        assert!(
            matches!(user_layout_file_name(&id), Err(StoreError::BadId(_))),
            "{bad:?}"
        );
        assert!(
            matches!(default_layout_file_name(&id), Err(StoreError::BadId(_))),
            "{bad:?}"
        );
    }
    let user = tempfile::tempdir().unwrap();
    let bundled = BundledLayouts::new(bundled_dir());
    let id = FileTypeId("a/../../x".into());
    assert!(matches!(
        resolve_layout(user.path(), &bundled, &id, &[]),
        Err(StoreError::BadId(_))
    ));
    assert!(matches!(
        timeline_reviewer_layouts::delete_layout(user.path(), &id),
        Err(StoreError::BadId(_))
    ));
    assert!(bundled.load(&id).is_err());
    assert!(user_layout_file_name(&FileTypeId("A.B".into())).is_ok());
}

// Item 4: a load then save writes every forced option as the live grid holds it.
#[test]
fn load_then_save_writes_all_forced_options() {
    let user = tempfile::tempdir().unwrap();
    let bundled = BundledLayouts::new(bundled_dir());
    // A base that disagrees with every forced option.
    let xml = r##"<XtraSerializer version="1.0" application="View">
  <property name="#LayoutScaleFactor">@1,Width=1@1,Height=1</property>
  <property name="OptionsView" isnull="true" iskey="true">
    <property name="BestFitMaxRowCount">5</property>
    <property name="ColumnAutoWidth">true</property>
    <property name="ShowAutoFilterRow">false</property>
    <property name="EnableAppearanceOddRow">false</property>
    <property name="EnableAppearanceEvenRow">false</property>
  </property>
  <property name="OptionsFilter" isnull="true" iskey="true">
    <property name="MRUFilterListCount">3</property>
  </property>
  <property name="OptionsFind" isnull="true" iskey="true">
    <property name="AllowFindPanel">false</property>
    <property name="FindDelay">10</property>
    <property name="ShowCloseButton">true</property>
    <property name="AlwaysVisible">false</property>
  </property>
  <property name="Columns" iskey="true" value="1">
    <property name="Item1" isnull="true" iskey="true">
      <property name="Name">colMeta</property>
      <property name="Visible">true</property>
      <property name="VisibleIndex">0</property>
      <property name="SortMode">Value</property>
    </property>
  </property>
  <property name="FindFilterText">zzz</property>
  <property name="FindPanelVisible">false</property>
</XtraSerializer>"##;
    let id = FileTypeId("Local.Forced".into());
    std::fs::write(user.path().join("Local.Forced.layout.local"), xml).unwrap();
    let r = resolve_layout(user.path(), &bundled, &id, &[]).unwrap();
    assert_eq!(r.model.find.text, "");
    let (p, _) = save_layout(user.path(), &bundled, &r.model)
        .unwrap()
        .unwrap();
    let out = XtraDoc::parse(&std::fs::read_to_string(p).unwrap()).unwrap();
    let r = &out.root;
    let v = |c: &str, n: &str| r.child(c).and_then(|c| c.value(n)).map(String::from);
    assert_eq!(
        v("OptionsView", "BestFitMaxRowCount").as_deref(),
        Some("1000")
    );
    assert_eq!(
        v("OptionsView", "ColumnAutoWidth").as_deref(),
        Some("false")
    );
    assert_eq!(
        v("OptionsView", "ShowAutoFilterRow").as_deref(),
        Some("true")
    );
    assert_eq!(
        v("OptionsView", "EnableAppearanceOddRow").as_deref(),
        Some("true")
    );
    assert_eq!(
        v("OptionsView", "EnableAppearanceEvenRow").as_deref(),
        Some("true")
    );
    assert_eq!(
        v("OptionsFilter", "MRUFilterListCount").as_deref(),
        Some("20")
    );
    assert_eq!(v("OptionsFind", "AllowFindPanel").as_deref(), Some("true"));
    assert_eq!(v("OptionsFind", "FindDelay").as_deref(), Some("1250"));
    assert_eq!(
        v("OptionsFind", "ShowCloseButton").as_deref(),
        Some("false")
    );
    assert_eq!(v("OptionsFind", "AlwaysVisible").as_deref(), Some("true"));
    assert_eq!(r.value("FindFilterText"), Some(""));
    // Not forced: TLE has no FindPanelVisible setter, so the file's value stands.
    assert_eq!(r.value("FindPanelVisible"), Some("false"));
    let col = r.child("Columns").unwrap().child("Item1").unwrap();
    assert_eq!(col.value("SortMode"), Some("Custom"));
    let gs = r.child("GroupSummary").expect("Count summary added");
    assert_eq!(gs.attr("value"), Some("1"));
    let item = gs.child("Item1").unwrap();
    assert_eq!(item.value("SummaryType"), Some("Count"));
    assert_eq!(item.value("DisplayFormat"), Some(" (Count: {0:N0})"));
    // The result is stable: a second pass changes nothing, and the import agrees.
    let mut again = out.clone();
    write_forced_options(&mut again);
    assert_eq!(again, out);
    let imp = timeline_reviewer_layouts::import_doc(&out, FileTypeId("Local.Forced".into()));
    assert_eq!(imp.options.find_delay_ms, Some(1250));
    assert!(imp.options.group_row_counts);
}

// The four files TLE forces differently from how they were saved: `Button` header filter
// mode and no `FilterCriteriaDisplayStyle`; all lack the 20-entry popup
// MRU count or carry it.
#[test]
fn save_forces_header_filter_mode_criteria_style_and_mru_popup_count_in_four_files() {
    let files = [
        "TLEFileMicrosoft.Autoruns.layout",
        "TLEFileMicrosoft.MsftMft.layout",
        "TLEFileTzWorks.PeScan.layout",
        "TLEFileTzWorks.Wisp.layout",
    ];
    let prop = |doc: &XtraDoc, sec: &str, name: &str| {
        doc.root
            .child(sec)
            .and_then(|s| s.value(name))
            .map(|t| t.trim().to_string())
    };
    for f in files {
        let text = std::fs::read_to_string(bundled_dir().join(f)).unwrap();
        let before = XtraDoc::parse(&text).unwrap();
        assert_eq!(
            prop(&before, "OptionsView", "HeaderFilterButtonShowMode").as_deref(),
            Some("Button"),
            "{f}"
        );
        assert_eq!(
            prop(&before, "OptionsView", "FilterCriteriaDisplayStyle"),
            None,
            "{f}"
        );
        // Through the real save path (user dir, bundled template), then re-read the bytes.
        let user = tempfile::tempdir().unwrap();
        let bundled = BundledLayouts::new(bundled_dir());
        let id = FileTypeId(f.trim_end_matches(".layout").to_string());
        let imp = bundled.load(&id).unwrap().unwrap();
        let (out, _) = save_layout(user.path(), &bundled, &imp.model)
            .unwrap()
            .unwrap();
        let written = XtraDoc::parse(&std::fs::read_to_string(out).unwrap()).unwrap();
        assert_eq!(
            prop(&written, "OptionsView", "HeaderFilterButtonShowMode").as_deref(),
            Some("SmartTag"),
            "{f}"
        );
        assert_eq!(
            prop(&written, "OptionsView", "FilterCriteriaDisplayStyle").as_deref(),
            Some("Visual"),
            "{f}"
        );
        assert_eq!(
            prop(&written, "OptionsFilter", "MRUFilterListPopupCount").as_deref(),
            Some("20"),
            "{f}"
        );
    }
}

// A 190-file sweep: after a forced-options write, the three properties hold TLE's values
// everywhere, and a second write changes nothing.
#[test]
fn forced_options_hold_the_il_values_in_all_190_and_are_idempotent() {
    let mut n = 0;
    for e in std::fs::read_dir(bundled_dir()).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_none_or(|x| x != "layout") {
            continue;
        }
        let mut doc = XtraDoc::parse(&std::fs::read_to_string(&p).unwrap()).unwrap();
        write_forced_options(&mut doc);
        let once = doc.to_xml();
        write_forced_options(&mut doc);
        assert_eq!(once, doc.to_xml(), "{p:?} not idempotent");
        let v = |s: &str, n: &str| {
            doc.root
                .child(s)
                .unwrap()
                .value(n)
                .unwrap()
                .trim()
                .to_string()
        };
        assert_eq!(v("OptionsView", "HeaderFilterButtonShowMode"), "SmartTag");
        assert_eq!(v("OptionsView", "FilterCriteriaDisplayStyle"), "Visual");
        assert_eq!(v("OptionsFilter", "MRUFilterListPopupCount"), "20");
        n += 1;
    }
    assert_eq!(n, 190);
}

#[test]
fn in_memory_load_overrides_cover_the_three_added_options() {
    let text =
        std::fs::read_to_string(bundled_dir().join("TLEFileMicrosoft.Autoruns.layout")).unwrap();
    let mut imp = import_dx_layout(&text, FileTypeId("TLEFileMicrosoft.Autoruns".into())).unwrap();
    assert_eq!(
        imp.options.header_filter_button_show_mode.as_deref(),
        Some("Button")
    );
    timeline_reviewer_layouts::apply_load_overrides(&mut imp);
    assert_eq!(
        imp.options.header_filter_button_show_mode.as_deref(),
        Some("SmartTag")
    );
    assert_eq!(
        imp.options.filter_criteria_display_style.as_deref(),
        Some("Visual")
    );
    assert_eq!(imp.options.mru_filter_list_popup_count, Some(20));
}

// `xml_depth` skips a DOCTYPE, so an internal subset (even one with a comment holding a
// quote) can make it undercount. roxmltree's default `allow_dtd = false` refuses the
// document, so the undercount never reaches the recursive builders.
#[test]
fn a_doctype_with_an_internal_subset_is_rejected() {
    for doc in [
        "<!DOCTYPE XtraSerializer [<!ENTITY e \"x\">]><XtraSerializer/>",
        "<!DOCTYPE XtraSerializer [<!-- it's a comment --><!ENTITY e \"x\">]><XtraSerializer/>",
        "<!DOCTYPE XtraSerializer SYSTEM \"x.dtd\"><XtraSerializer/>",
    ] {
        assert!(
            matches!(XtraDoc::parse(doc), Err(ImportError::Xml(_))),
            "{doc}"
        );
        assert!(
            timeline_reviewer_layouts::collect_paths(doc).is_err(),
            "{doc}"
        );
    }
}

#[test]
fn collect_paths_survives_deep_nesting_on_a_small_stack() {
    let xml = nested(MAX_XML_DEPTH);
    small_stack(move || {
        let paths = timeline_reviewer_layouts::collect_paths(&xml).unwrap();
        assert_eq!(paths.len(), MAX_XML_DEPTH - 1);
        assert!(paths.contains("a"));
    });
}

fn doc_of(body: &str) -> XtraDoc {
    XtraDoc::parse(&format!(
        "<XtraSerializer version=\"1.0\" application=\"View\">{body}</XtraSerializer>"
    ))
    .unwrap()
}

// The Count summary is added only when `GroupSummary.Count == 0`.
#[test]
fn count_summary_is_added_only_to_an_empty_group_summary() {
    // A non-Count item blocks the add.
    let other = r##"<property name="GroupSummary" iskey="true" value="1">
    <property name="Item1" isnull="true" iskey="true">
      <property name="Mode">AllRows</property>
      <property name="FieldName">Size</property>
      <property name="SummaryType">Sum</property>
    </property>
  </property>"##;
    let mut doc = doc_of(other);
    let before = doc.clone();
    write_forced_options(&mut doc);
    let gs = doc.root.child("GroupSummary").unwrap();
    assert_eq!(gs.attr("value"), Some("1"));
    assert_eq!(gs.items().len(), 1);
    assert_eq!(
        before.root.child("GroupSummary"),
        doc.root.child("GroupSummary")
    );
    let imp = timeline_reviewer_layouts::import_doc(&doc, FileTypeId("T".into()));
    assert_eq!(imp.options.group_summary_items, 1);
    assert!(!imp.options.group_row_counts);
    // The in-memory load override agrees: no counts are added.
    let mut imp = imp;
    timeline_reviewer_layouts::apply_load_overrides(&mut imp);
    assert!(!imp.options.group_row_counts);

    // An empty collection and an absent one both get the Count item, once.
    for body in [
        r##"<property name="GroupSummary" iskey="true" value="0" />"##,
        "",
    ] {
        let mut doc = doc_of(body);
        write_forced_options(&mut doc);
        let once = doc.clone();
        write_forced_options(&mut doc);
        assert_eq!(doc, once);
        let gs = doc.root.child("GroupSummary").unwrap();
        assert_eq!(gs.items().len(), 1);
        let mut imp = timeline_reviewer_layouts::import_doc(&doc_of(body), FileTypeId("T".into()));
        assert_eq!(imp.options.group_summary_items, 0);
        assert!(!imp.options.group_row_counts);
        timeline_reviewer_layouts::apply_load_overrides(&mut imp);
        assert!(imp.options.group_row_counts);
    }
}

// `AllowFindPanel` is a serializer default: written only when the file already has it.
#[test]
fn allow_find_panel_stays_absent_and_is_forced_true_when_present() {
    let mut doc = doc_of(
        r##"<property name="OptionsFind" isnull="true" iskey="true">
    <property name="FindDelay">10</property>
  </property>"##,
    );
    write_forced_options(&mut doc);
    let find = doc.root.child("OptionsFind").unwrap();
    assert!(find.child("AllowFindPanel").is_none());
    assert_eq!(find.value("FindDelay"), Some("1250"));
    let mut doc = doc_of(
        r##"<property name="OptionsFind" isnull="true" iskey="true">
    <property name="AllowFindPanel">false</property>
  </property>"##,
    );
    write_forced_options(&mut doc);
    assert_eq!(
        doc.root
            .child("OptionsFind")
            .unwrap()
            .value("AllowFindPanel"),
        Some("true")
    );
}

// `FindPanelVisible` is neither added nor changed by a forced-options write.
#[test]
fn find_panel_visible_is_not_forced() {
    let mut absent = doc_of("");
    write_forced_options(&mut absent);
    assert!(absent.root.child("FindPanelVisible").is_none());
    let mut on = doc_of(r#"<property name="FindPanelVisible">true</property>"#);
    write_forced_options(&mut on);
    assert_eq!(on.root.value("FindPanelVisible"), Some("true"));
}
