//! Property-path classification (SPEC §3.7.1 matrix). Every path found in the 190 bundled
//! files must land in the honored, read, or ignored set; a test lists the unclassified
//! paths. An unknown path in a user-imported file is logged, not fatal.

use std::collections::BTreeSet;

/// How v1 treats a property path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathClass {
    /// Mapped into the layout model or the importer's extras.
    Honored,
    /// Parsed, but v1 behavior is fixed to match (read-only grid, cell selection, ...).
    Read,
    /// Cosmetic or out of v1 scope.
    Ignored,
    /// A `~Xtra#Base64...` blob. Never decoded (§1.3.2).
    Blob,
}

const HONORED: &[&str] = &[
    "Columns",
    "Columns/ItemN",
    "Columns/ItemN/Name",
    "Columns/ItemN/VisibleIndex",
    "Columns/ItemN/Visible",
    "Columns/ItemN/Width",
    "Columns/ItemN/MinWidth",
    "Columns/ItemN/MaxWidth",
    "Columns/ItemN/SortMode",
    "#LayoutScaleFactor",
    "SortInfoState",
    "SortInfoState/GroupCount",
    "SortInfoState/ItemN",
    "SortInfoState/ItemN/Columns",
    "SortInfoState/ItemN/Orders",
    "SortInfoState/Content",
    "SortInfoState/Content/GroupCount",
    "SortInfoState/Items",
    "SortInfoState/Items/ItemN",
    "SortInfoState/Items/ItemN/Columns",
    "SortInfoState/Items/ItemN/Orders",
    "ActiveFilterString",
    "ActiveFilterEnabled",
    "FindFilterText",
    "FindPanelVisible",
    "OptionsFind",
    "OptionsFind/Behavior",
    "OptionsFind/Condition",
    "OptionsFind/ParserKind",
    "OptionsFind/FindDelay",
    "OptionsFind/AlwaysVisible",
    "OptionsFind/AllowFindPanel",
    "OptionsFind/ShowCloseButton",
    "FormatRules",
    "FormatRules/ItemN",
    "FormatRules/ItemN/ColumnName",
    "FormatRules/ItemN/Name",
    "FormatRules/ItemN/RuleType",
    "FormatRules/ItemN/ApplyToRow",
    "FormatRules/ItemN/Enabled",
    "FormatRules/ItemN/Rule",
    "FormatRules/ItemN/Rule/Expression",
    "FormatRules/ItemN/Rule/PredefinedName",
    "FormatRules/ItemN/Rule/Appearance",
    "FormatRules/ItemN/Rule/Appearance/BackColor",
    "FormatRules/ItemN/Rule/Appearance/ForeColor",
    "FormatRules/ItemN/Rule/Appearance/Font",
    "FormatRules/ItemN/Rule/Appearance/Options",
    "FormatRules/ItemN/Rule/Appearance/Options/UseBackColor",
    "FormatRules/ItemN/Rule/Appearance/Options/UseForeColor",
    "FormatRules/ItemN/Rule/Appearance/Options/UseFont",
    "MRUFiltersInfo",
    "MRUFiltersInfo/ItemN",
    "MRUFiltersInfo/ItemN/NonColumnFilter",
    "MRUFiltersInfo/ItemN/ColumnsFilter",
    "MRUFiltersInfo/ItemN/ColumnsFilter/ItemN",
    "MRUFiltersInfo/ItemN/ColumnsFilter/ItemN/Type",
    "MRUFiltersInfo/ItemN/ColumnsFilter/ItemN/FilterString",
    "MRUFiltersInfo/ItemN/ColumnsFilter/ItemN/ColumnName",
    "MRUFiltersInfo/ItemN/ColumnsFilter/ItemN/DisplayText",
    "GroupSummary",
    "GroupSummary/ItemN",
    "GroupSummary/ItemN/SummaryType",
    "GroupSummary/ItemN/DisplayFormat",
    "GroupSummary/ItemN/Mode",
    "GroupSummary/ItemN/FieldName",
    "GroupSummary/ItemN/ShowInGroupColumnFooterName",
    "GroupSummary/ItemN/Tag",
    "OptionsView",
    "OptionsView/ShowAutoFilterRow",
    "OptionsView/EnableAppearanceOddRow",
    "OptionsView/EnableAppearanceEvenRow",
    "OptionsView/ColumnAutoWidth",
    "OptionsView/HeaderFilterButtonShowMode",
    "OptionsView/FilterCriteriaDisplayStyle",
    "OptionsView/BestFitMaxRowCount",
    "OptionsFilter",
    "OptionsFilter/MRUFilterListCount",
    "OptionsFilter/ColumnFilterPopupMode",
    "OptionsFilter/DefaultFilterEditorView",
    "OptionsClipboard",
    "OptionsClipboard/CopyColumnHeaders",
];

/// Containers whose every child is "read" (v1 behavior fixed to match).
const READ_PREFIXES: &[&str] = &[
    "OptionsBehavior",
    "OptionsSelection",
    "OptionsMenu",
    "OptionsEditForm",
];

const READ: &[&str] = &[
    "GroupFormat",
    "OptionsFilter/MRUFilterListPopupCount",
    "OptionsFilter/UseNewCustomFilterDialog",
];

const IGNORED: &[&str] = &[
    "#LayoutVersion",
    "BorderStyle",
    "ChildGridLevelName",
    "ColumnPanelRowHeight",
    "DetailHeight",
    "DetailTabHeaderLocation",
    "FixedLineWidth",
    "FocusRectStyle",
    "FooterPanelHeight",
    "GroupPanelText",
    "GroupRowHeight",
    "GroupSummarySortInfoState",
    "HorzScrollStep",
    "HorzScrollVisibility",
    "IndicatorWidth",
    "LevelIndent",
    "Name",
    "NewItemRowText",
    "PreviewFieldName",
    "PreviewIndent",
    "PreviewLineCount",
    "RowHeight",
    "RowSeparatorHeight",
    "ScrollStyle",
    "SynchronizeClones",
    "Tag",
    "VertScrollTipFieldName",
    "VertScrollVisibility",
    "ViewCaption",
    "ViewCaptionHeight",
    // D-2: rows never auto-grow.
    "OptionsView/RowAutoHeight",
];

const BLOBS: &[&str] = &["SortInfo", "MRUFilters"];

/// Replace every `Item<digits>` segment with `ItemN` and join with `/`.
pub fn normalize_path(segments: &[&str]) -> String {
    let parts: Vec<String> = segments
        .iter()
        .map(|s| {
            let digits = s.strip_prefix("Item").unwrap_or("");
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                "ItemN".to_string()
            } else {
                (*s).to_string()
            }
        })
        .collect();
    parts.join("/")
}

/// Classify a normalized path (`Columns/ItemN/Width`). `None` means unclassified.
pub fn classify_path(path: &str) -> Option<PathClass> {
    if BLOBS.contains(&path) {
        return Some(PathClass::Blob);
    }
    if HONORED.contains(&path) {
        return Some(PathClass::Honored);
    }
    if READ.contains(&path)
        || READ_PREFIXES
            .iter()
            .any(|p| path == *p || path.strip_prefix(p).is_some_and(|r| r.starts_with('/')))
    {
        return Some(PathClass::Read);
    }
    if IGNORED.contains(&path) {
        return Some(PathClass::Ignored);
    }
    None
}

/// Every normalized property path in one layout file's XML (the root is not a path). The
/// walk is iterative (an explicit stack of child iterators), so a public caller handing in
/// deeply nested XML cannot overflow the call stack.
pub fn collect_paths(xml: &str) -> Result<BTreeSet<String>, roxmltree::Error> {
    let doc = roxmltree::Document::parse(strip_bom(xml))?;
    let mut out = BTreeSet::new();
    let mut names: Vec<String> = Vec::new();
    let mut iters = vec![doc.root_element().children()];
    while let Some(it) = iters.last_mut() {
        match it.find(|c| c.has_tag_name("property")) {
            Some(child) => {
                names.push(child.attribute("name").unwrap_or("").to_string());
                let segs: Vec<&str> = names.iter().map(String::as_str).collect();
                out.insert(normalize_path(&segs));
                iters.push(child.children());
            }
            None => {
                iters.pop();
                names.pop();
            }
        }
    }
    Ok(out)
}

pub(crate) fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}
