//! DevExpress XtraSerializer layout importer (SPEC §3.7.1). Import-only (Q4).
//!
//! Widths are divided by the `#LayoutScaleFactor` width factor (1 logical px = 1 CSS px).
//! `~Xtra#Base64...` values are skipped and never decoded (§1.3.2). Filter strings stay
//! strings; `query` parses them.

use crate::classify::{PathClass, classify_path, normalize_path};
use crate::colors::{ParsedColor, parse_net_color};
use crate::xtra::{Node, XtraDoc};
use std::path::Path;
use thiserror::Error;
use timeline_reviewer_core::{
    Appearance, ColumnLayout, FORMAT_RULE_KIND_DUPLICATE, FORMAT_RULE_KIND_EXPRESSION,
    FORMAT_RULE_KIND_UNIQUE, FileTypeId, FindCondition, FindMode, FindParser, FormatRule,
    GroupSpec, LayoutFilter, LayoutModel, RuleFont, SortDirection, SortSpec,
};

#[derive(Debug, Error)]
pub enum ImportError {
    #[error("layout XML is not well formed: {0}")]
    Xml(String),
    #[error("root element is not <XtraSerializer>")]
    NotXtraSerializer,
    #[error("layout XML nests deeper than {limit} elements")]
    TooDeep { limit: usize },
    #[error("cannot read {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
}

/// Per-column values the native `ColumnLayout` has no field for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnExtras {
    pub field: String,
    /// Logical px (scaled). `None` when the file has no `MinWidth`.
    pub min_width: Option<u32>,
    /// Logical px; 0 means none (`MaxWidth` 0).
    pub max_width: Option<u32>,
    /// `Custom` selects the G-05 comparator (MacTime `Meta`).
    pub sort_mode: Option<String>,
}

/// Honored options with no home in `LayoutModel`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DxOptions {
    pub find_panel_visible: bool,
    pub find_always_visible: Option<bool>,
    pub find_allow_panel: Option<bool>,
    pub find_show_close_button: Option<bool>,
    pub find_delay_ms: Option<u32>,
    /// Per-type override of the global copy-headers setting (`OptionsClipboard`).
    pub copy_column_headers: Option<bool>,
    pub column_auto_width: Option<bool>,
    pub enable_odd_row_appearance: Option<bool>,
    pub enable_even_row_appearance: Option<bool>,
    pub best_fit_max_row_count: Option<u32>,
    pub mru_filter_list_count: Option<u32>,
    pub mru_filter_list_popup_count: Option<u32>,
    /// XtraSerializer enum name (`SmartTag`, `Button`); TLE forces `SmartTag`.
    pub header_filter_button_show_mode: Option<String>,
    /// XtraSerializer enum name (`Visual`); TLE forces `Visual`.
    pub filter_criteria_display_style: Option<String>,
    /// `GroupSummary` has a `Count` item: group rows show counts.
    pub group_row_counts: bool,
    /// Items in `GroupSummary`, of any type. TLE adds its `Count` item only when this is 0
    ///, so a layout with other summaries gets no counts.
    pub group_summary_items: usize,
}

/// Result of importing one `.layout` / `.layout.local` file.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportedLayout {
    pub model: LayoutModel,
    /// Parallel to `model.columns`.
    pub column_extras: Vec<ColumnExtras>,
    pub options: DxOptions,
    /// Width factor from `#LayoutScaleFactor` (1.0 when absent).
    pub width_factor: f64,
    /// Notes for the Messages log: skipped blobs, unknown paths, unsupported rule types.
    pub messages: Vec<String>,
}

/// Parse `@9,Width=1.1666666@9,Height=1.2307693` into the width factor.
fn width_factor(text: &str) -> f64 {
    text.find("Width=")
        .map(|i| &text[i + "Width=".len()..])
        .and_then(|rest| {
            let end = rest
                .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                .unwrap_or(rest.len());
            rest[..end].parse::<f64>().ok()
        })
        .filter(|f| *f > 0.0)
        .unwrap_or(1.0)
}

pub(crate) fn scaled(raw: u32, factor: f64) -> u32 {
    (f64::from(raw) / factor).round() as u32
}

pub(crate) fn field_of(name: &str) -> String {
    name.strip_prefix("col").unwrap_or(name).to_string()
}

const BLOB_PREFIX: &str = "~Xtra#Base64";

/// Import one layout file's XML text for `file_type_id`.
pub fn import_dx_layout(
    xml: &str,
    file_type_id: FileTypeId,
) -> Result<ImportedLayout, ImportError> {
    Ok(import_doc(&XtraDoc::parse(xml)?, file_type_id))
}

/// Import from a parsed document (the writer re-imports its own output to diff against).
pub fn import_doc(doc: &XtraDoc, file_type_id: FileTypeId) -> ImportedLayout {
    let props = &doc.root;
    let mut messages = Vec::new();
    audit(props, &mut Vec::new(), &mut messages);

    let factor = props
        .value("#LayoutScaleFactor")
        .map(width_factor)
        .unwrap_or(1.0);

    let (columns, column_extras) = read_columns(props, factor);
    let (groups, sort) = read_sort(props, &columns);
    let mut model = LayoutModel::plain(file_type_id);
    model.columns = columns;
    model.sort = sort;
    model.groups = groups;

    let criteria = props.value("ActiveFilterString").unwrap_or("").trim();
    if !criteria.is_empty() {
        model.filter = Some(LayoutFilter {
            criteria: criteria.to_string(),
            enabled: props.flag("ActiveFilterEnabled").unwrap_or(true),
        });
    }

    model.find.text = props.value("FindFilterText").unwrap_or("").to_string();
    let find = props.child("OptionsFind");
    if let Some(of) = find {
        if let Some(b) = of.value("Behavior") {
            model.find.mode = match b.trim() {
                "Filter" => FindMode::Filter,
                _ => FindMode::Highlight,
            };
            model.find_behavior = Some(model.find.mode);
        }
        if let Some(c) = of.value("Condition") {
            model.find.condition = match c.trim() {
                "StartsWith" => FindCondition::StartsWith,
                "Like" => FindCondition::Like,
                "Equals" => FindCondition::Equals,
                _ => FindCondition::Contains,
            };
        }
        if let Some(p) = of.value("ParserKind") {
            model.find.parser = match p.trim() {
                "And" => FindParser::And,
                "Or" => FindParser::Or,
                "Exact" => FindParser::Exact,
                _ => FindParser::Mixed,
            };
        }
    }

    let view = props.child("OptionsView");
    model.show_auto_filter_row = view
        .and_then(|v| v.flag("ShowAutoFilterRow"))
        .unwrap_or(false);
    // The layouts never carry ShowGroupPanel; XtraSerializer omits defaults and the grid's
    // default is on, so the group panel shows (R-01).
    model.show_group_panel = view.and_then(|v| v.flag("ShowGroupPanel")).unwrap_or(true);

    model.format_rules = read_format_rules(props, &mut messages);
    model.recent_filters = read_recent_filters(props);

    let options = DxOptions {
        find_panel_visible: props.flag("FindPanelVisible").unwrap_or(false),
        find_always_visible: find.and_then(|f| f.flag("AlwaysVisible")),
        find_allow_panel: find.and_then(|f| f.flag("AllowFindPanel")),
        find_show_close_button: find.and_then(|f| f.flag("ShowCloseButton")),
        find_delay_ms: find.and_then(|f| f.uint("FindDelay")),
        copy_column_headers: props
            .child("OptionsClipboard")
            .and_then(|c| c.flag("CopyColumnHeaders")),
        column_auto_width: view.and_then(|v| v.flag("ColumnAutoWidth")),
        enable_odd_row_appearance: view.and_then(|v| v.flag("EnableAppearanceOddRow")),
        enable_even_row_appearance: view.and_then(|v| v.flag("EnableAppearanceEvenRow")),
        best_fit_max_row_count: view.and_then(|v| v.uint("BestFitMaxRowCount")),
        mru_filter_list_count: props
            .child("OptionsFilter")
            .and_then(|f| f.uint("MRUFilterListCount")),
        mru_filter_list_popup_count: props
            .child("OptionsFilter")
            .and_then(|f| f.uint("MRUFilterListPopupCount")),
        header_filter_button_show_mode: view
            .and_then(|v| v.value("HeaderFilterButtonShowMode"))
            .map(|t| t.trim().to_string()),
        filter_criteria_display_style: view
            .and_then(|v| v.value("FilterCriteriaDisplayStyle"))
            .map(|t| t.trim().to_string()),
        group_row_counts: props.child("GroupSummary").is_some_and(|g| {
            g.items()
                .iter()
                .any(|i| i.value("SummaryType").map(str::trim) == Some("Count"))
        }),
        group_summary_items: props.child("GroupSummary").map_or(0, |g| g.items().len()),
    };

    ImportedLayout {
        model,
        column_extras,
        options,
        width_factor: factor,
        messages,
    }
}

/// Log skipped blobs and unclassified paths. Never fatal.
fn audit(node: &Node, stack: &mut Vec<String>, messages: &mut Vec<String>) {
    for c in &node.children {
        stack.push(c.name().to_string());
        let segs: Vec<&str> = stack.iter().map(String::as_str).collect();
        let path = normalize_path(&segs);
        match classify_path(&path) {
            Some(PathClass::Blob) => {
                messages.push(format!(
                    "debug: skipped {path}: Base64 blob is never decoded"
                ));
            }
            Some(_) => {}
            None => messages.push(format!("debug: unclassified layout property {path}")),
        }
        // A blob outside the two known names is still never decoded.
        if c.text.starts_with(BLOB_PREFIX) && classify_path(&path) != Some(PathClass::Blob) {
            messages.push(format!(
                "debug: skipped {path}: Base64 blob is never decoded"
            ));
        }
        audit(c, stack, messages);
        stack.pop();
    }
}

/// Grid options TLE forces after every layout load (X8; TLE's tab setup):
/// the layout's values for these never matter. The file keeps its own values (the writer
/// leaves them byte-identical); this changes only the loaded view.
pub fn apply_load_overrides(imp: &mut ImportedLayout) {
    imp.model.find.text.clear();
    imp.model.show_auto_filter_row = true;
    let o = &mut imp.options;
    // `find_panel_visible` stays as the layout holds it: no setter in TLE (TLE's tab setup).
    o.find_always_visible = Some(true);
    o.find_allow_panel = Some(true);
    o.find_show_close_button = Some(false);
    o.find_delay_ms = Some(1250);
    o.column_auto_width = Some(false);
    o.enable_odd_row_appearance = Some(true);
    o.enable_even_row_appearance = Some(true);
    o.best_fit_max_row_count = Some(1000);
    o.mru_filter_list_count = Some(20);
    o.mru_filter_list_popup_count = Some(20);
    o.header_filter_button_show_mode = Some("SmartTag".to_string());
    o.filter_criteria_display_style = Some("Visual".to_string());
    // A Count group summary is added only when `GroupSummary.Count == 0`.
    if o.group_summary_items == 0 {
        o.group_summary_items = 1;
        o.group_row_counts = true;
    }
    // `colMeta` always sorts with the custom comparator (G-05).
    if let Some(e) = imp.column_extras.iter_mut().find(|e| e.field == "Meta") {
        e.sort_mode = Some("Custom".to_string());
    }
}

fn read_columns(props: &Node, factor: f64) -> (Vec<ColumnLayout>, Vec<ColumnExtras>) {
    let Some(cols) = props.child("Columns") else {
        return (Vec::new(), Vec::new());
    };
    let mut visible: Vec<(u32, ColumnLayout, ColumnExtras)> = Vec::new();
    let mut hidden: Vec<(ColumnLayout, ColumnExtras)> = Vec::new();
    for item in cols.items() {
        let Some(name) = item.value("Name") else {
            continue;
        };
        let field = field_of(name);
        let width = item.uint("Width").map(|w| scaled(w, factor));
        let extras = ColumnExtras {
            field: field.clone(),
            min_width: item.uint("MinWidth").map(|w| scaled(w, factor)),
            max_width: item.uint("MaxWidth").map(|w| scaled(w, factor)),
            sort_mode: item.value("SortMode").map(|s| s.trim().to_string()),
        };
        // No Visible/VisibleIndex means hidden.
        let is_visible = item.flag("Visible").unwrap_or(false);
        match (is_visible, item.uint("VisibleIndex")) {
            (true, Some(idx)) => visible.push((
                idx,
                ColumnLayout {
                    field,
                    visible: true,
                    index: idx,
                    width,
                    pinned: false,
                },
                extras,
            )),
            _ => hidden.push((
                ColumnLayout {
                    field,
                    visible: false,
                    index: 0,
                    width,
                    pinned: false,
                },
                extras,
            )),
        }
    }
    visible.sort_by_key(|(i, _, _)| *i);
    let mut next = visible.last().map_or(0, |(i, _, _)| i + 1);
    let mut columns = Vec::new();
    let mut extras = Vec::new();
    for (_, c, e) in visible {
        columns.push(c);
        extras.push(e);
    }
    for (mut c, e) in hidden {
        c.index = next;
        next += 1;
        columns.push(c);
        extras.push(e);
    }
    (columns, extras)
}

/// `SortInfoState`: both shapes (`ItemN` beside `Content/GroupCount`, and `GroupCount` with
/// `Items/ItemN`). The first `GroupCount` items are group columns.
fn read_sort(props: &Node, columns: &[ColumnLayout]) -> (Vec<GroupSpec>, Vec<SortSpec>) {
    let Some(state) = props.child("SortInfoState") else {
        return (Vec::new(), Vec::new());
    };
    let group_count = state
        .uint("GroupCount")
        .or_else(|| state.child("Content").and_then(|c| c.uint("GroupCount")))
        .unwrap_or(0) as usize;
    let items: Vec<&Node> = match state.child("Items") {
        Some(items) => items.items(),
        None => state.items(),
    };
    let resolve = |v: &str| -> String {
        let v = v.trim();
        let stripped = field_of(v);
        if columns.iter().any(|c| c.field == stripped) {
            stripped
        } else {
            v.to_string()
        }
    };
    let mut groups = Vec::new();
    let mut sort = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let Some(col) = item.value("Columns") else {
            continue;
        };
        let field = resolve(col);
        let direction = match item.value("Orders").map(str::trim) {
            Some("Descending") => SortDirection::Descending,
            _ => SortDirection::Ascending,
        };
        if i < group_count {
            // A group level's direction is the sort entry of its column (the group panel keeps
            // it there); an ascending level needs none.
            if direction == SortDirection::Descending {
                sort.push(SortSpec {
                    field: field.clone(),
                    direction,
                });
            }
            groups.push(GroupSpec(field));
        } else {
            sort.push(SortSpec { field, direction });
        }
    }
    (groups, sort)
}

fn read_format_rules(props: &Node, messages: &mut Vec<String>) -> Vec<FormatRule> {
    let Some(rules) = props.child("FormatRules") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in rules.items() {
        let name = item.value("Name").unwrap_or("").to_string();
        let column = item.value("ColumnName").map(field_of).unwrap_or_default();
        let rule_type = item.value("RuleType").unwrap_or("").trim();
        let rule = item.child("Rule");
        let appearance = rule.and_then(|r| r.child("Appearance"));
        let ap = read_appearance(appearance);
        // UNVERIFIED (Q8): no bundled file has the element; DevExpress `GridFormatRule`
        // serializes `ColumnApplyTo` as `ColumnApplyToName`, as `Column` is `ColumnName`.
        let column_apply_to = item.value("ColumnApplyToName").map(field_of);
        let apply_to_row = item.flag("ApplyToRow").unwrap_or(false);
        let enabled = item.flag("Enabled").unwrap_or(true);
        if rule_type == "#FormatConditionRuleExpression" {
            out.push(FormatRule {
                name,
                column,
                column_apply_to: column_apply_to.clone(),
                apply_to_row,
                enabled,
                kind: FORMAT_RULE_KIND_EXPRESSION.to_string(),
                expression: Some(
                    rule.and_then(|r| r.value("Expression"))
                        .unwrap_or("")
                        .to_string(),
                ),
                appearance: ap,
                global_copy: false,
            });
        } else if let Some(kind) = unique_duplicate_kind(rule_type, rule) {
            // UNVERIFIED shape: `FormatType` as the enum's name or its number.
            out.push(FormatRule {
                name,
                column,
                column_apply_to,
                apply_to_row,
                enabled,
                kind: kind.to_string(),
                expression: None,
                appearance: ap,
                global_copy: false,
            });
        } else {
            // UNVERIFIED shapes: keep the rule, disabled, with a note.
            let kind = rule_type
                .trim_start_matches("#FormatConditionRule")
                .to_ascii_lowercase();
            messages.push(format!(
                "warning: format rule {name:?} has unsupported type {rule_type:?}; imported disabled"
            ));
            out.push(FormatRule {
                name,
                column,
                column_apply_to: column_apply_to.clone(),
                apply_to_row,
                enabled: false,
                kind: if kind.is_empty() {
                    "unknown".into()
                } else {
                    kind
                },
                expression: None,
                appearance: ap,
                global_copy: false,
            });
        }
    }
    out
}

/// The Unique/Duplicate kind of a `#FormatConditionRuleUniqueDuplicate` rule, or `None` for any
/// other rule type or an unreadable `FormatType`.
fn unique_duplicate_kind(rule_type: &str, rule: Option<&Node>) -> Option<&'static str> {
    if rule_type != "#FormatConditionRuleUniqueDuplicate" {
        return None;
    }
    match rule?
        .value("FormatType")?
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "duplicate" | "1" => Some(FORMAT_RULE_KIND_DUPLICATE),
        "unique" | "0" => Some(FORMAT_RULE_KIND_UNIQUE),
        _ => None,
    }
}

fn read_appearance(ap: Option<&Node>) -> Appearance {
    let Some(ap) = ap else {
        return Appearance::default();
    };
    let options = ap.child("Options");
    // XtraSerializer omits defaults: a missing `Use*` flag means "not used".
    let used = |flag: &str| options.and_then(|o| o.flag(flag)).unwrap_or(false);
    let color = |name: &str, flag: &str| -> Option<String> {
        let text = ap.value(name)?;
        if !used(flag) {
            return None;
        }
        match parse_net_color(text) {
            ParsedColor::Rgb(h) => Some(h),
            // Transparent text means the default color (C-10).
            ParsedColor::Transparent | ParsedColor::Unknown => None,
        }
    };
    let (bold, font) = if used("UseFont") {
        ap.value("Font").map(parse_rule_font).unwrap_or_default()
    } else {
        (false, None)
    };
    Appearance {
        background: color("BackColor", "UseBackColor"),
        text: color("ForeColor", "UseForeColor"),
        bold,
        font,
    }
}

/// Reads a .NET font string such as `Tahoma, 8.25pt, style=Bold, Italic`. Returns the bold flag
/// and the font; the font is `None` when it is the Tahoma 8.25 pt face a bold-only rule carries,
/// so that default needs no stored font.
fn parse_rule_font(s: &str) -> (bool, Option<RuleFont>) {
    let mut parts = s.split(',').map(str::trim);
    let family = parts.next().filter(|f| !f.is_empty()).map(str::to_string);
    let mut f = RuleFont {
        family,
        ..RuleFont::default()
    };
    let mut bold = false;
    for p in parts {
        let lower = p.to_ascii_lowercase();
        let flag = lower.strip_prefix("style=").unwrap_or(&lower);
        if let Some(pt) = flag.strip_suffix("pt") {
            if let Ok(v) = pt.trim().parse::<f64>() {
                f.size_centipoints = Some((v * 100.0).round() as u32);
            }
            continue;
        }
        match flag {
            "bold" => bold = true,
            "italic" => f.italic = true,
            "strikeout" => f.strikeout = true,
            "underline" => f.underline = true,
            _ => {}
        }
    }
    let default_face = bold
        && f.family.as_deref() == Some("Tahoma")
        && f.size_centipoints == Some(825)
        && !f.italic
        && !f.strikeout
        && !f.underline;
    (bold, if default_face { None } else { Some(f) })
}

fn read_recent_filters(props: &Node) -> Vec<String> {
    let Some(mru) = props.child("MRUFiltersInfo") else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        let s = s.trim();
        if !s.is_empty() && !out.iter().any(|e| e == s) {
            out.push(s.to_string());
        }
    };
    for item in mru.items() {
        if let Some(n) = item.value("NonColumnFilter") {
            push(n);
        }
        if let Some(cf) = item.child("ColumnsFilter") {
            for f in cf.items() {
                if let Some(s) = f.value("FilterString") {
                    push(s);
                }
            }
        }
    }
    out
}

/// L-06: old names map to the new IDs (PeCmd, RbCmd, JleCmd, SbeCmd became PECmd, RBCmd,
/// JLECmd, SBECmd).
pub fn normalize_type_name(stem: &str) -> String {
    const RENAMES: [(&str, &str); 4] = [
        ("PeCmd", "PECmd"),
        ("RbCmd", "RBCmd"),
        ("JleCmd", "JLECmd"),
        ("SbeCmd", "SBECmd"),
    ];
    if let Some((ns, class)) = stem.split_once('.') {
        for (old, new) in RENAMES {
            if let Some(rest) = class.strip_prefix(old) {
                return format!("{ns}.{new}{rest}");
            }
        }
    }
    stem.to_string()
}

/// One file read by `import_layouts_dir`.
#[derive(Debug)]
pub struct DirEntryResult {
    pub file_name: String,
    pub file_type_id: FileTypeId,
    /// `.layout.local` (a user copy) rather than a `.layout` default.
    pub is_local: bool,
    pub result: Result<ImportedLayout, ImportError>,
}

/// L-07: read a `Layouts` folder of `.layout` and `.layout.local` files (the folder itself
/// and, when present, its `Default` subfolder). Results are sorted by file name.
pub fn import_layouts_dir(dir: &Path) -> Result<Vec<DirEntryResult>, ImportError> {
    let io = |p: &Path, e: std::io::Error| ImportError::Io {
        path: p.display().to_string(),
        source: e,
    };
    let mut dirs = vec![dir.to_path_buf()];
    let default = dir.join("Default");
    if default.is_dir() {
        dirs.push(default);
    }
    let mut files = Vec::new();
    for d in &dirs {
        for entry in std::fs::read_dir(d).map_err(|e| io(d, e))? {
            let path = entry.map_err(|e| io(d, e))?.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(String::from) else {
                continue;
            };
            if name.ends_with(".layout") || name.ends_with(".layout.local") {
                files.push((name, path));
            }
        }
    }
    files.sort();
    let mut out = Vec::new();
    for (name, path) in files {
        let is_local = name.ends_with(".local");
        let stem = name
            .strip_suffix(".layout.local")
            .or_else(|| name.strip_suffix(".layout"))
            .unwrap_or(&name);
        let id = FileTypeId(normalize_type_name(stem));
        let result = std::fs::read(&path)
            .map_err(|e| io(&path, e))
            .and_then(|b| {
                let text = String::from_utf8_lossy(&b).into_owned();
                import_dx_layout(&text, id.clone())
            });
        out.push(DirEntryResult {
            file_name: name,
            file_type_id: id,
            is_local,
            result,
        });
    }
    Ok(out)
}
