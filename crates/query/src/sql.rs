//! SQL compiler for DuckDB filtering (SPEC §3.6.1). One `FilterNode` in, one boolean SQL
//! expression out. Predicates are two-valued: a comparison on a NULL cell is false, so `Not`
//! of it is true (`coalesce(..., FALSE)` at every predicate leaf). That holds for the display
//! text comparison `[C] <> '5'` too: it is a comparison, so a NULL cell makes it false (UNVERIFIED
//! against DevExpress, Q8). The Rust evaluator in `eval` follows the same rules; the conformance
//! suite checks that.
//!
//! Literals never appear in the SQL text. Each text, number, and tick literal becomes a numbered
//! prepared-statement parameter (`$1`, `$2`, ...; the same value can be used more than once),
//! and `Plan::params` holds the values in order. Identifiers go through `quote_ident`, which
//! doubles embedded double quotes; an identifier with a NUL character is a `PlanError`.
//! Case-insensitive comparison, Like, Contains, StartsWith, EndsWith, and the Upper and Lower
//! functions call the `tl_*` functions from `udf`, never DuckDB's own `upper`, `lower`, or
//! `ILIKE`.
//!
//! Display-text filters on typed columns (`Contains([Time], '2024')`, `[Time] = '2024-01'`,
//! `[Time] Like '2024%'`) are not SQL: the compiler registers a matcher spec and emits
//! `(line IN (SELECT line FROM s<fileID>_g<gen>_<k>))`. The planner lifts top-level conjuncts of
//! this kind into the single `s<fileID>` semi-join instead (see `plan`).

use crate::funcs::{self, Sx, Ty, compile_call};
use crate::matcher::{MatchExpr, MatcherSpec, SpecBuilder, Target, TermMode};
use crate::schema::{Clock, Schema};
use std::cell::RefCell;
use timeline_reviewer_core::{ArithOp, ColumnType, CompareOp, FilterNode, Ticks, Value};

/// Double-quotes an identifier, doubling embedded double quotes. NUL characters cannot be
/// quoted: callers go through [`SqlCtx::ident`], which records them as errors.
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Marker the compiler puts around a parameter number before `finalize_params` renumbers it.
/// NUL never appears anywhere else in the SQL (identifiers with NUL are rejected, literals are
/// bound), so the marker cannot collide with a column name.
const MARK: char = '\0';

/// Rewrites the compiler's parameter markers into dense `$1..$n` in order of first use, and
/// returns the matching parameter values. Parameters the final SQL does not use (a branch the
/// compiler dropped) are left out, because DuckDB needs every `$n` from 1 to n to appear.
pub fn finalize_params(sql: &str, params: &[Value]) -> (String, Vec<Value>) {
    let mut out = String::with_capacity(sql.len());
    let mut used: Vec<usize> = Vec::new();
    let mut rest = sql;
    while let Some(i) = rest.find(MARK) {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let end = tail.find(MARK).expect("unterminated parameter marker");
        let k: usize = tail[..end].parse().expect("parameter marker number");
        let n = used.iter().position(|&u| u == k).unwrap_or_else(|| {
            used.push(k);
            used.len() - 1
        });
        out.push_str(&format!("${}", n + 1));
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    (out, used.iter().map(|&k| params[k].clone()).collect())
}

pub fn ty_of(ct: ColumnType) -> Ty {
    match ct {
        ColumnType::Text => Ty::Text,
        ColumnType::Int64 => Ty::Int,
        ColumnType::UInt64 => Ty::UInt,
        ColumnType::Double => Ty::Dbl,
        ColumnType::Bool => Ty::Bool,
        ColumnType::Ticks => Ty::Ticks,
        ColumnType::Duration => Ty::Dur,
    }
}

/// A display-text leaf: a text comparison against a typed (non-Text) schema column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayLeaf {
    pub column: usize,
    pub mode: TermMode,
    pub text: String,
    /// `<>` (the leaf is a `Not` around the match).
    pub negate: bool,
}

/// Detects `Contains/StartsWith/EndsWith([typed], 'text')`, `[typed] =/<> 'text'`, and
/// `[typed] Like 'pattern'`.
pub fn display_leaf(node: &FilterNode, schema: &Schema) -> Option<DisplayLeaf> {
    let typed_col = |n: &FilterNode| -> Option<usize> {
        if let FilterNode::Column { name } = n {
            let i = schema.find(name)?;
            (schema.columns[i].ty != ColumnType::Text).then_some(i)
        } else {
            None
        }
    };
    let text_lit = |n: &FilterNode| -> Option<String> {
        if let FilterNode::Literal {
            value: Value::Text(t),
        } = n
        {
            Some(t.clone())
        } else {
            None
        }
    };
    match node {
        FilterNode::Function { name, args } if args.len() == 2 => {
            let mode = match name.to_ascii_lowercase().as_str() {
                "contains" => TermMode::Contains,
                "startswith" => TermMode::StartsWith,
                "endswith" => TermMode::EndsWith,
                _ => return None,
            };
            Some(DisplayLeaf {
                column: typed_col(&args[0])?,
                mode,
                text: text_lit(&args[1])?,
                negate: false,
            })
        }
        FilterNode::Compare { cmp, left, right }
            if matches!(cmp, CompareOp::Eq | CompareOp::Ne) =>
        {
            Some(DisplayLeaf {
                column: typed_col(left)?,
                mode: TermMode::Equals,
                text: text_lit(right)?,
                negate: *cmp == CompareOp::Ne,
            })
        }
        FilterNode::Like { operand, pattern } => Some(DisplayLeaf {
            column: typed_col(operand)?,
            mode: TermMode::Like,
            text: text_lit(pattern)?,
            negate: false,
        }),
        _ => None,
    }
}

/// True when every leaf of the tree is a display-text leaf (so the engine can evaluate the
/// whole tree itself).
pub fn is_match_only(node: &FilterNode, schema: &Schema) -> bool {
    if display_leaf(node, schema).is_some() {
        return true;
    }
    match node {
        FilterNode::And { children } | FilterNode::Or { children } => {
            !children.is_empty() && children.iter().all(|c| is_match_only(c, schema))
        }
        FilterNode::Not { child } => is_match_only(child, schema),
        _ => false,
    }
}

/// Builds the match expression for a tree that passed `is_match_only`.
pub fn match_expr(node: &FilterNode, schema: &Schema, b: &mut SpecBuilder) -> MatchExpr {
    if let Some(l) = display_leaf(node, schema) {
        let term = b.term(&l.text, l.mode, Target::Column(l.column));
        return if l.negate {
            MatchExpr::Ne(term)
        } else {
            MatchExpr::Term(term)
        };
    }
    match node {
        FilterNode::And { children } => {
            MatchExpr::And(children.iter().map(|c| match_expr(c, schema, b)).collect())
        }
        FilterNode::Or { children } => {
            MatchExpr::Or(children.iter().map(|c| match_expr(c, schema, b)).collect())
        }
        FilterNode::Not { child } => MatchExpr::Not(Box::new(match_expr(child, schema, b))),
        _ => MatchExpr::True,
    }
}

pub struct SqlCtx<'a> {
    pub schema: &'a Schema,
    pub file: u64,
    pub clock: Clock,
    pub date_format: &'a str,
    /// Hit-table base `s<id>_g<generation>`; nested leaves append `_<k>`.
    pub hit_base: String,
    pub warnings: RefCell<Vec<String>>,
    /// Nested display-text leaves: (hit table name, spec).
    pub nested: RefCell<Vec<(String, MatcherSpec)>>,
    /// Literal values bound as parameters; the SQL holds `MARK k MARK` markers (see
    /// `finalize_params`).
    pub params: RefCell<Vec<Value>>,
    /// Identifiers that cannot be quoted (they contain NUL).
    pub bad_idents: RefCell<Vec<String>>,
}

fn cmp_sql(op: CompareOp) -> &'static str {
    match op {
        CompareOp::Eq => "=",
        CompareOp::Ne => "<>",
        CompareOp::Lt => "<",
        CompareOp::Le => "<=",
        CompareOp::Gt => ">",
        CompareOp::Ge => ">=",
    }
}

pub(crate) fn unify(a: Ty, b: Ty) -> Option<Ty> {
    use Ty::*;
    if a == b {
        return Some(a);
    }
    match (a, b) {
        (Null, x) | (x, Null) => Some(x),
        (x, y) if x.is_num() && y.is_num() => Some(Dbl),
        _ => None,
    }
}

fn cast_to(sx: &Sx, ty: Ty) -> String {
    if sx.ty == ty || sx.ty == Ty::Null {
        sx.sql.clone()
    } else {
        format!("CAST({} AS {})", sx.sql, ty.sql_name())
    }
}

impl<'a> SqlCtx<'a> {
    pub fn new(
        schema: &'a Schema,
        file: u64,
        clock: Clock,
        date_format: &'a str,
        hit_base: String,
    ) -> Self {
        Self {
            schema,
            file,
            clock,
            date_format,
            hit_base,
            warnings: RefCell::new(Vec::new()),
            nested: RefCell::new(Vec::new()),
            params: RefCell::new(Vec::new()),
            bad_idents: RefCell::new(Vec::new()),
        }
    }

    /// The quoted identifier for a column; a NUL in the name is recorded as an error.
    pub fn ident(&self, name: &str) -> String {
        if name.contains('\0') {
            let mut bad = self.bad_idents.borrow_mut();
            if !bad.iter().any(|b| b == name) {
                bad.push(name.to_string());
            }
        }
        quote_ident(name)
    }

    /// A bound literal: `CAST(<marker> AS ty)`.
    fn bind(&self, v: Value, ty: &str) -> String {
        let mut p = self.params.borrow_mut();
        p.push(v);
        format!("CAST({MARK}{}{MARK} AS {ty})", p.len() - 1)
    }

    fn warn(&self, msg: String) {
        let mut w = self.warnings.borrow_mut();
        if !w.contains(&msg) {
            w.push(msg);
        }
    }

    fn column(&self, name: &str) -> Sx {
        if let Some(i) = self.schema.find(name) {
            let def = &self.schema.columns[i];
            return Sx::new(self.ident(&def.name), ty_of(def.ty));
        }
        match name.to_lowercase().as_str() {
            "line" => Sx::new("CAST(line AS BIGINT)", Ty::Int),
            "tag" => Sx::new(
                format!("(line IN (SELECT line FROM t{}))", self.file),
                Ty::Bool,
            ),
            _ => {
                self.warn(format!("unknown column [{name}]: compares as NULL"));
                Sx::null()
            }
        }
    }

    fn literal(&self, v: &Value) -> Sx {
        match v {
            Value::Null => Sx::null(),
            Value::Text(_) => Sx::new(self.bind(v.clone(), "VARCHAR"), Ty::Text),
            Value::Int64(_) => Sx::new(self.bind(v.clone(), "BIGINT"), Ty::Int),
            Value::UInt64(_) => Sx::new(self.bind(v.clone(), "UBIGINT"), Ty::UInt),
            Value::Double(_) => Sx::new(self.bind(v.clone(), "DOUBLE"), Ty::Dbl),
            Value::Bool(b) => Sx::new(if *b { "TRUE" } else { "FALSE" }, Ty::Bool),
            Value::Ticks(Ticks(_)) => Sx::new(self.bind(v.clone(), "BIGINT"), Ty::Ticks),
            Value::Duration(_) => Sx::new(self.bind(v.clone(), "BIGINT"), Ty::Dur),
        }
    }

    fn leaf_hits(&self, leaf: &DisplayLeaf) -> String {
        let mut b = SpecBuilder::new(self.schema, self.date_format);
        let t = b.term(&leaf.text, leaf.mode, Target::Column(leaf.column));
        let spec = b.finish(MatchExpr::Term(t));
        let mut nested = self.nested.borrow_mut();
        let table = format!("{}_{}", self.hit_base, nested.len() + 1);
        nested.push((table.clone(), spec));
        let inn = format!("(line IN (SELECT line FROM {table}))");
        if leaf.negate {
            // `<>` is a comparison: a NULL cell makes it false, not true.
            let cell = self.ident(&self.schema.columns[leaf.column].name);
            format!("(NOT {inn} AND {cell} IS NOT NULL)")
        } else {
            inn
        }
    }

    /// A two-valued boolean SQL expression.
    pub fn pred(&self, node: &FilterNode) -> String {
        if let Some(leaf) = display_leaf(node, self.schema) {
            return self.leaf_hits(&leaf);
        }
        match node {
            FilterNode::And { children } => self.join(children, "AND", "TRUE"),
            FilterNode::Or { children } => self.join(children, "OR", "FALSE"),
            FilterNode::Not { child } => format!("(NOT {})", self.pred(child)),
            FilterNode::Compare { cmp, left, right } => self.compare(*cmp, left, right),
            FilterNode::In { operand, values } => {
                let a = self.value(operand);
                let parts: Vec<String> = values
                    .iter()
                    .map(|v| self.cmp_sx(CompareOp::Eq, &a, &self.value(v)))
                    .collect();
                if parts.is_empty() {
                    "FALSE".into()
                } else {
                    format!("({})", parts.join(" OR "))
                }
            }
            FilterNode::Between { operand, low, high } => {
                let a = self.value(operand);
                format!(
                    "({} AND {})",
                    self.cmp_sx(CompareOp::Ge, &a, &self.value(low)),
                    self.cmp_sx(CompareOp::Le, &a, &self.value(high))
                )
            }
            FilterNode::Like { operand, pattern } => {
                let (a, p) = (self.value(operand), self.value(pattern));
                if a.ty == Ty::Text && p.ty == Ty::Text {
                    format!("coalesce(tl_like({}, {}), FALSE)", a.sql, p.sql)
                } else {
                    "FALSE".into()
                }
            }
            FilterNode::IsNull { operand } => format!("({} IS NULL)", self.value(operand).sql),
            FilterNode::Unsupported { text } => {
                self.warn(format!("unsupported expression `{text}` matches nothing"));
                "FALSE".into()
            }
            other => {
                let v = self.value(other);
                if v.ty == Ty::Bool {
                    format!("coalesce({}, FALSE)", v.sql)
                } else {
                    "FALSE".into()
                }
            }
        }
    }

    fn join(&self, children: &[FilterNode], op: &str, empty: &str) -> String {
        match children {
            [] => empty.into(),
            [one] => self.pred(one),
            _ => format!(
                "({})",
                children
                    .iter()
                    .map(|c| self.pred(c))
                    .collect::<Vec<_>>()
                    .join(&format!(" {op} "))
            ),
        }
    }

    fn compare(&self, cmp: CompareOp, l: &FilterNode, r: &FilterNode) -> String {
        let null_lit = |n: &FilterNode| matches!(n, FilterNode::Literal { value: Value::Null });
        if matches!(cmp, CompareOp::Eq | CompareOp::Ne) && (null_lit(l) || null_lit(r)) {
            let other = if null_lit(l) { r } else { l };
            let is_null = format!("({} IS NULL)", self.value(other).sql);
            return if cmp == CompareOp::Eq {
                is_null
            } else {
                format!("(NOT {is_null})")
            };
        }
        self.cmp_sx(cmp, &self.value(l), &self.value(r))
    }

    fn cmp_sx(&self, cmp: CompareOp, a: &Sx, b: &Sx) -> String {
        let op = cmp_sql(cmp);
        let ok = match (a.ty, b.ty) {
            (Ty::Text, Ty::Text) => {
                return format!(
                    "coalesce(tl_fold({}) {op} tl_fold({}), FALSE)",
                    a.sql, b.sql
                );
            }
            (x, y) if x.is_num() && y.is_num() => true,
            (x, y) => x == y && x != Ty::Null,
        };
        if ok {
            format!("coalesce({} {op} {}, FALSE)", a.sql, b.sql)
        } else {
            "FALSE".into()
        }
    }

    /// A value expression with its static type.
    pub fn value(&self, node: &FilterNode) -> Sx {
        if let Some(leaf) = display_leaf(node, self.schema) {
            return Sx::new(self.leaf_hits(&leaf), Ty::Bool);
        }
        match node {
            FilterNode::Literal { value } => self.literal(value),
            FilterNode::Column { name } => self.column(name),
            FilterNode::And { .. }
            | FilterNode::Or { .. }
            | FilterNode::Not { .. }
            | FilterNode::Compare { .. }
            | FilterNode::In { .. }
            | FilterNode::Between { .. }
            | FilterNode::Like { .. }
            | FilterNode::IsNull { .. } => Sx::new(self.pred(node), Ty::Bool),
            FilterNode::Arithmetic { arith, left, right } => {
                self.arith(*arith, &self.value(left), &self.value(right))
            }
            FilterNode::Function { name, args } => self.function(&name.to_ascii_lowercase(), args),
            FilterNode::Unsupported { text } => {
                self.warn(format!("unsupported expression `{text}` matches nothing"));
                Sx::null()
            }
        }
    }

    fn arith(&self, op: ArithOp, a: &Sx, b: &Sx) -> Sx {
        use Ty::*;
        let sym = match op {
            ArithOp::Add => "+",
            ArithOp::Sub => "-",
            ArithOp::Mul => "*",
            ArithOp::Div => "/",
            ArithOp::Mod => "%",
        };
        match (a.ty, b.ty) {
            (Text, Text) if op == ArithOp::Add => {
                Sx::new(format!("({} || {})", a.sql, b.sql), Text)
            }
            (x, y) if x.is_num() && y.is_num() => {
                let t = if x == y && x != Dbl { x } else { Dbl };
                if t == Dbl {
                    let (l, r) = (cast_to(a, Dbl), cast_to(b, Dbl));
                    return match op {
                        ArithOp::Div | ArithOp::Mod => Sx::new(
                            format!("CASE WHEN {r} = 0 THEN NULL ELSE ({l} {sym} {r}) END"),
                            Dbl,
                        ),
                        _ => Sx::new(format!("({l} {sym} {r})"), Dbl),
                    };
                }
                match op {
                    ArithOp::Div => Sx::new(
                        format!(
                            "CASE WHEN {1} = 0 THEN NULL ELSE try({0} // {1}) END",
                            a.sql, b.sql
                        ),
                        t,
                    ),
                    ArithOp::Mod => Sx::new(
                        format!(
                            "CASE WHEN {1} = 0 THEN NULL ELSE try({0} % {1}) END",
                            a.sql, b.sql
                        ),
                        t,
                    ),
                    _ => Sx::new(format!("try({} {sym} {})", a.sql, b.sql), t),
                }
            }
            (Null, _) | (_, Null) => Sx::null(),
            _ => Sx::null(),
        }
    }

    fn function(&self, name: &str, args: &[FilterNode]) -> Sx {
        match (name, args.len()) {
            ("iif", n) if n >= 3 && n % 2 == 1 => {
                let conds: Vec<String> = args[..n - 1]
                    .iter()
                    .step_by(2)
                    .map(|c| self.pred(c))
                    .collect();
                let vals: Vec<Sx> = args[..n - 1]
                    .iter()
                    .skip(1)
                    .step_by(2)
                    .chain(std::iter::once(&args[n - 1]))
                    .map(|v| self.value(v))
                    .collect();
                let Some(ty) = vals.iter().try_fold(Ty::Null, |acc, v| unify(acc, v.ty)) else {
                    return Sx::null();
                };
                let mut sql = String::from("CASE");
                for (i, c) in conds.iter().enumerate() {
                    sql.push_str(&format!(" WHEN {c} THEN {}", cast_to(&vals[i], ty)));
                }
                sql.push_str(&format!(" ELSE {} END", cast_to(&vals[vals.len() - 1], ty)));
                Sx::new(sql, ty)
            }
            ("isnull", 1) => Sx::new(format!("({} IS NULL)", self.value(&args[0]).sql), Ty::Bool),
            ("isnull", 2) => {
                let (a, b) = (self.value(&args[0]), self.value(&args[1]));
                match unify(a.ty, b.ty) {
                    Some(ty) => Sx::new(
                        format!("coalesce({}, {})", cast_to(&a, ty), cast_to(&b, ty)),
                        ty,
                    ),
                    None => Sx::null(),
                }
            }
            _ => {
                let a: Vec<Sx> = args.iter().map(|x| self.value(x)).collect();
                if !funcs::is_supported(name) {
                    return Sx::null();
                }
                compile_call(name, &a, &self.clock)
            }
        }
    }
}
