//! Lossless XtraSerializer document tree (SPEC §3.7.1). Parsing keeps every element,
//! attribute (in order), and text value, and serialization reproduces TLE's formatting
//! byte for byte (two-space indent, `<property name="X" />` for empty leaves, an optional
//! UTF-8 BOM, no trailing newline). Unknown elements and the `~Xtra#Base64...` blobs pass
//! through verbatim; nothing here decodes them.

use crate::dx::ImportError;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Node {
    pub tag: String,
    /// In document order, `name` first for `<property>` elements.
    pub attrs: Vec<(String, String)>,
    /// Leaf text, decoded. Empty for containers and empty leaves.
    pub text: String,
    pub children: Vec<Node>,
    /// Leading spaces of the opening tag when they differ from two per depth. Three bundled
    /// layouts (ActivityOperation and the two BrowsingHistoryView ones) have `Columns`
    /// items at column 0; this keeps their bytes. `None` for normal and for new nodes.
    pub open_indent: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XtraDoc {
    pub bom: bool,
    pub root: Node,
}

impl Node {
    /// A `<property name="..." >text</property>` leaf.
    pub fn leaf(name: &str, text: &str) -> Node {
        Node {
            tag: "property".into(),
            attrs: vec![("name".into(), name.into())],
            text: text.into(),
            children: Vec::new(),
            open_indent: None,
        }
    }

    /// A container with extra attributes after `name` (`isnull`, `iskey`, `value`).
    pub fn container(name: &str, extra: &[(&str, &str)], children: Vec<Node>) -> Node {
        let mut attrs = vec![("name".to_string(), name.to_string())];
        attrs.extend(
            extra
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string())),
        );
        Node {
            tag: "property".into(),
            attrs,
            text: String::new(),
            children,
            open_indent: None,
        }
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn set_attr(&mut self, key: &str, value: &str) {
        match self.attrs.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v = value.to_string(),
            None => self.attrs.push((key.to_string(), value.to_string())),
        }
    }

    pub fn name(&self) -> &str {
        self.attr("name").unwrap_or("")
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children
            .iter()
            .find(|c| c.tag == "property" && c.name() == name)
    }

    pub fn child_mut(&mut self, name: &str) -> Option<&mut Node> {
        self.children
            .iter_mut()
            .find(|c| c.tag == "property" && c.name() == name)
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        self.child(name).map(|c| c.text.as_str())
    }

    pub fn flag(&self, name: &str) -> Option<bool> {
        match self.value(name)?.trim().to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }

    pub fn uint(&self, name: &str) -> Option<u32> {
        self.value(name).and_then(|v| v.trim().parse().ok())
    }

    /// `ItemN` children in numeric order.
    pub fn items(&self) -> Vec<&Node> {
        let mut v: Vec<(u32, &Node)> = self
            .children
            .iter()
            .filter_map(|c| item_index(c.name()).map(|n| (n, c)))
            .collect();
        v.sort_by_key(|(n, _)| *n);
        v.into_iter().map(|(_, p)| p).collect()
    }

    /// Set a leaf's text, creating it before the first of `before` (or last) when absent.
    pub fn set_leaf(&mut self, name: &str, text: &str, before: &[&str]) {
        if let Some(c) = self.child_mut(name) {
            c.text = text.to_string();
            c.children.clear();
        } else {
            self.insert_before(Node::leaf(name, text), before);
        }
    }

    /// Insert before the first child named in `before`, else append.
    pub fn insert_before(&mut self, node: Node, before: &[&str]) {
        let pos = self
            .children
            .iter()
            .position(|c| before.contains(&c.name()))
            .unwrap_or(self.children.len());
        self.children.insert(pos, node);
    }

    pub fn remove_child(&mut self, name: &str) {
        self.children
            .retain(|c| !(c.tag == "property" && c.name() == name));
    }
}

pub fn item_index(name: &str) -> Option<u32> {
    name.strip_prefix("Item")?.parse().ok()
}

/// Deepest element nesting a layout or settings file may have. The 190 bundled layouts nest
/// at most 7 deep (measured by `xml_depth`; the root is depth 1) and `TLE_settings.xml`
/// fewer; 256 leaves wide room while keeping `roxmltree`'s recursive parser and this
/// module's recursive `build`, `audit`, and `write_node` (all bounded by this limit, since
/// every document passes `XtraDoc::parse`) far inside a 2 MB worker-thread stack.
pub const MAX_XML_DEPTH: usize = 256;

/// Maximum element depth of `xml` (the root element is depth 1), by one iterative pass over
/// the bytes: no recursion, no allocation. Comments, CDATA sections, processing
/// instructions, and the DOCTYPE (with its internal subset) are skipped, and `>` inside a
/// quoted attribute value does not end a tag. The scan stops as soon as the depth passes
/// `limit` and returns `limit + 1`. Malformed input gets a best-effort count; the real
/// parser reports the error.
pub fn xml_depth(xml: &str, limit: usize) -> usize {
    let b = xml.as_bytes();
    let (mut i, mut depth, mut max) = (0usize, 0usize, 0usize);
    let find = |from: usize, pat: &[u8]| -> usize {
        b[from.min(b.len())..]
            .windows(pat.len())
            .position(|w| w == pat)
            .map_or(b.len(), |p| from + p + pat.len())
    };
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &b[i..];
        if rest.starts_with(b"<!--") {
            i = find(i + 4, b"-->");
        } else if rest.starts_with(b"<![CDATA[") {
            i = find(i + 9, b"]]>");
        } else if rest.starts_with(b"<?") {
            i = find(i + 2, b"?>");
        } else if rest.starts_with(b"<!") {
            // DOCTYPE: ends at the first `>` outside quotes and outside `[...]`.
            let (mut quote, mut bracket) = (0u8, 0usize);
            i += 2;
            while i < b.len() {
                let c = b[i];
                i += 1;
                match c {
                    q @ (b'"' | b'\'') if quote == 0 => quote = q,
                    q if q == quote => quote = 0,
                    b'[' if quote == 0 => bracket += 1,
                    b']' if quote == 0 => bracket = bracket.saturating_sub(1),
                    b'>' if quote == 0 && bracket == 0 => break,
                    _ => {}
                }
            }
        } else {
            let closing = rest.starts_with(b"</");
            let (mut quote, mut last) = (0u8, 0u8);
            i += 1;
            while i < b.len() {
                let c = b[i];
                i += 1;
                match c {
                    q @ (b'"' | b'\'') if quote == 0 => quote = q,
                    q if q == quote => quote = 0,
                    b'>' if quote == 0 => break,
                    _ => {}
                }
                last = c;
            }
            if closing {
                depth = depth.saturating_sub(1);
            } else {
                // A self-closing tag still occupies one level while it is open.
                max = max.max(depth + 1);
                if max > limit {
                    return limit + 1;
                }
                if last != b'/' {
                    depth += 1;
                }
            }
        }
    }
    max
}

fn build(n: roxmltree::Node, src: &str, depth: usize) -> Node {
    let children: Vec<Node> = n
        .children()
        .filter(|c| c.is_element())
        .map(|c| build(c, src, depth + 1))
        .collect();
    let start = n.range().start;
    let line_start = src[..start].rfind('\n').map_or(0, |i| i + 1);
    let lead = &src[line_start..start];
    let open_indent = (lead.bytes().all(|b| b == b' ') && lead.len() != 2 * depth && depth > 0
        || depth == 0 && !lead.is_empty())
    .then_some(lead.len());
    let text = if children.is_empty() {
        n.text().unwrap_or("").to_string()
    } else {
        String::new()
    };
    Node {
        tag: n.tag_name().name().to_string(),
        attrs: n
            .attributes()
            .map(|a| (a.name().to_string(), a.value().to_string()))
            .collect(),
        text,
        children,
        open_indent,
    }
}

impl XtraDoc {
    pub fn parse(xml: &str) -> Result<XtraDoc, ImportError> {
        let (bom, body) = match xml.strip_prefix('\u{feff}') {
            Some(b) => (true, b),
            None => (false, xml),
        };
        // roxmltree and `build` recurse per level: refuse pathological nesting up front, so a
        // hostile file is an ordinary import error instead of a stack overflow.
        if xml_depth(body, MAX_XML_DEPTH) > MAX_XML_DEPTH {
            return Err(ImportError::TooDeep {
                limit: MAX_XML_DEPTH,
            });
        }
        let doc = roxmltree::Document::parse(body).map_err(|e| ImportError::Xml(e.to_string()))?;
        let root = build(doc.root_element(), body, 0);
        if root.tag != "XtraSerializer" {
            return Err(ImportError::NotXtraSerializer);
        }
        Ok(XtraDoc { bom, root })
    }

    pub fn to_xml(&self) -> String {
        let mut out = String::new();
        if self.bom {
            out.push('\u{feff}');
        }
        write_node(&self.root, 0, &mut out);
        out
    }
}

fn esc(s: &str, attr: bool) -> String {
    let mut o = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' if attr => o.push_str("&quot;"),
            '\r' => o.push_str("&#xD;"),
            '\n' if attr => o.push_str("&#xA;"),
            c => o.push(c),
        }
    }
    o
}

fn write_node(n: &Node, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    out.push_str(&" ".repeat(n.open_indent.unwrap_or(2 * depth)));
    out.push('<');
    out.push_str(&n.tag);
    for (k, v) in &n.attrs {
        out.push_str(&format!(" {k}=\"{}\"", esc(v, true)));
    }
    if n.children.is_empty() {
        if n.text.is_empty() {
            out.push_str(" />");
        } else {
            out.push('>');
            out.push_str(&esc(&n.text, false));
            out.push_str(&format!("</{}>", n.tag));
        }
        return;
    }
    out.push_str(">\n");
    for (i, c) in n.children.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        write_node(c, depth + 1, out);
    }
    out.push('\n');
    out.push_str(&pad);
    out.push_str(&format!("</{}>", n.tag));
}
