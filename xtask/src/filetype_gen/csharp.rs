// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! C# extraction with tree-sitter (SPEC §3.5.4). Reads the pinned TLEFilePlugins sources as
//! data. Any construct it does not recognize stops the run and names the type and source line
//! (SPEC §3.5.3: the generator must fail loudly).

// Nested `if let` chains read as the C# shapes they match; `.map_err(|e| wrap(e.into))` keeps one
// error type across &str and String sources.
#![allow(clippy::collapsible_if, clippy::useless_conversion)]

use std::collections::BTreeMap;
use tree_sitter::{Node, Parser};

/// Source files, in the order they are read, with the family each one belongs to.
pub const SOURCES: &[(&str, &str)] = &[
    ("TLEFileEZTools/EZTools.cs", "EzTools"),
    ("TLEFileGenericCsv/GenericCsv.cs", "GenericCsv"),
    ("TLEFileKAPE/KAPE.cs", "Kape"),
    ("TLEFileMicrosoft/Microsoft.cs", "Microsoft"),
    ("TLEFileMisc/Misc.cs", "Misc"),
    ("TLEFileTimelines/Timelines.cs", "Timelines"),
    ("TLEFileTzWorks/TZWorks.cs", "TzWorks"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct ColIr {
    pub name: String,
    pub clr: String,
    pub ty: &'static str,
    pub clr_nullable: bool,
    pub headers: Vec<String>,
    pub converter: Option<&'static str>,
    pub computed: Option<String>,
    pub time_policy: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LoaderIr {
    Shared {
        delimiter: u8,
        fixup: Option<&'static str>,
    },
    HandParsed,
    Generic,
}

#[derive(Clone, Debug)]
pub struct TypeIr {
    pub id: String,
    pub class: String,
    pub family: &'static str,
    pub guid: String,
    pub author: String,
    pub description: String,
    pub headers: Vec<String>,
    pub columns: Vec<ColIr>,
    pub loader: LoaderIr,
    pub source_ref: String,
    /// The row class's `ToString` interpolation (D-6): (is_column, text).
    pub to_string: Vec<(bool, String)>,
}

type Res<T> = Result<T, String>;

fn text<'a>(n: Node, src: &'a str) -> &'a str {
    &src[n.byte_range()]
}

fn line(n: Node) -> usize {
    n.start_position().row + 1
}

fn err_at<T>(file: &str, n: Node, what: &str) -> Res<T> {
    Err(format!("{file}:{}: {what}", line(n)))
}

fn named_children<'t>(n: Node<'t>) -> Vec<Node<'t>> {
    let mut c = n.walk();
    n.named_children(&mut c)
        .filter(|k| k.kind() != "comment")
        .collect()
}

fn strip_ws(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Decodes a C# string literal: regular (`"a\"b"`) or verbatim (`@"a""b"`).
fn decode_literal(file: &str, n: Node, src: &str) -> Res<String> {
    let t = text(n, src);
    if let Some(body) = t.strip_prefix("@\"").and_then(|r| r.strip_suffix('"')) {
        return Ok(body.replace("\"\"", "\""));
    }
    let Some(body) = t.strip_prefix('"').and_then(|r| r.strip_suffix('"')) else {
        return err_at(file, n, &format!("unsupported string literal form: {t}"));
    };
    let mut out = String::new();
    let mut it = body.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('\'') => out.push('\''),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('0') => out.push('\0'),
            other => return err_at(file, n, &format!("unsupported escape \\{other:?} in {t}")),
        }
    }
    Ok(out)
}

fn string_arg(file: &str, arg: Node, src: &str) -> Res<String> {
    let e = arg_expr(arg);
    if e.kind() != "string_literal" {
        return err_at(file, e, "expected a string literal argument");
    }
    decode_literal(file, e, src)
}

fn arg_expr(arg: Node) -> Node {
    *named_children(arg)
        .last()
        .expect("argument has an expression")
}

fn arg_name<'a>(arg: Node, src: &'a str) -> Option<&'a str> {
    arg.child_by_field_name("name").map(|c| text(c, src))
}

struct Seg<'t> {
    name: String,
    generic: Option<String>,
    args: Option<Vec<Node<'t>>>,
}

/// Flattens `a.B(x).C.D<T>(y)` into the base identifier and its member segments.
fn flatten<'t>(file: &str, n: Node<'t>, src: &str) -> Res<(String, Vec<Seg<'t>>)> {
    match n.kind() {
        "identifier" => Ok((text(n, src).to_string(), vec![])),
        "member_access_expression" => {
            let e = n
                .child_by_field_name("expression")
                .ok_or("member access without expression")?;
            let nm = n
                .child_by_field_name("name")
                .ok_or("member access without name")?;
            let (base, mut segs) = flatten(file, e, src)?;
            let (name, generic) = if nm.kind() == "generic_name" {
                let ident = named_children(nm)
                    .into_iter()
                    .find(|c| c.kind() == "identifier")
                    .map(|c| text(c, src).to_string())
                    .unwrap_or_default();
                let targ = named_children(nm)
                    .into_iter()
                    .find(|c| c.kind() == "type_argument_list")
                    .map(|c| strip_ws(text(c, src).trim_matches(|ch| ch == '<' || ch == '>')));
                (ident, targ)
            } else {
                (text(nm, src).to_string(), None)
            };
            segs.push(Seg {
                name,
                generic,
                args: None,
            });
            Ok((base, segs))
        }
        "invocation_expression" => {
            let f = n
                .child_by_field_name("function")
                .ok_or("invocation without function")?;
            let (base, mut segs) = flatten(file, f, src)?;
            let Some(last) = segs.last_mut() else {
                return err_at(file, n, "call on a bare identifier");
            };
            let al = n
                .child_by_field_name("arguments")
                .ok_or("invocation without arguments")?;
            last.args = Some(
                named_children(al)
                    .into_iter()
                    .filter(|c| c.kind() == "argument")
                    .collect(),
            );
            Ok((base, segs))
        }
        k => err_at(file, n, &format!("unsupported expression kind {k}")),
    }
}

fn lambda_param<'a>(lam: Node, src: &'a str) -> Res<&'a str> {
    let p = lam
        .child_by_field_name("parameters")
        .ok_or("lambda without parameters")?;
    if p.kind() == "implicit_parameter" {
        return Ok(text(p, src));
    }
    let first = named_children(p)
        .into_iter()
        .next()
        .ok_or("empty lambda parameter list")?;
    let nm = first.child_by_field_name("name").unwrap_or(first);
    Ok(text(nm, src))
}

/// The expression statements of a lambda body (a block of statements, or one expression).
fn lambda_statements<'t>(file: &str, lam: Node<'t>) -> Res<Vec<Node<'t>>> {
    let body = lam
        .child_by_field_name("body")
        .ok_or("lambda without body")?;
    if body.kind() != "block" {
        return Ok(vec![body]);
    }
    let mut out = Vec::new();
    for st in named_children(body) {
        if st.kind() != "expression_statement" {
            return err_at(
                file,
                st,
                &format!("unsupported statement {} in a map lambda", st.kind()),
            );
        }
        out.push(named_children(st)[0]);
    }
    Ok(out)
}

/// `m => m.Prop` gives `Prop`.
fn member_lambda_prop(file: &str, lam: Node, src: &str) -> Res<String> {
    if lam.kind() != "lambda_expression" {
        return err_at(file, lam, "expected a member lambda");
    }
    let p = lambda_param(lam, src)?;
    let body = lam
        .child_by_field_name("body")
        .ok_or("lambda without body")?;
    let (base, segs) = flatten(file, body, src)?;
    if base != p || segs.len() != 1 || segs[0].args.is_some() {
        return err_at(file, lam, "expected a lambda of the form m => m.Property");
    }
    Ok(segs[0].name.clone())
}

#[derive(Default, Clone)]
struct MapState {
    headers: Option<Vec<String>>,
    converter: Option<&'static str>,
    ignored: bool,
}

/// Recognizes `CsvLoader.ParseTime(<row>.Row.GetField<string>("X")[?.Replace("Z", "")])[.ToUniversalTime]`
/// and returns (converter, header). Anything else is not ported and stops the run.
fn parse_convert(file: &str, lam: Node, src: &str) -> Res<(&'static str, String)> {
    let full = strip_ws(text(lam, src));
    let body = full
        .split_once("=>")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    let Some(rest) = body.strip_prefix("CsvLoader.ParseTime(") else {
        return err_at(
            file,
            lam,
            &format!("unknown Convert lambda (not ported): {full}"),
        );
    };
    let (inner, utc) = if let Some(i) = rest.strip_suffix(").ToUniversalTime()") {
        (i, true)
    } else if let Some(i) = rest.strip_suffix(')') {
        (i, false)
    } else {
        return err_at(
            file,
            lam,
            &format!("unknown Convert lambda (not ported): {full}"),
        );
    };
    let Some((_, after)) = inner.split_once(".Row.GetField<string>(\"") else {
        return err_at(
            file,
            lam,
            &format!("unknown Convert lambda (not ported): {full}"),
        );
    };
    let Some((header, tail)) = after.split_once("\")") else {
        return err_at(
            file,
            lam,
            &format!("unknown Convert lambda (not ported): {full}"),
        );
    };
    let strip_z = match tail {
        "" => false,
        "?.Replace(\"Z\",\"\")" | ".Replace(\"Z\",\"\")" => true,
        _ => {
            return err_at(
                file,
                lam,
                &format!("unknown Convert lambda (not ported): {full}"),
            );
        }
    };
    let conv = match (utc, strip_z) {
        (true, false) => "ParseTimeUtc",
        (false, false) => "ParseTime",
        (false, true) => "ParseTimeStripZ",
        (true, true) => return err_at(file, lam, "Replace plus ToUniversalTime is not ported"),
    };
    Ok((conv, header.to_string()))
}

/// Applies the chain after `Map(...)` to a property's map state.
fn apply_map_chain(
    file: &str,
    stmt: Node,
    segs: &[Seg],
    src: &str,
    shared: bool,
) -> Res<(String, MapState)> {
    let first = &segs[0];
    let args = first.args.as_ref().ok_or("Map without arguments")?;
    let prop = member_lambda_prop(file, arg_expr(args[0]), src)?;
    let mut st = MapState::default();
    let mut i = 1;
    while i < segs.len() {
        let s = &segs[i];
        match s.name.as_str() {
            "Name" => {
                let a = s.args.as_ref().ok_or("Name without arguments")?;
                let mut names = Vec::new();
                for x in a {
                    names.push(string_arg(file, *x, src)?.to_lowercase());
                }
                st.headers = Some(names);
            }
            "Ignore" => st.ignored = true,
            "TypeConverter" => {
                st.converter = Some(match s.generic.as_deref() {
                    Some("LenientDateTimeConverter") => "LenientDateTime",
                    Some("W3CNumberConverter") => "W3cNumber",
                    other => return err_at(file, stmt, &format!("unknown converter {other:?}")),
                });
            }
            "TypeConverterOption" => {
                let next = segs
                    .get(i + 1)
                    .ok_or("TypeConverterOption without a setter")?;
                let a = next
                    .args
                    .as_ref()
                    .ok_or("DateTimeStyles without arguments")?;
                let t = strip_ws(text(a[0], src));
                let known = t == "DateTimeStyles.AssumeUniversal&DateTimeStyles.AdjustToUniversal"
                    || (!shared && t == "DateTimeStyles.AssumeUniversal");
                if next.name != "DateTimeStyles" || !known {
                    return err_at(
                        file,
                        stmt,
                        &format!("unknown TypeConverterOption setting: {t}"),
                    );
                }
                i += 1;
            }
            "Convert" => {
                if shared {
                    let a = s.args.as_ref().ok_or("Convert without arguments")?;
                    let (conv, header) = parse_convert(file, arg_expr(a[0]), src)?;
                    st.converter = Some(conv);
                    st.headers = Some(vec![header.to_lowercase()]);
                }
            }
            other => return err_at(file, stmt, &format!("unknown map setting .{other}")),
        }
        i += 1;
    }
    Ok((prop, st))
}

struct Class<'t> {
    ns: String,
    name: String,
    node: Node<'t>,
    file: String,
    family: &'static str,
    bases: Vec<String>,
}

/// One parsed source file. Holds the tree so nodes stay valid.
pub struct Parsed {
    file: String,
    family: &'static str,
    src: String,
    tree: tree_sitter::Tree,
}

pub fn parse_sources(root: &std::path::Path) -> Res<Vec<Parsed>> {
    let mut out = Vec::new();
    for (rel, family) in SOURCES {
        let path = root.join(rel);
        let raw = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let src = raw.trim_start_matches('\u{feff}').to_string();
        let mut p = Parser::new();
        p.set_language(&tree_sitter_c_sharp::LANGUAGE.into())
            .map_err(|e| e.to_string())?;
        let tree = p
            .parse(&src, None)
            .ok_or_else(|| format!("{rel}: parse failed"))?;
        if tree.root_node().has_error() {
            return Err(format!("{rel}: tree-sitter reported syntax errors"));
        }
        out.push(Parsed {
            file: (*rel).to_string(),
            family,
            src,
            tree,
        });
    }
    Ok(out)
}

fn collect_classes<'t>(parsed: &'t [Parsed]) -> Res<Vec<Class<'t>>> {
    let mut out = Vec::new();
    for p in parsed {
        let mut stack = vec![(p.tree.root_node(), String::new())];
        while let Some((n, ns)) = stack.pop() {
            for c in named_children(n) {
                match c.kind() {
                    "namespace_declaration" => {
                        let name = c
                            .child_by_field_name("name")
                            .map(|x| text(x, &p.src).to_string())
                            .unwrap_or_default();
                        let body = c
                            .child_by_field_name("body")
                            .ok_or("namespace without body")?;
                        stack.push((body, name));
                    }
                    "file_scoped_namespace_declaration" => {
                        return err_at(&p.file, c, "file-scoped namespaces are not handled");
                    }
                    "class_declaration" => {
                        let name = text(
                            c.child_by_field_name("name").ok_or("class without name")?,
                            &p.src,
                        )
                        .to_string();
                        // A partial class's other declarations hold members this walk would
                        // not see, so a table built from one declaration would be wrong.
                        if named_children(c)
                            .iter()
                            .any(|m| m.kind() == "modifier" && text(*m, &p.src) == "partial")
                        {
                            return err_at(
                                &p.file,
                                c,
                                &format!(
                                    "class {name} is partial; the generator reads one declaration and cannot merge the others"
                                ),
                            );
                        }
                        let mut bases = Vec::new();
                        for k in named_children(c) {
                            if k.kind() == "base_list" {
                                for b in named_children(k) {
                                    bases.push(text(b, &p.src).to_string());
                                }
                            }
                        }
                        out.push(Class {
                            ns: ns.clone(),
                            name,
                            node: c,
                            file: p.file.clone(),
                            family: p.family,
                            bases,
                        });
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(out)
}

fn class_members<'t>(c: Node<'t>) -> Vec<Node<'t>> {
    c.child_by_field_name("body")
        .map(named_children)
        .unwrap_or_default()
}

fn prop_name<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    n.child_by_field_name("name").map(|x| text(x, src))
}

fn has_public(n: Node, src: &str) -> bool {
    named_children(n)
        .iter()
        .any(|m| m.kind() == "modifier" && text(*m, src) == "public")
}

fn arrow_string(file: &str, member: Node, src: &str) -> Res<String> {
    let v = named_children(member)
        .into_iter()
        .find(|c| c.kind() == "arrow_expression_clause")
        .ok_or_else(|| {
            format!(
                "{file}:{}: expected an expression-bodied property",
                line(member)
            )
        })?;
    let e = named_children(v)[0];
    if e.kind() != "string_literal" {
        return err_at(file, e, "expected a string literal property value");
    }
    decode_literal(file, e, src)
}

fn clr_to_column(file: &str, at: Node, clr: &str) -> Res<(&'static str, bool)> {
    let (base, q) = match clr.strip_suffix('?') {
        Some(b) => (b, true),
        None => (clr, false),
    };
    let ty = match base {
        "string" => "Text",
        "int" | "long" | "short" => "Int64",
        "uint" | "ulong" | "ushort" => "UInt64",
        "float" | "double" => "Double",
        "bool" => "Bool",
        "DateTime" => "Ticks",
        "TimeSpan" => "Duration",
        _ => return err_at(file, at, &format!("unsupported property type {clr}")),
    };
    Ok((ty, q || base == "string"))
}

/// The statement of `ProcessFile` that calls `CsvLoader.Load<T>`, if there is one.
fn find_load_call<'t>(body: Node<'t>, src: &str) -> Option<Node<'t>> {
    let mut stack = vec![body];
    while let Some(n) = stack.pop() {
        if n.kind() == "invocation_expression" {
            if let Some(f) = n.child_by_field_name("function") {
                if f.kind() == "member_access_expression"
                    && text(f, src).starts_with("CsvLoader.Load<")
                {
                    return Some(n);
                }
            }
        }
        stack.extend(named_children(n));
    }
    None
}

/// A row class the generator can read: its base list is `IFileSpecData` alone (a base class
/// would contribute properties this walk never sees), and neither it nor a property carries a
/// CsvHelper attribute (`[Name]`, `[Index]`, `[Ignore]`, ...), which would change the header a
/// column reads. Anything else stops the run and names the file, line, and class.
fn check_row_class(c: &Class, src: &str) -> Res<()> {
    if c.bases.len() != 1 {
        let extra: Vec<&str> = c
            .bases
            .iter()
            .map(String::as_str)
            .filter(|b| *b != "IFileSpecData")
            .collect();
        return err_at(
            &c.file,
            c.node,
            &format!(
                "row class {} lists {extra:?} beyond IFileSpecData; a base class would contribute properties the generator does not read",
                c.name
            ),
        );
    }
    let attribute_of = |n: Node| -> Option<String> {
        named_children(n)
            .into_iter()
            .find(|k| k.kind() == "attribute_list")
            .map(|a| text(a, src).to_string())
    };
    if let Some(a) = attribute_of(c.node) {
        return err_at(
            &c.file,
            c.node,
            &format!("row class {} has the attribute {a}", c.name),
        );
    }
    for m in class_members(c.node) {
        if m.kind() == "property_declaration" {
            if let Some(a) = attribute_of(m) {
                return err_at(
                    &c.file,
                    m,
                    &format!(
                        "row class {}: property {} has the attribute {a}; [Name], [Index], and [Ignore] change which header feeds a column and are not supported",
                        c.name,
                        prop_name(m, src).unwrap_or("?")
                    ),
                );
            }
        }
    }
    Ok(())
}

pub fn extract(parsed: &[Parsed]) -> Res<Vec<TypeIr>> {
    let classes = collect_classes(parsed)?;
    let src_of =
        |file: &str| -> &str { &parsed.iter().find(|p| p.file == file).expect("file").src };
    let mut data: BTreeMap<String, &Class> = BTreeMap::new();
    for c in &classes {
        if c.bases.iter().any(|b| b == "IFileSpecData") {
            check_row_class(c, src_of(&c.file))?;
            data.insert(c.name.clone(), c);
        }
    }
    let mut out = Vec::new();
    for c in classes
        .iter()
        .filter(|c| c.bases.iter().any(|b| b == "IFileSpec"))
    {
        let src = src_of(&c.file);
        let id = format!("{}.{}", c.ns, c.name);
        let wrap = |e: String| format!("{id}: {e}");
        let members = class_members(c.node);
        let mut guid = None;
        let mut author = None;
        let mut description = None;
        let mut process_file = None;
        let mut ctor = None;
        for m in &members {
            match m.kind() {
                "property_declaration" => match prop_name(*m, src) {
                    Some("InternalGuid") => {
                        guid = Some(arrow_string(&c.file, *m, src).map_err(wrap)?)
                    }
                    Some("Author") => author = Some(arrow_string(&c.file, *m, src).map_err(wrap)?),
                    Some("FileDescription") => {
                        description = Some(arrow_string(&c.file, *m, src).map_err(wrap)?)
                    }
                    _ => {}
                },
                "method_declaration" if prop_name(*m, src) == Some("ProcessFile") => {
                    process_file = Some(*m)
                }
                "constructor_declaration" => ctor = Some(*m),
                _ => {}
            }
        }
        let guid = guid.ok_or_else(|| wrap("no InternalGuid".into()))?;
        let author = author.ok_or_else(|| wrap("no Author".into()))?;
        let description = description.ok_or_else(|| wrap("no FileDescription".into()))?;
        let process_file = process_file.ok_or_else(|| wrap("no ProcessFile".into()))?;
        let ctor = ctor.ok_or_else(|| wrap("no constructor".into()))?;

        // Constructor: ExpectedHeaders initializer and the DataList row type.
        let mut headers = Vec::new();
        let mut data_class: Option<String> = None;
        let mut stack = vec![ctor];
        while let Some(n) = stack.pop() {
            if n.kind() == "assignment_expression" {
                let left = text(
                    n.child_by_field_name("left")
                        .ok_or("assignment without left")?,
                    src,
                );
                let right = n
                    .child_by_field_name("right")
                    .ok_or("assignment without right")?;
                if left == "ExpectedHeaders" {
                    // Generic CSV claims no header line, so it has no initializer.
                    let init = named_children(right)
                        .into_iter()
                        .find(|k| k.kind() == "initializer_expression");
                    for lit in init.map(named_children).unwrap_or_default() {
                        headers.push(decode_literal(&c.file, lit, src).map_err(wrap)?);
                    }
                } else if left == "DataList" {
                    let t = right
                        .child_by_field_name("type")
                        .map(|x| strip_ws(text(x, src)))
                        .unwrap_or_default();
                    let arg = t
                        .strip_prefix("BindingList<")
                        .and_then(|r| r.strip_suffix('>'))
                        .ok_or_else(|| {
                            wrap(format!(
                                "{}:{}: DataList is not a BindingList<T>",
                                c.file,
                                line(right)
                            ))
                        })?;
                    data_class = Some(arg.to_string());
                }
            }
            stack.extend(named_children(n));
        }

        // Columns from the row class.
        let mut columns: Vec<ColIr> = Vec::new();
        let dc = match data_class.as_deref() {
            Some("dynamic") | None => None,
            Some(n) => Some(
                *data
                    .get(n)
                    .ok_or_else(|| wrap(format!("row class {n} not found")))?,
            ),
        };
        if let Some(dc) = dc {
            let dsrc = src_of(&dc.file);
            for m in class_members(dc.node) {
                if m.kind() != "property_declaration" || !has_public(m, dsrc) {
                    continue;
                }
                let name = prop_name(m, dsrc)
                    .ok_or("property without name")
                    .map_err(|e| wrap(e.into()))?;
                if name == "Line" || name == "Tag" {
                    continue;
                }
                let clr = strip_ws(text(
                    m.child_by_field_name("type")
                        .ok_or("property without type")
                        .map_err(|e| wrap(e.into()))?,
                    dsrc,
                ));
                let (ty, nullable) = clr_to_column(&dc.file, m, &clr).map_err(wrap)?;
                let getter_only_expr = named_children(m)
                    .iter()
                    .any(|k| k.kind() == "arrow_expression_clause");
                columns.push(ColIr {
                    name: name.to_string(),
                    clr,
                    ty,
                    clr_nullable: nullable,
                    headers: if getter_only_expr {
                        vec![]
                    } else {
                        vec![name.to_lowercase()]
                    },
                    converter: None,
                    computed: if getter_only_expr {
                        Some(format!("{}.{}", c.name, name))
                    } else {
                        None
                    },
                    time_policy: None,
                });
            }
        }

        // ToString template (D-6).
        let mut to_string: Vec<(bool, String)> = Vec::new();
        if let Some(dc) = dc {
            let dsrc = src_of(&dc.file);
            let m = class_members(dc.node)
                .into_iter()
                .find(|m| {
                    m.kind() == "method_declaration" && prop_name(*m, dsrc) == Some("ToString")
                })
                .ok_or_else(|| {
                    wrap(format!(
                        "{}: row class {} has no ToString()",
                        dc.file, dc.name
                    ))
                })?;
            let mut found = Vec::new();
            let mut st = vec![m];
            while let Some(n) = st.pop() {
                if n.kind() == "interpolated_string_expression" {
                    found.push(n);
                } else {
                    st.extend(named_children(n));
                }
            }
            if found.is_empty() {
                return Err(wrap(format!(
                    "{}:{}: ToString() holds no interpolated string",
                    dc.file,
                    line(m)
                )));
            }
            // Adjacent `$"..." + $"..."` pieces concatenate, in source order.
            found.sort_by_key(|n| n.start_byte());
            let mut lit = String::new();
            for fnode in &found {
                let t = text(*fnode, dsrc);
                let body = t
                    .strip_prefix("$\"")
                    .and_then(|r| r.strip_suffix('"'))
                    .ok_or_else(|| {
                        wrap(format!(
                            "{}:{}: unsupported interpolated string form",
                            dc.file,
                            line(*fnode)
                        ))
                    })?;
                let mut it = body.chars().peekable();
                while let Some(ch) = it.next() {
                    match ch {
                        '{' if it.peek() == Some(&'{') => {
                            it.next();
                            lit.push('{');
                        }
                        '}' if it.peek() == Some(&'}') => {
                            it.next();
                            lit.push('}');
                        }
                        '{' => {
                            let mut name = String::new();
                            for c2 in it.by_ref() {
                                if c2 == '}' {
                                    break;
                                }
                                name.push(c2);
                            }
                            if !columns.iter().any(|c| c.name == name) {
                                return Err(wrap(format!(
                                    "{}:{}: ToString() references {name:?}, which is not a column",
                                    dc.file,
                                    line(*fnode)
                                )));
                            }
                            if !lit.is_empty() {
                                to_string.push((false, std::mem::take(&mut lit)));
                            }
                            to_string.push((true, name));
                        }
                        '\\' => {
                            return Err(wrap(format!(
                                "{}:{}: escape in a ToString() template is not ported",
                                dc.file,
                                line(*fnode)
                            )));
                        }
                        c2 => lit.push(c2),
                    }
                }
            }
            if !lit.is_empty() {
                to_string.push((false, lit));
            }
        }

        // Loader.
        let pbody = process_file
            .child_by_field_name("body")
            .ok_or_else(|| wrap("ProcessFile without body".into()))?;
        let loader = if id == "TLEFileGenericCsv.GenericCsv" {
            LoaderIr::Generic
        } else if let Some(call) = find_load_call(pbody, src) {
            let (f, targs) = {
                let f = call
                    .child_by_field_name("function")
                    .ok_or("call without function")
                    .map_err(|e| wrap(e.into()))?;
                let (_, segs) = flatten(&c.file, f, src).map_err(wrap)?;
                (f, segs.last().and_then(|s| s.generic.clone()))
            };
            let _ = f;
            if targs != data_class {
                return Err(wrap(format!(
                    "{}:{}: Load<{targs:?}> differs from the DataList row class {data_class:?}",
                    c.file,
                    line(call)
                )));
            }
            let al = call
                .child_by_field_name("arguments")
                .ok_or("call without arguments")
                .map_err(|e| wrap(e.into()))?;
            let args: Vec<Node> = named_children(al)
                .into_iter()
                .filter(|k| k.kind() == "argument")
                .collect();
            let mut delimiter = b',';
            let mut fixup = None;
            let mut map_lambda = None;
            for (i, a) in args.iter().enumerate() {
                match (i, arg_name(*a, src)) {
                    (0..=2, None) => {}
                    (3, None) | (_, Some("configureMap")) => map_lambda = Some(arg_expr(*a)),
                    (_, Some("configure")) => {
                        let lam = arg_expr(*a);
                        let p = lambda_param(lam, src).map_err(|e| wrap(e.into()))?;
                        for st in lambda_statements(&c.file, lam).map_err(wrap)? {
                            if st.kind() != "assignment_expression" {
                                return Err(wrap(format!(
                                    "{}:{}: unsupported configure statement",
                                    c.file,
                                    line(st)
                                )));
                            }
                            let l = strip_ws(text(
                                st.child_by_field_name("left")
                                    .ok_or("no left")
                                    .map_err(|e| wrap(e.into()))?,
                                src,
                            ));
                            let r = st
                                .child_by_field_name("right")
                                .ok_or("no right")
                                .map_err(|e| wrap(e.into()))?;
                            if l == format!("{p}.Delimiter") && r.kind() == "string_literal" {
                                let d = decode_literal(&c.file, r, src).map_err(wrap)?;
                                if d.len() != 1 {
                                    return Err(wrap(format!(
                                        "{}:{}: delimiter is not one byte",
                                        c.file,
                                        line(st)
                                    )));
                                }
                                delimiter = d.as_bytes()[0];
                            } else if l == format!("{p}.ShouldUseConstructorParameters")
                                && strip_ws(text(r, src)) == "_=>false"
                            {
                                // No effect here: rows are built by column, not by constructor.
                            } else {
                                return Err(wrap(format!(
                                    "{}:{}: unknown configure setting: {l}",
                                    c.file,
                                    line(st)
                                )));
                            }
                        }
                    }
                    (_, Some("fixup")) => {
                        let body = strip_ws(text(arg_expr(*a), src));
                        fixup = Some(match body.as_str() {
                            "record=>{if(record.FileAttributes==\"0\"){record.FileAttributes=string.Empty;}}" => {
                                "JleCmdAutoFileAttributesZero"
                            }
                            _ => {
                                return Err(wrap(format!(
                                    "{}:{}: unknown fixup (not ported): {body}",
                                    c.file,
                                    line(*a)
                                )));
                            }
                        });
                    }
                    (_, other) => {
                        return Err(wrap(format!(
                            "{}:{}: unknown Load argument {other:?} at position {i}",
                            c.file,
                            line(*a)
                        )));
                    }
                }
            }
            if let Some(lam) = map_lambda {
                let p = lambda_param(lam, src)
                    .map_err(|e| wrap(e.into()))?
                    .to_string();
                for st in lambda_statements(&c.file, lam).map_err(wrap)? {
                    let (base, segs) = flatten(&c.file, st, src).map_err(wrap)?;
                    if base != p || segs.first().map(|s| s.name.as_str()) != Some("Map") {
                        return Err(wrap(format!(
                            "{}:{}: unknown map statement: {}",
                            c.file,
                            line(st),
                            text(st, src)
                        )));
                    }
                    let (prop, ms) =
                        apply_map_chain(&c.file, st, &segs, src, true).map_err(wrap)?;
                    let Some(col) = columns.iter_mut().find(|x| x.name == prop) else {
                        return Err(wrap(format!(
                            "{}:{}: mapped property {prop} is not a column",
                            c.file,
                            line(st)
                        )));
                    };
                    if ms.ignored {
                        col.headers.clear();
                    }
                    if let Some(h) = ms.headers {
                        col.headers = h;
                    }
                    if ms.converter.is_some() {
                        col.converter = ms.converter;
                    }
                }
            }
            LoaderIr::Shared { delimiter, fixup }
        } else {
            // Hand-parsed: record Name maps for the table; the Rust module owns the parsing.
            let mut stack = vec![pbody];
            while let Some(n) = stack.pop() {
                if n.kind() == "expression_statement" {
                    if let Some(e) = named_children(n).first() {
                        if let Ok((_, segs)) = flatten(&c.file, *e, src) {
                            if segs.first().map(|s| s.name.as_str()) == Some("Map")
                                && segs.first().is_some_and(|s| s.args.is_some())
                            {
                                if let Ok((prop, ms)) =
                                    apply_map_chain(&c.file, *e, &segs, src, false)
                                {
                                    if let Some(col) = columns.iter_mut().find(|x| x.name == prop) {
                                        if ms.ignored {
                                            col.headers.clear();
                                        }
                                        if let Some(h) = ms.headers {
                                            col.headers = h;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                stack.extend(named_children(n));
            }
            LoaderIr::HandParsed
        };

        out.push(TypeIr {
            id,
            class: c.name.clone(),
            family: c.family,
            guid,
            author,
            description,
            headers,
            columns,
            loader,
            source_ref: format!("{}:{}", c.file, line(c.node)),
            to_string,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}
