// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! Bundled default layouts: parsing for the gates, the Q5 strip, and the acknowledgements text.

pub struct LayoutColumn {
    pub name: String,
    pub visible_index: Option<i64>,
    pub visible: bool,
}

/// Columns of the `Columns` block (items are found by name, not by indent).
pub fn parse_columns(text: &str) -> Vec<LayoutColumn> {
    let mut out: Vec<LayoutColumn> = Vec::new();
    let mut in_cols = false;
    for l in text.lines() {
        if l.starts_with("  <property name=\"Columns\"") {
            in_cols = true;
            continue;
        }
        if !in_cols {
            continue;
        }
        if l == "  </property>" {
            break;
        }
        // Some files indent an item oddly (Item24 of ActivityOperation sits at column 0).
        let t = l.trim_start();
        if t.starts_with("<property name=\"Item") {
            out.push(LayoutColumn {
                name: String::new(),
                visible_index: None,
                visible: true,
            });
        } else {
            let Some(cur) = out.last_mut() else { continue };
            if let Some(v) = value_of(t, "Name") {
                cur.name = v.to_string();
            } else if let Some(v) = value_of(t, "VisibleIndex") {
                cur.visible_index = v.parse().ok();
            } else if let Some(v) = value_of(t, "Visible") {
                cur.visible = v != "false";
            }
        }
    }
    out
}

fn value_of<'a>(line: &'a str, prop: &str) -> Option<&'a str> {
    line.strip_prefix(&format!("<property name=\"{prop}\">"))?
        .strip_suffix("</property>")
}

/// The first two visible columns by VisibleIndex, as the upstream test computes them.
pub fn first_two_visible(cols: &[LayoutColumn]) -> Vec<&str> {
    let mut v: Vec<&LayoutColumn> = cols
        .iter()
        .filter(|c| {
            c.name.starts_with("col") && c.visible && c.visible_index.is_some_and(|i| i >= 0)
        })
        .collect();
    v.sort_by_key(|c| c.visible_index);
    v.iter().take(2).map(|c| &c.name[3..]).collect()
}

pub fn acknowledgements(commit: &str) -> String {
    format!(
        "TimelineReviewer file-type layer: acknowledgements\n\
         \n\
         The file types, the column definitions, the default layouts, and the color and parsing\n\
         rules in this crate are a licensed derivative of EricZimmerman/TLEFilePlugins at commit\n\
         {commit} (MIT License, Copyright (c) Eric R. Zimmerman 2027). The license text is in\n\
         assets/layouts/LICENSE-TLEFilePlugins.txt.\n\
         \n\
         The 190 bundled default layouts (*.layout) are byte-identical to\n\
         TimelineExplorer/Layouts/Default, leftovers included.\n"
    )
}
