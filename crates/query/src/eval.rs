//! Rust evaluator for the criteria language: format rules and highlights while pages are built
//! (SPEC §3.6.1), and the reference the SQL compiler is checked against.
//!
//! Semantics mirror `sql` exactly: two-valued predicates (a NULL comparison is false, `<>` on a
//! NULL cell included), text comparisons ignore case (`fold`, the .NET OrdinalIgnoreCase rule
//! the SQL reaches through `tl_fold`), mismatched types compare false and make function calls
//! NULL, `= null` means `Is Null`.

use crate::fold;
use crate::funcs::{self, Ty, eval_call};
use crate::matcher::{MatchTerm, term_matches};
use crate::schema::{Clock, Schema};
use crate::sql::{SqlCtx, display_leaf, unify};
use std::cmp::Ordering;
use timeline_reviewer_core::{ArithOp, CompareOp, FilterNode, Ticks, Value};

/// One record for evaluation: typed values in schema order, the Line number, and tag state.
pub struct Row<'a> {
    pub values: &'a [Value],
    pub line: u32,
    pub tagged: bool,
}

/// Display text of a typed cell, for display-text filters on typed columns. The engine passes
/// its page-builder formatter; this default covers numbers and booleans and returns `None` for
/// timestamps and durations (their text depends on the display format).
pub fn default_display(v: &Value) -> Option<String> {
    match v {
        Value::Null | Value::Ticks(_) | Value::Duration(_) => None,
        Value::Text(s) => Some(s.clone()),
        Value::Int64(n) => Some(n.to_string()),
        Value::UInt64(n) => Some(n.to_string()),
        Value::Double(d) => Some(format!("{d}")),
        Value::Bool(true) => Some("True".into()),
        Value::Bool(false) => Some("False".into()),
    }
}

pub struct Evaluator<'a> {
    pub schema: &'a Schema,
    pub clock: Clock,
    pub display: &'a dyn Fn(&Value) -> Option<String>,
}

fn cmp_f64(a: f64, b: f64) -> Ordering {
    // DuckDB ordering: NaN equals NaN and sorts above everything else.
    match (a.is_nan(), b.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
    }
}

/// Total comparison for comparable values; `None` when the types don't compare.
fn compare_values(a: &Value, b: &Value) -> Option<Ordering> {
    use Value::*;
    match (a, b) {
        (Text(x), Text(y)) => Some(fold::fold(x).cmp(&fold::fold(y))),
        (Int64(x), Int64(y)) => Some(x.cmp(y)),
        (UInt64(x), UInt64(y)) => Some(x.cmp(y)),
        (Int64(x), UInt64(y)) => Some((*x as i128).cmp(&(*y as i128))),
        (UInt64(x), Int64(y)) => Some((*x as i128).cmp(&(*y as i128))),
        (Bool(x), Bool(y)) => Some(x.cmp(y)),
        (Ticks(x), Ticks(y)) => Some(x.cmp(y)),
        (Duration(x), Duration(y)) => Some(x.cmp(y)),
        (x, y) => Some(cmp_f64(funcs::num_f64(x)?, funcs::num_f64(y)?)),
    }
}

fn apply_cmp(op: CompareOp, ord: Option<Ordering>) -> bool {
    let Some(o) = ord else { return false };
    match op {
        CompareOp::Eq => o == Ordering::Equal,
        CompareOp::Ne => o != Ordering::Equal,
        CompareOp::Lt => o == Ordering::Less,
        CompareOp::Le => o != Ordering::Greater,
        CompareOp::Gt => o == Ordering::Greater,
        CompareOp::Ge => o != Ordering::Less,
    }
}

/// The branch the compiler would pick, converted to the unified static type.
fn widen(v: Value, ty: Ty) -> Value {
    if ty == Ty::Dbl {
        funcs::num_f64(&v).map_or(v, Value::Double)
    } else {
        v
    }
}

impl<'a> Evaluator<'a> {
    pub fn new(schema: &'a Schema, clock: Clock) -> Self {
        Self {
            schema,
            clock,
            display: &default_display,
        }
    }

    fn column(&self, name: &str, row: &Row) -> Value {
        if let Some(i) = self.schema.find(name) {
            return row.values.get(i).cloned().unwrap_or(Value::Null);
        }
        match name.to_lowercase().as_str() {
            "line" => Value::Int64(i64::from(row.line)),
            "tag" => Value::Bool(row.tagged),
            _ => Value::Null,
        }
    }

    /// Whether the row satisfies the criteria.
    pub fn matches(&self, node: &FilterNode, row: &Row) -> bool {
        if let Some(leaf) = display_leaf(node, self.schema) {
            let cell = row.values.get(leaf.column).cloned().unwrap_or(Value::Null);
            let hit = (self.display)(&cell).is_some_and(|text| {
                let term = MatchTerm {
                    folded: fold::fold(&leaf.text),
                    mode: leaf.mode,
                    scan: vec![],
                    pruned: vec![],
                };
                term_matches(&term, &fold::fold(&text))
            });
            // `<>` is a comparison: a NULL cell makes it false (the SQL path agrees).
            return if leaf.negate {
                !matches!(cell, Value::Null) && !hit
            } else {
                hit
            };
        }
        match node {
            FilterNode::And { children } => children.iter().all(|c| self.matches(c, row)),
            FilterNode::Or { children } => children.iter().any(|c| self.matches(c, row)),
            FilterNode::Not { child } => !self.matches(child, row),
            FilterNode::Compare { cmp, left, right } => {
                let null_lit =
                    |n: &FilterNode| matches!(n, FilterNode::Literal { value: Value::Null });
                if matches!(cmp, CompareOp::Eq | CompareOp::Ne)
                    && (null_lit(left) || null_lit(right))
                {
                    let other = if null_lit(left) { right } else { left };
                    let is_null = matches!(self.value(other, row), Value::Null);
                    return is_null == (*cmp == CompareOp::Eq);
                }
                let (a, b) = (self.value(left, row), self.value(right, row));
                self.cmp(*cmp, &a, &b)
            }
            FilterNode::In { operand, values } => {
                let a = self.value(operand, row);
                values
                    .iter()
                    .any(|v| self.cmp(CompareOp::Eq, &a, &self.value(v, row)))
            }
            FilterNode::Between { operand, low, high } => {
                let a = self.value(operand, row);
                self.cmp(CompareOp::Ge, &a, &self.value(low, row))
                    && self.cmp(CompareOp::Le, &a, &self.value(high, row))
            }
            FilterNode::Like { operand, pattern } => {
                match (self.value(operand, row), self.value(pattern, row)) {
                    (Value::Text(t), Value::Text(p)) => {
                        let term = MatchTerm {
                            folded: fold::fold(&p),
                            mode: crate::matcher::TermMode::Like,
                            scan: vec![],
                            pruned: vec![],
                        };
                        term_matches(&term, &fold::fold(&t))
                    }
                    _ => false,
                }
            }
            FilterNode::IsNull { operand } => matches!(self.value(operand, row), Value::Null),
            FilterNode::Unsupported { .. } => false,
            other => matches!(self.value(other, row), Value::Bool(true)),
        }
    }

    /// Static type shared by branch expressions (the compiler's rule); `None` on a clash.
    /// Only `Iif` and two-argument `IsNull` pay for this.
    fn unified_ty(&self, nodes: &[&FilterNode]) -> Option<Ty> {
        let cx = SqlCtx::new(self.schema, 0, self.clock, "", String::new());
        nodes
            .iter()
            .try_fold(Ty::Null, |acc, n| unify(acc, cx.value(n).ty))
    }

    fn cmp(&self, op: CompareOp, a: &Value, b: &Value) -> bool {
        if matches!(a, Value::Null) || matches!(b, Value::Null) {
            return false;
        }
        apply_cmp(op, compare_values(a, b))
    }

    /// The value of an expression for a row.
    pub fn value(&self, node: &FilterNode, row: &Row) -> Value {
        if display_leaf(node, self.schema).is_some() {
            return Value::Bool(self.matches(node, row));
        }
        match node {
            FilterNode::Literal { value } => value.clone(),
            FilterNode::Column { name } => self.column(name, row),
            FilterNode::And { .. }
            | FilterNode::Or { .. }
            | FilterNode::Not { .. }
            | FilterNode::Compare { .. }
            | FilterNode::In { .. }
            | FilterNode::Between { .. }
            | FilterNode::Like { .. }
            | FilterNode::IsNull { .. } => Value::Bool(self.matches(node, row)),
            FilterNode::Arithmetic { arith, left, right } => {
                arith_values(*arith, &self.value(left, row), &self.value(right, row))
            }
            FilterNode::Function { name, args } => {
                let lower = name.to_ascii_lowercase();
                match (lower.as_str(), args.len()) {
                    ("iif", n) if n >= 3 && n % 2 == 1 => {
                        let vals: Vec<Value> = args[..n - 1]
                            .iter()
                            .skip(1)
                            .step_by(2)
                            .chain(std::iter::once(&args[n - 1]))
                            .map(|v| self.value(v, row))
                            .collect();
                        let nodes: Vec<&FilterNode> = args[..n - 1]
                            .iter()
                            .skip(1)
                            .step_by(2)
                            .chain(std::iter::once(&args[n - 1]))
                            .collect();
                        let Some(ty) = self.unified_ty(&nodes) else {
                            return Value::Null;
                        };
                        let pick = args[..n - 1]
                            .iter()
                            .step_by(2)
                            .position(|c| self.matches(c, row))
                            .unwrap_or(vals.len() - 1);
                        widen(vals[pick].clone(), ty)
                    }
                    ("isnull", 1) => Value::Bool(matches!(self.value(&args[0], row), Value::Null)),
                    ("isnull", 2) => {
                        let vals = [self.value(&args[0], row), self.value(&args[1], row)];
                        let Some(ty) = self.unified_ty(&[&args[0], &args[1]]) else {
                            return Value::Null;
                        };
                        let pick = if matches!(vals[0], Value::Null) { 1 } else { 0 };
                        widen(vals[pick].clone(), ty)
                    }
                    ("iif", _) => Value::Null,
                    _ => {
                        let a: Vec<Value> = args.iter().map(|x| self.value(x, row)).collect();
                        eval_call(&lower, &a, &self.clock)
                    }
                }
            }
            FilterNode::Unsupported { .. } => Value::Null,
        }
    }
}

fn arith_values(op: ArithOp, a: &Value, b: &Value) -> Value {
    use Value::*;
    match (a, b) {
        (Null, _) | (_, Null) => Null,
        (Text(x), Text(y)) if op == ArithOp::Add => Text(format!("{x}{y}")),
        (Int64(x), Int64(y)) => {
            let r = match op {
                ArithOp::Add => x.checked_add(*y),
                ArithOp::Sub => x.checked_sub(*y),
                ArithOp::Mul => x.checked_mul(*y),
                ArithOp::Div => (*y != 0).then(|| x.checked_div(*y)).flatten(),
                ArithOp::Mod => (*y != 0).then(|| x.checked_rem(*y)).flatten(),
            };
            r.map_or(Null, Int64)
        }
        (UInt64(x), UInt64(y)) => {
            let r = match op {
                ArithOp::Add => x.checked_add(*y),
                ArithOp::Sub => x.checked_sub(*y),
                ArithOp::Mul => x.checked_mul(*y),
                ArithOp::Div => x.checked_div(*y),
                ArithOp::Mod => x.checked_rem(*y),
            };
            r.map_or(Null, UInt64)
        }
        (x, y) => match (funcs::num_f64(x), funcs::num_f64(y)) {
            (Some(l), Some(r)) => match op {
                ArithOp::Add => Double(l + r),
                ArithOp::Sub => Double(l - r),
                ArithOp::Mul => Double(l * r),
                ArithOp::Div => {
                    if r == 0.0 {
                        Null
                    } else {
                        Double(l / r)
                    }
                }
                ArithOp::Mod => {
                    if r == 0.0 {
                        Null
                    } else {
                        Double(l % r)
                    }
                }
            },
            _ => Null,
        },
    }
}

/// Convenience: ticks literal for tests and callers.
pub fn ticks(t: i64) -> Value {
    Value::Ticks(Ticks(t))
}
