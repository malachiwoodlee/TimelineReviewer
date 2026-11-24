//! M4 acceptance 1 to 3: the 81 criteria strings in the bundled layouts (rev 2.3: the
//! PsortTimeline active filter and the AnalyzeMft find text ship and apply on open), every
//! supported `[DX-CRIT]` example, round trips, and `Unsupported` nodes.

use std::path::PathBuf;
use timeline_reviewer_core::{CompareOp, FilterNode, Value};
use timeline_reviewer_query::parse::{MAX_DEPTH, ast_depth};
use timeline_reviewer_query::{parse, print};

fn layouts_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../third_party/TLEFilePlugins/Layouts/Default")
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// (file, property name, text) for every non-empty property with this name.
fn props(names: &[&str]) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut files: Vec<_> = std::fs::read_dir(layouts_dir())
        .expect("bundled layouts directory")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "layout"))
        .collect();
    files.sort();
    assert_eq!(files.len(), 190, "bundled layouts");
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        let text = text.trim_start_matches('\u{feff}');
        for name in names {
            let open = format!("<property name=\"{name}\"");
            let mut rest = text;
            while let Some(i) = rest.find(&open) {
                rest = &rest[i + open.len()..];
                let Some(gt) = rest.find('>') else { break };
                if rest[..gt].ends_with('/') {
                    continue;
                }
                let body = &rest[gt + 1..];
                let end = body.find("</property>").unwrap();
                let value = unescape(&body[..end]);
                if !value.is_empty() {
                    out.push((
                        f.file_name().unwrap().to_string_lossy().into(),
                        name.to_string(),
                        value,
                    ));
                }
            }
        }
    }
    out
}

fn has_unsupported(n: &FilterNode) -> bool {
    match n {
        FilterNode::Unsupported { .. } => true,
        FilterNode::And { children } | FilterNode::Or { children } => {
            children.iter().any(has_unsupported)
        }
        FilterNode::Not { child } => has_unsupported(child),
        FilterNode::Compare { left, right, .. } | FilterNode::Arithmetic { left, right, .. } => {
            has_unsupported(left) || has_unsupported(right)
        }
        FilterNode::Function { args, .. } => args.iter().any(has_unsupported),
        FilterNode::In { operand, values } => {
            has_unsupported(operand) || values.iter().any(has_unsupported)
        }
        FilterNode::IsNull { operand } => has_unsupported(operand),
        FilterNode::Like { operand, pattern } => {
            has_unsupported(operand) || has_unsupported(pattern)
        }
        FilterNode::Between { operand, low, high } => {
            has_unsupported(operand) || has_unsupported(low) || has_unsupported(high)
        }
        _ => false,
    }
}

#[test]
fn all_81_bundled_criteria_parse_and_round_trip() {
    let all = props(&["Expression", "FilterString", "ActiveFilterString"]);
    let count = |n: &str| all.iter().filter(|(_, p, _)| p == n).count();
    assert_eq!(count("ActiveFilterString"), 1);
    assert_eq!(count("Expression"), 50);
    assert_eq!(count("FilterString"), 30);
    assert_eq!(all.len(), 81);
    let mut parsed = 0;
    for (file, prop, text) in &all {
        let ast = parse(text).unwrap_or_else(|e| panic!("{file} {prop} `{text}`: {e}"));
        assert!(!has_unsupported(&ast), "{file}: `{text}`");
        let printed = print(&ast);
        assert_eq!(
            parse(&printed).unwrap(),
            ast,
            "{file}: `{text}` -> `{printed}`"
        );
        parsed += 1;
    }
    assert_eq!(parsed, 81, "corpus parse rate 81/81");
}

#[test]
fn rev_2_3_shipped_filter_and_find_text() {
    // PsortTimeline: the one active filter.
    let active = props(&["ActiveFilterString"]);
    assert_eq!(active.len(), 1);
    assert!(active[0].0.contains("PsortTimeline"), "{active:?}");
    let ast = parse(&active[0].2).unwrap();
    assert_eq!(
        ast,
        FilterNode::Compare {
            cmp: CompareOp::Eq,
            left: Box::new(FilterNode::Column {
                name: "Color".into()
            }),
            right: Box::new(FilterNode::Literal {
                value: Value::Text("WebHistory".into())
            }),
        }
    );
    assert_eq!(print(&ast), "[Color] = 'WebHistory'");
    // AnalyzeMft: the find text `a.exe` applies as a Mixed-mode Contains keyword.
    let find = props(&["FindFilterText"]);
    assert_eq!(find.len(), 1);
    assert!(find[0].0.contains("AnalyzeMft"), "{find:?}");
    assert_eq!(find[0].2, "a.exe");
}

/// Examples from the DevExpress Criteria Language Syntax page (`[DX-CRIT]`) that use a
/// construct in the v1 grammar.
const DX_CRIT: &[&str] = &[
    "[Country] == 'France'",
    "[Name] == 'O''Neil'",
    "[Code] == 'a'c",
    "[OrderDate] >= #2018-03-22 13:18:51.94944#",
    "[OrderDate] >= #!2018-03-22!#",
    "[OrderTime] >= #!18:22:00!#",
    "[InStock] == True",
    "[InStock] == False",
    "[Status] == 1",
    "Status = 1",
    "[OrderID] == {513724e5-17b7-4ec6-abc4-0eae12c72c1f}",
    "[Price] == 25.0m",
    "Iif([Price] > 25.0m, [Price], null)",
    "[OrderDate] >= #1/1/2009#",
    "[Region] is null",
    "IsNull([Region])",
    "[Region] is not null",
    "[UnitPrice] + 4",
    "[Price1] - [Price2]",
    "[Quantity] * [UnitPrice] * (1 - [BonusAmount])",
    "[Quantity] / 2",
    "[Quantity] % 3",
    "[Quantity] == 10",
    "[Country] != 'France'",
    "[Country] <> 'France'",
    "[UnitPrice] < 20",
    "[UnitPrice] <= 20",
    "[UnitPrice] >= 30",
    "[UnitPrice] > 30",
    "[Country] In ('USA', 'UK', 'Italy')",
    "[Quantity] Between (10, 20)",
    "[InStock] And ([ExtendedPrice]> 100)",
    "[InStock] && ([ExtendedPrice]> 100)",
    "[Country]=='USA' Or [Country]=='UK'",
    "[Country]=='USA' || [Country]=='UK'",
    "Not [InStock]",
    "![InStock]",
    "+[Value] = 10",
    "-[Value] = 20",
    "[Name] like 'Jo%'",
    "[Name] not like 'Jo%'",
    "AddDays([OrderDate], 30)",
    "DateDiffDay([StartTime], Now()) > 3",
    "InDateRange([OrderDate], #2022-01-01#, #2022-12-31#)",
    "Iif(Name = 'Bob', 1, 0)",
    "IsNull([ShipDate], [RequiredDate])",
    "StartsWith([Color], 'LogFile')",
    "[ArtifactName] = 'Jumplists' And [TimestampInfo] = 'Source Created'",
    "[ArtifactName] In ('Event Logs', 'WindowsTimelineActivity')",
    "Contains([LongDescription], '107')",
];

#[test]
fn dx_crit_examples_parse_and_round_trip() {
    for src in DX_CRIT {
        let ast = parse(src).unwrap_or_else(|e| panic!("`{src}`: {e}"));
        assert!(!has_unsupported(&ast), "`{src}` should be fully supported");
        let printed = print(&ast);
        assert_eq!(parse(&printed).unwrap(), ast, "`{src}` -> `{printed}`");
    }
}

#[test]
fn dx_crit_parses_expected_shapes() {
    assert_eq!(
        parse("[Code] == 'a'c").unwrap(),
        parse("[Code] = 'a'").unwrap(),
        "char literal suffix is ignored"
    );
    assert_eq!(parse("![A]").unwrap(), parse("Not [A]").unwrap());
    assert_eq!(
        parse("[A] && [B] || [C]").unwrap(),
        parse("([A] And [B]) Or [C]").unwrap()
    );
    assert_eq!(parse("[A] <> 1").unwrap(), parse("[A] != 1").unwrap());
    assert_eq!(
        parse("[A] Not In (1, 2)").unwrap(),
        parse("Not ([A] In (1, 2))").unwrap()
    );
    // Numeric suffixes are ignored: 25.0m is the double 25.0.
    assert_eq!(
        parse("[P] == 25.0m").unwrap(),
        parse("[P] == 25.0").unwrap()
    );
}

#[test]
fn unsupported_functions_are_nodes_not_errors() {
    for src in [
        "[Products].Avg([UnitPrice])",
        "[Products].Count()",
        "[Products].Sum([UnitsInStock])",
        "[Categories][[CategoryID] == 7].Exists()",
        "[Collection].Single([Property1])",
        "InRange([ProductPrice], 10.00, 50.00)",
        "IsOutlookIntervalToday([Date])",
        "LocalDateTimeThisWeek()",
        "MyCustomFunction([A], 'x')",
    ] {
        let ast = parse(src).unwrap_or_else(|e| panic!("`{src}`: {e}"));
        match &ast {
            FilterNode::Unsupported { text } => assert_eq!(text, src),
            other => panic!("`{src}` parsed to {other:?}"),
        }
        assert_eq!(print(&ast), src);
    }
    // Inside a larger expression, and `is not null` after an aggregate.
    let ast = parse("[Accounts].Single() is not null And [A] = 1").unwrap();
    assert!(has_unsupported(&ast));
    assert_eq!(parse(&print(&ast)).unwrap(), ast);
    // Arguments of an unsupported call may hold anything, including nested calls.
    let ast = parse("Foo(Bar([A]), (1 + 2))").unwrap();
    assert!(matches!(ast, FilterNode::Unsupported { .. }));
}

#[test]
fn malformed_input_is_an_error() {
    for src in [
        "",
        "[A] =",
        "[A",
        "'abc",
        "[A] In (1, 2",
        "[A] Is 5",
        "(1",
        "[A] & 1",
        "#nope#",
        "[A] = = 1",
    ] {
        assert!(parse(src).is_err(), "`{src}` should not parse");
    }
}

/// B2: the depth limit leaves room. The deepest of the 81 bundled criteria trees is
/// `CORPUS_MAX_DEPTH` levels; the parser's limit is `MAX_DEPTH`.
const CORPUS_MAX_DEPTH: usize = 3;

#[test]
fn corpus_depth_is_far_below_the_parser_limit() {
    let all = props(&["Expression", "FilterString", "ActiveFilterString"]);
    let (deepest, text) = all
        .iter()
        .map(|(_, _, t)| (ast_depth(&parse(t).unwrap()), t))
        .max_by_key(|(d, _)| *d)
        .unwrap();
    println!("corpus max depth {deepest}: {text}");
    assert_eq!(deepest, CORPUS_MAX_DEPTH, "{text}");
    assert!(
        deepest * 4 <= MAX_DEPTH,
        "the limit must leave generous room"
    );
}
