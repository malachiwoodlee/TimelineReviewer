//! M4 acceptance 4: every `[DX-FIND]` example from the Find Panel Syntax page gives the
//! documented result on a fixture table. The page doesn't list its sample table, so the
//! fixture is built from the values the page names (Madrid, Marseille, Kostroma, Omaha,
//! Manager, Germany, UK, Cowes, Mexico, London, Seattle, Portland, USA, ...).

use std::collections::BTreeSet;
use timeline_reviewer_core::{ColumnType, FindCondition, FindMode, FindParser, FindQuery};
use timeline_reviewer_query::matcher::SpecBuilder;
use timeline_reviewer_query::{ColumnDef, MatchExpr, Schema};

const COLS: [&str; 5] = ["Company", "Contact", "Contact Title", "City", "Country"];

/// (id, company, contact, title, city, country)
const ROWS: &[[&str; 6]] = &[
    [
        "1",
        "Bottom-Dollar Markets",
        "Elizabeth Lincoln",
        "Accounting Manager",
        "Tsawassen",
        "Canada",
    ],
    [
        "2",
        "Eastern Connection",
        "Ann Devon",
        "Sales Agent",
        "London",
        "UK",
    ],
    [
        "3",
        "B's Beverages",
        "Victoria Ashworth",
        "Sales Representative",
        "London",
        "UK",
    ],
    [
        "4",
        "Island Trading",
        "Helen Bennett",
        "Marketing Manager",
        "Cowes",
        "UK",
    ],
    [
        "5",
        "Split Rail Beer & Ale",
        "Art Braunschweiger",
        "Sales Manager",
        "Lander",
        "USA",
    ],
    [
        "6",
        "Great Lakes Food Market",
        "Howard Snyder",
        "Marketing Manager",
        "Eugene",
        "USA",
    ],
    [
        "7",
        "Save-a-lot Markets",
        "Jose Pavarotti",
        "Sales Representative",
        "Boise",
        "USA",
    ],
    [
        "8",
        "Pacific Cafe",
        "Dan Schmitt",
        "Sales Associate",
        "Seattle",
        "USA",
    ],
    [
        "9",
        "Portland Wines",
        "Carine Schmitt",
        "Marketing Manager",
        "Portland",
        "USA",
    ],
    ["10", "Omaha Foods", "Lee Park", "Owner", "Omaha", "USA"],
    [
        "11",
        "Kostroma Trade",
        "Ivan Petrov",
        "Sales Manager",
        "Kostroma",
        "Russia",
    ],
    [
        "12",
        "Madrid Imports",
        "Rosa Garcia",
        "Sales Agent",
        "Madrid",
        "Spain",
    ],
    [
        "13",
        "Marseille Wines",
        "Paul Henriot",
        "Marketing Assistant",
        "Marseille",
        "France",
    ],
    [
        "14",
        "Berlin Haus",
        "Hanna Moos",
        "Sales Representative",
        "Berlin",
        "Germany",
    ],
    [
        "15",
        "Taco Palace",
        "Sergio Gutierrez",
        "Owner",
        "Mexico City",
        "Mexico",
    ],
    [
        "16",
        "Sweden Fish",
        "Anna Lindqvist",
        "Sales Agent",
        "Stockholm",
        "Sweden",
    ],
];

fn schema() -> Schema {
    Schema::new(
        COLS.iter()
            .map(|c| ColumnDef::new(c, ColumnType::Text))
            .collect(),
    )
}

fn q(text: &str, parser: FindParser, condition: FindCondition) -> FindQuery {
    FindQuery {
        text: text.into(),
        mode: FindMode::Filter,
        condition,
        parser,
    }
}

fn run_q(query: &FindQuery) -> BTreeSet<u32> {
    let schema = schema();
    let mut b = SpecBuilder::new(&schema, "yyyy-MM-dd HH:mm:ss.fffffff");
    let expr = timeline_reviewer_query::find::find_expr(query, &schema, &mut b)
        .expect("query has keywords");
    let spec = b.finish(expr);
    ROWS.iter()
        .filter(|r| {
            spec.matches_row(&|c| {
                let idx = schema.find(&spec.columns[c].name).unwrap();
                Some(r[idx + 1].to_string())
            })
        })
        .map(|r| r[0].parse().unwrap())
        .collect()
}

fn run(text: &str, parser: FindParser) -> BTreeSet<u32> {
    run_q(&q(text, parser, FindCondition::Contains))
}

fn ids(v: &[u32]) -> BTreeSet<u32> {
    v.iter().copied().collect()
}

#[test]
fn keyword_forms() {
    // `USA`: records containing USA in any column.
    assert_eq!(run("USA", FindParser::Mixed), ids(&[5, 6, 7, 8, 9, 10]));
    // `"Bottom-Dollar Markets"`: the exact phrase in any column.
    assert_eq!(
        run("\"Bottom-Dollar Markets\"", FindParser::Mixed),
        ids(&[1])
    );
    // `City:Madrid`: Madrid in the City column only (Madrid Imports has it in Company too).
    assert_eq!(run("City:Madrid", FindParser::Mixed), ids(&[12]));
    assert_eq!(run("Company:Madrid", FindParser::Mixed), ids(&[12]));
    assert_eq!(run("Country:Madrid", FindParser::Mixed), ids(&[]));
    // `Country:USA Manager`: USA in Country, Manager anywhere.
    assert_eq!(
        run("Country:USA Manager", FindParser::Mixed),
        ids(&[5, 6, 9])
    );
    // `"Sales Representative" -City:London`: the phrase, excluding London in City.
    assert_eq!(
        run("\"Sales Representative\" -City:London", FindParser::Mixed),
        ids(&[7, 14])
    );
    // `Ci:Madrid`: first column whose name starts with "Ci" (City).
    assert_eq!(run("Ci:Madrid", FindParser::Mixed), ids(&[12]));
    // `"Contact Title":Manager` and `[Contact Title]:Manager` (brackets only in And/Or).
    let manager = ids(&[1, 4, 5, 6, 9, 11]);
    assert_eq!(run("\"Contact Title\":Manager", FindParser::Mixed), manager);
    assert_eq!(run("[Contact Title]:Manager", FindParser::And), manager);
    assert_eq!(run("[Contact Title]:Manager", FindParser::Or), manager);
    // In Mixed mode brackets are not a column marker, so the text is a plain keyword that
    // matches nothing here.
    assert_eq!(run("[Contact Title]:Manager", FindParser::Mixed), ids(&[]));
}

#[test]
fn conditions() {
    // The Condition setting applies in Or/And/Exact; Mixed ignores it (S-02).
    let cond = |t: &str, c| run_q(&q(t, FindParser::Or, c));
    // Contains: `ma` matches Manager and Germany.
    let contains = cond("ma", FindCondition::Contains);
    assert!(contains.contains(&5) && contains.contains(&14) && contains.contains(&12));
    // StartsWith: `ma` matches "Marketing Manager" and Madrid, not Germany or "Sales Manager".
    let starts = cond("ma", FindCondition::StartsWith);
    assert!(starts.contains(&4) && starts.contains(&12) && starts.contains(&13));
    assert!(!starts.contains(&14) && !starts.contains(&5));
    // Like: `ma%` matches Madrid and Marseille; `%ma` Kostroma; `%ma%` Omaha.
    let like = cond("ma%", FindCondition::Like);
    assert!(like.contains(&12) && like.contains(&13) && !like.contains(&11));
    let like_end = cond("%ma", FindCondition::Like);
    assert!(like_end.contains(&11) && !like_end.contains(&12));
    let like_mid = cond("%ma%", FindCondition::Like);
    assert!(like_mid.contains(&10));
    // Equals: `UK` matches only UK.
    assert_eq!(cond("UK", FindCondition::Equals), ids(&[2, 3, 4]));
}

#[test]
fn operator_modifiers() {
    // `*ma co`: Contains ma, or co.
    let r = run("*ma co", FindParser::Mixed);
    assert!(r.contains(&14) && r.contains(&4)); // Germany, Cowes
    // `^ma co`: StartsWith ma (Manager), or Contains co (Mexico).
    let r = run("^ma co", FindParser::Mixed);
    assert!(r.contains(&4) && r.contains(&15));
    assert!(
        !r.contains(&5),
        "Sales Manager neither starts with ma nor contains co"
    );
    // `~%ma co`: Like %ma (Kostroma) or Contains co (Cowes).
    let r = run("~%ma co", FindParser::Mixed);
    assert!(r.contains(&11) && r.contains(&4));
    // `=UK co`: Equals UK or Contains co (Cowes).
    let r = run("=UK co", FindParser::Mixed);
    assert!(r.contains(&2) && r.contains(&4));
    let uk_only = run("=UK", FindParser::Mixed);
    assert_eq!(uk_only, ids(&[2, 3, 4]));
}

#[test]
fn parser_modes() {
    // And: all keywords required.
    assert_eq!(run("Sales Marketing London", FindParser::And), ids(&[]));
    assert_eq!(
        run("Sales Representative London", FindParser::And),
        ids(&[3])
    );
    // Or: any keyword.
    let or = run("Agent Manager London", FindParser::Or);
    assert!(or.contains(&2) && or.contains(&5) && or.contains(&3));
    // Mixed: any keyword matches...
    assert_eq!(
        run("USA Seattle Portland", FindParser::Mixed),
        ids(&[5, 6, 7, 8, 9, 10])
    );
    // ...but a keyword with a field name is mandatory: USA in Country and Seattle or Portland.
    assert_eq!(
        run("Country:USA Seattle Portland", FindParser::Mixed),
        ids(&[8, 9])
    );
    // Exact: the whole query must match as one string.
    assert_eq!(run("Eastern Connection", FindParser::Exact), ids(&[2]));
    assert_eq!(run("Connection Eastern", FindParser::Exact), ids(&[]));
}

#[test]
fn keyword_prefixes() {
    // `?Agent ?Manager London` (And): London required; Agent and Manager optional.
    assert_eq!(run("?Agent ?Manager London", FindParser::And), ids(&[2, 3]));
    // `Agent Manager +London` (Or): London required.
    assert_eq!(run("Agent Manager +London", FindParser::Or), ids(&[2, 3]));
    // `"Marketing Manager" +"Carine Schmitt"` makes Carine Schmitt required.
    assert_eq!(
        run("\"Marketing Manager\" +\"Carine Schmitt\"", FindParser::Or),
        ids(&[9])
    );
    // `Manager -Schmitt`: Manager but not Schmitt.
    let r = run("Manager -Schmitt", FindParser::Mixed);
    assert!(r.contains(&5) && !r.contains(&9));
    assert_eq!(r, ids(&[1, 4, 5, 6, 11]));
    // `+*Lo`: required Contains.
    let r = run("+*Lo", FindParser::Or);
    assert!(r.contains(&2) && r.contains(&3) && !r.contains(&12)); // London, not Madrid
}

#[test]
fn quoted_names_and_literals() {
    assert_eq!(
        run("\"Contact Title\":\"Marketing Manager\"", FindParser::Mixed),
        ids(&[4, 6, 9])
    );
    // An unknown column prefix makes the whole token a plain keyword (so timestamps with
    // colons still search).
    let schema = Schema::new(vec![ColumnDef::new("Time", ColumnType::Text)]);
    let mut b = SpecBuilder::new(&schema, "");
    let e = timeline_reviewer_query::find::find_expr(
        &q("12:30:00", FindParser::Mixed, FindCondition::Contains),
        &schema,
        &mut b,
    )
    .unwrap();
    let spec = b.finish(e);
    assert_eq!(spec.terms[0].folded, "12:30:00");
    assert!(matches!(spec.expr, MatchExpr::Term(0)));
}

#[test]
fn case_folding_is_ordinal_per_character() {
    // The one Rust fold: É matches é, ß does not match ss.
    let schema = Schema::new(vec![ColumnDef::new("T", ColumnType::Text)]);
    let run_text = |query: &str, cell: &str| {
        let mut b = SpecBuilder::new(&schema, "");
        let e = timeline_reviewer_query::find::find_expr(
            &q(query, FindParser::Mixed, FindCondition::Contains),
            &schema,
            &mut b,
        )
        .unwrap();
        let spec = b.finish(e);
        spec.matches_row(&|_| Some(cell.to_string()))
    };
    assert!(run_text("ÉMILE", "émile"));
    assert!(run_text("ПРИВЕТ", "привет мир"));
    assert!(!run_text("ss", "straße"));
    assert!(!run_text("e\u{301}", "é"));
}

#[test]
fn mixed_mode_ignores_the_condition() {
    // Condition = Equals would match nothing for `ma`; Mixed keeps Contains.
    assert!(!run_q(&q("ma", FindParser::Mixed, FindCondition::Equals)).is_empty());
    assert!(run_q(&q("ma", FindParser::Or, FindCondition::Equals)).is_empty());
}
