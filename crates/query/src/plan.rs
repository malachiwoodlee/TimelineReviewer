//! View planner (SPEC §3.4.2, §3.6): `ViewState` → SQL plus matcher specs.
//!
//! The plan reads `f<id>` (one table per file, `line UINTEGER` first). Search and display-text
//! column filters are never SQL `contains`: they become a [`MatcherSpec`] the engine runs in
//! Rust, and the SQL reaches the hits through `SEMI JOIN s<id>_g<gen> USING (line)`. The engine fills
//! the TEMP table `s<id>_g<gen>(line UINTEGER)` from the spec before running the SQL. Tag filters use
//! `SEMI JOIN t<id> USING (line)`.
//!
//! `hits[0]` is the primary table `s<id>_g<gen>` when present: the AND of the Filter-mode find query and
//! every top-level conjunct of the filter that is a display-text comparison. A display-text
//! comparison nested under an `Or`/`Not` that also holds SQL terms can't join that way; it gets
//! its own table `s<id>_g<gen>_<k>` and the SQL tests `line IN (SELECT line FROM s<id>_<k>)`.
//! Find in either mode produces `highlight` (a spec for the matched spans, no SQL); Highlight
//! mode adds nothing else, so every row stays.
//!
//! Literals are prepared-statement parameters, not SQL text: every query in a [`Plan`] takes the
//! same `Plan::params` (`$1..$n`), and `Plan::duck_params` converts them for DuckDB. Text
//! columns sort by `tl_sortkey` (the `collate` rule), or by the store's materialized `__sk_<column>`
//! when `PlanContext::sort_keys` names it, `Meta` sorts by `tl_meta_int` (G-05); both
//! come from `udf::register_functions`, which the store runs on every connection.

use crate::find::find_expr;
use crate::matcher::{MatchExpr, MatcherSpec, SpecBuilder};
use crate::schema::{Clock, Schema};
use crate::sql::{SqlCtx, finalize_params, is_match_only, match_expr};
use std::fmt;
use timeline_reviewer_core::{
    ColumnType, FileId, FilterNode, FindMode, SortDirection, Value, ViewState,
};

/// Why a view cannot become SQL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    /// A column the view uses has a NUL character in its name; SQL identifiers cannot hold one.
    NulInIdentifier(String),
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlanError::NulInIdentifier(name) => write!(
                f,
                "column name {name:?} contains a NUL character and cannot be used in a filter, sort, or group"
            ),
        }
    }
}

impl std::error::Error for PlanError {}

pub struct PlanContext<'a> {
    pub file: FileId,
    /// View generation: hit tables are per generation, `s<id>_g<generation>`.
    pub generation: u64,
    pub schema: &'a Schema,
    pub clock: Clock,
    /// The tab's display format, fixed when the tab opens (Z-01, X9), not the live setting:
    /// Ticks alphabets follow it, and the engine must format timestamps with the same string.
    pub date_format: &'a str,
    /// Columns whose layout `SortMode` is Custom (the mactime `Meta` column, G-05). They sort
    /// by the integer before the first `-`.
    pub custom_sort: &'a [&'a str],
    /// Text columns whose sort key is already materialized in the store (`__sk_<column>`, see
    /// `Conn::ensure_sort_key`). The plan orders by that column instead of `tl_sortkey(column)`.
    /// The engine fills it from `Conn::sort_key_column`; names compare ignoring case.
    pub sort_keys: &'a [&'a str],
}

/// Prefix of a materialized sort-key column. Equal to `timeline_reviewer_store::SORT_KEY_PREFIX`
/// (a test pins it; this crate does not depend on the store).
pub const SORT_KEY_PREFIX: &str = "__sk_";

/// A TEMP table of hit lines the engine must fill before running the SQL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HitSet {
    /// `s<fileID>_g<generation>` or `s<fileID>_g<generation>_<k>`.
    pub table: String,
    pub spec: MatcherSpec,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// `SELECT line ...` in view order: group columns, then sort keys, then `line`.
    pub rows_sql: String,
    pub count_sql: String,
    /// One query per group level (prefix of the group columns): key columns and `n`.
    pub group_sql: Vec<String>,
    /// Text columns the plan sorts or groups by through `tl_sortkey(column)` because no
    /// materialized key is in `PlanContext::sort_keys`. The engine may call
    /// `Conn::ensure_sort_key` for each (it is one pass over the column, then cached for the
    /// file) and plan again with `sort_keys` filled in; the plan is correct either way.
    pub materialize: Vec<String>,
    pub hits: Vec<HitSet>,
    pub highlight: Option<MatcherSpec>,
    pub warnings: Vec<String>,
    /// Values for `$1..$n`, the same for `rows_sql`, `count_sql`, and every `group_sql` query.
    pub params: Vec<Value>,
}

impl Plan {
    /// `params` as DuckDB values, ready for `stmt.query(duckdb::params_from_iter(...))`.
    pub fn duck_params(&self) -> Vec<duckdb::types::Value> {
        use duckdb::types::Value as D;
        self.params
            .iter()
            .map(|v| match v {
                Value::Null => D::Null,
                Value::Text(s) => D::Text(s.clone()),
                Value::Int64(n) => D::BigInt(*n),
                Value::UInt64(n) => D::UBigInt(*n),
                Value::Double(d) => D::Double(*d),
                Value::Bool(b) => D::Boolean(*b),
                Value::Ticks(t) => D::BigInt(t.0),
                Value::Duration(t) => D::BigInt(*t),
            })
            .collect()
    }
}

/// G-05 : the integer before the first `-` (the whole text if none), parsed like
/// `Int32.TryParse` (`tl_meta_int`, the `numparse` rule). Rows where it parses sort by that
/// integer, and equal integers compare equal (no text tie-break). Rows where it doesn't parse
/// follow, in default text order (`tl_sortkey`).
fn meta_items(col: &str, dir: SortDirection) -> Vec<String> {
    let text = format!("CAST({col} AS VARCHAR)");
    let int = format!("tl_meta_int({text})");
    let d = match dir {
        SortDirection::Ascending => "ASC NULLS FIRST",
        SortDirection::Descending => "DESC NULLS LAST",
    };
    vec![
        match dir {
            SortDirection::Ascending => format!("{int} ASC NULLS LAST"),
            SortDirection::Descending => format!("{int} DESC NULLS LAST"),
        },
        format!("CASE WHEN {int} IS NULL THEN tl_sortkey({text}) END {d}"),
    ]
}

/// A sort or group column.
#[derive(Clone)]
struct Col {
    /// Quoted SQL identifier (or `line`).
    sql: String,
    text: bool,
    /// The column's own name, for text columns (what `Plan::materialize` reports).
    name: String,
    /// Quoted identifier of the materialized sort-key column, when the store has one.
    sort_key: Option<String>,
}

impl Col {
    /// The expression that orders it: text sorts by collation key, from the materialized
    /// column when there is one.
    fn key(&self) -> String {
        match (self.text, &self.sort_key) {
            (true, Some(sk)) => sk.clone(),
            (true, None) => format!("tl_sortkey({})", self.sql),
            (false, _) => self.sql.clone(),
        }
    }
}

fn order_item(c: &Col, dir: SortDirection) -> String {
    let d = match dir {
        SortDirection::Ascending => "ASC NULLS FIRST",
        SortDirection::Descending => "DESC NULLS LAST",
    };
    format!("{} {d}", c.key())
}

/// Order items for a group column. Values whose collation keys tie but differ still form
/// separate groups, so the raw value breaks the tie and keeps each group's rows together.
fn group_order_items(c: &Col, dir: SortDirection) -> Vec<String> {
    let mut v = vec![order_item(c, dir)];
    if c.text {
        v.push(order_item(
            &Col {
                sql: c.sql.clone(),
                text: false,
                name: String::new(),
                sort_key: None,
            },
            dir,
        ));
    }
    v
}

/// Resolves a sort/group field to its SQL column.
fn resolve(cx: &SqlCtx, field: &str, sort_keys: &[&str]) -> Option<Col> {
    if let Some(i) = cx.schema.find(field) {
        let def = &cx.schema.columns[i];
        let text = def.ty == ColumnType::Text;
        let sort_key = (text && sort_keys.iter().any(|k| k.eq_ignore_ascii_case(&def.name)))
            .then(|| cx.ident(&format!("{SORT_KEY_PREFIX}{}", def.name)));
        return Some(Col {
            sql: cx.ident(&def.name),
            text,
            name: def.name.clone(),
            sort_key,
        });
    }
    // Line and Tag are not schema columns. (The page-column spellings `__line`/`__tag` are
    // mapped to these names once, where the engine takes a view; see `engine::view::resolve_view`.)
    let sql = if field.eq_ignore_ascii_case("line") {
        "line".to_string()
    } else if field.eq_ignore_ascii_case("tag") {
        format!("(line IN (SELECT line FROM t{}))", cx.file)
    } else {
        return None;
    };
    Some(Col {
        sql,
        text: false,
        name: String::new(),
        sort_key: None,
    })
}

pub fn plan(view: &ViewState, cx: &PlanContext) -> Result<Plan, PlanError> {
    let id = cx.file.0;
    let schema = cx.schema;
    let hit_base = format!("s{id}_g{}", cx.generation); // = timeline_reviewer_store::hit_table
    let sql_ctx = SqlCtx::new(schema, id, cx.clock, cx.date_format, hit_base.clone());
    let mut warnings = Vec::new();

    // Matcher side: top-level display-text conjuncts and the Filter-mode find query.
    let mut builder = SpecBuilder::new(schema, cx.date_format);
    let mut exprs: Vec<MatchExpr> = Vec::new();
    let mut where_terms: Vec<String> = Vec::new();
    if let Some(filter) = &view.filter {
        let conjuncts: Vec<&FilterNode> = match filter {
            FilterNode::And { children } if children.len() > 1 => children.iter().collect(),
            other => vec![other],
        };
        for c in conjuncts {
            if is_match_only(c, schema) {
                exprs.push(match_expr(c, schema, &mut builder));
            } else {
                where_terms.push(sql_ctx.pred(c));
            }
        }
    }
    let mut highlight = None;
    if let Some(find) = &view.find {
        match find.mode {
            FindMode::Filter => {
                if let Some(e) = find_expr(find, schema, &mut builder) {
                    exprs.push(e);
                }
            }
            FindMode::Highlight => {}
        }
        // Both modes mark the matched text (S-14): Filter keeps only matching rows and still
        // highlights the matched span in them.
        let mut hb = SpecBuilder::new(schema, cx.date_format);
        if let Some(e) = find_expr(find, schema, &mut hb) {
            highlight = Some(hb.finish(e));
        }
    }
    let mut hits = Vec::new();
    if !exprs.is_empty() {
        let expr = if exprs.len() == 1 {
            exprs.remove(0)
        } else {
            MatchExpr::And(exprs)
        };
        hits.push(HitSet {
            table: hit_base.clone(),
            spec: builder.finish(expr),
        });
    }
    hits.extend(sql_ctx.nested.borrow().iter().map(|(t, s)| HitSet {
        table: t.clone(),
        spec: s.clone(),
    }));

    // FROM / WHERE.
    let mut from = format!("f{id}");
    if !hits.is_empty() && hits[0].table == hit_base {
        from.push_str(&format!(" SEMI JOIN {hit_base} USING (line)"));
    }
    if view.tagged_only {
        from.push_str(&format!(" SEMI JOIN t{id} USING (line)"));
    }
    let where_sql = if where_terms.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", where_terms.join(" AND "))
    };

    // Grouping and sorting.
    let sort_dir = |field: &str| {
        view.sort
            .iter()
            .find(|s| s.field.eq_ignore_ascii_case(field))
            .map(|s| s.direction)
    };
    let mut keys: Vec<(Col, SortDirection, bool, bool)> = Vec::new(); // (col, dir, custom, group)
    let mut group_cols: Vec<(Col, SortDirection)> = Vec::new();
    for g in &view.groups {
        match resolve(&sql_ctx, &g.0, cx.sort_keys) {
            Some(col) => {
                let dir = sort_dir(&g.0).unwrap_or(SortDirection::Ascending);
                if !group_cols.iter().any(|(c, _)| c.sql == col.sql) {
                    group_cols.push((col.clone(), dir));
                    keys.push((col, dir, false, true));
                }
            }
            None => warnings.push(format!("unknown group column [{}] ignored", g.0)),
        }
    }
    for s in &view.sort {
        match resolve(&sql_ctx, &s.field, cx.sort_keys) {
            Some(col) => {
                if !keys.iter().any(|(c, ..)| c.sql == col.sql) {
                    let custom = cx
                        .custom_sort
                        .iter()
                        .any(|n| n.eq_ignore_ascii_case(&s.field));
                    keys.push((col, s.direction, custom, false));
                }
            }
            None => warnings.push(format!("unknown sort column [{}] ignored", s.field)),
        }
    }
    // Text keys that sort through the function: the engine may materialize them (not the
    // `Meta` custom sort, which orders by its integer, nor the raw-value group tie-break).
    let mut materialize: Vec<String> = Vec::new();
    for (c, _, custom, _) in &keys {
        if c.text && !custom && c.sort_key.is_none() && !materialize.contains(&c.name) {
            materialize.push(c.name.clone());
        }
    }
    // Sort by Summary: a level ordered by its Count summary. The count is that of the group
    // (the prefix of group columns through this level), so each row carries it as a window.
    let summary_of = |c: &Col| {
        view.group_summary_sort
            .iter()
            .find(|s| s.field.eq_ignore_ascii_case(&c.name))
            .map(|s| s.direction)
    };
    // `grouped_at`: the level of the grouped query the items order, whose own level counts with
    // `count(*)` and whose parents sum it.
    let group_items = |j: usize, grouped_at: Option<usize>| -> Vec<String> {
        let (c, d) = &group_cols[j];
        let mut items = Vec::new();
        if let Some(sd) = summary_of(c) {
            let part: Vec<&str> = group_cols[..=j]
                .iter()
                .map(|(g, _)| g.sql.as_str())
                .collect();
            let count = match grouped_at {
                Some(k) if k == j => "count(*)".to_string(),
                Some(_) => format!("sum(count(*)) OVER (PARTITION BY {})", part.join(", ")),
                None => format!("count(*) OVER (PARTITION BY {})", part.join(", ")),
            };
            let dir = match sd {
                SortDirection::Ascending => "ASC",
                SortDirection::Descending => "DESC",
            };
            items.push(format!("{count} {dir}"));
        }
        items.extend(group_order_items(c, *d));
        items
    };
    let mut group_at = 0usize;
    let mut order: Vec<String> = keys
        .iter()
        .flat_map(|(c, d, custom, group)| {
            if *custom {
                meta_items(&c.sql, *d)
            } else if *group {
                group_at += 1;
                group_items(group_at - 1, None)
            } else {
                vec![order_item(c, *d)]
            }
        })
        .collect();
    order.push("line".to_string());

    if let Some(bad) = sql_ctx.bad_idents.borrow().first() {
        return Err(PlanError::NulInIdentifier(bad.clone()));
    }

    // Literals become `$1..$n`, numbered by first use in the WHERE clause (the only place they
    // appear), and every query below carries the same clause.
    let (where_sql, params) = finalize_params(&where_sql, &sql_ctx.params.borrow());

    let rows_sql = format!(
        "SELECT line FROM {from}{where_sql} ORDER BY {}",
        order.join(", ")
    );
    let count_sql = format!("SELECT count(*) FROM {from}{where_sql}");
    let group_sql = (1..=group_cols.len())
        .map(|k| {
            let cols: Vec<&str> = group_cols[..k]
                .iter()
                .map(|(c, _)| c.sql.as_str())
                .collect();
            let ord: Vec<String> = (0..k).flat_map(|j| group_items(j, Some(k - 1))).collect();
            // ORDER BY may use a materialized `__sk_<col>`, so it must be grouped too.
            let group_by: Vec<String> = group_cols[..k]
                .iter()
                .flat_map(|(c, _)| std::iter::once(c.sql.clone()).chain(c.sort_key.clone()))
                .collect();
            format!(
                "SELECT {0}, count(*) AS n FROM {from}{where_sql} GROUP BY {1} ORDER BY {2}",
                cols.join(", "),
                group_by.join(", "),
                ord.join(", ")
            )
        })
        .collect();

    warnings.extend(sql_ctx.warnings.borrow().iter().cloned());
    Ok(Plan {
        rows_sql,
        count_sql,
        group_sql,
        materialize,
        hits,
        highlight,
        warnings,
        params,
    })
}
