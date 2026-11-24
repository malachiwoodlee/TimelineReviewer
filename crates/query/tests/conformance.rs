//! M4 acceptance 6: 200+ generated expressions return identical row sets from the SQL plan
//! (DuckDB) and from the Rust evaluator. Every expression goes through `plan`, so
//! display-text leaves run end to end: the harness plays the engine and fills the TEMP hit
//! tables from each matcher spec.

mod common;

use common::*;
use timeline_reviewer_core::{FileId, FilterNode, Value, ViewState};
use timeline_reviewer_query::{Clock, Evaluator, PlanContext, Row, parse, plan, print};

const DATE_FORMAT: &str = "yyyy-MM-dd HH:mm:ss.fffffff";

const TEMPLATES: &[&str] = &[
    // Comparison, case folding, null handling.
    "[Name] = 'alpha'",
    "[Name] <> 'alpha'",
    "[Name] != 'ALPHA'",
    "[Name] = 'émile'",
    "[Name] = 'ÉMILE'",
    "[Name] < 'b'",
    "[Name] >= 'beta'",
    "[Name] = ''",
    "[Tool] In ('ez tools', 'AXIOM')",
    "[Tool] Not In ('Axiom')",
    "[Count] In (1, 2, 3)",
    "[Count] In ()",
    "[Count] Between (1, 10)",
    "[Count] Not Between (1, 10)",
    "[Name] Like 'a%'",
    "[Name] Like '%A'",
    "[Name] Not Like '_eta%'",
    "[Name] Like '%'",
    "[Name] Is Null",
    "[Name] Is Not Null",
    "[Name] = null",
    "[Name] <> null",
    "null = null",
    "[Tool] = 'x' Or [Tool] Is Null",
    // Numbers.
    "[Count] > 2",
    "[Count] >= 3 And [Count] < 100",
    "[Count] + 1 = 3",
    "[Count] * 2 > 10",
    "[Count] - 5 < 0",
    "[Count] / 2 = 1",
    "[Count] % 3 = 1",
    "[Count] / 0 = 1",
    "[Count] % 0 = 1",
    "[Score] / 2 > 1",
    "[Score] % 1 = 0.5",
    "[Score] + [Count] > 3",
    "[Big] > 1",
    "[Big] = 18446744073709551615",
    "[Big] + 1 > 5",
    "[Big] - 1 = 0",
    "[Count] < [Big]",
    "[Score] = 100",
    "[Score] >= 2.5",
    "-[Count] = 5",
    "-[Count] * 2 > 0",
    "[Count] * 9223372036854775807 > 0",
    "[Name] + '!' = 'Alpha!'",
    "[Count] = 'x'",
    "[Name] = 1",
    "[Ts] = 5",
    // Booleans.
    "[Flag]",
    "Not [Flag]",
    "[Flag] = True",
    "[Flag] <> False",
    "[Flag] And [Count] > 0",
    "Not ([Flag] Or [Count] > 5)",
    // String functions.
    "Contains([Name], 'LPH')",
    "StartsWith([Name], 'be')",
    "EndsWith([Name], 'A')",
    "Contains([Name], '')",
    "Contains([Name], [Tool])",
    "Len([Name]) = 5",
    "Len([Name]) > 3",
    "Lower([Name]) = 'alpha'",
    "Upper([Name]) = 'ALPHA'",
    "Substring([Name], 1, 3) = 'lph'",
    "Substring([Name], 2) = 'ta'",
    "Substring([Name], 100) = ''",
    "Substring([Name], -2, 3) = 'Alp'",
    "Substring([Name], 1, -4) = ''",
    "Trim([Name]) = 'padded'",
    "Concat([Name], '-', [Tool]) = 'Alpha-Axiom'",
    "Concat([Name], [Count]) Like '%42'",
    "Concat([Flag], 'x') = 'Truex'",
    "Concat([Count], [Big]) Like '1%'",
    "Concat(null, 'a') = 'a'",
    "Replace([Name], 'a', 'o') = 'olpho'",
    "Replace([Name], '', 'o') = [Name]",
    "CharIndex('ph', [Name]) = 2",
    "CharIndex('A', [Name]) >= 0",
    "CharIndex('a', [Name], 1) = 4",
    "CharIndex('a', [Name], 99) = -1",
    "CharIndex('', [Name]) = 0",
    "PadLeft([Name], 8) = '   Alpha'",
    "PadLeft([Name], 8, '*') = '***Alpha'",
    "PadRight([Name], 7, '.') = 'Alpha..'",
    "PadLeft([Name], 3) = [Name]",
    "PadLeft([Name], 8, '**') = 'x'",
    "Insert([Name], 2, 'XX') = 'AlXXpha'",
    "Insert([Name], 99, 'XX') = 'x'",
    "Remove([Name], 2) = 'Al'",
    "Remove([Name], 1, 2) = 'Apha'",
    "Remove([Name], 1, 99) = 'A'",
    "Remove([Name], 1, -1) = 'A'",
    "Reverse([Name]) = 'ahplA'",
    "ToStr([Count]) = '42'",
    "ToStr([Flag]) = 'True'",
    "ToStr([Score]) = '2.5'",
    "ToStr([Ts]) Is Null",
    "IsNullOrEmpty([Name])",
    "Not IsNullOrEmpty([Name])",
    "IsNullOrEmpty([Count])",
    "IsNullOrEmpty(null)",
    "Len([Count]) = 2",
    "Contains([Count], 1)",
    // Logical.
    "Iif([Count] > 2, 'big', 'small') = 'big'",
    "Iif([Flag], 1, 0) = 1",
    "Iif([Count] > 100, 'a', [Count] > 2, 'b', 'c') = 'b'",
    "Iif([Count] > 2, [Score], [Count]) > 1",
    "Iif([Count] > 2, 'a')",
    "IsNull([Name], 'none') = 'none'",
    "IsNull([Count], 0) = 0",
    "IsNull([Count], [Score]) > 1",
    "IsNull([Name])",
    "IsNull([Count], 'x') = 'x'",
    // Dates.
    "[Ts] > #2020-01-01#",
    "[Ts] <= #2000-02-29 12:34:56.7891234#",
    "[Ts] = #2024-06-15 14:30:00#",
    "[Ts] Between (#2000-01-01#, #2021-01-01#)",
    "[Ts] Is Null",
    "GetYear([Ts]) = 2024",
    "GetMonth([Ts]) = 2",
    "GetDay([Ts]) = 29",
    "GetHour([Ts]) = 12",
    "GetMinute([Ts]) = 34",
    "GetSecond([Ts]) = 56",
    "GetMilliSecond([Ts]) = 789",
    "GetDayOfWeek([Ts]) = 6",
    "GetDayOfYear([Ts]) = 60",
    "GetDate([Ts]) = #2000-02-29#",
    "GetTimeOfDay([Ts]) > #!12:00:00!#",
    "GetHour([Ts]) < 0",
    "GetYear([Count]) = 1",
    "[Dur] > #!01:00:00!#",
    "[Dur] = 0",
    "AddDays([Ts], 1) > #2024-06-16#",
    "AddDays([Ts], -366) < #1970-01-01#",
    "AddHours([Ts], 5) = #2020-01-31 15:00:00#",
    "AddMinutes([Ts], 30) = #2020-01-31 10:30:00#",
    "AddSeconds([Ts], 1) > [Ts]",
    "AddMilliSeconds([Ts], 1) > [Ts]",
    "AddTicks([Ts], 1) > [Ts]",
    "AddMonths([Ts], 1) = #2020-02-29 10:00:00#",
    "AddMonths([Ts], -2) = #2019-11-30 10:00:00#",
    "AddYears([Ts], 1) = #2001-02-28 12:34:56.7891234#",
    "AddYears([Ts], 4) > #2004-02-28#",
    "AddMonths([Ts], 12) > #2024-01-01#",
    "AddDays([Ts], 99999999) Is Null",
    "AddDays([Ts], 1.5) Is Null",
    "DateDiffYear([Ts], #2024-01-01#) = 4",
    "DateDiffMonth([Ts], #2024-06-15#) > 12",
    "DateDiffDay([Ts], #2024-06-15#) > 100",
    "DateDiffHour([Ts], #2024-06-15#) = 0",
    "DateDiffMinute(#2024-06-15#, [Ts]) < 0",
    "DateDiffSecond([Ts], Now()) = 0",
    "DateDiffMilliSecond([Ts], #2024-06-15#) > 0",
    "DateDiffTick([Ts], #2024-06-15#) > 0",
    "IsSameDay([Ts], #2024-06-15 01:00:00#)",
    "InDateRange([Ts], #2020-01-01#, #2024-01-01#)",
    "IsThisWeek([Ts])",
    "IsThisMonth([Ts])",
    "IsThisYear([Ts])",
    "IsLastMonth([Ts])",
    "IsLastYear([Ts])",
    "IsJanuary([Ts])",
    "IsFebruary([Ts])",
    "IsMarch([Ts])",
    "IsMay([Ts])",
    "IsJune([Ts])",
    "IsDecember([Ts])",
    "GetYear(Today()) = 2024",
    "[Ts] < Now()",
    "[Ts] >= LocalDateTimeToday()",
    "[Ts] < LocalDateTimeYesterday()",
    "[Ts] < UtcNow()",
    "[Ts] < Today()",
    // Math.
    "Abs([Count]) = 5",
    "Abs([Score]) > 1",
    "Abs([Big]) = 5",
    "Round([Score]) = 2",
    "Round([Score], 1) = 3.1",
    "Round([Count]) = [Count]",
    "Floor([Score]) = 3",
    "Ceiling([Score]) = 4",
    "Floor([Count]) = [Count]",
    "Power([Count], 2) = 4",
    "Power([Score], 0.5) > 1",
    "Power(2, 10) = 1024",
    "Power([Score], 400) > 1",
    "Power([Count], -1) > 0",
    "Power([Score], 2) > 1",
    "Sqr([Score]) > 1",
    "Sqr([Count]) = 7",
    "Sqr([Count]) Is Null",
    "ToInt([Score]) = 2",
    "ToInt([Name]) = 100",
    "ToInt([Flag]) = 1",
    "ToLong([Name]) > 12",
    "ToInt('12.5') = 12",
    "ToInt('+7') = 7",
    "ToDouble([Name]) = 12.5",
    "ToDouble([Count]) > 2.5",
    "ToDecimal([Score]) > 2",
    "ToInt([Ts]) > 0",
    "ToInt([Big]) = 5",
    "ToInt([Big]) Is Null",
    "ToDouble('1.5') = 1.5",
    // Display text on typed columns (matcher spec, never SQL contains).
    "Contains([Count], '4')",
    "StartsWith([Ts], '2024')",
    "EndsWith([Flag], 'e')",
    "[Count] = '42'",
    "[Count] <> '42'",
    "[Count] <> 5",
    "[Count] <> '5'",
    "[Count] != '42'",
    "Not ([Count] = '42')",
    "Not ([Count] <> '42')",
    "[Ts] <> '2024-06-15 14:30:00'",
    "[Flag] <> 'True'",
    "[Name] <> 'zzz'",
    "[Name] Like 'ß%' Or [Name] Like '_milE'",
    "Contains([Name], 'ſ') Or Contains([Name], 'ß')",
    "[Name] < 'Émile'",
    "[Name] >= 'STRASSE'",
    "[Ts] Like '2024-06%'",
    "Contains([Ts], '-06-')",
    "Contains([Dur], ':')",
    "Contains([Score], '.5')",
    "StartsWith([Big], '1')",
    "Contains([Flag], 'als')",
    "Contains([Count], '4') Or [Name] = 'alpha'",
    "Not Contains([Count], '4')",
    "Contains([Count], '4') And Contains([Ts], '2024')",
    "Iif(Contains([Count], '4'), 1, 0) = 1",
    // Virtual columns and unsupported constructs.
    "[Line] > 60",
    "[Line] % 7 = 0",
    "Not [Tag]",
    "[Tag] Or [Count] = 1",
    "[Nope] = 1",
    "[Nope] Is Null",
    "Foo([Name]) = 1",
    "Not Foo([Name]) = 1",
    "[Products].Count() > 1",
];

/// Atoms for the random compositions.
const ATOMS: &[&str] = &[
    "[Name] = 'alpha'",
    "[Count] > 2",
    "[Count] < 10",
    "[Flag]",
    "[Tool] In ('Axiom', 'Chainsaw')",
    "StartsWith([Name], 'be')",
    "Contains([Name], 'a')",
    "[Score] >= 1.5",
    "[Ts] > #2020-01-01#",
    "GetYear([Ts]) = 2024",
    "[Big] > 1",
    "IsNullOrEmpty([Name])",
    "[Name] Like '%a%'",
    "Contains([Count], '4')",
    "StartsWith([Ts], '2024')",
    "[Dur] > 0",
    "Len([Name]) > 4",
    "IsThisMonth([Ts])",
    "[Tool] Is Null",
    "Abs([Count]) = 5",
    "[Line] % 3 = 0",
];

struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n
    }
}

fn random_expressions(count: usize) -> Vec<String> {
    let mut rng = Lcg(0x5EED);
    (0..count)
        .map(|_| {
            let n = 2 + rng.next(3);
            let mut s = String::new();
            for k in 0..n {
                if k > 0 {
                    s.push_str(if rng.next(2) == 0 { " And " } else { " Or " });
                }
                let atom = ATOMS[rng.next(ATOMS.len())];
                match rng.next(4) {
                    0 => s.push_str(&format!("Not ({atom})")),
                    1 => s.push_str(&format!("({atom})")),
                    _ => s.push_str(atom),
                }
            }
            if rng.next(3) == 0 {
                s = format!("({s}) Or [Count] = {}", rng.next(5));
            }
            s
        })
        .collect()
}

fn view_for(ast: &FilterNode) -> ViewState {
    ViewState {
        filter: Some(ast.clone()),
        ..ViewState::default()
    }
}

/// Plays the engine: fills each hit table from its spec.
fn fill_hits(
    conn: &duckdb::Connection,
    rows: &[Vec<Value>],
    p: &timeline_reviewer_query::Plan,
    schema: &timeline_reviewer_query::Schema,
) {
    for h in &p.hits {
        conn.execute_batch(&format!(
            "DROP TABLE IF EXISTS {0}; CREATE TEMP TABLE {0}(line UINTEGER)",
            h.table
        ))
        .unwrap();
        for (i, r) in rows.iter().enumerate() {
            let hit = h.spec.matches_row(&|c| {
                let idx = schema.find(&h.spec.columns[c].name).unwrap();
                display(&r[idx])
            });
            if hit {
                conn.execute_batch(&format!("INSERT INTO {} VALUES ({})", h.table, i + 1))
                    .unwrap();
            }
        }
    }
}

#[test]
fn sql_and_rust_evaluator_return_identical_row_sets() {
    let schema = schema();
    let rows = rows();
    let conn = open(&rows);
    // A few tagged rows so [Tag] has both values.
    conn.execute_batch("INSERT INTO t1 VALUES (3), (10), (11), (50)")
        .unwrap();
    let tagged = [3u32, 10, 11, 50];
    let clock = Clock::new(now());
    let eval = Evaluator {
        schema: &schema,
        clock,
        display: &display,
    };

    let mut exprs: Vec<String> = TEMPLATES.iter().map(|s| s.to_string()).collect();
    exprs.extend(random_expressions(120));
    assert!(
        exprs.len() >= 200,
        "need at least 200 expressions, have {}",
        exprs.len()
    );

    let mut failures: Vec<String> = Vec::new();
    let mut nonempty = 0;
    let mut nonfull = 0;
    for text in &exprs {
        let ast = parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
        // The printed form must be the same expression.
        assert_eq!(parse(&print(&ast)).unwrap(), ast, "{text}");
        let cx = PlanContext {
            file: FileId(1),
            generation: 7,
            schema: &schema,
            clock,
            date_format: DATE_FORMAT,
            custom_sort: &[],
            sort_keys: &[],
        };
        let p = plan(&view_for(&ast), &cx).unwrap();
        fill_hits(&conn, &rows, &p, &schema);
        // One implementation (SPEC 3.2 rule 7): the SQL never uses DuckDB's own case rules.
        assert_no_duckdb_text_rules(&p, text);
        let sql_lines = match try_plan_lines(&conn, &p, &p.rows_sql) {
            Ok(l) => l,
            Err(e) => {
                failures.push(format!(
                    "SQL ERROR for {text}\n  {}\n  {}",
                    p.rows_sql,
                    e.lines().next().unwrap_or("")
                ));
                continue;
            }
        };
        let rust_lines: Vec<u32> = rows
            .iter()
            .enumerate()
            .filter(|(i, r)| {
                let line = (*i + 1) as u32;
                eval.matches(
                    &ast,
                    &Row {
                        values: r,
                        line,
                        tagged: tagged.contains(&line),
                    },
                )
            })
            .map(|(i, _)| (i + 1) as u32)
            .collect();
        if sql_lines != rust_lines {
            failures.push(format!(
                "MISMATCH {text}\n  sql  {sql_lines:?}\n  rust {rust_lines:?}"
            ));
            continue;
        }
        if !rust_lines.is_empty() {
            nonempty += 1;
        }
        if rust_lines.len() < rows.len() {
            nonfull += 1;
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    // Guard against a corpus that proves nothing: most expressions select some but not all rows.
    assert!(
        nonempty * 10 >= exprs.len() * 7,
        "only {nonempty}/{} select any row",
        exprs.len()
    );
    assert!(
        nonfull * 10 >= exprs.len() * 8,
        "only {nonfull}/{} filter any row",
        exprs.len()
    );
}
