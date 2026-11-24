//! P6: the planner orders by a materialized `__sk_<column>` when the store has one, and by
//! `tl_sortkey(column)` otherwise; both orders agree on every row. Also the guard that keeps
//! DuckDB's own case and collation rules out of every SQL string a plan emits.

mod common;

use common::*;
use timeline_reviewer_core::{ColumnType, FileId, GroupSpec, SortDirection, SortSpec, ViewState};
use timeline_reviewer_query::{
    Clock, ColumnDef, Plan, PlanContext, SORT_KEY_PREFIX, Schema, parse, plan,
};

const FMT: &str = "yyyy-MM-dd HH:mm:ss.fffffff";

fn do_plan(view: &ViewState, sort_keys: &[&str], custom: &[&str]) -> Plan {
    let schema = schema();
    plan(
        view,
        &PlanContext {
            file: FileId(1),
            generation: 1,
            schema: &schema,
            clock: Clock::new(now()),
            date_format: FMT,
            custom_sort: custom,
            sort_keys,
        },
    )
    .unwrap()
}

fn sorted(field: &str, dir: SortDirection) -> ViewState {
    ViewState {
        sort: vec![SortSpec {
            field: field.into(),
            direction: dir,
        }],
        ..ViewState::default()
    }
}

#[test]
fn text_sort_asks_for_materialization_until_the_key_exists() {
    let view = sorted("Name", SortDirection::Ascending);
    let p = do_plan(&view, &[], &[]);
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 ORDER BY tl_sortkey(\"Name\") ASC NULLS FIRST, line"
    );
    assert_eq!(p.materialize, vec!["Name".to_string()]);

    // The key exists (names compare ignoring case): the plan orders by the column.
    let p = do_plan(&view, &["name"], &[]);
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 ORDER BY \"__sk_Name\" ASC NULLS FIRST, line"
    );
    assert!(p.materialize.is_empty());
    assert_eq!(p.count_sql, "SELECT count(*) FROM f1");

    // Descending keeps the NULLS LAST rule on the key column.
    let p = do_plan(&sorted("Name", SortDirection::Descending), &["Name"], &[]);
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 ORDER BY \"__sk_Name\" DESC NULLS LAST, line"
    );
}

#[test]
fn only_plain_text_sort_keys_are_requested() {
    // Numbers, the line column, and the Meta custom sort never ask for a key.
    assert!(
        do_plan(&sorted("Count", SortDirection::Ascending), &[], &[])
            .materialize
            .is_empty()
    );
    assert!(
        do_plan(&sorted("line", SortDirection::Ascending), &[], &[])
            .materialize
            .is_empty()
    );
    assert!(
        do_plan(&sorted("Name", SortDirection::Ascending), &[], &["Name"])
            .materialize
            .is_empty()
    );
    // A multi-key sort lists each text column once, in order.
    let view = ViewState {
        sort: vec![
            SortSpec {
                field: "Tool".into(),
                direction: SortDirection::Ascending,
            },
            SortSpec {
                field: "Name".into(),
                direction: SortDirection::Descending,
            },
        ],
        ..ViewState::default()
    };
    assert_eq!(
        do_plan(&view, &["Tool"], &[]).materialize,
        vec!["Name".to_string()]
    );
    assert_eq!(
        do_plan(&view, &[], &[]).materialize,
        vec!["Tool".to_string(), "Name".to_string()]
    );
}

#[test]
fn group_tie_break_on_the_raw_value_stays() {
    let view = ViewState {
        groups: vec![GroupSpec("Name".into())],
        ..ViewState::default()
    };
    let p = do_plan(&view, &["Name"], &[]);
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 ORDER BY \"__sk_Name\" ASC NULLS FIRST, \"Name\" ASC NULLS FIRST, line"
    );
    assert_eq!(
        p.group_sql,
        vec![
            "SELECT \"Name\", count(*) AS n FROM f1 GROUP BY \"Name\", \"__sk_Name\" \
             ORDER BY \"__sk_Name\" ASC NULLS FIRST, \"Name\" ASC NULLS FIRST"
        ]
    );
    // Without the key the same plan sorts through the function, with the same tie-break.
    let p = do_plan(&view, &[], &[]);
    assert!(
        p.rows_sql
            .contains("tl_sortkey(\"Name\") ASC NULLS FIRST, \"Name\" ASC NULLS FIRST")
    );
    assert_eq!(p.materialize, vec!["Name".to_string()]);
}

#[test]
fn materialized_and_function_orders_agree_on_every_row() {
    let conn = open(&rows());
    for col in ["Name", "Tool"] {
        conn.execute_batch(&format!(
            "ALTER TABLE f1 ADD COLUMN \"{SORT_KEY_PREFIX}{col}\" BLOB; \
             UPDATE f1 SET \"{SORT_KEY_PREFIX}{col}\" = tl_sortkey(\"{col}\");"
        ))
        .unwrap();
    }
    for dir in [SortDirection::Ascending, SortDirection::Descending] {
        let view = ViewState {
            filter: Some(parse("[Count] > -1000").unwrap()),
            ..sorted("Name", dir)
        };
        let a = do_plan(&view, &[], &[]);
        let b = do_plan(&view, &["Name"], &[]);
        assert_ne!(a.rows_sql, b.rows_sql);
        assert_eq!(
            plan_lines(&conn, &a, &a.rows_sql),
            plan_lines(&conn, &b, &b.rows_sql),
            "{dir:?}"
        );
    }
    let view = ViewState {
        groups: vec![GroupSpec("Name".into())],
        ..sorted("Tool", SortDirection::Ascending)
    };
    let a = do_plan(&view, &[], &[]);
    let b = do_plan(&view, &["Name", "Tool"], &[]);
    assert_eq!(
        plan_lines(&conn, &a, &a.rows_sql),
        plan_lines(&conn, &b, &b.rows_sql)
    );
}

#[test]
fn group_sql_groups_by_the_materialized_key_and_runs() {
    let conn = open(&rows());
    for col in ["Name", "Tool"] {
        conn.execute_batch(&format!(
            "ALTER TABLE f1 ADD COLUMN \"{SORT_KEY_PREFIX}{col}\" BLOB; \
             UPDATE f1 SET \"{SORT_KEY_PREFIX}{col}\" = tl_sortkey(\"{col}\");"
        ))
        .unwrap();
    }
    let view = ViewState {
        groups: vec![GroupSpec("Name".into()), GroupSpec("Tool".into())],
        ..ViewState::default()
    };
    let p = do_plan(&view, &["Name", "Tool"], &[]);
    assert!(p.group_sql[0].contains("GROUP BY \"Name\", \"__sk_Name\" ORDER BY"));
    assert!(p.group_sql[1].contains("GROUP BY \"Name\", \"__sk_Name\", \"Tool\", \"__sk_Tool\""));
    // Both levels run (DuckDB rejects an ORDER BY key that is not grouped) and cover every row.
    for sql in &p.group_sql {
        let mut stmt = conn.prepare(sql).unwrap_or_else(|e| panic!("{sql}\n{e}"));
        let total: i64 = stmt
            .query_map(duckdb::params_from_iter(p.duck_params()), |r| {
                r.get::<_, i64>(r.as_ref().column_count() - 1)
            })
            .unwrap()
            .map(Result::unwrap)
            .sum();
        assert_eq!(total, rows().len() as i64, "{sql}");
    }
}

#[test]
fn prefix_matches_the_store() {
    assert_eq!(SORT_KEY_PREFIX, timeline_reviewer_store::SORT_KEY_PREFIX);
}

#[test]
fn guard_catches_every_duckdb_case_and_collation_alias() {
    for bad in [
        "SELECT upper(x)",
        "SELECT UPPER (x)",
        "SELECT lower(x)",
        "SELECT ucase(x)",
        "SELECT LCASE(x)",
        "SELECT x ILIKE 'a'",
        "SELECT x NOT ILIKE 'a'",
        "SELECT x COLLATE NOCASE",
        "SELECT x COLLATE de",
        "SELECT x COLLATE \"en_US\"",
        "SELECT x ORDER BY y collate nocase",
        "SELECT x ~~* 'a%'",
        "SELECT x !~~* 'a%'",
        "SELECT x NOT ~~* 'a%'",
        "SELECT ilike_escape(x, 'a', '\\')",
        "SELECT not_ilike_escape(x, 'a', '\\')",
        "SELECT regexp_matches(x, 'abc', 'i')",
        "SELECT REGEXP_MATCHES (x, 'abc', 'gi')",
        "SELECT regexp_full_match(x, 'abc', 'i')",
        "SELECT regexp_replace(x, 'a,b', 'c', 'i')",
        "SELECT regexp_replace(x, 'a', 'c', 'gi')",
        "SELECT regexp_matches(lower_bound(x, 1), 'a', 'i')",
        "SELECT regexp_matches(x, '(?i)abc')",
    ] {
        assert!(duckdb_text_rule_use(bad).is_some(), "{bad}");
    }
    for ok in [
        "SELECT tl_to_upper(x), tl_to_lower(x), tl_fold(x), tl_sortkey(x)",
        "SELECT \"lower(x)\" FROM f1 WHERE y = 'ucase(z) collate'",
        "SELECT upper_bound, lowercase FROM f1",
        "SELECT x ~~ 'a%', x !~~ 'a%', x ~ 'a', x !~ 'a'",
        "SELECT regexp_matches(x, 'abc'), regexp_matches(x, 'abc', 'c')",
        "SELECT regexp_full_match(x, 'i'), regexp_matches(x, 'a', 's')",
        "SELECT regexp_replace(x, 'i', 'i'), regexp_replace(x, 'a', 'i', 'g')",
        "SELECT regexp_matches(x, '(?s)abc'), regexp_matches(x, '(?-i)abc')",
        "SELECT \"regexp_matches\" FROM f1 WHERE y = 'regexp_matches(x, a, i)'",
        "SELECT x FROM f1 WHERE y = 'a ~~* b'",
    ] {
        assert!(duckdb_text_rule_use(ok).is_none(), "{ok}");
    }
}

#[test]
fn guard_scans_count_and_group_sql_not_only_rows_sql() {
    let view = ViewState {
        groups: vec![GroupSpec("Name".into())],
        ..ViewState::default()
    };
    let good = do_plan(&view, &[], &[]);
    assert_no_duckdb_text_rules(&good, "clean plan");
    let tainted = |edit: fn(&mut Plan)| {
        let mut p = good.clone();
        edit(&mut p);
        std::panic::catch_unwind(|| assert_no_duckdb_text_rules(&p, "tainted")).is_err()
    };
    assert!(tainted(|p| p
        .count_sql
        .push_str(" WHERE ucase(\"Name\") = 'A'")));
    assert!(tainted(|p| p.group_sql[0].push_str(" COLLATE NOCASE")));
    assert!(tainted(|p| p.rows_sql.push_str(" , lcase(\"Name\")")));
}

#[test]
fn nothing_else_changes_for_non_text_schemas() {
    let schema = Schema::new(vec![ColumnDef::new("N", ColumnType::Int64)]);
    let p = plan(
        &sorted("N", SortDirection::Ascending),
        &PlanContext {
            file: FileId(1),
            generation: 1,
            schema: &schema,
            clock: Clock::new(now()),
            date_format: FMT,
            custom_sort: &[],
            sort_keys: &["N"],
        },
    )
    .unwrap();
    assert_eq!(
        p.rows_sql,
        "SELECT line FROM f1 ORDER BY \"N\" ASC NULLS FIRST, line"
    );
    assert!(p.materialize.is_empty());
}
