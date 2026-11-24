//! M4 acceptance 5: planner golden tests (ViewState -> SQL for sorts, filters, groups, tag
//! filters), matcher specs for find and display-text filters (never SQL `contains`), and the
//! plans executed on DuckDB with the hit tables filled the way the engine fills them.

mod common;

use common::*;
use timeline_reviewer_core::{
    ColumnType, FileId, FindCondition, FindMode, FindParser, FindQuery, GroupSpec, SortDirection,
    SortSpec, Value, ViewState,
};
use timeline_reviewer_query::matcher::TermMode;
use timeline_reviewer_query::{
    Clock, ColumnDef, Plan, PlanContext, PlanError, Schema, parse, plan,
};

const FMT: &str = "yyyy-MM-dd HH:mm:ss.fffffff";

fn do_plan(view: &ViewState) -> Plan {
    do_plan_fmt(view, FMT)
}

fn do_plan_fmt(view: &ViewState, fmt: &str) -> Plan {
    let schema = schema();
    plan(
        view,
        &PlanContext {
            file: FileId(1),
            generation: 7,
            schema: &schema,
            clock: Clock::new(now()),
            date_format: fmt,
            custom_sort: &[],
            sort_keys: &[],
        },
    )
    .unwrap()
}

fn filter(text: &str) -> ViewState {
    ViewState {
        filter: Some(parse(text).unwrap()),
        ..ViewState::default()
    }
}

fn find(text: &str, mode: FindMode, parser: FindParser) -> FindQuery {
    FindQuery {
        text: text.into(),
        mode,
        condition: FindCondition::Contains,
        parser,
    }
}

fn sort(field: &str, direction: SortDirection) -> SortSpec {
    SortSpec {
        field: field.into(),
        direction,
    }
}

fn no_sql_text_search(p: &Plan) {
    for sql in std::iter::once(&p.rows_sql)
        .chain(&p.group_sql)
        .chain([&p.count_sql])
    {
        let l = sql.to_lowercase();
        assert!(
            !l.contains("contains(")
                && !l.contains("like")
                && !l.contains("starts_with")
                && !l.contains("ends_with"),
            "{sql}"
        );
    }
}

#[test]
fn golden_empty_view() {
    let p = do_plan(&ViewState::default());
    assert_eq!(p.rows_sql, "SELECT line FROM f1 ORDER BY line");
    assert_eq!(p.count_sql, "SELECT count(*) FROM f1");
    assert!(
        p.group_sql.is_empty()
            && p.hits.is_empty()
            && p.highlight.is_none()
            && p.warnings.is_empty()
    );
}

#[test]
fn golden_sorts() {
    let p = do_plan(&ViewState {
        sort: vec![
            sort("Count", SortDirection::Descending),
            sort("name", SortDirection::Ascending),
        ],
        ..ViewState::default()
    });
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 ORDER BY \"Count\" DESC NULLS LAST, tl_sortkey(\"Name\") ASC NULLS FIRST, line"
    );
    // The Line column sorts on the line column; unknown columns warn and drop out.
    let p = do_plan(&ViewState {
        sort: vec![
            sort("Line", SortDirection::Descending),
            sort("Nope", SortDirection::Ascending),
        ],
        ..ViewState::default()
    });
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 ORDER BY line DESC NULLS LAST, line"
    );
    assert_eq!(
        p.warnings,
        vec!["unknown sort column [Nope] ignored".to_string()]
    );
}

#[test]
fn golden_filters() {
    let p = do_plan(&filter("[Count] > 2 And [Tool] = 'Axiom'"));
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 WHERE coalesce(\"Count\" > CAST($1 AS BIGINT), FALSE) \
         AND coalesce(tl_fold(\"Tool\") = tl_fold(CAST($2 AS VARCHAR)), FALSE) ORDER BY line"
    );
    assert_eq!(
        p.count_sql,
        "SELECT count(*) FROM f1 WHERE coalesce(\"Count\" > CAST($1 AS BIGINT), FALSE) \
         AND coalesce(tl_fold(\"Tool\") = tl_fold(CAST($2 AS VARCHAR)), FALSE)"
    );
    assert_eq!(p.params, vec![Value::Int64(2), Value::Text("Axiom".into())]);
    // No literal text reaches the SQL.
    assert!(!p.rows_sql.contains("Axiom"));
    let p = do_plan(&filter("[Tool] In ('Axiom', 'EZ Tools') Or Not [Flag]"));
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 WHERE ((coalesce(tl_fold(\"Tool\") = tl_fold(CAST($1 AS VARCHAR)), FALSE) OR \
         coalesce(tl_fold(\"Tool\") = tl_fold(CAST($2 AS VARCHAR)), FALSE)) OR (NOT coalesce(\"Flag\", FALSE))) ORDER BY line"
    );
    let p = do_plan(&filter("[Name] Like 'a%' And StartsWith([Name], 'Al')"));
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 WHERE coalesce(tl_like(\"Name\", CAST($1 AS VARCHAR)), FALSE) AND \
         coalesce(starts_with(tl_fold(\"Name\"), tl_fold(CAST($2 AS VARCHAR))), FALSE) ORDER BY line"
    );
    assert_no_duckdb_text_rules(&p, "like and starts_with");
    // Dates go through tl_ts.
    let p = do_plan(&filter("GetYear([Ts]) = 2024"));
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 WHERE coalesce(CAST(year(tl_ts(tl_rng(\"Ts\"))) AS BIGINT) = CAST($1 AS BIGINT), FALSE) ORDER BY line"
    );
    // The clock enters as an integer the compiler computed (never user text), so it stays inline.
    let p = do_plan(&filter("[Ts] < Today()"));
    assert!(
        p.rows_sql.contains(&format!(
            "CAST({} AS BIGINT)",
            ticks_of("2024-06-15 00:00:00")
        )),
        "{}",
        p.rows_sql
    );
    assert!(p.params.is_empty());
}

#[test]
fn golden_groups() {
    let p = do_plan(&ViewState {
        groups: vec![GroupSpec("Tool".into()), GroupSpec("Name".into())],
        sort: vec![
            sort("Name", SortDirection::Descending),
            sort("Count", SortDirection::Ascending),
        ],
        filter: Some(parse("[Count] > 0").unwrap()),
        ..ViewState::default()
    });
    let w = "WHERE coalesce(\"Count\" > CAST($1 AS BIGINT), FALSE)";
    assert_eq!(
        p.rows_sql,
        format!(
            "SELECT line FROM f1 {w} ORDER BY tl_sortkey(\"Tool\") ASC NULLS FIRST, \"Tool\" ASC NULLS FIRST, \
             tl_sortkey(\"Name\") DESC NULLS LAST, \"Name\" DESC NULLS LAST, \"Count\" ASC NULLS FIRST, line"
        )
    );
    assert_eq!(
        p.group_sql,
        vec![
            format!(
                "SELECT \"Tool\", count(*) AS n FROM f1 {w} GROUP BY \"Tool\" \
                 ORDER BY tl_sortkey(\"Tool\") ASC NULLS FIRST, \"Tool\" ASC NULLS FIRST"
            ),
            format!(
                "SELECT \"Tool\", \"Name\", count(*) AS n FROM f1 {w} GROUP BY \"Tool\", \"Name\" \
                 ORDER BY tl_sortkey(\"Tool\") ASC NULLS FIRST, \"Tool\" ASC NULLS FIRST, \
                 tl_sortkey(\"Name\") DESC NULLS LAST, \"Name\" DESC NULLS LAST"
            ),
        ]
    );
}

#[test]
fn golden_tag_filters() {
    let p = do_plan(&ViewState {
        tagged_only: true,
        ..ViewState::default()
    });
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 SEMI JOIN t1 USING (line) ORDER BY line"
    );
    assert_eq!(
        p.count_sql,
        "SELECT count(*) FROM f1 SEMI JOIN t1 USING (line)"
    );
    // "Tag is checked" inside a criteria expression reads t<id>.
    let p = do_plan(&filter("[Tag] Or [Count] = 1"));
    assert!(
        p.rows_sql.contains("(line IN (SELECT line FROM t1))"),
        "{}",
        p.rows_sql
    );
}

#[test]
fn find_filter_mode_is_a_matcher_spec_and_a_semi_join() {
    let p = do_plan(&ViewState {
        find: Some(find("ALPHA", FindMode::Filter, FindParser::Mixed)),
        ..ViewState::default()
    });
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 SEMI JOIN s1_g7 USING (line) ORDER BY line"
    );
    no_sql_text_search(&p);
    assert_eq!(p.hits.len(), 1);
    assert_eq!(p.hits[0].table, "s1_g7");
    let spec = &p.hits[0].spec;
    assert_eq!(spec.terms.len(), 1);
    let t = &spec.terms[0];
    assert_eq!((t.folded.as_str(), t.mode), ("ALPHA", TermMode::Contains));
    // Alphabet pruning: the word `alpha` can't occur in numbers, bools, doubles, or default-
    // format timestamps, so only the two text columns are scanned.
    let scanned: Vec<&str> = t
        .scan
        .iter()
        .map(|&i| spec.columns[i].name.as_str())
        .collect();
    assert_eq!(scanned, ["Name", "Tool"]);
    assert_eq!(t.pruned.len(), 6);
    // A digit term scans the numeric columns too.
    let digits = do_plan(&ViewState {
        find: Some(find("2024-06", FindMode::Filter, FindParser::Mixed)),
        ..ViewState::default()
    });
    let spec = &digits.hits[0].spec;
    let scanned: Vec<&str> = spec.terms[0]
        .scan
        .iter()
        .map(|&i| spec.columns[i].name.as_str())
        .collect();
    // Digits and `-` fit every numeric, double, tick, and duration column; the Bool can't hold them.
    assert_eq!(
        scanned,
        ["Name", "Tool", "Count", "Big", "Score", "Ts", "Dur"]
    );
}

#[test]
fn find_highlight_mode_makes_a_spec_and_no_sql() {
    let p = do_plan(&ViewState {
        find: Some(find("alpha", FindMode::Highlight, FindParser::Mixed)),
        ..ViewState::default()
    });
    assert_eq!(p.rows_sql, "SELECT line FROM f1 ORDER BY line");
    assert!(p.hits.is_empty());
    assert_eq!(p.highlight.as_ref().unwrap().terms[0].folded, "ALPHA");
}

/// S-14: Filter mode keeps only matching rows and still highlights the matched span in them.
#[test]
fn find_filter_mode_also_makes_a_highlight_spec() {
    let p = do_plan(&ViewState {
        find: Some(find("alpha", FindMode::Filter, FindParser::Mixed)),
        ..ViewState::default()
    });
    assert_eq!(p.hits.len(), 1);
    assert_eq!(p.highlight.as_ref().unwrap().terms[0].folded, "ALPHA");
}

#[test]
fn display_text_filters_on_typed_columns_never_become_sql_contains() {
    let p = do_plan(&filter("Contains([Ts], '2024-06') And [Count] > 2"));
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 SEMI JOIN s1_g7 USING (line) WHERE coalesce(\"Count\" > CAST($1 AS BIGINT), FALSE) ORDER BY line"
    );
    no_sql_text_search(&p);
    let spec = &p.hits[0].spec;
    assert_eq!(spec.terms.len(), 1);
    assert_eq!(spec.terms[0].folded, "2024-06");
    assert_eq!(spec.date_format, FMT);
    assert_eq!(spec.terms[0].mode, TermMode::Contains);
    assert_eq!(spec.columns.len(), 1);
    assert_eq!(spec.columns[0].name, "Ts");
    assert_eq!(spec.columns[0].ty, ColumnType::Ticks);

    // Per-column alphabets: the Int column rejects a letter term, so it never scans.
    let p = do_plan(&filter("Contains([Count], 'x')"));
    assert!(p.hits[0].spec.terms[0].scan.is_empty());
    assert_eq!(p.hits[0].spec.terms[0].pruned.len(), 1);

    // Equals and Like on typed columns also go to the matcher.
    let p = do_plan(&filter("[Count] = '42' And [Ts] Like '2024%'"));
    let modes: Vec<TermMode> = p.hits[0].spec.terms.iter().map(|t| t.mode).collect();
    assert_eq!(modes, [TermMode::Equals, TermMode::Like]);
    no_sql_text_search(&p);

    // Under an Or with SQL terms the leaf gets its own hit table, reached through IN.
    let p = do_plan(&filter("Contains([Ts], '2024') Or [Count] = 1"));
    assert_eq!(p.hits.len(), 1);
    assert_eq!(p.hits[0].table, "s1_g7_1");
    assert!(
        p.rows_sql.contains("(line IN (SELECT line FROM s1_g7_1))"),
        "{}",
        p.rows_sql
    );
    no_sql_text_search(&p);

    // Text columns keep ordinary SQL (F-13): this is not a display-text filter.
    let p = do_plan(&filter("Contains([Name], 'x')"));
    assert!(p.hits.is_empty());
    assert!(
        p.rows_sql
            .contains("contains(tl_fold(\"Name\"), tl_fold(CAST($1 AS VARCHAR)))"),
        "{}",
        p.rows_sql
    );
}

#[test]
fn find_and_display_filters_share_one_semi_join() {
    let p = do_plan(&ViewState {
        filter: Some(parse("Contains([Count], '4')").unwrap()),
        find: Some(find("alpha", FindMode::Filter, FindParser::Mixed)),
        tagged_only: true,
        ..ViewState::default()
    });
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 SEMI JOIN s1_g7 USING (line) SEMI JOIN t1 USING (line) ORDER BY line"
    );
    assert_eq!(p.hits.len(), 1);
    assert_eq!(p.hits[0].spec.terms.len(), 2);
}

#[test]
fn ticks_alphabet_follows_the_display_format() {
    let view = ViewState {
        find: Some(find("jan", FindMode::Filter, FindParser::Mixed)),
        ..ViewState::default()
    };
    let scanned = |p: &Plan| -> Vec<String> {
        let spec = &p.hits[0].spec;
        spec.terms[0]
            .scan
            .iter()
            .map(|&i| spec.columns[i].name.clone())
            .collect()
    };
    assert_eq!(scanned(&do_plan(&view)), ["Name", "Tool"]);
    assert_eq!(
        scanned(&do_plan_fmt(&view, "MMM dd yyyy")),
        ["Name", "Tool", "Ts"]
    );
}

#[test]
fn rev_2_3_shipped_filter_and_find_text_plan() {
    let schema = Schema::new(vec![
        ColumnDef::new("Color", ColumnType::Text),
        ColumnDef::new("LongDescription", ColumnType::Text),
    ]);
    let cx = PlanContext {
        file: FileId(1),
        generation: 7,
        schema: &schema,
        clock: Clock::new(now()),
        date_format: FMT,
        custom_sort: &[],
        sort_keys: &[],
    };
    // PsortTimeline: [Color] = 'WebHistory'. AnalyzeMft: find text `a.exe`.
    let p = plan(
        &ViewState {
            filter: Some(parse("[Color] = 'WebHistory'").unwrap()),
            find: Some(find("a.exe", FindMode::Highlight, FindParser::Mixed)),
            ..ViewState::default()
        },
        &cx,
    )
    .unwrap();
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 WHERE coalesce(tl_fold(\"Color\") = tl_fold(CAST($1 AS VARCHAR)), FALSE) ORDER BY line"
    );
    assert_eq!(p.params, vec![Value::Text("WebHistory".into())]);
    let h = p.highlight.unwrap();
    assert_eq!(h.terms[0].folded, "A.EXE");
    assert_eq!(h.terms[0].scan.len(), 2);
}

/// Day granularity (D-7): a popup date filter on one day is a half-open tick range. The
/// range form, `InDateRange`, `IsSameDay`, and `Between` agree.
#[test]
fn day_granularity_date_filters() {
    let rows = rows();
    let conn = open(&rows);
    let day = |text: &str| {
        let p = do_plan(&filter(text));
        no_sql_text_search(&p);
        plan_lines(&conn, &p, &p.rows_sql)
    };
    let a = day("[Ts] >= #2024-06-15# And [Ts] < #2024-06-16#");
    let b = day("InDateRange([Ts], #2024-06-15#, #2024-06-16#)");
    let c = day("IsSameDay([Ts], #2024-06-15#)");
    let d = day("[Ts] Between (#2024-06-15#, #2024-06-15 23:59:59.9999999#)");
    let e = day("GetDate([Ts]) = #2024-06-15#");
    assert!(!a.is_empty());
    assert_eq!((&a, &a, &a, &a), (&b, &c, &d, &e));
    // Month and year buckets (the popup's tree) are the same kind of range.
    let m = day("GetYear([Ts]) = 2024 And GetMonth([Ts]) = 6");
    assert!(m.len() > a.len());
}

fn fill_hits(conn: &duckdb::Connection, rows: &[Vec<Value>], p: &Plan, schema: &Schema) {
    for h in &p.hits {
        conn.execute_batch(&format!(
            "DROP TABLE IF EXISTS {0}; CREATE TEMP TABLE {0}(line UINTEGER)",
            h.table
        ))
        .unwrap();
        for (i, r) in rows.iter().enumerate() {
            let hit = h
                .spec
                .matches_row(&|c| display(&r[schema.find(&h.spec.columns[c].name).unwrap()]));
            if hit {
                conn.execute_batch(&format!("INSERT INTO {} VALUES ({})", h.table, i + 1))
                    .unwrap();
            }
        }
    }
}

#[test]
fn plans_run_on_duckdb_with_engine_filled_hit_tables() {
    let schema = schema();
    let rows = rows();
    let conn = open(&rows);
    conn.execute_batch(
        "INSERT INTO t1 VALUES (1), (2), (3), (4), (5), (6), (7), (8), (9), (10), (11), (12)",
    )
    .unwrap();
    let view = ViewState {
        filter: Some(parse("Contains([Ts], '-0') And [Count] > -50").unwrap()),
        find: Some(find("a", FindMode::Filter, FindParser::Mixed)),
        sort: vec![sort("Count", SortDirection::Descending)],
        groups: vec![GroupSpec("Tool".into())],
        tagged_only: true,
        group_summary_sort: Vec::new(),
    };
    let p = do_plan(&view);
    no_sql_text_search(&p);
    fill_hits(&conn, &rows, &p, &schema);
    let got = plan_lines(&conn, &p, &p.rows_sql);
    // Expected by hand: tagged rows 1..=12, Count > -50, Ts text contains "-0", any visible
    // column contains "a" (case-insensitive); order Tool asc nulls first, Count desc nulls last, line.
    let mut expect: Vec<(usize, &Vec<Value>)> = rows
        .iter()
        .enumerate()
        .filter(|(i, r)| {
            *i < 12
                && matches!(r[2], Value::Int64(n) if n > -50)
                && display(&r[6]).is_some_and(|t| t.contains("-0"))
                && r.iter()
                    .any(|v| display(v).is_some_and(|t| t.to_lowercase().contains('a')))
        })
        .collect();
    let tool = |r: &Vec<Value>| match &r[1] {
        Value::Text(s) => Some(s.clone()),
        _ => None,
    };
    let count = |r: &Vec<Value>| match r[2] {
        Value::Int64(n) => n,
        _ => unreachable!(),
    };
    expect.sort_by(|(ia, a), (ib, b)| {
        tool(a)
            .cmp(&tool(b))
            .then(count(b).cmp(&count(a)))
            .then(ia.cmp(ib))
    });
    let expect: Vec<u32> = expect.iter().map(|(i, _)| (*i + 1) as u32).collect();
    assert!(!expect.is_empty());
    assert_eq!(got, expect, "{}", p.rows_sql);
    let n: i64 = conn
        .query_row(
            &p.count_sql,
            duckdb::params_from_iter(p.duck_params()),
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n as usize, expect.len());
    let groups: i64 = conn
        .query_row(
            &format!("SELECT sum(n) FROM ({})", p.group_sql[0]),
            duckdb::params_from_iter(p.duck_params()),
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(groups as usize, expect.len());
}

/// The planner's table names are the store's (`timeline_reviewer_store::hit_table`).
#[test]
fn hit_table_names_match_the_store() {
    let p = do_plan(&ViewState {
        find: Some(find("alpha", FindMode::Filter, FindParser::Mixed)),
        ..ViewState::default()
    });
    assert_eq!(
        p.hits[0].table,
        timeline_reviewer_store::hit_table(FileId(1), 7)
    );
    assert!(
        p.rows_sql
            .contains(&format!("SEMI JOIN {} USING (line)", p.hits[0].table))
    );
}

/// X9: the spec carries the tab's date format, and Ticks alphabets follow it.
#[test]
fn spec_carries_the_tabs_date_format() {
    let view = ViewState {
        find: Some(find("jan", FindMode::Filter, FindParser::Mixed)),
        ..ViewState::default()
    };
    assert_eq!(do_plan(&view).hits[0].spec.date_format, FMT);
    assert_eq!(
        do_plan_fmt(&view, "MMM dd yyyy").hits[0].spec.date_format,
        "MMM dd yyyy"
    );
}

/// S-02: the Condition radio is disabled in Mixed, so Mixed searches use Contains.
#[test]
fn mixed_mode_ignores_the_condition_setting() {
    let mk = |parser| ViewState {
        find: Some(FindQuery {
            text: "ab".into(),
            mode: FindMode::Filter,
            condition: FindCondition::Equals,
            parser,
        }),
        ..ViewState::default()
    };
    assert_eq!(
        do_plan(&mk(FindParser::Mixed)).hits[0].spec.terms[0].mode,
        TermMode::Contains
    );
    assert_eq!(
        do_plan(&mk(FindParser::Or)).hits[0].spec.terms[0].mode,
        TermMode::Equals
    );
    assert_eq!(
        do_plan(&mk(FindParser::And)).hits[0].spec.terms[0].mode,
        TermMode::Equals
    );
    assert_eq!(
        do_plan(&mk(FindParser::Exact)).hits[0].spec.terms[0].mode,
        TermMode::Equals
    );
}

/// G-05 : custom sort on the mactime Meta column.
#[test]
fn meta_custom_sort() {
    let schema = Schema::new(vec![ColumnDef::new("Meta", ColumnType::Text)]);
    let cx = PlanContext {
        file: FileId(1),
        generation: 1,
        schema: &schema,
        clock: Clock::new(now()),
        date_format: FMT,
        custom_sort: &["Meta"],
        sort_keys: &[],
    };
    let mk = |dir| {
        plan(
            &ViewState {
                sort: vec![sort("Meta", dir)],
                ..ViewState::default()
            },
            &cx,
        )
        .unwrap()
    };
    let p = mk(SortDirection::Ascending);
    let int = "tl_meta_int(CAST(\"Meta\" AS VARCHAR))";
    assert_eq!(
        p.rows_sql,
        format!(
            "SELECT line FROM f1 ORDER BY {int} ASC NULLS LAST, CASE WHEN {int} IS NULL THEN \
             tl_sortkey(CAST(\"Meta\" AS VARCHAR)) END ASC NULLS FIRST, line"
        )
    );
    // Run it: integers before the first `-` compare as numbers (`Int32.TryParse` rules); equal
    // integers keep line order (no text tie-break); unparsed values follow in text order.
    let conn = bare();
    let vals = [
        "51206-128-4",
        "9-1",
        "100",
        "9-0",
        "x",
        "",
        "007",
        "-5",
        "a-b",
        " 7 -z",
        "1.5-2",
        "1e3",
        "0x10",
        "1_000",
        "2147483648-1",
        "2147483647-1",
    ];
    conn.execute_batch("CREATE TABLE f1(line UINTEGER, \"Meta\" VARCHAR)")
        .unwrap();
    for (i, v) in vals.iter().enumerate() {
        conn.execute_batch(&format!("INSERT INTO f1 VALUES ({}, '{v}')", i + 1))
            .unwrap();
    }
    // Parsed: 007=7 (7), " 7 "=7 (10), 9 (2), 9 (4), 100 (3), 51206 (1), 2147483647 (16).
    // Unparsed, in collation order: "" (6), "-5" (8), "0x10" (13), "1.5-2" (11), "1_000" (14),
    // "1e3" (12), "2147483648-1" (15), "a-b" (9), "x" (5).
    let unparsed_sorted = {
        let mut v: Vec<(usize, &str)> = [
            (6, ""),
            (8, "-5"),
            (13, "0x10"),
            (11, "1.5-2"),
            (14, "1_000"),
            (12, "1e3"),
            (15, "2147483648-1"),
            (9, "a-b"),
            (5, "x"),
        ]
        .to_vec();
        v.sort_by(|a, b| timeline_reviewer_query::collate::compare(a.1, b.1).then(a.0.cmp(&b.0)));
        v.into_iter().map(|(l, _)| l as u32).collect::<Vec<u32>>()
    };
    let mut want = vec![7, 10, 2, 4, 3, 1, 16];
    want.extend(unparsed_sorted);
    assert_eq!(plan_lines(&conn, &p, &p.rows_sql), want);
    // Descending: parsed values high to low (ties by line), then unparsed in reverse text order.
    let p = mk(SortDirection::Descending);
    let got = plan_lines(&conn, &p, &p.rows_sql);
    assert_eq!(&got[..7], &[16, 1, 3, 2, 4, 7, 10]);
    assert_eq!(got.len(), vals.len());
}

/// Text sorts by collation (G-04, UNVERIFIED Q8): `a` before `B`, not byte order.
#[test]
fn text_columns_sort_by_collation_not_bytes() {
    let schema = Schema::new(vec![ColumnDef::new("N", ColumnType::Text)]);
    let conn = bare();
    conn.execute_batch("CREATE TABLE f1(line UINTEGER, \"N\" VARCHAR)")
        .unwrap();
    let vals = ["b", "B", "a", "A", "é", "e", "f", "Z", "10", "9"];
    for (i, v) in vals.iter().enumerate() {
        conn.execute_batch(&format!("INSERT INTO f1 VALUES ({}, '{v}')", i + 1))
            .unwrap();
    }
    conn.execute_batch("INSERT INTO f1 VALUES (11, NULL)")
        .unwrap();
    let cx = PlanContext {
        file: FileId(1),
        generation: 1,
        schema: &schema,
        clock: Clock::new(now()),
        date_format: FMT,
        custom_sort: &[],
        sort_keys: &[],
    };
    let run = |dir| {
        let p = plan(
            &ViewState {
                sort: vec![sort("N", dir)],
                ..ViewState::default()
            },
            &cx,
        )
        .unwrap();
        plan_lines(&conn, &p, &p.rows_sql)
    };
    let asc = run(SortDirection::Ascending);
    let names: Vec<&str> = asc
        .iter()
        .map(|&l| vals.get(l as usize - 1).copied().unwrap_or("<null>"))
        .collect();
    // NULL first; digits before letters, numbers by value (D-30); lower case before upper;
    // accents after the base letter.
    assert_eq!(
        names,
        ["<null>", "9", "10", "a", "A", "b", "B", "e", "é", "f", "Z"]
    );
    let desc = run(SortDirection::Descending);
    let mut rev = asc.clone();
    rev.remove(0);
    rev.reverse();
    rev.push(11);
    assert_eq!(desc, rev);
}

/// D-30: text with numbers sorts by the numbers' values (group order uses the same keys, see
/// the group order vectors). Empty and NULL keep their places.
#[test]
fn text_columns_sort_numbers_by_value() {
    let schema = Schema::new(vec![ColumnDef::new("N", ColumnType::Text)]);
    let conn = bare();
    conn.execute_batch("CREATE TABLE f1(line UINTEGER, \"N\" VARCHAR)")
        .unwrap();
    let vals = [
        "8.57%", "16.67%", "0.00%", "9.09%", "", "file10", "file2", "file10a", "a10b", "a2b",
        "8.5", "8.45",
    ];
    for (i, v) in vals.iter().enumerate() {
        conn.execute_batch(&format!("INSERT INTO f1 VALUES ({}, '{v}')", i + 1))
            .unwrap();
    }
    conn.execute_batch("INSERT INTO f1 VALUES (13, NULL)")
        .unwrap();
    let cx = PlanContext {
        file: FileId(1),
        generation: 1,
        schema: &schema,
        clock: Clock::new(now()),
        date_format: FMT,
        custom_sort: &[],
        sort_keys: &[],
    };
    let names = |dir| {
        let p = plan(
            &ViewState {
                sort: vec![sort("N", dir)],
                ..ViewState::default()
            },
            &cx,
        )
        .unwrap();
        plan_lines(&conn, &p, &p.rows_sql)
            .iter()
            .map(|&l| vals.get(l as usize - 1).copied().unwrap_or("<null>"))
            .collect::<Vec<_>>()
    };
    let asc = names(SortDirection::Ascending);
    assert_eq!(
        asc,
        [
            "<null>", "", "0.00%", "8.45", "8.5", "8.57%", "9.09%", "16.67%", "a2b", "a10b",
            "file2", "file10", "file10a"
        ]
    );
    let desc = names(SortDirection::Descending);
    assert_eq!(
        &desc[..4],
        ["file10a", "file10", "file2", "a10b"],
        "{desc:?}"
    );
    let pct: Vec<&str> = desc.iter().copied().filter(|v| v.ends_with('%')).collect();
    assert_eq!(pct, ["16.67%", "9.09%", "8.57%", "0.00%"]);
}

/// A group column whose collation keys tie but whose values differ stays in separate,
/// contiguous groups: the raw value breaks the tie.
#[test]
fn groups_keep_rows_together_when_collation_keys_tie() {
    let schema = Schema::new(vec![ColumnDef::new("G", ColumnType::Text)]);
    let conn = bare();
    conn.execute_batch("CREATE TABLE f1(line UINTEGER, \"G\" VARCHAR)")
        .unwrap();
    // U+200B (zero-width space) is ignorable: "ab" and "a\u{200b}b" collate equal.
    let vals = ["ab", "a\u{200b}b", "ab", "a\u{200b}b", "ab"];
    for (i, v) in vals.iter().enumerate() {
        conn.execute_batch(&format!("INSERT INTO f1 VALUES ({}, '{v}')", i + 1))
            .unwrap();
    }
    assert_eq!(
        timeline_reviewer_query::collate::compare("ab", "a\u{200b}b"),
        std::cmp::Ordering::Equal
    );
    let cx = PlanContext {
        file: FileId(1),
        generation: 1,
        schema: &schema,
        clock: Clock::new(now()),
        date_format: FMT,
        custom_sort: &[],
        sort_keys: &[],
    };
    let p = plan(
        &ViewState {
            groups: vec![GroupSpec("G".into())],
            ..ViewState::default()
        },
        &cx,
    )
    .unwrap();
    let rows = plan_lines(&conn, &p, &p.rows_sql);
    let first_group: Vec<&str> = rows.iter().map(|&l| vals[l as usize - 1]).collect();
    // Two contiguous runs, not an interleaving.
    let changes = first_group.windows(2).filter(|w| w[0] != w[1]).count();
    assert_eq!(changes, 1, "{first_group:?}");
    let mut stmt = conn.prepare(&p.group_sql[0]).unwrap();
    let groups: Vec<(String, i64)> = stmt
        .query_map(duckdb::params_from_iter(p.duck_params()), |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(groups.len(), 2);
}

#[test]
fn nul_in_an_identifier_is_a_plan_error() {
    let name = "a\0b";
    let schema = Schema::new(vec![ColumnDef::new(name, ColumnType::Text)]);
    let cx = PlanContext {
        file: FileId(1),
        generation: 1,
        schema: &schema,
        clock: Clock::new(now()),
        date_format: FMT,
        custom_sort: &[],
        sort_keys: &[],
    };
    let node = timeline_reviewer_core::FilterNode::Compare {
        cmp: timeline_reviewer_core::CompareOp::Eq,
        left: Box::new(timeline_reviewer_core::FilterNode::Column { name: name.into() }),
        right: Box::new(timeline_reviewer_core::FilterNode::Literal {
            value: Value::Text("v".into()),
        }),
    };
    for view in [
        ViewState {
            filter: Some(node),
            ..ViewState::default()
        },
        ViewState {
            sort: vec![sort(name, SortDirection::Ascending)],
            ..ViewState::default()
        },
        ViewState {
            groups: vec![GroupSpec(name.into())],
            ..ViewState::default()
        },
    ] {
        let e = plan(&view, &cx).unwrap_err();
        assert_eq!(e, PlanError::NulInIdentifier(name.into()));
        assert!(e.to_string().contains("NUL"), "{e}");
    }
    // A view that never touches the column plans fine.
    assert!(plan(&ViewState::default(), &cx).is_ok());
}
