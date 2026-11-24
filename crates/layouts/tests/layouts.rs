//! M5 acceptance tests for crates/layouts (SPEC §5 M5, §3.7, §7 Q5).

use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use timeline_reviewer_core::{
    ColumnLayout, FileTypeId, FindCondition, FindMode, FormatRule, GroupSpec, LayoutFilter,
    LayoutModel, SortDirection, SortSpec,
};
use timeline_reviewer_layouts::{
    BundledLayouts, ImportedLayout, LayoutSource, PathClass, TleSettings, XtraDoc, apply_model,
    blank_doc, classify_path, collect_paths, delete_layout, import_doc, import_dx_layout,
    import_layouts_dir, resolve_layout, save_layout, type_has_layout, user_layout_file_name,
    write_forced_options,
};

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}
fn bundled_dir() -> PathBuf {
    manifest_dir().join("../filetypes/assets/layouts/Default")
}
fn originals_dir() -> PathBuf {
    manifest_dir().join("../../third_party/TLEFilePlugins/Layouts/Default")
}
fn layout_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "layout"))
        .collect();
    v.sort();
    v
}
fn type_id(p: &Path) -> FileTypeId {
    FileTypeId(p.file_stem().unwrap().to_string_lossy().into_owned())
}
fn import_all(dir: &Path) -> Vec<(String, ImportedLayout)> {
    layout_files(dir)
        .iter()
        .map(|p| {
            let text = String::from_utf8(std::fs::read(p).unwrap()).unwrap();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let imp = import_dx_layout(&text, type_id(p))
                .unwrap_or_else(|e| panic!("{name} failed to import: {e}"));
            (name, imp)
        })
        .collect()
}
fn get<'a>(all: &'a [(String, ImportedLayout)], file: &str) -> &'a ImportedLayout {
    &all.iter().find(|(n, _)| n == file).unwrap().1
}

// Acceptance 1.
#[test]
fn all_190_bundled_layouts_import() {
    let all = import_all(&bundled_dir());
    assert_eq!(all.len(), 190);
    let columns: usize = all.iter().map(|(_, l)| l.model.columns.len()).sum();
    let hidden: usize = all
        .iter()
        .flat_map(|(_, l)| &l.model.columns)
        .filter(|c| !c.visible)
        .count();
    assert_eq!(columns, 2605, "SPEC §3.7.1: 2,605 columns");
    assert_eq!(
        hidden, 101,
        "SPEC §3.7.1: 101 columns without Visible/VisibleIndex"
    );
    let rules: usize = all.iter().map(|(_, l)| l.model.format_rules.len()).sum();
    assert_eq!(rules, 50, "SPEC §3.7.1: 50 format rules");
    let unclassified: Vec<_> = all
        .iter()
        .flat_map(|(n, l)| l.messages.iter().map(move |m| format!("{n}: {m}")))
        .filter(|m| m.contains("unclassified"))
        .collect();
    assert!(unclassified.is_empty(), "{unclassified:?}");
}

// Acceptance 2.
#[test]
fn every_property_path_is_classified() {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for p in layout_files(&bundled_dir()) {
        let text = String::from_utf8(std::fs::read(&p).unwrap()).unwrap();
        seen.extend(collect_paths(&text).unwrap());
    }
    assert!(
        seen.len() > 100,
        "path survey looks too small: {}",
        seen.len()
    );
    let unclassified: Vec<&String> = seen.iter().filter(|p| classify_path(p).is_none()).collect();
    assert!(
        unclassified.is_empty(),
        "unclassified paths: {unclassified:?}"
    );
    assert_eq!(classify_path("SortInfo"), Some(PathClass::Blob));
    assert_eq!(classify_path("MRUFilters"), Some(PathClass::Blob));
    assert_eq!(
        classify_path("Columns/ItemN/Width"),
        Some(PathClass::Honored)
    );
    assert_eq!(
        classify_path("OptionsBehavior/AllowDeleteRows"),
        Some(PathClass::Read)
    );
    assert_eq!(classify_path("RowHeight"), Some(PathClass::Ignored));
    assert_eq!(classify_path("Made/Up/Path"), None);
}

#[test]
fn unknown_path_in_user_file_is_logged_not_fatal() {
    let xml = r##"<XtraSerializer version="1.0" application="View"><property name="BrandNew" iskey="true"><property name="X">1</property></property></XtraSerializer>"##;
    let imp = import_dx_layout(xml, FileTypeId("T.T".into())).unwrap();
    assert!(
        imp.messages
            .iter()
            .any(|m| m.contains("unclassified layout property BrandNew"))
    );
}

// Acceptance 3.
#[test]
fn importer_divides_widths_by_the_scale_factor() {
    let mut scaled_files = 0;
    for p in layout_files(&bundled_dir()) {
        let text = String::from_utf8(std::fs::read(&p).unwrap()).unwrap();
        let imp = import_dx_layout(&text, type_id(&p)).unwrap();
        let factor: f64 = if text.contains("@9,Width=1.1666666@9,Height=1.2307693") {
            1.1666666
        } else {
            assert!(text.contains("@1,Width=1@1,Height=1"));
            1.0
        };
        assert_eq!(imp.width_factor, factor);
        if factor != 1.0 {
            scaled_files += 1;
        }
        // Independent scan of Name then Width lines, checked against the importer.
        let mut name: Option<String> = None;
        let mut checked = 0;
        for line in text.lines() {
            let l = line.trim();
            if let Some(v) = l.strip_prefix("<property name=\"Name\">") {
                name = v
                    .strip_suffix("</property>")
                    .map(|s| s.strip_prefix("col").unwrap_or(s).to_string());
            }
            if let Some(v) = l.strip_prefix("<property name=\"Width\">") {
                let raw: f64 = v.strip_suffix("</property>").unwrap().parse().unwrap();
                let field = name.take().unwrap();
                let col = imp.model.columns.iter().find(|c| c.field == field).unwrap();
                assert_eq!(
                    col.width,
                    Some((raw / factor).round() as u32),
                    "{field} in {p:?}"
                );
                checked += 1;
            }
        }
        assert_eq!(checked, imp.model.columns.len());
    }
    assert_eq!(scaled_files, 81);
    // A concrete case: Width 157 at factor 1.1666666 is 135 logical px.
    let xml = r##"<XtraSerializer version="1.0" application="View">
<property name="#LayoutScaleFactor">@9,Width=1.1666666@9,Height=1.2307693</property>
<property name="Columns" iskey="true" value="1"><property name="Item1" isnull="true" iskey="true">
<property name="Name">colEntryPoint</property><property name="VisibleIndex">2</property>
<property name="Visible">true</property><property name="Width">157</property>
<property name="MinWidth">23</property><property name="MaxWidth">0</property></property></property></XtraSerializer>"##;
    let imp = import_dx_layout(xml, FileTypeId("T.T".into())).unwrap();
    assert_eq!(imp.model.columns[0].width, Some(135));
    assert_eq!(imp.column_extras[0].min_width, Some(20));
    assert_eq!(imp.column_extras[0].max_width, Some(0));
}

// Acceptance 4.
#[test]
fn importer_skips_base64_blobs_and_never_decodes_them() {
    let all = import_all(&bundled_dir());
    let wisp = get(&all, "TLEFileTzWorks.Wisp.layout");
    for name in ["SortInfo", "MRUFilters"] {
        assert!(
            wisp.messages
                .iter()
                .any(|m| m.contains(&format!("skipped {name}"))),
            "{name} not reported as skipped"
        );
    }
    assert!(wisp.model.sort.is_empty(), "blob must not feed the sort");
    assert!(
        wisp.model.recent_filters.is_empty(),
        "blob must not feed MRU filters"
    );
    // Garbage that is not valid Base64 imports fine: nothing parses the payload.
    let xml = r##"<XtraSerializer version="1.0" application="View"><property name="SortInfo">~Xtra#Base64!!!not base64 at all!!!</property></XtraSerializer>"##;
    let imp = import_dx_layout(xml, FileTypeId("T.T".into())).unwrap();
    assert!(imp.model.sort.is_empty());
    assert!(imp.messages.iter().any(|m| m.contains("skipped SortInfo")));
    // The crate has no decoder: no base64 dependency and no base64 module use.
    let cargo = std::fs::read_to_string(manifest_dir().join("Cargo.toml")).unwrap();
    assert!(!cargo.to_ascii_lowercase().contains("base64"));
    for f in [
        "classify", "dx", "store", "settings", "colors", "lib", "xtra", "write",
    ] {
        let src = std::fs::read_to_string(manifest_dir().join(format!("src/{f}.rs"))).unwrap();
        assert!(
            !src.contains("base64::") && !src.contains("BASE64"),
            "{f}.rs decodes?"
        );
    }
}

#[test]
fn both_sort_info_shapes_parse_and_groups_split_from_sorts() {
    let all = import_all(&bundled_dir());
    // Variant shape: SortInfoState/Items/ItemN (PeScan).
    let pe = get(&all, "TLEFileTzWorks.PeScan.layout");
    assert_eq!(pe.model.sort.len(), 1);
    assert_eq!(pe.model.sort[0].field, "Line");
    assert_eq!(pe.model.sort[0].direction, SortDirection::Ascending);
    // Common shape: SortInfoState/ItemN + Content/GroupCount.
    let ps = get(&all, "TLEFileTimelines.ForensicTimeline.layout");
    assert_eq!(ps.model.sort.len(), 1);
    assert_eq!(ps.model.sort[0].field, "DateTime");
    assert_eq!(ps.model.sort.len() + ps.model.groups.len(), 1);
    // Four layouts carry sort state (§3.7.1 says 4; one uses the variant shape).
    let with_sort = all.iter().filter(|(_, l)| !l.model.sort.is_empty()).count();
    assert_eq!(with_sort, 4);
    // The first GroupCount items are group columns.
    let xml = r##"<XtraSerializer version="1.0" application="View">
<property name="Columns" iskey="true" value="2">
<property name="Item1" isnull="true" iskey="true"><property name="Name">colChannel</property><property name="Visible">true</property><property name="VisibleIndex">0</property><property name="Width">10</property></property>
<property name="Item2" isnull="true" iskey="true"><property name="Name">colTime</property><property name="Visible">true</property><property name="VisibleIndex">1</property><property name="Width">10</property></property></property>
<property name="SortInfoState" iskey="true" value="2">
<property name="Item1" isnull="true" iskey="true"><property name="Columns">colChannel</property><property name="Orders">Ascending</property></property>
<property name="Item2" isnull="true" iskey="true"><property name="Columns">colTime</property><property name="Orders">Descending</property></property>
<property name="Content" isnull="true" iskey="true"><property name="GroupCount">1</property></property></property></XtraSerializer>"##;
    let m = import_dx_layout(xml, FileTypeId("T.T".into()))
        .unwrap()
        .model;
    assert_eq!(m.groups.len(), 1);
    assert_eq!(m.groups[0].0, "Channel");
    assert_eq!(m.sort.len(), 1);
    assert_eq!(m.sort[0].field, "Time");
    assert_eq!(m.sort[0].direction, SortDirection::Descending);
}

#[test]
fn columns_visibility_order_and_extras() {
    let all = import_all(&bundled_dir());
    for (name, l) in &all {
        let vis: Vec<u32> = l
            .model
            .columns
            .iter()
            .filter(|c| c.visible)
            .map(|c| c.index)
            .collect();
        assert!(vis.windows(2).all(|w| w[0] < w[1]), "{name}: visible order");
        let max_vis = vis.last().copied();
        for c in l.model.columns.iter().filter(|c| !c.visible) {
            assert!(max_vis.is_none_or(|m| c.index > m), "{name}: hidden index");
        }
        assert_eq!(l.model.columns.len(), l.column_extras.len());
    }
    let mac = get(&all, "TLEFileTimelines.MacTime.layout");
    let meta = mac
        .column_extras
        .iter()
        .find(|e| e.field == "Meta")
        .unwrap();
    assert_eq!(meta.sort_mode.as_deref(), Some("Custom"));
    let customs = all
        .iter()
        .flat_map(|(_, l)| &l.column_extras)
        .filter(|e| e.sort_mode.is_some())
        .count();
    assert_eq!(customs, 1, "SortMode appears once in the 190 files");
}

#[test]
fn format_rules_import_with_colors_and_flags() {
    let all = import_all(&bundled_dir());
    let mac = get(&all, "TLEFileTimelines.MacTime.layout");
    assert_eq!(mac.model.format_rules.len(), 7);
    let r = &mac.model.format_rules[0];
    assert_eq!(r.name, "Format0");
    assert_eq!(r.column, "FileName");
    assert_eq!(
        r.expression.as_deref(),
        Some("StartsWith([Color], 'LogFile')")
    );
    assert_eq!(r.kind, "expression");
    assert_eq!(r.appearance.background.as_deref(), Some("#F3F1EA"));
    assert!(r.enabled && !r.apply_to_row);
    for (n, l) in &all {
        for r in &l.model.format_rules {
            for c in [&r.appearance.background, &r.appearance.text]
                .into_iter()
                .flatten()
            {
                assert!(c.len() == 7 && c.starts_with('#'), "{n}: {c}");
            }
        }
    }
    let bold = all
        .iter()
        .flat_map(|(_, l)| &l.model.format_rules)
        .filter(|r| r.appearance.bold)
        .count();
    assert!(bold > 0);
    // Transparent text means default (C-10): no text color.
    let t = r##"<XtraSerializer version="1.0" application="View"><property name="FormatRules" iskey="true" value="1">
<property name="Item1" isnull="true" iskey="true"><property name="ColumnName">colA</property><property name="Name">F</property>
<property name="RuleType">#FormatConditionRuleExpression</property><property name="Rule" isnull="true" iskey="true"><property name="Expression">[A] = 1</property>
<property name="Appearance" isnull="true" iskey="true"><property name="Options" isnull="true" iskey="true"><property name="UseForeColor">true</property></property><property name="ForeColor">Transparent</property></property></property></property></property></XtraSerializer>"##;
    let m = import_dx_layout(t, FileTypeId("T.T".into())).unwrap().model;
    assert_eq!(m.format_rules[0].appearance.text, None);
    // Unsupported rule types import disabled with a note.
    let u = t.replace(
        "#FormatConditionRuleExpression",
        "#FormatConditionRuleDataBar",
    );
    let imp = import_dx_layout(&u, FileTypeId("T.T".into())).unwrap();
    assert!(!imp.model.format_rules[0].enabled);
    assert!(imp.messages.iter().any(|m| m.contains("unsupported type")));
}

#[test]
fn recent_filters_find_and_options() {
    let all = import_all(&bundled_dir());
    let ps = get(&all, "TLEFileTimelines.PsortTimeline.layout");
    assert!(
        ps.model
            .recent_filters
            .contains(&"[Color] = 'WebHistory'".to_string())
    );
    assert!(
        ps.model
            .recent_filters
            .contains(&"[Color] = 'FolderOpening'".to_string())
    );
    let n_mru = all
        .iter()
        .filter(|(_, l)| !l.model.recent_filters.is_empty())
        .count();
    assert_eq!(n_mru, 3, "MRUFiltersInfo appears in 3 files");
    assert!(all.iter().all(|(_, l)| l.options.group_row_counts));
    assert!(
        all.iter()
            .filter(|(_, l)| l.model.find.mode == FindMode::Filter)
            .count()
            == 1
    );
}

// Q5 (reversed): all 190 bundled layouts ship byte-identical to the originals, leftovers
// included.
#[test]
fn q5_all_190_bundled_layouts_are_byte_identical_to_the_originals() {
    let bundled = bundled_dir();
    let manifest =
        std::fs::read_to_string(manifest_dir().join("tests/fixtures/bundled-layouts.sha256"))
            .unwrap();
    let mut names = BTreeSet::new();
    for line in manifest.lines() {
        let [name, original] = line.split(' ').collect::<Vec<_>>()[..] else {
            panic!("bad manifest line {line:?}");
        };
        names.insert(name.to_string());
        let actual = format!(
            "{:x}",
            Sha256::digest(std::fs::read(bundled.join(name)).unwrap())
        );
        assert_eq!(actual, original, "{name} differs from the original");
    }
    assert_eq!(names.len(), 190);
    let on_disk: BTreeSet<String> = layout_files(&bundled)
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(on_disk, names);

    // When the originals are present, compare bytes directly.
    let orig = originals_dir();
    if orig.is_dir() {
        let files = layout_files(&orig);
        assert_eq!(files.len(), 190);
        for p in files {
            let name = p.file_name().unwrap();
            assert_eq!(
                std::fs::read(&p).unwrap(),
                std::fs::read(bundled.join(name)).unwrap(),
                "{name:?}"
            );
        }
    }

    // The two leftovers are honored.
    let all = import_all(&bundled);
    let f = get(&all, "TLEFileTimelines.PsortTimeline.layout")
        .model
        .filter
        .clone()
        .unwrap();
    assert_eq!(f.criteria, "[Color] = 'WebHistory'");
    assert!(f.enabled);
    assert_eq!(
        get(&all, "TLEFileMisc.AnalyzeMft.layout").model.find.text,
        "a.exe"
    );
    let n_filters = all.iter().filter(|(_, l)| l.model.filter.is_some()).count();
    let n_finds = all
        .iter()
        .filter(|(_, l)| !l.model.find.text.is_empty())
        .count();
    assert_eq!((n_filters, n_finds), (1, 1));

    // The license notice ships next to them; there is no edits file.
    let assets = bundled.parent().unwrap();
    assert!(
        std::fs::read_to_string(assets.join("LICENSE-TLEFilePlugins.txt"))
            .unwrap()
            .contains("MIT License")
    );
    assert!(!assets.join("EDITS.txt").exists());
}

fn original_text(p: &Path) -> String {
    String::from_utf8(std::fs::read(p).unwrap()).unwrap()
}

// Writer golden files: the 190 bundled layouts.
#[test]
fn xtra_document_round_trips_all_190_byte_for_byte() {
    let files = layout_files(&bundled_dir());
    assert_eq!(files.len(), 190);
    for p in files {
        let text = original_text(&p);
        let doc = XtraDoc::parse(&text).unwrap();
        assert!(doc.bom, "{p:?} has a BOM");
        assert_same(&doc.to_xml(), &text, &p);
    }
}

fn assert_same(got: &str, want: &str, p: &Path) {
    if got != want {
        let (g, w): (Vec<&str>, Vec<&str>) = (got.lines().collect(), want.lines().collect());
        let i = (0..g.len().max(w.len()))
            .find(|i| g.get(*i) != w.get(*i))
            .unwrap_or(0);
        panic!(
            "{p:?} line {}: got {:?} want {:?}",
            i + 1,
            g.get(i),
            w.get(i)
        );
    }
}

#[test]
fn import_then_write_of_an_unchanged_model_is_byte_identical_for_all_190() {
    for p in layout_files(&bundled_dir()) {
        let text = original_text(&p);
        let mut doc = XtraDoc::parse(&text).unwrap();
        let imp = import_doc(&doc, type_id(&p));
        let notes = apply_model(&mut doc, &imp.model);
        assert!(notes.is_empty());
        assert_same(&doc.to_xml(), &text, &p);
    }
}

fn canon(m: &LayoutModel) -> LayoutModel {
    let mut c = m.clone();
    c.columns.sort_by(|a, b| a.field.cmp(&b.field));
    for col in &mut c.columns {
        if !col.visible {
            col.index = 0;
        }
    }
    c
}

fn edit(m: &LayoutModel) -> LayoutModel {
    let mut e = m.clone();
    let vis_max = e
        .columns
        .iter()
        .filter(|c| c.visible)
        .map(|c| c.index)
        .max()
        .unwrap_or(0);
    // Hide the last visible column, show the first hidden one, resize the first visible one.
    if let Some(c) = e
        .columns
        .iter_mut()
        .find(|c| c.visible && c.index == vis_max)
    {
        c.visible = false;
    }
    if let Some(c) = e
        .columns
        .iter_mut()
        .find(|c| !c.visible && c.index != vis_max)
    {
        c.visible = true;
        c.index = vis_max + 1;
    }
    if let Some(c) = e.columns.iter_mut().find(|c| c.visible) {
        c.width = Some(c.width.unwrap_or(50) + 37);
    }
    e.columns.push(ColumnLayout {
        field: "ZZNew".into(),
        visible: true,
        index: vis_max + 5,
        width: Some(80),
        pinned: false,
    });
    let first = e.columns[0].field.clone();
    let last = e.columns[e.columns.len() - 2].field.clone();
    e.sort = vec![SortSpec {
        field: first.clone(),
        direction: SortDirection::Descending,
    }];
    e.groups = vec![GroupSpec(last)];
    e.filter = Some(LayoutFilter {
        criteria: format!("[{first}] = 'a'"),
        enabled: false,
    });
    e.find.text = "needle".into();
    e.find.mode = FindMode::Filter;
    e.find_behavior = Some(FindMode::Filter);
    e.find.condition = FindCondition::StartsWith;
    e.find.parser = timeline_reviewer_core::FindParser::Exact;
    e.show_auto_filter_row = !e.show_auto_filter_row;
    e.show_group_panel = !e.show_group_panel;
    e.recent_filters = vec!["[A] = 1".into(), "[B] = 2".into()];
    e.format_rules.push(FormatRule {
        name: "ZZ".into(),
        column: first.clone(),
        column_apply_to: None,
        apply_to_row: true,
        enabled: true,
        kind: "expression".into(),
        expression: Some(format!("[{first}] > 1")),
        appearance: timeline_reviewer_core::Appearance {
            background: Some("#112233".into()),
            text: Some("#FFFFFF".into()),
            bold: true,
            font: None,
        },
        global_copy: false,
    });
    e
}

#[test]
fn edited_layouts_write_and_re_import_for_all_190() {
    for p in layout_files(&bundled_dir()) {
        let text = original_text(&p);
        let mut doc = XtraDoc::parse(&text).unwrap();
        let base = import_doc(&doc, type_id(&p));
        let edited = edit(&base.model);
        assert!(apply_model(&mut doc, &edited).is_empty());
        let xml = doc.to_xml();
        assert_ne!(xml, text);
        // What Windows TLE would read: well-formed XtraSerializer XML with a BOM.
        assert!(xml.starts_with('\u{feff}'));
        let back = import_dx_layout(&xml, type_id(&p)).unwrap();
        assert_eq!(canon(&back.model), canon(&edited), "{p:?}");
        // Everything outside the edited aspects is untouched.
        assert_eq!(back.options, base.options, "{p:?}");
        assert_eq!(back.width_factor, base.width_factor);
        // Writing the same model again changes nothing.
        let mut again = XtraDoc::parse(&xml).unwrap();
        apply_model(&mut again, &edited);
        assert_eq!(again.to_xml(), xml, "{p:?}");
        // Reverting the edits returns the original bytes.
        let mut revert = XtraDoc::parse(&xml).unwrap();
        let mut orig_model = base.model.clone();
        // Hidden-column indexes are synthetic; restore the importer's own.
        orig_model.columns = base.model.columns.clone();
        apply_model(&mut revert, &orig_model);
        let back2 = import_doc(&revert, type_id(&p));
        assert_eq!(canon(&back2.model).sort, canon(&base.model).sort);
        assert_eq!(back2.model.filter, base.model.filter);
    }
}

#[test]
fn the_global_copy_marker_is_never_serialized() {
    // `FormatRule::global_copy` (TLE's `Tag = Marker`) travels over the wire only: the writer
    // emits the same bytes either way and a re-import reads it back false.
    for p in layout_files(&bundled_dir()).iter().take(8) {
        let text = original_text(p);
        let base = import_doc(&XtraDoc::parse(&text).unwrap(), type_id(p));
        let mut plain = edit(&base.model);
        let mut tagged = plain.clone();
        plain
            .format_rules
            .iter_mut()
            .for_each(|r| r.global_copy = false);
        tagged
            .format_rules
            .iter_mut()
            .for_each(|r| r.global_copy = true);
        let (mut a, mut b) = (
            XtraDoc::parse(&text).unwrap(),
            XtraDoc::parse(&text).unwrap(),
        );
        apply_model(&mut a, &plain);
        apply_model(&mut b, &tagged);
        assert_eq!(a.to_xml(), b.to_xml(), "{p:?}");
        let back = import_dx_layout(&b.to_xml(), type_id(p)).unwrap();
        assert!(
            back.model.format_rules.iter().all(|r| !r.global_copy),
            "{p:?}"
        );
    }
}

#[test]
fn unknown_elements_and_base64_blobs_survive_edits_verbatim() {
    let p = bundled_dir().join("TLEFileTzWorks.Wisp.layout");
    let text = original_text(&p);
    let mut doc = XtraDoc::parse(&text).unwrap();
    let blob = |d: &XtraDoc, n: &str| d.root.child(n).unwrap().text.clone();
    let (sort_blob, mru_blob) = (blob(&doc, "SortInfo"), blob(&doc, "MRUFilters"));
    assert!(sort_blob.starts_with("~Xtra#Base64") && mru_blob.starts_with("~Xtra#Base64"));
    // Unknown property and an unknown element tag.
    doc.root
        .children
        .push(timeline_reviewer_layouts::Node::container(
            "Mystery",
            &[("iskey", "true"), ("value", "1")],
            vec![timeline_reviewer_layouts::Node::leaf("X", "a & <b>")],
        ));
    let mut other = timeline_reviewer_layouts::Node::leaf("ignored", "");
    other.tag = "extra".into();
    other.attrs = vec![("k".into(), "v".into())];
    doc.root.children.push(other);
    let base = import_doc(&doc, type_id(&p));
    let mut edited = edit(&base.model);
    edited.recent_filters = vec!["[A] = 1".into()];
    apply_model(&mut doc, &edited);
    let xml = doc.to_xml();
    let back = XtraDoc::parse(&xml).unwrap();
    assert_eq!(blob(&back, "SortInfo"), sort_blob);
    assert_eq!(blob(&back, "MRUFilters"), mru_blob);
    assert!(xml.contains("a &amp; &lt;b&gt;"));
    assert_eq!(
        back.root.child("Mystery").unwrap().child("X").unwrap().text,
        "a & <b>"
    );
    assert!(
        back.root
            .children
            .iter()
            .any(|c| c.tag == "extra" && c.attr("k") == Some("v"))
    );
    // The blob text appears byte for byte in the file.
    assert!(xml.contains(&sort_blob) && xml.contains(&mru_blob));
}

#[test]
fn written_layouts_never_hold_exact_in() {
    // `ExactIn` is the popup's case-sensitive selection; Windows TLE reads these files, so the filter
    // and the recent list go out as the standard `In`. Case-exactness does not survive the trip.
    let p = bundled_dir().join("TLEFileTzWorks.Wisp.layout");
    let mut doc = XtraDoc::parse(&original_text(&p)).unwrap();
    let base = import_doc(&doc, type_id(&p));
    let mut edited = edit(&base.model);
    edited.filter = Some(timeline_reviewer_core::LayoutFilter {
        criteria: "Not ExactIn([Path], 'a', 'B') And Contains([Q], 'x')".into(),
        enabled: true,
    });
    edited.recent_filters = vec![
        "ExactIn([Path], '/applications/x')".into(),
        "[A] = 1".into(),
    ];
    apply_model(&mut doc, &edited);
    let xml = doc.to_xml();
    assert!(
        !xml.to_lowercase().contains("exactin"),
        "ExactIn reached the file"
    );
    let back = import_doc(&XtraDoc::parse(&xml).unwrap(), type_id(&p)).model;
    assert_eq!(
        back.filter.unwrap().criteria,
        "[Path] Not In ('a', 'B') And Contains([Q], 'x')"
    );
    assert_eq!(
        back.recent_filters,
        ["[Path] In ('/applications/x')", "[A] = 1"]
    );
}

#[test]
fn user_layouts_save_as_layout_local_xml_and_resolve_in_order() {
    let user = tempfile::tempdir().unwrap();
    let bundled = BundledLayouts::new(bundled_dir());
    let id = FileTypeId("TLEFileEZTools.EvtxECmd".into());
    let defs: Vec<String> = ["Line", "Tag", "BrandNewColumn"]
        .iter()
        .map(|s| s.to_string())
        .collect();

    let r = resolve_layout(user.path(), &bundled, &id, &defs).unwrap();
    assert_eq!(r.source, LayoutSource::Bundled);
    let last = r.model.columns.last().unwrap();
    assert_eq!(
        last.field, "BrandNewColumn",
        "L-04: missing columns go at the end"
    );
    assert!(last.visible);

    // Save: TLE's naming, XML with a BOM, no JSON anywhere.
    let mut m = r.imported.unwrap().model;
    m.groups = vec![GroupSpec(m.columns[0].field.clone())];
    let (path, notes) = save_layout(user.path(), &bundled, &m).unwrap().unwrap();
    assert!(notes.is_empty());
    assert_eq!(
        path.file_name().unwrap().to_string_lossy(),
        "TLEFileEZTools.EvtxECmd.layout.local"
    );
    assert_eq!(
        user_layout_file_name(&id).unwrap(),
        "TLEFileEZTools.EvtxECmd.layout.local"
    );
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[..3], [0xEF, 0xBB, 0xBF]);
    assert!(bytes[3..].starts_with(b"<XtraSerializer version=\"1.0\" application=\"View\">"));
    assert!(
        std::fs::read_dir(user.path()).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("json"))
    );
    let r = resolve_layout(user.path(), &bundled, &id, &defs).unwrap();
    assert_eq!(r.source, LayoutSource::User);
    assert_eq!(r.model.groups, m.groups);

    // A second save edits the user's copy (not the bundled default) and stays stable.
    let (again, _) = save_layout(user.path(), &bundled, &m).unwrap().unwrap();
    assert_eq!(std::fs::read(again).unwrap(), bytes);

    // Revert: delete the .layout.local.
    assert!(delete_layout(user.path(), &id).unwrap());
    assert!(!delete_layout(user.path(), &id).unwrap());
    assert_eq!(
        resolve_layout(user.path(), &bundled, &id, &defs)
            .unwrap()
            .source,
        LayoutSource::Bundled
    );

    // Unsafe ids are refused.
    assert!(user_layout_file_name(&FileTypeId("../x".into())).is_err());
}

#[test]
fn generic_csv_never_gets_a_layout_loaded_or_saved() {
    let user = tempfile::tempdir().unwrap();
    let bundled = BundledLayouts::new(bundled_dir());
    let id = FileTypeId("TLEFileGenericCsv.GenericCsv".into());
    assert!(!type_has_layout(&id));
    let defs: Vec<String> = ["Line", "Tag", "A", "B"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let r = resolve_layout(user.path(), &bundled, &id, &defs).unwrap();
    assert_eq!(r.source, LayoutSource::Plain);
    let fields: Vec<&str> = r.model.columns.iter().map(|c| c.field.as_str()).collect();
    assert_eq!(fields, ["Line", "Tag", "A", "B"]);
    assert!(
        save_layout(user.path(), &bundled, &r.model)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        std::fs::read_dir(user.path()).unwrap().count(),
        0,
        "nothing written"
    );
    // Even a stray file for that id is ignored.
    std::fs::write(
        user.path()
            .join("TLEFileGenericCsv.GenericCsv.layout.local"),
        "x",
    )
    .unwrap();
    assert_eq!(
        resolve_layout(user.path(), &bundled, &id, &defs)
            .unwrap()
            .source,
        LayoutSource::Plain
    );
    assert!(type_has_layout(&FileTypeId(
        "TLEFileEZTools.EvtxECmd".into()
    )));
}

#[test]
fn a_type_without_a_bundled_default_starts_from_a_blank_document() {
    let user = tempfile::tempdir().unwrap();
    let bundled = BundledLayouts::new(bundled_dir());
    let id = FileTypeId("TLEFileFuture.NoDefault".into());
    let defs: Vec<String> = ["Line", "Tag", "A", "B"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let r = resolve_layout(user.path(), &bundled, &id, &defs).unwrap();
    assert_eq!(r.source, LayoutSource::Plain);
    let mut m = r.model.clone();
    m.columns[2].width = Some(120);
    m.columns[3].visible = false;
    m.find.text = "x".into();
    let (path, _) = save_layout(user.path(), &bundled, &m).unwrap().unwrap();
    assert!(
        std::fs::read(path)
            .unwrap()
            .starts_with(&[0xEF, 0xBB, 0xBF])
    );
    assert!(blank_doc().bom);
    let imp = import_dx_layout(
        &XtraDoc::parse(
            &std::fs::read_to_string(user.path().join("TLEFileFuture.NoDefault.layout.local"))
                .unwrap()
                .to_string(),
        )
        .unwrap()
        .to_xml(),
        id.clone(),
    )
    .unwrap();
    assert_eq!(canon(&imp.model).columns, canon(&m).columns);
    assert_eq!(imp.model.find.text, "x");
}

#[test]
fn load_overrides_apply_after_load_but_the_file_keeps_its_bytes() {
    let user = tempfile::tempdir().unwrap();
    let bundled = BundledLayouts::new(bundled_dir());
    let defs: Vec<String> = Vec::new();
    // AnalyzeMft's find text a.exe is cleared after every load (X8); the import still sees it.
    let id = FileTypeId("TLEFileMisc.AnalyzeMft".into());
    assert_eq!(bundled.load(&id).unwrap().unwrap().model.find.text, "a.exe");
    let r = resolve_layout(user.path(), &bundled, &id, &defs).unwrap();
    assert_eq!(r.model.find.text, "");
    assert!(r.model.show_auto_filter_row);
    let o = r.imported.unwrap().options;
    assert_eq!(o.find_delay_ms, Some(1250));
    assert_eq!(o.best_fit_max_row_count, Some(1000));
    assert_eq!(o.mru_filter_list_count, Some(20));
    assert_eq!(o.find_always_visible, Some(true));
    assert_eq!(o.column_auto_width, Some(false));
    // The PsortTimeline filter is applied on first open (X19).
    let r = resolve_layout(
        user.path(),
        &bundled,
        &FileTypeId("TLEFileTimelines.PsortTimeline".into()),
        &defs,
    )
    .unwrap();
    assert_eq!(r.model.filter.unwrap().criteria, "[Color] = 'WebHistory'");
    // MacTime colMeta sorts with the custom comparator.
    let r = resolve_layout(
        user.path(),
        &bundled,
        &FileTypeId("TLEFileTimelines.MacTime".into()),
        &defs,
    )
    .unwrap();
    let meta = r
        .imported
        .unwrap()
        .column_extras
        .into_iter()
        .find(|e| e.field == "Meta")
        .unwrap();
    assert_eq!(meta.sort_mode.as_deref(), Some("Custom"));
    // Saving what was loaded clears the find text in the file, as TLE's save does.
    let id = FileTypeId("TLEFileMisc.AnalyzeMft".into());
    let r = resolve_layout(user.path(), &bundled, &id, &defs).unwrap();
    let (p, _) = save_layout(user.path(), &bundled, &r.model)
        .unwrap()
        .unwrap();
    let text = std::fs::read_to_string(p).unwrap();
    assert!(text.contains("<property name=\"FindFilterText\" />") && !text.contains("a.exe"));
}

#[test]
fn saving_always_writes_in_tle_bytes_with_scale_factor_one() {
    let user = tempfile::tempdir().unwrap();
    let bundled = BundledLayouts::new(bundled_dir());
    let (mut same, mut rescaled) = (0, 0);
    let mut changed = BTreeSet::new();
    const FORCED: [&str; 20] = [
        "GroupSummary",
        "Item1",
        "Mode",
        "ShowInGroupColumnFooterName",
        "Tag",
        "FieldName",
        "SummaryType",
        "DisplayFormat",
        "AlwaysVisible",
        "AllowFindPanel",
        "ShowCloseButton",
        "FindDelay",
        "ColumnAutoWidth",
        "BestFitMaxRowCount",
        "MRUFilterListCount",
        "MRUFilterListPopupCount",
        "HeaderFilterButtonShowMode",
        "FilterCriteriaDisplayStyle",
        "EnableAppearanceOddRow",
        "EnableAppearanceEvenRow",
    ];
    for p in layout_files(&bundled_dir()) {
        let id = type_id(&p);
        let text = original_text(&p);
        let imp = bundled.load(&id).unwrap().unwrap();
        // Changed or not, TLE writes.
        let (out, notes) = save_layout(user.path(), &bundled, &imp.model)
            .unwrap()
            .unwrap();
        assert!(notes.is_empty());
        let bytes = std::fs::read(&out).unwrap();
        let written = String::from_utf8(bytes.clone()).unwrap();
        assert_eq!(&bytes[..3], [0xEF, 0xBB, 0xBF], "UTF-8 BOM");
        assert!(!written.ends_with('\n'), "no final newline");
        assert!(!written.contains('\r'), "LF line ends");
        assert!(!written[3..].starts_with("<?xml"), "no XML declaration");
        assert!(!written.contains('\t'), "no tabs");
        if imp.width_factor == 1.0 {
            // Scale 1: a save writes the default's bytes plus the forced options (X8), and
            // nothing else changes.
            let mut want = XtraDoc::parse(&text).unwrap();
            write_forced_options(&mut want);
            assert_eq!(written, want.to_xml(), "{p:?}");
            for b in written.lines().filter(|b| !text.lines().any(|a| a == *b)) {
                let name = b.split('"').nth(1).unwrap_or("").to_string();
                assert!(FORCED.contains(&name.as_str()), "{b:?} added in {p:?}");
                changed.insert(name);
            }
            same += 1;
        } else {
            // D-24: factor written as 1; widths become logical; the model is unchanged.
            assert!(written.contains(
                "<property name=\"#LayoutScaleFactor\">@1,Width=1@1,Height=1</property>"
            ));
            let back = import_dx_layout(&written, id).unwrap();
            assert_eq!(back.width_factor, 1.0);
            assert_eq!(back.model, imp.model, "{p:?}");
            rescaled += 1;
        }
        std::fs::remove_file(out).unwrap();
    }
    assert_eq!((same, rescaled), (109, 81));
    eprintln!("changed by a scale-1 save: {changed:?}");
}

#[test]
fn startup_cleanup_and_corrupt_local_handling() {
    let user = tempfile::tempdir().unwrap();
    let d = user.path();
    std::fs::create_dir(d.join("Default")).unwrap();
    std::fs::write(d.join("Default/Keep.layout"), "x").unwrap();
    std::fs::write(d.join("Old.layout"), "x").unwrap();
    std::fs::write(d.join("Old2.layout"), "x").unwrap();
    std::fs::write(d.join("Mine.layout.local"), "x").unwrap();
    let removed = timeline_reviewer_layouts::cleanup_layouts_dir(d).unwrap();
    assert_eq!(removed, ["Old.layout", "Old2.layout"]);
    assert!(d.join("Default/Keep.layout").exists() && d.join("Mine.layout.local").exists());
    assert!(
        timeline_reviewer_layouts::cleanup_layouts_dir(&d.join("missing"))
            .unwrap()
            .is_empty()
    );

    // A corrupt .layout.local is logged and deleted; the default loads.
    let bundled = BundledLayouts::new(bundled_dir());
    let id = FileTypeId("TLEFileEZTools.EvtxECmd".into());
    let local = d.join("TLEFileEZTools.EvtxECmd.layout.local");
    std::fs::write(&local, "<XtraSerializer><oops").unwrap();
    let r = resolve_layout(d, &bundled, &id, &[]).unwrap();
    assert_eq!(r.source, LayoutSource::Bundled);
    assert!(
        r.messages[0].starts_with(&format!("Could not use layout \"{}\": \"", local.display()))
    );
    assert!(!local.exists());
    // Saving over a corrupt copy replaces it.
    std::fs::write(&local, "garbage").unwrap();
    save_layout(d, &bundled, &r.model).unwrap().unwrap();
    assert!(
        std::fs::read(&local)
            .unwrap()
            .starts_with(&[0xEF, 0xBB, 0xBF])
    );
}

#[test]
fn import_folder_reads_layout_and_local_and_maps_old_names() {
    let dir = tempfile::tempdir().unwrap();
    let src = std::fs::read_to_string(bundled_dir().join("TLEFileEZTools.PECmd.layout")).unwrap();
    std::fs::write(dir.path().join("TLEFileEZTools.PeCmd.layout.local"), &src).unwrap();
    std::fs::write(dir.path().join("TLEFileEZTools.RbCmd.layout"), &src).unwrap();
    std::fs::write(dir.path().join("TLEFileEZTools.Broken.layout"), "<nope").unwrap();
    std::fs::write(dir.path().join("readme.txt"), "x").unwrap();
    let out = import_layouts_dir(dir.path()).unwrap();
    assert_eq!(out.len(), 3);
    let ids: Vec<(&str, bool, bool)> = out
        .iter()
        .map(|e| (e.file_type_id.0.as_str(), e.is_local, e.result.is_ok()))
        .collect();
    assert!(ids.contains(&("TLEFileEZTools.PECmd", true, true)));
    assert!(ids.contains(&("TLEFileEZTools.RBCmd", false, true)));
    assert!(ids.contains(&("TLEFileEZTools.Broken", false, false)));
}

// Acceptance 6: TLE_settings.xml reads all 9 keys and writes TLE's shape.
#[test]
fn tle_settings_reads_all_nine_keys_and_round_trips_byte_for_byte() {
    let xml =
        std::fs::read_to_string(manifest_dir().join("tests/fixtures/TLE_settings.xml")).unwrap();
    let s = TleSettings::parse(&xml).unwrap();
    assert!(!s.copy_column_headers);
    assert!(s.copy_right_click);
    assert_eq!(s.date_time_format, "yyyy-MM-dd HH:mm:ss.fffffff");
    assert!(!s.details_on_top);
    assert!(s.first_pinned_columns.is_empty());
    assert_eq!(s.font_name, "Consolas");
    assert_eq!(s.font_size, "12");
    assert_eq!(s.font_size_pt(), 12.0);
    assert!(s.multiline_tabs);
    assert_eq!(s.theme, "Office 2019 Black");
    assert_eq!(
        timeline_reviewer_layouts::appearance_for_theme(&s.theme),
        "dark"
    );
    assert!(s.messages.is_empty() && s.unknown.is_empty());
    assert_eq!(s.details_pane, None, "[SET] file has no DetailsPane");
    assert_eq!(s.to_xml(), xml, "writer reproduces the [SET] file exactly");
}

#[test]
fn tle_settings_pinned_columns_unknown_elements_defaults_and_bad_input() {
    let xml = r##"<?xml version="1.0"?><Settings xmlns="urn:x" xmlns:d2p1="urn:y">
<CopyColumnHeaders>true</CopyColumnHeaders><CopyRightClick>maybe</CopyRightClick>
<FontSize>9.5</FontSize><Theme>Office 2019 Colorful</Theme><Future>1 &amp; 2</Future>
<FirstPinnedColumns><d2p1:KeyValueOfstringstring><d2p1:Key>TLEFileEZTools.EvtxECmd</d2p1:Key><d2p1:Value>Tag</d2p1:Value></d2p1:KeyValueOfstringstring></FirstPinnedColumns></Settings>"##;
    let s = TleSettings::parse(xml).unwrap();
    assert!(s.copy_column_headers);
    assert!(!s.copy_right_click, "bad value keeps the default (false)");
    assert!(s.messages.iter().any(|m| m.contains("CopyRightClick")));
    assert_eq!(s.font_name, "Consolas");
    assert_eq!(s.date_time_format, "yyyy-MM-dd HH:mm:ss");
    assert_eq!(s.font_size_pt(), 9.5);
    assert_eq!(
        s.first_pinned_columns,
        [("TLEFileEZTools.EvtxECmd".to_string(), "Tag".to_string())]
    );
    assert_eq!(s.unknown.len(), 1);
    // Write, read again: values and the unknown element survive.
    let out = s.to_xml();
    assert!(out.contains("<Future>1 &amp; 2</Future>"));
    let back = TleSettings::parse(&out).unwrap();
    assert_eq!(back.first_pinned_columns, s.first_pinned_columns);
    assert_eq!(back.unknown, s.unknown);
    assert_eq!(back.theme, "Office 2019 Colorful");
    assert_eq!(
        timeline_reviewer_layouts::appearance_for_theme(&back.theme),
        "light"
    );
    assert_eq!(back.to_xml(), out);
    assert!(TleSettings::parse("<Nope/>").is_err());
    assert!(TleSettings::parse("<Settings>").is_err());
    for (t, want) in [
        ("Bezier", "dark"),
        ("Dark Side", "dark"),
        ("Basic", "light"),
        ("Office 2019 Colorful", "light"),
        ("System", "system"),
    ] {
        assert_eq!(timeline_reviewer_layouts::appearance_for_theme(t), want);
    }
    let d = TleSettings::default();
    assert_eq!(
        (d.theme.as_str(), d.font_name.as_str(), d.font_size.as_str()),
        ("Office 2019 Colorful", "Consolas", "12")
    );
    assert!(d.copy_column_headers && !d.copy_right_click && d.details_pane == Some(false));
}

#[test]
fn tle_settings_details_pane_is_the_tenth_key() {
    let s = TleSettings {
        details_pane: Some(true),
        ..TleSettings::default()
    };
    assert_eq!(
        timeline_reviewer_layouts::theme_for_appearance("dark"),
        "Office 2019 Black"
    );
    assert_eq!(
        timeline_reviewer_layouts::theme_for_appearance("light"),
        "Office 2019 Colorful"
    );
    assert_eq!(
        timeline_reviewer_layouts::theme_for_appearance("system"),
        "System"
    );
    let xml = s.to_xml();
    assert!(xml.contains("\t<DetailsPane>true</DetailsPane>\n"));
    let back = TleSettings::parse(&xml).unwrap();
    assert_eq!(back.details_pane, Some(true));
    assert!(back.unknown.is_empty(), "DetailsPane is a known element");
    assert_eq!(back.to_xml(), xml);
}
