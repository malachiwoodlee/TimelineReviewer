// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! `cargo xtask gen-filetypes` (SPEC §3.5.4): reads the pinned TLEFilePlugins snapshot and
//! writes the file-type table, its JSON twin, and the bundled layouts. Output is deterministic:
//! stable order, sorted keys, no clock, no absolute paths.

mod csharp;
mod layouts;
mod registry;
#[cfg(test)]
mod tests;

use csharp::{ColIr, LoaderIr, TypeIr};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

pub const TABLE_RS: &str = "crates/filetypes/src/generated.rs";
pub const TABLE_JSON: &str = "crates/filetypes/generated/filetypes.json";
/// M5 owns the bundled layouts and the license text here; the generator only checks them.
pub const LAYOUT_DIR: &str = "crates/filetypes/assets/layouts/Default";
pub const LICENSE_FILE: &str = "crates/filetypes/assets/layouts/LICENSE-TLEFilePlugins.txt";
pub const ACK_FILE: &str = "crates/filetypes/assets/ACKNOWLEDGEMENTS.txt";
const UPSTREAM: &str = "third_party/TLEFilePlugins";

/// Everything one run produces: (path relative to the workspace root, bytes).
pub type Outputs = BTreeMap<String, Vec<u8>>;

/// Fields beyond those the CLI prints are read by the unit tests and the gates.
#[derive(Debug)]
#[allow(dead_code)]
pub struct Report {
    pub types: usize,
    pub shared: usize,
    pub hand_parsed: usize,
    pub generic: usize,
    pub header_lines: usize,
    pub current_headers_matched: usize,
    pub current_headers_total: usize,
    pub layouts: usize,
    pub columns: usize,
}

fn rust_str(s: &str) -> String {
    format!("{s:?}")
}

fn variant<'a>(table: &'a [(&str, &str)], id: &str) -> Option<&'a str> {
    table.iter().find(|(k, _)| *k == id).map(|(_, v)| *v)
}

fn lower(s: &str) -> String {
    s.to_lowercase()
}

/// Runs the generator in memory against the pinned snapshot under `root`.
pub fn generate(root: &Path) -> Result<(Outputs, Report), String> {
    generate_from(root, &root.join(UPSTREAM))
}

/// Runs the generator in memory, reading the TLEFilePlugins snapshot from `up`.
pub fn generate_from(root: &Path, up: &Path) -> Result<(Outputs, Report), String> {
    let commit_full =
        std::fs::read_to_string(up.join("COMMIT")).map_err(|e| format!("COMMIT: {e}"))?;
    let commit_full = commit_full.trim().to_string();
    if !commit_full.starts_with("7199c81") {
        return Err(format!(
            "COMMIT is {commit_full}, expected the pinned 7199c81"
        ));
    }

    let parsed = csharp::parse_sources(up)?;
    let mut types = csharp::extract(&parsed)?;
    apply_registry(&mut types)?;

    // Header lines per type, deduplicated ignoring case (the C# HashSet is case-insensitive).
    let mut header_lines = 0;
    for t in &mut types {
        let mut seen = BTreeSet::new();
        t.headers.retain(|h| seen.insert(lower(h)));
        header_lines += t.headers.len();
    }

    // Gates (mirroring the upstream tests, SPEC §3.5.4).
    let shared = types
        .iter()
        .filter(|t| matches!(t.loader, LoaderIr::Shared { .. }))
        .count();
    let hand = types
        .iter()
        .filter(|t| t.loader == LoaderIr::HandParsed)
        .count();
    let generic = types
        .iter()
        .filter(|t| t.loader == LoaderIr::Generic)
        .count();
    let mut failures: Vec<String> = Vec::new();
    let mut check = |ok: bool, msg: String| {
        if !ok {
            failures.push(msg);
        }
    };
    check(
        types.len() == registry::EXPECTED_TYPES,
        format!(
            "{} types, expected {}",
            types.len(),
            registry::EXPECTED_TYPES
        ),
    );
    check(
        header_lines == registry::EXPECTED_HEADER_LINES,
        format!(
            "{header_lines} header lines, expected {}",
            registry::EXPECTED_HEADER_LINES
        ),
    );
    check(
        shared == registry::EXPECTED_SHARED,
        format!(
            "{shared} shared-loader types, expected {}",
            registry::EXPECTED_SHARED
        ),
    );
    check(
        hand == registry::EXPECTED_HAND_PARSED,
        format!(
            "{hand} hand-parsed types, expected {}",
            registry::EXPECTED_HAND_PARSED
        ),
    );
    check(generic == 1, format!("{generic} generic types, expected 1"));

    let mut guids: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for t in &types {
        guids
            .entry(t.guid.as_str())
            .or_default()
            .push(t.id.as_str());
    }
    for (g, ids) in &guids {
        check(
            ids.len() == 1,
            format!("GUID {g} is shared by {}", ids.join(", ")),
        );
    }

    let mut claimed: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for t in &types {
        for h in &t.headers {
            check(
                h.is_ascii(),
                format!(
                    "{}: header line has non-ASCII text, so Unicode lowercasing may differ from OrdinalIgnoreCase",
                    t.id
                ),
            );
            claimed.entry(lower(h)).or_default().push(t.id.as_str());
        }
    }
    for (h, ids) in &claimed {
        check(
            ids.len() == 1,
            format!("header line {h:?} is claimed by {}", ids.join(", ")),
        );
    }

    // The current-tools fixture: every line matches exactly one type.
    let tsv = std::fs::read_to_string(up.join("TLEFile.Test/TestFiles/CurrentHeaders.tsv"))
        .map_err(|e| format!("CurrentHeaders.tsv: {e}"))?;
    let mut cur_total = 0;
    let mut cur_ok = 0;
    for l in tsv.lines() {
        if l.starts_with('#') || l.is_empty() {
            continue;
        }
        cur_total += 1;
        let header = l.splitn(3, '\t').nth(2).unwrap_or("");
        let hits = claimed.get(&lower(header)).map_or(0, |v| v.len());
        if hits == 1 {
            cur_ok += 1;
        } else {
            failures.push(format!(
                "current header matched {hits} types: {}",
                l.replace('\t', " | ")
            ));
        }
    }
    if cur_total != registry::EXPECTED_CURRENT_HEADERS {
        failures.push(format!(
            "{cur_total} current headers, expected {}",
            registry::EXPECTED_CURRENT_HEADERS
        ));
    }

    // Layouts: bundle with the Q5 strips; every layout belongs to a type, starts with Line then
    // Tag, and names only columns the type has.
    let mut outputs = Outputs::new();
    let ids: BTreeMap<&str, &TypeIr> = types.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut layout_names = BTreeSet::new();
    let ldir = up.join("Layouts/Default");
    let mut entries: Vec<_> = std::fs::read_dir(&ldir)
        .map_err(|e| format!("{}: {e}", ldir.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".layout"))
        .collect();
    entries.sort();
    for name in &entries {
        let text = std::fs::read_to_string(ldir.join(name)).map_err(|e| format!("{name}: {e}"))?;
        let id = name.trim_end_matches(".layout");
        let Some(t) = ids.get(id) else {
            failures.push(format!("layout {name} has no type"));
            continue;
        };
        let cols = layouts::parse_columns(&text);
        check_layout(t, name, &cols, &mut failures);
        // Q5: the bundled copy must be byte-identical to the original (the generator never writes it).
        let raw = std::fs::read(ldir.join(name)).map_err(|e| format!("{name}: {e}"))?;
        match std::fs::read(root.join(LAYOUT_DIR).join(name)) {
            Ok(b) if b == raw => {}
            Ok(_) => failures.push(format!(
                "{LAYOUT_DIR}/{name} differs from the original layout"
            )),
            Err(e) => failures.push(format!("{LAYOUT_DIR}/{name}: {e}")),
        }
        layout_names.insert(name.clone());
    }
    if layout_names.len() != registry::EXPECTED_LAYOUTS {
        failures.push(format!(
            "{} layouts, expected {}",
            layout_names.len(),
            registry::EXPECTED_LAYOUTS
        ));
    }

    if !failures.is_empty() {
        return Err(format!("gates failed:\n  {}", failures.join("\n  ")));
    }

    let license = std::fs::read(up.join("LICENSE")).map_err(|e| format!("LICENSE: {e}"))?;
    if std::fs::read(root.join(LICENSE_FILE)).map_err(|e| format!("{LICENSE_FILE}: {e}"))?
        != license
    {
        return Err(format!("{LICENSE_FILE} differs from the upstream LICENSE"));
    }
    outputs.insert(
        ACK_FILE.to_string(),
        layouts::acknowledgements(&commit_full).into_bytes(),
    );
    outputs.insert(
        TABLE_RS.to_string(),
        emit_rust(&types, &commit_full, &layout_names).into_bytes(),
    );
    outputs.insert(
        TABLE_JSON.to_string(),
        emit_json(&types, &commit_full, &layout_names)?.into_bytes(),
    );

    let report = Report {
        types: types.len(),
        shared,
        hand_parsed: hand,
        generic,
        header_lines,
        current_headers_matched: cur_ok,
        current_headers_total: cur_total,
        layouts: layout_names.len(),
        columns: types.iter().map(|t| t.columns.len()).sum(),
    };
    Ok((outputs, report))
}

fn check_layout(
    t: &TypeIr,
    name: &str,
    cols: &[layouts::LayoutColumn],
    failures: &mut Vec<String>,
) {
    let have: BTreeSet<&str> = t.columns.iter().map(|c| c.name.as_str()).collect();
    if cols.is_empty() {
        failures.push(format!("{name}: no Columns block parsed"));
    }
    for c in cols {
        let Some(n) = c.name.strip_prefix("col") else {
            failures.push(format!("{name}: column {:?} lacks the col prefix", c.name));
            continue;
        };
        let known = registry::LAYOUT_COLUMN_EXCEPTIONS.contains(&(t.id.as_str(), n));
        if n != "Line" && n != "Tag" && !have.contains(n) && !known {
            failures.push(format!(
                "{name}: layout column {n} is not a column of {}",
                t.id
            ));
        }
    }
    let first = layouts::first_two_visible(cols);
    if first != ["Line", "Tag"] {
        failures.push(format!(
            "{name}: first two visible columns are {first:?}, expected Line, Tag"
        ));
    }
}

fn apply_registry(types: &mut [TypeIr]) -> Result<(), String> {
    let hand_ids: BTreeSet<&str> = registry::HAND_PARSED.iter().map(|(k, _)| *k).collect();
    for t in types.iter_mut() {
        if (t.loader == LoaderIr::HandParsed) != hand_ids.contains(t.id.as_str()) {
            return Err(format!(
                "{}: hand-parsed status disagrees with the registry (ProcessFile has no CsvLoader.Load call)",
                t.id
            ));
        }
        let is_hand = t.loader == LoaderIr::HandParsed;
        for col in &mut t.columns {
            if let Some(key) = col.computed.clone() {
                let Some((_, v, pol)) = registry::COMPUTED.iter().find(|(k, _, _)| *k == key)
                else {
                    return Err(format!(
                        "{}: getter-only property {key} is not ported (add it to the registry and write the Rust function)",
                        t.id
                    ));
                };
                col.computed = Some((*v).to_string());
                col.time_policy = *pol;
                continue;
            }
            if col.clr.trim_end_matches('?') == "DateTime" {
                col.time_policy = Some(if is_hand {
                    registry::hand_time_policy(&t.id)
                        .ok_or_else(|| format!("{}: no time policy registered", t.id))?
                } else {
                    match col.converter {
                        Some("LenientDateTime") => "LenientCulture",
                        Some("ParseTimeUtc") => "ToUtcFromLocal",
                        _ => "AsWritten",
                    }
                });
            }
        }
    }
    for (k, _, _) in registry::COMPUTED {
        let (class, prop) = k.split_once('.').unwrap_or((k, ""));
        if !types.iter().any(|t| {
            t.class == class
                && t.columns
                    .iter()
                    .any(|c| c.name == prop && c.computed.is_some())
        }) {
            return Err(format!(
                "registry names {k}, which the sources no longer have"
            ));
        }
    }
    Ok(())
}

fn family_variant(f: &str) -> &str {
    f
}

fn opt_variant(prefix: &str, v: Option<&str>) -> String {
    match v {
        Some(v) => format!("Some({prefix}::{v})"),
        None => "None".to_string(),
    }
}

fn emit_rust(types: &[TypeIr], commit: &str, layouts: &BTreeSet<String>) -> String {
    let mut s = String::new();
    s.push_str("// @generated by `cargo xtask gen-filetypes`. Do not edit by hand.\n");
    s.push_str("// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.\n");
    let _ = writeln!(s, "// Source commit: {commit}");
    s.push_str("//\n// The table holds every fact a table can hold (SPEC §3.5.2, §3.5.3): IDs, GUIDs, header lines\n");
    s.push_str("// byte for byte, columns in declaration order, header renames, converters, computed columns.\n\n");
    s.push_str("use crate::model::*;\n\n");
    s.push_str("pub static FILE_TYPES: &[FileTypeDef] = &[\n");
    for t in types {
        s.push_str("    FileTypeDef {\n");
        let _ = writeln!(s, "        id: FileTypeId({}),", rust_str(&t.id));
        let _ = writeln!(s, "        guid: {},", rust_str(&t.guid));
        let _ = writeln!(s, "        author: {},", rust_str(&t.author));
        let _ = writeln!(s, "        description: {},", rust_str(&t.description));
        let _ = writeln!(s, "        family: Family::{},", family_variant(t.family));
        s.push_str("        signatures: &[\n");
        for h in &t.headers {
            let _ = writeln!(
                s,
                "            HeaderSignature::ExactLine({}),",
                rust_str(h)
            );
        }
        if let Some(p) = variant(registry::FIRST_LINE_PREFIXES, &t.id) {
            let _ = writeln!(
                s,
                "            HeaderSignature::FirstLinePrefix({}),",
                rust_str(p)
            );
        }
        s.push_str("        ],\n        columns: &[\n");
        for c in &t.columns {
            emit_column(&mut s, c);
        }
        s.push_str("        ],\n");
        match &t.loader {
            LoaderIr::Shared { delimiter, fixup } => {
                let _ = writeln!(
                    s,
                    "        loader: LoaderKind::Shared(SharedLoaderOptions {{ delimiter: {delimiter}, fixup: {} }}),",
                    opt_variant("FixupId", *fixup)
                );
            }
            LoaderIr::HandParsed => {
                let v = variant(registry::HAND_PARSED, &t.id).expect("registered");
                let _ = writeln!(
                    s,
                    "        loader: LoaderKind::HandParsed(HandParsedId::{v}),"
                );
            }
            LoaderIr::Generic => s.push_str("        loader: LoaderKind::Generic,\n"),
        }
        let _ = writeln!(
            s,
            "        color_rule: {},",
            opt_variant("ColorRuleId", variant(registry::COLOR_RULES, &t.id))
        );
        let layout = format!("{}.layout", t.id);
        if layouts.contains(&layout) {
            let _ = writeln!(s, "        default_layout: Some({}),", rust_str(&layout));
        } else {
            s.push_str("        default_layout: None,\n");
        }
        let _ = writeln!(s, "        source_ref: {},", rust_str(&t.source_ref));
        s.push_str("        to_string: &[\n");
        for (is_col, txt) in &t.to_string {
            if *is_col {
                let idx = t
                    .columns
                    .iter()
                    .position(|c| &c.name == txt)
                    .expect("checked");
                let _ = writeln!(s, "            ToStringPart::Col({idx}),");
            } else {
                let _ = writeln!(s, "            ToStringPart::Lit({}),", rust_str(txt));
            }
        }
        s.push_str("        ],\n    },\n");
    }
    s.push_str("];\n\n");
    s.push_str("/// The bundled default layouts (Q5 strips applied), keyed by file name.\n");
    s.push_str("pub static DEFAULT_LAYOUTS: &[(&str, &[u8])] = &[\n");
    for l in layouts {
        let _ = writeln!(
            s,
            "    ({}, include_bytes!(\"../assets/layouts/Default/{l}\")),",
            rust_str(l)
        );
    }
    s.push_str("];\n");
    s
}

fn emit_column(s: &mut String, c: &ColIr) {
    let hdrs: Vec<String> = c.headers.iter().map(|h| rust_str(h)).collect();
    let _ = writeln!(
        s,
        "            ColumnDef {{ name: {}, ty: ColumnType::{}, clr: {}, clr_nullable: {}, header_names: &[{}], converter: {}, time_policy: {}, computed: {} }},",
        rust_str(&c.name),
        c.ty,
        rust_str(&c.clr),
        c.clr_nullable,
        hdrs.join(", "),
        opt_variant("ConverterId", c.converter),
        opt_variant("TimePolicy", c.time_policy),
        opt_variant("ComputedId", c.computed.as_deref()),
    );
}

fn emit_json(types: &[TypeIr], commit: &str, layouts: &BTreeSet<String>) -> Result<String, String> {
    use serde_json::{Value, json};
    let mut list = Vec::new();
    for t in types {
        let mut sigs: Vec<Value> = t
            .headers
            .iter()
            .map(|h| json!({"kind": "exactLine", "text": h}))
            .collect();
        if let Some(p) = variant(registry::FIRST_LINE_PREFIXES, &t.id) {
            sigs.push(json!({"kind": "firstLinePrefix", "text": p}));
        }
        let cols: Vec<Value> = t
            .columns
            .iter()
            .map(|c| {
                json!({
                    "name": c.name, "clr": c.clr, "type": c.ty, "clrNullable": c.clr_nullable,
                    "headerNames": c.headers, "converter": c.converter, "timePolicy": c.time_policy, "computed": c.computed,
                })
            })
            .collect();
        let loader = match &t.loader {
            LoaderIr::Shared { delimiter, fixup } => {
                json!({"kind": "shared", "delimiter": (*delimiter as char).to_string(), "fixup": fixup})
            }
            LoaderIr::HandParsed => {
                json!({"kind": "handParsed", "id": variant(registry::HAND_PARSED, &t.id)})
            }
            LoaderIr::Generic => json!({"kind": "generic"}),
        };
        let layout = format!("{}.layout", t.id);
        list.push(json!({
            "id": t.id, "guid": t.guid, "author": t.author, "description": t.description, "family": t.family,
            "signatures": sigs, "columns": cols, "loader": loader,
            "colorRule": variant(registry::COLOR_RULES, &t.id),
            "defaultLayout": if layouts.contains(&layout) { Value::String(layout) } else { Value::Null },
            "sourceRef": t.source_ref,
            "toString": t.to_string.iter().map(|(c, x)| if *c { json!({"column": x}) } else { json!({"literal": x}) }).collect::<Vec<_>>(),
        }));
    }
    let doc = json!({
        "generator": "cargo xtask gen-filetypes",
        "license": "Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.",
        "sourceCommit": commit,
        "types": list,
    });
    let mut out = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    out.push('\n');
    Ok(out)
}

/// Writes every output under `root`, or in check mode fails on any difference.
pub fn write_or_check(root: &Path, outputs: &Outputs, check: bool) -> Result<usize, String> {
    let mut diffs = Vec::new();
    let mut written = 0;
    for (rel, bytes) in outputs {
        let path: PathBuf = root.join(rel);
        let same = std::fs::read(&path)
            .map(|cur| &cur == bytes)
            .unwrap_or(false);
        if same {
            continue;
        }
        if check {
            diffs.push(rel.clone());
        } else {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            written += 1;
        }
    }
    if !diffs.is_empty() {
        return Err(format!(
            "gen-filetypes --check: {} file(s) differ from the generator output (run `cargo xtask gen-filetypes`):\n  {}",
            diffs.len(),
            diffs.join("\n  ")
        ));
    }
    Ok(written)
}

/// The `gen-filetypes` entry point.
/// `source` overrides the snapshot directory (used to prove `--check` catches drift).
pub fn run(root: &Path, check: bool, source: Option<&Path>) -> Result<Report, String> {
    let (outputs, report) = match source {
        Some(up) => generate_from(root, up)?,
        None => generate(root)?,
    };
    write_or_check(root, &outputs, check)?;
    Ok(report)
}
