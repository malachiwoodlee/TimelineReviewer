//! Prints a `FilterNode` back to criteria text (SPEC §3.6.2). `parse(print(ast)) == ast`
//! holds for every tree the parser produces: the printer parenthesizes whenever a child binds
//! looser than its parent, and keeps nested `And`/`Or` groups parenthesized. It recurses over the
//! tree, which is at most `parse::MAX_DEPTH` deep for any tree the parser returns.

use crate::datetime;
use timeline_reviewer_core::{ArithOp, CompareOp, FilterNode, Value};

const P_OR: u8 = 1;
const P_AND: u8 = 2;
const P_NOT: u8 = 3;
const P_CMP: u8 = 4;
const P_ADD: u8 = 5;
const P_MUL: u8 = 6;
const P_ATOM: u8 = 7;

/// Criteria text for a node.
pub fn print(node: &FilterNode) -> String {
    p(node, 0)
}

fn prec(node: &FilterNode) -> u8 {
    match node {
        FilterNode::Or { children } if children.len() > 1 => P_OR,
        FilterNode::And { children } if children.len() > 1 => P_AND,
        FilterNode::Or { .. } | FilterNode::And { .. } => P_ATOM,
        FilterNode::Not { child } => match **child {
            // Printed as `x Not In (...)`, `x Is Not Null`, and so on.
            FilterNode::In { .. }
            | FilterNode::Between { .. }
            | FilterNode::Like { .. }
            | FilterNode::IsNull { .. } => P_CMP,
            _ => P_NOT,
        },
        FilterNode::Compare { .. }
        | FilterNode::In { .. }
        | FilterNode::Between { .. }
        | FilterNode::Like { .. }
        | FilterNode::IsNull { .. } => P_CMP,
        FilterNode::Arithmetic { arith, .. } => match arith {
            ArithOp::Add | ArithOp::Sub => P_ADD,
            _ => P_MUL,
        },
        _ => P_ATOM,
    }
}

fn p(node: &FilterNode, min: u8) -> String {
    let s = raw(node);
    if prec(node) < min {
        format!("({s})")
    } else {
        s
    }
}

fn raw(node: &FilterNode) -> String {
    match node {
        FilterNode::Literal { value } => literal(value),
        FilterNode::Column { name } => format!("[{}]", escape_name(name)),
        FilterNode::And { children } => join(children, " And ", P_NOT),
        FilterNode::Or { children } => join(children, " Or ", P_AND),
        FilterNode::Not { child } => match &**child {
            FilterNode::In { operand, values } => {
                format!("{} Not In ({})", p(operand, P_ADD), list(values))
            }
            FilterNode::Between { operand, low, high } => format!(
                "{} Not Between ({}, {})",
                p(operand, P_ADD),
                p(low, P_ADD),
                p(high, P_ADD)
            ),
            FilterNode::Like { operand, pattern } => {
                format!("{} Not Like {}", p(operand, P_ADD), p(pattern, P_ADD))
            }
            FilterNode::IsNull { operand } => format!("{} Is Not Null", p(operand, P_ADD)),
            other => format!("Not {}", p(other, P_CMP)),
        },
        FilterNode::Compare { cmp, left, right } => {
            let op = match cmp {
                CompareOp::Eq => "=",
                CompareOp::Ne => "<>",
                CompareOp::Lt => "<",
                CompareOp::Le => "<=",
                CompareOp::Gt => ">",
                CompareOp::Ge => ">=",
            };
            format!("{} {op} {}", p(left, P_ADD), p(right, P_ADD))
        }
        FilterNode::In { operand, values } => {
            format!("{} In ({})", p(operand, P_ADD), list(values))
        }
        FilterNode::Between { operand, low, high } => format!(
            "{} Between ({}, {})",
            p(operand, P_ADD),
            p(low, P_ADD),
            p(high, P_ADD)
        ),
        FilterNode::Like { operand, pattern } => {
            format!("{} Like {}", p(operand, P_ADD), p(pattern, P_ADD))
        }
        FilterNode::IsNull { operand } => format!("{} Is Null", p(operand, P_ADD)),
        FilterNode::Arithmetic { arith, left, right } => {
            let (op, own) = match arith {
                ArithOp::Add => ("+", P_ADD),
                ArithOp::Sub => ("-", P_ADD),
                ArithOp::Mul => ("*", P_MUL),
                ArithOp::Div => ("/", P_MUL),
                ArithOp::Mod => ("%", P_MUL),
            };
            format!("{} {op} {}", p(left, own), p(right, own + 1))
        }
        FilterNode::Function { name, args } => format!("{name}({})", list(args)),
        FilterNode::Unsupported { text } => text.clone(),
    }
}

/// Escapes a column name for `[...]` (the inverse of the parser's `unescape_name`): `\`, `[`,
/// and `]` get a backslash, and tab, line feed, and carriage return print as `\t`, `\n`, `\r`.
fn escape_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '\\' | '[' | ']' => {
                out.push('\\');
                out.push(c);
            }
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

fn join(children: &[FilterNode], sep: &str, min: u8) -> String {
    match children {
        [] => "True".into(),
        [only] => p(only, 0),
        _ => children
            .iter()
            .map(|c| p(c, min))
            .collect::<Vec<_>>()
            .join(sep),
    }
}

fn list(items: &[FilterNode]) -> String {
    items.iter().map(print).collect::<Vec<_>>().join(", ")
}

/// Criteria text for a literal value.
pub fn literal(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Text(s) => format!("'{}'", s.replace('\'', "''")),
        Value::Int64(n) => n.to_string(),
        Value::UInt64(n) => n.to_string(),
        Value::Double(d) => format!("{d:?}"),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Ticks(t) => format!("#{}#", datetime::format_ticks(t.0)),
        Value::Duration(t) => format!("#!{}!#", datetime::format_time(*t)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    fn rt(src: &str) -> String {
        let ast = parse(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        let text = print(&ast);
        assert_eq!(parse(&text).unwrap(), ast, "{src} -> {text}");
        text
    }

    #[test]
    fn canonical_forms() {
        assert_eq!(rt("[A]=1 and [B]=='x'"), "[A] = 1 And [B] = 'x'");
        assert_eq!(rt("not ([A] in (1,2))"), "[A] Not In (1, 2)");
        assert_eq!(rt("[A] is not null"), "[A] Is Not Null");
        assert_eq!(
            rt("([A]=1 or [B]=2) and [C]=3"),
            "([A] = 1 Or [B] = 2) And [C] = 3"
        );
        assert_eq!(rt("a And (b And c)"), "[a] And ([b] And [c])");
        assert_eq!(rt("-[A] * 2 > -5"), "(0 - [A]) * 2 > -5");
        assert_eq!(rt("[Name] == 'O''Neil'"), "[Name] = 'O''Neil'");
        assert_eq!(rt("[P] == 25.0m"), "[P] = 25.0");
        assert_eq!(
            rt("[T] >= #2018-03-22 13:18:51.94944#"),
            "[T] >= #2018-03-22 13:18:51.9494400#"
        );
        assert_eq!(rt("Not Not [A]"), "Not (Not [A])");
        assert_eq!(rt("[A] - (3 - 2)"), "[A] - (3 - 2)");
    }

    #[test]
    fn unsupported_round_trips_verbatim() {
        let ast = parse("[Products].Count() > 2 And Foo([A], 1) = 3").unwrap();
        let text = print(&ast);
        assert_eq!(text, "[Products].Count() > 2 And Foo([A], 1) = 3");
        assert_eq!(parse(&text).unwrap(), ast);
    }
}
