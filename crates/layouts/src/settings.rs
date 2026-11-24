//! `Settings/TLE_settings.xml` (SPEC §3.9, A-02, A-03): TLE's own file, in its DataContract
//! XML shape and element names, read and written as-is so a copy from a Windows install
//! works both ways. Unknown elements are kept verbatim.

use thiserror::Error;

const NS_ROOT: &str = "http://schemas.datacontract.org/2004/07/TimelineExplorer.Classes";
const NS_ARRAYS: &str = "http://schemas.microsoft.com/2003/10/Serialization/Arrays";
const NS_I: &str = "http://www.w3.org/2001/XMLSchema-instance";

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("TLE_settings.xml is not well formed: {0}")]
    Xml(String),
    #[error("root element is not <Settings>")]
    NotSettings,
    #[error("TLE_settings.xml nests deeper than {limit} elements")]
    TooDeep { limit: usize },
}

/// The 10 TLE keys. `font_size` keeps TLE's text (`12`); see `font_size_pt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TleSettings {
    pub copy_column_headers: bool,
    pub copy_right_click: bool,
    pub date_time_format: String,
    pub details_on_top: bool,
    /// File type ID -> first pinned column, in file order.
    pub first_pinned_columns: Vec<(String, String)>,
    pub font_name: String,
    pub font_size: String,
    pub multiline_tabs: bool,
    /// The 10th key (matches TLE). `None` when the file has no `DetailsPane` element; it
    /// reads as `false` and is written only when set.
    pub details_pane: Option<bool>,
    /// A DevExpress skin name, or `System`.
    pub theme: String,
    /// Elements this build does not know, as written, appended on save.
    pub unknown: Vec<String>,
    /// Notes for the Messages log (bad values replaced by defaults).
    pub messages: Vec<String>,
}

impl Default for TleSettings {
    /// TLE's defaults from its code (matches TLE).
    fn default() -> Self {
        Self {
            copy_column_headers: true,
            copy_right_click: false,
            date_time_format: "yyyy-MM-dd HH:mm:ss".into(),
            details_on_top: false,
            first_pinned_columns: Vec::new(),
            font_name: "Consolas".into(),
            font_size: "12".into(),
            multiline_tabs: true,
            details_pane: Some(false),
            theme: "Office 2019 Colorful".into(),
            unknown: Vec::new(),
            messages: Vec::new(),
        }
    }
}

/// On read: names containing "Black", "Dark", or "Bezier" map to dark, "System" to system,
/// anything else to light (D-12).
pub fn appearance_for_theme(theme: &str) -> &'static str {
    let t = theme.to_ascii_lowercase();
    if t == "system" {
        "system"
    } else if ["black", "dark", "bezier"].iter().any(|w| t.contains(w)) {
        "dark"
    } else {
        "light"
    }
}

/// On write: light -> `Office 2019 Colorful`, dark -> `Office 2019 Black`, system -> `System`.
pub fn theme_for_appearance(appearance: &str) -> &'static str {
    match appearance {
        "dark" => "Office 2019 Black",
        "system" => "System",
        _ => "Office 2019 Colorful",
    }
}

const KNOWN: [&str; 10] = [
    "CopyColumnHeaders",
    "CopyRightClick",
    "DateTimeFormat",
    "DetailsOnTop",
    "DetailsPane",
    "FirstPinnedColumns",
    "FontName",
    "FontSize",
    "MultilineTabs",
    "Theme",
];

impl TleSettings {
    pub fn font_size_pt(&self) -> f64 {
        self.font_size.trim().parse().unwrap_or(8.25)
    }

    pub fn parse(xml: &str) -> Result<TleSettings, SettingsError> {
        let src = xml.strip_prefix('\u{feff}').unwrap_or(xml);
        if crate::xtra::xml_depth(src, crate::xtra::MAX_XML_DEPTH) > crate::xtra::MAX_XML_DEPTH {
            return Err(SettingsError::TooDeep {
                limit: crate::xtra::MAX_XML_DEPTH,
            });
        }
        let doc = roxmltree::Document::parse(src).map_err(|e| SettingsError::Xml(e.to_string()))?;
        let root = doc.root_element();
        if root.tag_name().name() != "Settings" {
            return Err(SettingsError::NotSettings);
        }
        let mut s = TleSettings {
            details_pane: None,
            ..TleSettings::default()
        };
        let find = |name: &str| {
            root.children()
                .find(|c| c.is_element() && c.tag_name().name() == name)
        };
        let text = |name: &str| find(name).map(|c| c.text().unwrap_or("").trim().to_string());
        let flag = |name: &str, slot: &mut bool, msgs: &mut Vec<String>| match text(name)
            .map(|t| t.to_ascii_lowercase())
            .as_deref()
        {
            Some("true") => *slot = true,
            Some("false") => *slot = false,
            Some(other) => msgs.push(format!("warning: {name} is {other:?}; using {slot}")),
            None => {}
        };
        let mut msgs = Vec::new();
        flag("CopyColumnHeaders", &mut s.copy_column_headers, &mut msgs);
        flag("CopyRightClick", &mut s.copy_right_click, &mut msgs);
        flag("DetailsOnTop", &mut s.details_on_top, &mut msgs);
        flag("MultilineTabs", &mut s.multiline_tabs, &mut msgs);
        let mut pane = false;
        if find("DetailsPane").is_some() {
            flag("DetailsPane", &mut pane, &mut msgs);
            s.details_pane = Some(pane);
        }
        s.messages = msgs;
        if let Some(t) = text("DateTimeFormat").filter(|t| !t.is_empty()) {
            s.date_time_format = t;
        }
        if let Some(t) = text("FontName").filter(|t| !t.is_empty()) {
            s.font_name = t;
        }
        if let Some(t) = text("FontSize").filter(|t| t.parse::<f64>().is_ok_and(|n| n > 0.0)) {
            s.font_size = t;
        }
        if let Some(t) = text("Theme").filter(|t| !t.is_empty()) {
            s.theme = t;
        }
        if let Some(fp) = find("FirstPinnedColumns") {
            for kv in fp.children().filter(|c| c.is_element()) {
                let part = |n: &str| {
                    kv.children()
                        .find(|c| c.is_element() && c.tag_name().name() == n)
                        .map(|c| c.text().unwrap_or("").trim().to_string())
                };
                if let (Some(k), Some(v)) = (part("Key"), part("Value")) {
                    s.first_pinned_columns.push((k, v));
                }
            }
        }
        for c in root.children().filter(|c| c.is_element()) {
            if !KNOWN.contains(&c.tag_name().name()) {
                s.unknown.push(src[c.range()].to_string());
            }
        }
        Ok(s)
    }

    /// TLE's shape: elements in DataContract (alphabetical) order, tab indent, LF, no BOM,
    /// no trailing newline. Indentation of dictionary entries is **UNVERIFIED**.
    pub fn to_xml(&self) -> String {
        let esc = |t: &str| {
            t.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        let tf = |b: bool| if b { "true" } else { "false" };
        let mut o = String::new();
        o.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
        o.push_str(&format!(
            "<Settings xmlns:i=\"{NS_I}\" xmlns=\"{NS_ROOT}\">\n"
        ));
        let mut leaf =
            |name: &str, v: &str| o.push_str(&format!("\t<{name}>{}</{name}>\n", esc(v)));
        leaf("CopyColumnHeaders", tf(self.copy_column_headers));
        leaf("CopyRightClick", tf(self.copy_right_click));
        leaf("DateTimeFormat", &self.date_time_format);
        leaf("DetailsOnTop", tf(self.details_on_top));
        if let Some(p) = self.details_pane {
            leaf("DetailsPane", tf(p));
        }
        if self.first_pinned_columns.is_empty() {
            o.push_str(&format!(
                "\t<FirstPinnedColumns xmlns:d2p1=\"{NS_ARRAYS}\" />\n"
            ));
        } else {
            o.push_str(&format!(
                "\t<FirstPinnedColumns xmlns:d2p1=\"{NS_ARRAYS}\">\n"
            ));
            for (k, v) in &self.first_pinned_columns {
                o.push_str("\t\t<d2p1:KeyValueOfstringstring>\n");
                o.push_str(&format!("\t\t\t<d2p1:Key>{}</d2p1:Key>\n", esc(k)));
                o.push_str(&format!("\t\t\t<d2p1:Value>{}</d2p1:Value>\n", esc(v)));
                o.push_str("\t\t</d2p1:KeyValueOfstringstring>\n");
            }
            o.push_str("\t</FirstPinnedColumns>\n");
        }
        o.push_str(&format!(
            "\t<FontName>{}</FontName>\n",
            esc(&self.font_name)
        ));
        o.push_str(&format!(
            "\t<FontSize>{}</FontSize>\n",
            esc(&self.font_size)
        ));
        o.push_str(&format!(
            "\t<MultilineTabs>{}</MultilineTabs>\n",
            tf(self.multiline_tabs)
        ));
        o.push_str(&format!("\t<Theme>{}</Theme>\n", esc(&self.theme)));
        for u in &self.unknown {
            o.push_str(&format!("\t{u}\n"));
        }
        o.push_str("</Settings>");
        o
    }
}
