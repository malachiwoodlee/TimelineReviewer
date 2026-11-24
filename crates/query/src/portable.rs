//! Criteria text as Windows TLE can read it. `ExactIn` is ours (the column popup's case-sensitive
//! selection); a layout file or a recent-filter list that TLE opens must hold the standard
//! `[col] In (...)`. Case-exactness does not survive that trip: `In` ignores case.

use crate::{parse, print};
use timeline_reviewer_core::FilterNode;

fn rewrite(n: FilterNode) -> FilterNode {
    use FilterNode as N;
    match n {
        N::Function { name, mut args }
            if name.eq_ignore_ascii_case("exactin") && args.len() >= 2 =>
        {
            let operand = Box::new(rewrite(args.remove(0)));
            N::In {
                operand,
                values: args.into_iter().map(rewrite).collect(),
            }
        }
        N::And { children } => N::And {
            children: children.into_iter().map(rewrite).collect(),
        },
        N::Or { children } => N::Or {
            children: children.into_iter().map(rewrite).collect(),
        },
        N::Not { child } => N::Not {
            child: Box::new(rewrite(*child)),
        },
        N::Compare { cmp, left, right } => N::Compare {
            cmp,
            left: Box::new(rewrite(*left)),
            right: Box::new(rewrite(*right)),
        },
        N::Function { name, args } => N::Function {
            name,
            args: args.into_iter().map(rewrite).collect(),
        },
        other => other,
    }
}

/// `src` with every `ExactIn(x, a, b)` written as `x In (a, b)`. Text without `ExactIn`, and text
/// that does not parse, comes back unchanged.
pub fn portable(src: &str) -> String {
    if !src.to_ascii_lowercase().contains("exactin") {
        return src.to_string();
    }
    match parse(src) {
        Ok(n) => print(&rewrite(n)),
        Err(_) => src.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_in_becomes_in_and_nothing_else_changes() {
        assert_eq!(portable("ExactIn([P], 'a', 'B')"), "[P] In ('a', 'B')");
        assert_eq!(
            portable("Not ExactIn([P], 'a') And Contains([Q], 'x')"),
            "[P] Not In ('a') And Contains([Q], 'x')"
        );
        assert_eq!(
            portable("ExactIn([P], 'a') Or IsNullOrEmpty([P])"),
            "[P] In ('a') Or IsNullOrEmpty([P])"
        );
        assert_eq!(portable("[A] = 1"), "[A] = 1");
        assert_eq!(portable("not parseable ExactIn("), "not parseable ExactIn(");
        assert!(
            !portable("Not (ExactIn([P], 'a', 'b') Or IsNullOrEmpty([P]))")
                .to_lowercase()
                .contains("exactin")
        );
    }
}
