//! M15: format-rule fonts and the Unique/Duplicate kinds through the layout reader and writer.

use std::path::PathBuf;
use timeline_reviewer_core::{
    Appearance, FORMAT_RULE_KIND_DUPLICATE, FORMAT_RULE_KIND_EXPRESSION, FORMAT_RULE_KIND_UNIQUE,
    FileTypeId, FormatRule, RuleFont,
};
use timeline_reviewer_layouts::{XtraDoc, apply_model, import_doc, import_dx_layout};

fn mac_time() -> (String, FileTypeId) {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../filetypes/assets/layouts/Default/TLEFileTimelines.MacTime.layout");
    (
        String::from_utf8(std::fs::read(&p).unwrap()).unwrap(),
        FileTypeId("TLEFileTimelines.MacTime".into()),
    )
}

fn rule(name: &str, kind: &str, appearance: Appearance) -> FormatRule {
    FormatRule {
        name: name.into(),
        column: "FileName".into(),
        column_apply_to: None,
        apply_to_row: true,
        enabled: true,
        kind: kind.into(),
        expression: (kind == FORMAT_RULE_KIND_EXPRESSION).then(|| "[Line] > 1".into()),
        appearance,
        global_copy: false,
    }
}

#[test]
fn a_bold_only_rule_keeps_the_layouts_tahoma_8_25_face() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../filetypes/assets/layouts/Default");
    let mut bold = 0;
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_none_or(|x| x != "layout") {
            continue;
        }
        let text = String::from_utf8(std::fs::read(&p).unwrap()).unwrap();
        let id = FileTypeId(p.file_stem().unwrap().to_string_lossy().into_owned());
        for r in import_dx_layout(&text, id).unwrap().model.format_rules {
            if r.appearance.bold {
                bold += 1;
                // "Tahoma, 8.25pt, style=Bold" is the default a bold rule carries: no font is stored.
                assert!(r.appearance.font.is_none(), "{p:?}");
            }
        }
    }
    assert_eq!(bold, 28);
}

#[test]
fn rule_fonts_and_aggregate_kinds_round_trip() {
    let (text, id) = mac_time();
    let mut doc = XtraDoc::parse(&text).unwrap();
    let base = import_doc(&doc, id.clone());
    let mut model = base.model.clone();
    model.format_rules = vec![
        rule(
            "Italic",
            FORMAT_RULE_KIND_EXPRESSION,
            Appearance {
                background: Some("#FFFF00".into()),
                text: Some("#808000".into()),
                bold: false,
                font: Some(RuleFont {
                    family: Some("Tahoma".into()),
                    size_centipoints: Some(825),
                    italic: true,
                    strikeout: true,
                    underline: false,
                }),
            },
        ),
        rule(
            "Big",
            FORMAT_RULE_KIND_EXPRESSION,
            Appearance {
                bold: true,
                font: Some(RuleFont {
                    family: Some("Segoe UI".into()),
                    size_centipoints: Some(1200),
                    ..RuleFont::default()
                }),
                ..Appearance::default()
            },
        ),
        rule(
            "Dup",
            FORMAT_RULE_KIND_DUPLICATE,
            Appearance {
                background: Some("#FF0000".into()),
                ..Appearance::default()
            },
        ),
        rule(
            "Uniq",
            FORMAT_RULE_KIND_UNIQUE,
            Appearance {
                text: Some("#00B050".into()),
                ..Appearance::default()
            },
        ),
    ];
    assert!(apply_model(&mut doc, &model).is_empty());
    let xml = doc.to_xml();
    assert!(xml.contains("Tahoma, 8.25pt, style=Italic, Strikeout"));
    assert!(xml.contains("Segoe UI, 12pt, style=Bold"));
    let back = import_dx_layout(&xml, id).unwrap();
    assert_eq!(back.model.format_rules, model.format_rules);
}
