//! DevExpress `.layout.local` writer (SPEC §3.7). User layouts are TLE's own XtraSerializer
//! XML, so Windows TLE opens them and this app opens TLE's.
//!
//! The writer edits a base document (the user's existing `.layout.local`, else the bundled
//! default, else a blank one) and rewrites only the aspects that differ from what the base
//! imports as. Everything it does not understand stays verbatim, including the two
//! `~Xtra#Base64...` blobs, which are never decoded. Importing and writing an unchanged model
//! reproduces the file byte for byte.

use crate::dx::{ImportedLayout, field_of, import_doc, scaled};
use crate::xtra::{Node, XtraDoc, item_index};
use timeline_reviewer_core::{
    Appearance, FORMAT_RULE_KIND_DUPLICATE, FORMAT_RULE_KIND_EXPRESSION, FORMAT_RULE_KIND_UNIQUE,
    FindCondition, FindMode, FindParser, FormatRule, LayoutModel, SortDirection,
};

const BLANK: &str = include_str!("blank.layout.xml");

/// A blank layout document (no columns), shaped like the bundled scale-1 layouts.
pub fn blank_doc() -> XtraDoc {
    let mut doc = XtraDoc::parse(BLANK).expect("blank layout template parses");
    doc.bom = true;
    doc
}

fn b(v: bool) -> &'static str {
    if v { "true" } else { "false" }
}

fn item_node(index: usize, children: Vec<Node>) -> Node {
    Node::container(
        &format!("Item{}", index + 1),
        &[("isnull", "true"), ("iskey", "true")],
        children,
    )
}

fn set_count(n: &mut Node, count: usize) {
    n.set_attr("value", &count.to_string());
}

/// What D-24 writes: macOS has no Windows DPI scaling.
pub const SCALE_FACTOR_ONE: &str = "@1,Width=1@1,Height=1";

/// D-24: make the document's `#LayoutScaleFactor` `@1,Width=1@1,Height=1`. A document saved
/// at another factor (the 81 bundled `@9` files) has its pixel-valued properties converted
/// to logical pixels first, so the layout looks the same. Those are each column's `Width`,
/// `MinWidth`, and `MaxWidth`, and `OptionsEditForm/PopupEditFormWidth` (933 at `@9`).
/// Every other numeric property in the 81 files (`RowHeight`, `FixedLineWidth`,
/// `DetailHeight`, the `-1` sentinels, counts, delays) is identical in the `@1` files, so it
/// is not pixel-scaled. Call before
/// `apply_model` when saving; `apply_model` alone leaves the factor as it is, which keeps
/// read then write byte-identical.
pub fn normalize_scale_factor(doc: &mut XtraDoc) {
    let factor = import_doc(doc, timeline_reviewer_core::FileTypeId(String::new())).width_factor;
    if (factor - 1.0).abs() > f64::EPSILON
        && let Some(cols) = doc.root.child_mut("Columns")
    {
        for item in cols
            .children
            .iter_mut()
            .filter(|c| item_index(c.name()).is_some())
        {
            for name in ["Width", "MinWidth", "MaxWidth"] {
                if let Some(raw) = item.uint(name) {
                    item.set_leaf(name, &scaled(raw, factor).to_string(), &[]);
                }
            }
        }
    }
    if (factor - 1.0).abs() > f64::EPSILON
        && let Some(w) = doc
            .root
            .child_mut("OptionsEditForm")
            .and_then(|f| f.child_mut("PopupEditFormWidth"))
        && let Ok(raw) = w.text.trim().parse::<u32>()
    {
        w.text = scaled(raw, factor).to_string();
    }
    if let Some(n) = doc.root.child_mut("#LayoutScaleFactor") {
        n.text = SCALE_FACTOR_ONE.to_string();
    }
}

/// Apply `model` to `doc`. Returns notes for rules the writer could not express.
pub fn apply_model(doc: &mut XtraDoc, model: &LayoutModel) -> Vec<String> {
    let base: ImportedLayout = import_doc(doc, model.file_type_id.clone());
    let mut notes = Vec::new();
    write_columns(doc, &base, model);
    write_sort(doc, &base, model);
    write_filter(doc, &base, model);
    write_find(doc, &base, model);
    write_panels(doc, &base, model);
    write_rules(doc, &base, model, &mut notes);
    write_recent(doc, &base, model);
    notes
}

/// TLE saves the live grid with `StoreAllOptions`, so every option it forces after a load
/// (X8; `apply_load_overrides`) is written as the live grid holds it. The model
/// carries two of them (find text, auto filter row), which `apply_model` writes; the rest
/// have no model field and the grid always holds the forced value, so this writes them.
/// The full list is every grid-option assignment in TLE's tab setup. Written:
/// - (`FindPanelVisible` is not forced: TLE's tab setup has no setter for it, and 188 of
///   the 190 bundled files hold false. It is kept as the file has it.)
/// - `OptionsBehavior`: `EditorShowMode` MouseDown, `AllowDeleteRows` False,
///   `AllowIncrementalSearch` true.
/// - `OptionsSelection`: `MultiSelect` true, `MultiSelectMode` CellSelect.
/// - `OptionsView`: `BestFitMaxRowCount` 1000, `EnableAppearanceEvenRow` and
///   `EnableAppearanceOddRow` true, `ShowAutoFilterRow` true (the
///   model field), `HeaderFilterButtonShowMode` SmartTag (2),
///   `FilterCriteriaDisplayStyle` Visual (1), `ColumnAutoWidth` false,
///   `RowAutoHeight` true.
/// - `OptionsMenu`: `ShowConditionalFormattingItem` true.
/// - `OptionsFilter`: `DefaultFilterEditorView` VisualAndText (2),
///   `ColumnFilterPopupMode` Excel (1), `MRUFilterListCount` 20,
///   `MRUFilterListPopupCount` 20.
/// - `OptionsFind`: `ShowCloseButton` false, `AlwaysVisible` true, `FindDelay`
///   1250.
/// - A `Count` group summary when the `GroupSummary` collection is empty (TLE skips the add when
///   `GroupSummary.Count` is not zero, so an item of any other type also suppresses it),
///   `SortMode` `Custom` on `colMeta` (`LayoutColumnNames` pass), and
///   `FindFilterText` emptied .
///
/// TLE also forces options whose value is the DevExpress default, so XtraSerializer
/// omits them and most of the 190 bundled files do not carry them: `OptionsFind`
/// `AllowFindPanel` true (absent in 188 of 190), `OptionsBehavior`
/// `Editable` true and `ReadOnly` false, `OptionsFind` `ShowClearButton`
/// true and `ShowSearchNavButtons` true, `OptionsFilter`
/// `AllowMRUFilterList` true and `AllowColumnMRUFilterList` true. A save
/// rewrites these only when the document already holds the node (a user file with a
/// non-default value); otherwise they stay absent, as TLE's own saves leave them.
/// UNVERIFIED (Q8): that those values are the serializer defaults. `OptionsFind`
/// `FindPanelLocation` (value 0) is not written at all: no bundled file has it and the
/// enum member name for 0 is unknown.
///
/// Call after `apply_model` on a save. It is not part of `apply_model`, so parse then write
/// of a never-loaded file stays byte-identical.
pub fn write_forced_options(doc: &mut XtraDoc) {
    let behavior = options_node(
        doc,
        "OptionsBehavior",
        &[
            "OptionsSelection",
            "OptionsView",
            "OptionsFilter",
            "OptionsFind",
        ],
    );
    behavior.set_leaf(
        "AllowIncrementalSearch",
        "true",
        &["AllowDeleteRows", "EditorShowMode"],
    );
    behavior.set_leaf("AllowDeleteRows", "False", &["EditorShowMode"]);
    behavior.set_leaf("EditorShowMode", "MouseDown", &[]);
    set_if_present(behavior, "Editable", "true");
    set_if_present(behavior, "ReadOnly", "false");
    let selection = options_node(
        doc,
        "OptionsSelection",
        &["OptionsView", "OptionsFilter", "OptionsFind"],
    );
    selection.set_leaf("MultiSelectMode", "CellSelect", &["MultiSelect"]);
    selection.set_leaf("MultiSelect", "true", &[]);
    let view = options_node(doc, "OptionsView", &["OptionsFilter", "OptionsFind"]);
    view.set_leaf(
        "BestFitMaxRowCount",
        "1000",
        &["HeaderFilterButtonShowMode"],
    );
    view.set_leaf(
        "HeaderFilterButtonShowMode",
        "SmartTag",
        &["ColumnAutoWidth", "RowAutoHeight", "ShowAutoFilterRow"],
    );
    view.set_leaf(
        "ColumnAutoWidth",
        "false",
        &["RowAutoHeight", "ShowAutoFilterRow"],
    );
    view.set_leaf("RowAutoHeight", "true", &["ShowAutoFilterRow"]);
    view.set_leaf(
        "EnableAppearanceOddRow",
        "true",
        &["EnableAppearanceEvenRow"],
    );
    view.set_leaf(
        "EnableAppearanceEvenRow",
        "true",
        &["FilterCriteriaDisplayStyle"],
    );
    view.set_leaf("FilterCriteriaDisplayStyle", "Visual", &[]);
    let filter = options_node(doc, "OptionsFilter", &["OptionsFind"]);
    filter.set_leaf(
        "DefaultFilterEditorView",
        "VisualAndText",
        &[
            "UseNewCustomFilterDialog",
            "MRUFilterListCount",
            "MRUFilterListPopupCount",
            "ColumnFilterPopupMode",
        ],
    );
    filter.set_leaf(
        "MRUFilterListCount",
        "20",
        &["MRUFilterListPopupCount", "ColumnFilterPopupMode"],
    );
    filter.set_leaf("MRUFilterListPopupCount", "20", &["ColumnFilterPopupMode"]);
    filter.set_leaf("ColumnFilterPopupMode", "Excel", &[]);
    set_if_present(filter, "AllowMRUFilterList", "true");
    set_if_present(filter, "AllowColumnMRUFilterList", "true");
    let menu = options_node(doc, "OptionsMenu", &["OptionsEditForm", "FixedLineWidth"]);
    menu.set_leaf("ShowConditionalFormattingItem", "true", &[]);
    let find = options_node(
        doc,
        "OptionsFind",
        &["OptionsMenu", "OptionsEditForm", "FixedLineWidth"],
    );
    set_if_present(find, "AllowFindPanel", "true");
    find.set_leaf("FindDelay", "1250", &["ShowCloseButton", "AlwaysVisible"]);
    find.set_leaf("ShowCloseButton", "false", &["AlwaysVisible"]);
    find.set_leaf("AlwaysVisible", "true", &[]);
    set_if_present(find, "ShowClearButton", "true");
    set_if_present(find, "ShowSearchNavButtons", "true");
    if let Some(cols) = doc.root.child_mut("Columns") {
        for item in cols
            .children
            .iter_mut()
            .filter(|c| item_index(c.name()).is_some())
        {
            if item.value("Name").map(field_of).as_deref() == Some("Meta") {
                item.set_leaf("SortMode", "Custom", &["Width", "MinWidth", "MaxWidth"]);
            }
        }
    }
    // TLE: `if (GridView.GroupSummary.Count != 0) skip`. Any item blocks the add.
    let summary_is_empty = doc
        .root
        .child("GroupSummary")
        .is_none_or(|g| g.items().is_empty());
    if summary_is_empty {
        if doc.root.child("GroupSummary").is_none() {
            doc.root.insert_before(
                Node::container("GroupSummary", &[("iskey", "true"), ("value", "0")], vec![]),
                &["ActiveFilterString", "FormatRules"],
            );
        }
        let g = doc.root.child_mut("GroupSummary").expect("just ensured");
        let n = g.items().len();
        g.children.push(item_node(
            n,
            vec![
                Node::leaf("Mode", "AllRows"),
                Node::container("ShowInGroupColumnFooterName", &[], vec![]),
                Node::container("Tag", &[("isnull", "true")], vec![]),
                Node::container("FieldName", &[], vec![]),
                Node::leaf("SummaryType", "Count"),
                Node::leaf("DisplayFormat", " (Count: {0:N0})"),
            ],
        ));
        set_count(g, n + 1);
    }
}

fn write_columns(doc: &mut XtraDoc, base: &ImportedLayout, model: &LayoutModel) {
    let factor = base.width_factor;
    if doc.root.child("Columns").is_none() {
        doc.root.insert_before(
            Node::container("Columns", &[("iskey", "true"), ("value", "0")], vec![]),
            &["ViewCaption", "BorderStyle"],
        );
    }
    let cols = doc.root.child_mut("Columns").expect("Columns exists");
    for mc in &model.columns {
        let bc = base.model.columns.iter().find(|c| c.field == mc.field);
        let pos = cols.children.iter().position(|i| {
            item_index(i.name()).is_some()
                && i.value("Name").map(field_of).as_deref() == Some(&mc.field)
        });
        match (bc, pos) {
            (Some(bc), Some(pos)) => {
                let item = &mut cols.children[pos];
                if mc.width != bc.width {
                    match mc.width {
                        Some(w) => {
                            let raw = (f64::from(w) * factor).round() as u32;
                            item.set_leaf("Width", &raw.to_string(), &["MinWidth", "MaxWidth"]);
                        }
                        None => item.remove_child("Width"),
                    }
                }
                if mc.visible != bc.visible || (mc.visible && mc.index != bc.index) {
                    if mc.visible {
                        item.set_leaf(
                            "VisibleIndex",
                            &mc.index.to_string(),
                            &["Visible", "SortMode", "Width", "MinWidth", "MaxWidth"],
                        );
                        item.set_leaf(
                            "Visible",
                            "true",
                            &["SortMode", "Width", "MinWidth", "MaxWidth"],
                        );
                    } else {
                        item.remove_child("VisibleIndex");
                        item.remove_child("Visible");
                    }
                }
            }
            _ => {
                let mut kids = vec![Node::leaf("Name", &format!("col{}", mc.field))];
                if mc.visible {
                    kids.push(Node::leaf("VisibleIndex", &mc.index.to_string()));
                    kids.push(Node::leaf("Visible", "true"));
                }
                if let Some(w) = mc.width {
                    kids.push(Node::leaf(
                        "Width",
                        &((f64::from(w) * factor).round() as u32).to_string(),
                    ));
                }
                kids.push(Node::leaf(
                    "MinWidth",
                    &scaled_default_min(factor).to_string(),
                ));
                kids.push(Node::leaf("MaxWidth", "0"));
                let n = cols.children.len();
                cols.children.push(item_node(n, kids));
            }
        }
    }
    let n = cols
        .children
        .iter()
        .filter(|c| item_index(c.name()).is_some())
        .count();
    set_count(cols, n);
}

fn scaled_default_min(factor: f64) -> u32 {
    (20.0 * factor).round() as u32
}

fn write_sort(doc: &mut XtraDoc, base: &ImportedLayout, model: &LayoutModel) {
    if base.model.sort == model.sort && base.model.groups == model.groups {
        return;
    }
    let variant = doc
        .root
        .child("SortInfoState")
        .is_some_and(|s| s.child("Items").is_some());
    let mut entries: Vec<(String, &'static str)> = Vec::new();
    let word = |d: SortDirection| match d {
        SortDirection::Ascending => "Ascending",
        SortDirection::Descending => "Descending",
    };
    // A group level's direction is its column's sort entry; that column is not written twice.
    for g in &model.groups {
        let dir = model
            .sort
            .iter()
            .find(|s| s.field == g.0)
            .map_or("Ascending", |s| word(s.direction));
        entries.push((g.0.clone(), dir));
    }
    for s in model
        .sort
        .iter()
        .filter(|s| !model.groups.iter().any(|g| g.0 == s.field))
    {
        entries.push((
            s.field.clone(),
            match s.direction {
                SortDirection::Ascending => "Ascending",
                SortDirection::Descending => "Descending",
            },
        ));
    }
    let items: Vec<Node> = entries
        .iter()
        .enumerate()
        .map(|(i, (f, o))| {
            item_node(
                i,
                vec![
                    Node::leaf("Orders", o),
                    Node::leaf("Columns", &format!("col{f}")),
                ],
            )
        })
        .collect();
    let count = model.groups.len().to_string();
    let node = if variant {
        Node::container(
            "SortInfoState",
            &[("isnull", "true"), ("iskey", "true")],
            vec![
                Node::leaf("GroupCount", &count),
                Node::container(
                    "Items",
                    &[("iskey", "true"), ("value", &items.len().to_string())],
                    items,
                ),
            ],
        )
    } else {
        let n = items.len().to_string();
        let mut kids = items;
        kids.push(Node::container(
            "Content",
            &[("isnull", "true"), ("iskey", "true")],
            vec![Node::leaf("GroupCount", &count)],
        ));
        Node::container("SortInfoState", &[("iskey", "true"), ("value", &n)], kids)
    };
    match doc.root.child_mut("SortInfoState") {
        Some(old) => *old = node,
        None => doc
            .root
            .insert_before(node, &["GroupSummarySortInfoState", "FindFilterText"]),
    }
}

fn write_filter(doc: &mut XtraDoc, base: &ImportedLayout, model: &LayoutModel) {
    if base.model.filter == model.filter {
        return;
    }
    let (criteria, enabled) = model
        .filter
        .as_ref()
        .map_or(("", true), |f| (f.criteria.as_str(), f.enabled));
    // Windows TLE reads this file: our case-sensitive `ExactIn` goes out as the standard `In`.
    let criteria = timeline_reviewer_query::portable::portable(criteria);
    doc.root.set_leaf(
        "ActiveFilterString",
        &criteria,
        &["FormatRules", "GroupSummarySortInfoState"],
    );
    let base_enabled = base.model.filter.as_ref().is_none_or(|f| f.enabled);
    if enabled != base_enabled || doc.root.child("ActiveFilterEnabled").is_none() {
        doc.root
            .set_leaf("ActiveFilterEnabled", b(enabled), &["ActiveFilterString"]);
    }
}

/// Overwrite a property only when the document already carries it. For options whose forced
/// value is the serializer default, which `StoreAllOptions` leaves out of the file.
fn set_if_present(n: &mut Node, name: &str, text: &str) {
    if let Some(c) = n.child_mut(name) {
        c.text = text.to_string();
        c.children.clear();
    }
}

fn options_node<'a>(doc: &'a mut XtraDoc, name: &str, before: &[&str]) -> &'a mut Node {
    if doc.root.child(name).is_none() {
        doc.root.insert_before(
            Node::container(name, &[("isnull", "true"), ("iskey", "true")], vec![]),
            before,
        );
    }
    doc.root.child_mut(name).expect("just created")
}

fn write_find(doc: &mut XtraDoc, base: &ImportedLayout, model: &LayoutModel) {
    if base.model.find.text != model.find.text {
        doc.root
            .set_leaf("FindFilterText", &model.find.text, &["FindPanelVisible"]);
    }
    let (bf, mf) = (&base.model.find, &model.find);
    // An unset Behavior stays unset unless the model names one (a save from a tab that chose it).
    let behavior_changed = bf.mode != mf.mode
        || (model.find_behavior.is_some() && model.find_behavior != base.model.find_behavior);
    if behavior_changed || bf.condition != mf.condition || bf.parser != mf.parser {
        let of = options_node(
            doc,
            "OptionsFind",
            &["OptionsMenu", "OptionsEditForm", "FixedLineWidth"],
        );
        if behavior_changed {
            let v = match mf.mode {
                FindMode::Filter => "Filter",
                FindMode::Highlight => "Search",
            };
            of.set_leaf("Behavior", v, &["Condition", "ParserKind", "FindDelay"]);
        }
        if bf.condition != mf.condition {
            let v = match mf.condition {
                FindCondition::Contains => "Contains",
                FindCondition::StartsWith => "StartsWith",
                FindCondition::Like => "Like",
                FindCondition::Equals => "Equals",
            };
            of.set_leaf("Condition", v, &["ParserKind", "FindDelay"]);
        }
        if bf.parser != mf.parser {
            let v = match mf.parser {
                FindParser::Mixed => "Mixed",
                FindParser::And => "And",
                FindParser::Or => "Or",
                FindParser::Exact => "Exact",
            };
            of.set_leaf("ParserKind", v, &["FindDelay"]);
        }
    }
}

fn write_panels(doc: &mut XtraDoc, base: &ImportedLayout, model: &LayoutModel) {
    if base.model.show_auto_filter_row != model.show_auto_filter_row
        || base.model.show_group_panel != model.show_group_panel
    {
        let v = options_node(doc, "OptionsView", &["OptionsFilter", "OptionsFind"]);
        if base.model.show_auto_filter_row != model.show_auto_filter_row {
            v.set_leaf(
                "ShowAutoFilterRow",
                b(model.show_auto_filter_row),
                &["EnableAppearanceOddRow"],
            );
        }
        if base.model.show_group_panel != model.show_group_panel {
            v.set_leaf("ShowGroupPanel", b(model.show_group_panel), &[]);
        }
    }
}

fn net_color(hex: &str) -> Option<String> {
    let h = hex.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let n = u32::from_str_radix(h, 16).ok()?;
    Some(format!(
        "{}, {}, {}",
        (n >> 16) & 255,
        (n >> 8) & 255,
        n & 255
    ))
}

/// The .NET font string of a rule appearance (`Tahoma, 8.25pt, style=Bold, Italic`), or `None`
/// when the rule sets no font. A missing family or size is Tahoma 8.25 pt.
fn net_font(ap: &Appearance) -> Option<String> {
    let f = ap.font.as_ref();
    if !ap.bold && f.is_none() {
        return None;
    }
    let family = f.and_then(|f| f.family.as_deref()).unwrap_or("Tahoma");
    let cpt = f.and_then(|f| f.size_centipoints).unwrap_or(825);
    let size = if cpt.is_multiple_of(100) {
        format!("{}", cpt / 100)
    } else if cpt.is_multiple_of(10) {
        format!("{}.{}", cpt / 100, (cpt % 100) / 10)
    } else {
        format!("{}.{:02}", cpt / 100, cpt % 100)
    };
    let mut styles = Vec::new();
    if ap.bold {
        styles.push("Bold");
    }
    if f.is_some_and(|f| f.italic) {
        styles.push("Italic");
    }
    if f.is_some_and(|f| f.strikeout) {
        styles.push("Strikeout");
    }
    if f.is_some_and(|f| f.underline) {
        styles.push("Underline");
    }
    let mut out = format!("{family}, {size}pt");
    if !styles.is_empty() {
        out.push_str(", style=");
        out.push_str(&styles.join(", "));
    }
    Some(out)
}

fn rule_node(i: usize, r: &FormatRule) -> Node {
    let ap: &Appearance = &r.appearance;
    let mut options = Vec::new();
    let mut ap_kids = Vec::new();
    let back = ap.background.as_deref().and_then(net_color);
    let fore = ap.text.as_deref().and_then(net_color);
    if fore.is_some() {
        options.push(Node::leaf("UseForeColor", "true"));
    }
    if back.is_some() {
        options.push(Node::leaf("UseBackColor", "true"));
    }
    let font = net_font(ap);
    if font.is_some() {
        options.push(Node::leaf("UseFont", "true"));
    }
    ap_kids.push(Node::container(
        "Options",
        &[("isnull", "true"), ("iskey", "true")],
        options,
    ));
    if let Some(c) = back {
        ap_kids.push(Node::leaf("BackColor", &c));
    }
    if let Some(c) = fore {
        ap_kids.push(Node::leaf("ForeColor", &c));
    }
    if let Some(f) = font {
        ap_kids.push(Node::leaf("Font", &f));
    }
    let mut kids = vec![
        Node::leaf("ColumnName", &format!("col{}", r.column)),
        Node::leaf("Name", &r.name),
        Node::leaf("RuleType", "#FormatConditionRuleExpression"),
    ];
    if let Some(c) = &r.column_apply_to {
        kids.insert(1, Node::leaf("ColumnApplyToName", &format!("col{c}")));
    }
    if r.apply_to_row {
        kids.push(Node::leaf("ApplyToRow", "true"));
    }
    if !r.enabled {
        kids.push(Node::leaf("Enabled", "false"));
    }
    let appearance = Node::container(
        "Appearance",
        &[("isnull", "true"), ("iskey", "true")],
        ap_kids,
    );
    // Unique/Duplicate rules carry a `FormatType`, not an expression (shape UNVERIFIED).
    let rule_kids = match r.kind.as_str() {
        FORMAT_RULE_KIND_DUPLICATE | FORMAT_RULE_KIND_UNIQUE => {
            if let Some(k) = kids.iter_mut().find(|k| k.name() == "RuleType") {
                *k = Node::leaf("RuleType", "#FormatConditionRuleUniqueDuplicate");
            }
            let t = if r.kind == FORMAT_RULE_KIND_DUPLICATE {
                "Duplicate"
            } else {
                "Unique"
            };
            vec![Node::leaf("FormatType", t), appearance]
        }
        _ => vec![
            // As in filters, no ExactIn reaches a file the original reads.
            Node::leaf(
                "Expression",
                &timeline_reviewer_query::portable::portable(r.expression.as_deref().unwrap_or("")),
            ),
            appearance,
        ],
    };
    kids.push(Node::container(
        "Rule",
        &[("isnull", "true"), ("iskey", "true")],
        rule_kids,
    ));
    item_node(i, kids)
}

fn write_rules(
    doc: &mut XtraDoc,
    base: &ImportedLayout,
    model: &LayoutModel,
    notes: &mut Vec<String>,
) {
    if base.model.format_rules == model.format_rules {
        return;
    }
    let old: Vec<Node> = doc
        .root
        .child("FormatRules")
        .map(|n| n.items().into_iter().cloned().collect())
        .unwrap_or_default();
    let mut items = Vec::new();
    for r in &model.format_rules {
        // An unchanged rule keeps its original node (unknown properties and all).
        let same = base
            .model
            .format_rules
            .iter()
            .position(|b| b == r)
            .filter(|i| *i < old.len());
        if let Some(i) = same {
            let mut n = old[i].clone();
            n.set_attr("name", &format!("Item{}", items.len() + 1));
            items.push(n);
        } else if matches!(
            r.kind.as_str(),
            FORMAT_RULE_KIND_EXPRESSION | FORMAT_RULE_KIND_DUPLICATE | FORMAT_RULE_KIND_UNIQUE
        ) {
            items.push(rule_node(items.len(), r));
        } else {
            notes.push(format!(
                "warning: format rule {:?} of kind {:?} cannot be written; dropped",
                r.name, r.kind
            ));
        }
    }
    let count = items.len().to_string();
    let node = Node::container(
        "FormatRules",
        &[("iskey", "true"), ("value", &count)],
        items,
    );
    match doc.root.child_mut("FormatRules") {
        Some(o) => *o = node,
        None => doc
            .root
            .insert_before(node, &["GroupSummarySortInfoState", "FindFilterText"]),
    }
}

fn mru_strings(item: &Node) -> Vec<String> {
    let mut v = Vec::new();
    if let Some(s) = item.value("NonColumnFilter") {
        v.push(s.trim().to_string());
    }
    if let Some(cf) = item.child("ColumnsFilter") {
        for f in cf.items() {
            if let Some(s) = f.value("FilterString") {
                v.push(s.trim().to_string());
            }
        }
    }
    v.retain(|s| !s.is_empty());
    v
}

fn write_recent(doc: &mut XtraDoc, base: &ImportedLayout, model: &LayoutModel) {
    if base.model.recent_filters == model.recent_filters {
        return;
    }
    let old: Vec<Node> = doc
        .root
        .child("MRUFiltersInfo")
        .map(|n| n.items().into_iter().cloned().collect())
        .unwrap_or_default();
    let mut used = vec![false; old.len()];
    let mut items: Vec<Node> = Vec::new();
    // The recent list goes to a file Windows TLE reads: no `ExactIn`.
    let recents: Vec<String> = model
        .recent_filters
        .iter()
        .map(|s| timeline_reviewer_query::portable::portable(s))
        .collect();
    for s in &recents {
        let hit = (0..old.len()).find(|i| !used[*i] && mru_strings(&old[*i]).contains(s));
        if let Some(i) = hit {
            used[i] = true;
            let mut n = old[i].clone();
            n.set_attr("name", &format!("Item{}", items.len() + 1));
            items.push(n);
        } else {
            // UNVERIFIED: a filter with no column goes in NonColumnFilter.
            items.push(item_node(
                items.len(),
                vec![
                    Node::leaf("NonColumnFilter", s),
                    Node::container(
                        "ColumnsFilter",
                        &[("iskey", "true"), ("value", "0")],
                        vec![],
                    ),
                ],
            ));
        }
    }
    let count = items.len().to_string();
    let node = Node::container(
        "MRUFiltersInfo",
        &[("iskey", "true"), ("value", &count)],
        items,
    );
    match doc.root.child_mut("MRUFiltersInfo") {
        Some(o) => *o = node,
        None => doc
            .root
            .insert_before(node, &["GroupSummarySortInfoState", "FindFilterText"]),
    }
}
