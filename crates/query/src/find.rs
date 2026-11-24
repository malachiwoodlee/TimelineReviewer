//! Find-panel query syntax `[DX-FIND]` (SPEC §3.6.3) → matcher spec.
//!
//! Keywords split on spaces; `"quoted phrase"` is one keyword. `column:value`, `"Two Words":v`
//! and `[Two Words]:v` (brackets in And/Or modes only) target a column; a partial name matches
//! the first column that starts with it. Prefixes `+` (mandatory), `-` (exclude), `?`
//! (optional); condition marks `*` Contains, `^` StartsWith, `~` Like, `=` Equals.
//!
//! Mode semantics (the DevExpress page examples, restated as rules):
//! - Required = `+` keywords, plus column-targeted keywords in Mixed, plus every plain keyword in And.
//! - Excluded = `-` keywords: the row must not match them.
//! - Optional = `?` keywords, plus plain keywords in Or and Mixed. Optional keywords form one
//!   "any of" group. The group constrains the row in Mixed mode (`Country:USA Seattle Portland`
//!   needs USA in Country and Seattle or Portland anywhere) and in And/Or mode when no keyword is
//!   required (`?Agent ?Manager London` keeps London required and Agent/Manager optional;
//!   `Agent Manager +London` keeps London required).
//! - Exact: the whole text is one keyword.
//!
//! The Condition setting applies in And, Or, and Exact. It is disabled in Mixed (S-02,
//! item 19), so Mixed keywords use Contains unless a `* ^ ~ =` mark says otherwise.

use crate::matcher::{MatchExpr, SpecBuilder, Target, TermMode};
use crate::schema::Schema;
use timeline_reviewer_core::{FindCondition, FindParser, FindQuery};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Plain,
    Required,
    Excluded,
    Optional,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Keyword {
    role: Role,
    mode: TermMode,
    /// Schema column index when the keyword targets one.
    column: Option<usize>,
    text: String,
}

fn mode_of(c: FindCondition) -> TermMode {
    match c {
        FindCondition::Contains => TermMode::Contains,
        FindCondition::StartsWith => TermMode::StartsWith,
        FindCondition::Like => TermMode::Like,
        FindCondition::Equals => TermMode::Equals,
    }
}

/// Condition radio (S-02): disabled while Match criteria is Mixed, so Mixed always uses Contains.
fn default_mode(q: &FindQuery) -> TermMode {
    if q.parser == FindParser::Mixed {
        TermMode::Contains
    } else {
        mode_of(q.condition)
    }
}

fn resolve_column(schema: &Schema, name: &str) -> Option<usize> {
    let lower = name.to_lowercase();
    schema
        .columns
        .iter()
        .position(|c| c.name.to_lowercase() == lower)
        .or_else(|| {
            schema
                .columns
                .iter()
                .position(|c| c.name.to_lowercase().starts_with(&lower))
        })
}

/// Reads a `"..."` run starting at `chars[i] == '"'`; returns (text, index after).
fn quoted(chars: &[char], i: usize) -> (String, usize) {
    let mut j = i + 1;
    let mut s = String::new();
    while j < chars.len() && chars[j] != '"' {
        s.push(chars[j]);
        j += 1;
    }
    (s, (j + 1).min(chars.len()))
}

#[allow(clippy::collapsible_if)]
fn keywords(q: &FindQuery, schema: &Schema) -> Vec<Keyword> {
    let chars: Vec<char> = q.text.chars().collect();
    let default_mode = default_mode(q);
    let brackets_ok = matches!(q.parser, FindParser::And | FindParser::Or);
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        let mut role = Role::Plain;
        while i + 1 < chars.len()
            && matches!(chars[i], '+' | '-' | '?')
            && !chars[i + 1].is_whitespace()
        {
            role = match chars[i] {
                '+' => Role::Required,
                '-' => Role::Excluded,
                _ => Role::Optional,
            };
            i += 1;
        }
        let mut mode = default_mode;
        if i + 1 < chars.len()
            && matches!(chars[i], '*' | '^' | '~' | '=')
            && !chars[i + 1].is_whitespace()
        {
            mode = match chars[i] {
                '*' => TermMode::Contains,
                '^' => TermMode::StartsWith,
                '~' => TermMode::Like,
                _ => TermMode::Equals,
            };
            i += 1;
        }
        // Optional column part, then the value.
        let mut column: Option<usize> = None;
        let mut text: String;
        let start = i;
        if i < chars.len() && chars[i] == '"' {
            let (s, next) = quoted(&chars, i);
            if chars.get(next) == Some(&':')
                && next + 1 < chars.len()
                && !chars[next + 1].is_whitespace()
            {
                column = resolve_column(schema, &s);
                i = next + 1;
                if chars[i] == '"' {
                    let (v, n2) = quoted(&chars, i);
                    text = v;
                    i = n2;
                } else {
                    let b = i;
                    while i < chars.len() && !chars[i].is_whitespace() {
                        i += 1;
                    }
                    text = chars[b..i].iter().collect();
                }
                if column.is_none() {
                    text = format!("{s}:{text}");
                }
            } else {
                text = s;
                i = next;
            }
        } else if brackets_ok && i < chars.len() && chars[i] == '[' && {
            let close = chars[i..].iter().position(|&c| c == ']').map(|p| p + i);
            close.is_some_and(|c| chars.get(c + 1) == Some(&':'))
        } {
            let close = chars[i..].iter().position(|&c| c == ']').unwrap() + i;
            let name: String = chars[i + 1..close].iter().collect();
            column = resolve_column(schema, &name);
            i = close + 2;
            if i < chars.len() && chars[i] == '"' {
                let (v, n2) = quoted(&chars, i);
                text = v;
                i = n2;
            } else {
                let b = i;
                while i < chars.len() && !chars[i].is_whitespace() {
                    i += 1;
                }
                text = chars[b..i].iter().collect();
            }
            if column.is_none() {
                text = format!("[{name}]:{text}");
            }
        } else {
            while i < chars.len() && !chars[i].is_whitespace() {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            text = token.clone();
            if let Some(p) = token.find(':') {
                if p > 0 && p + 1 < token.len() {
                    let (name, value) = (&token[..p], &token[p + 1..]);
                    if let Some(c) = resolve_column(schema, name) {
                        column = Some(c);
                        text = value.to_string();
                        // `City:"New York"` is not split on spaces by the loop above, so a
                        // quoted value with a space needs its closing quote.
                        if text.starts_with('"') && !text[1..].contains('"') {
                            let b = i;
                            while i < chars.len() && chars[i] != '"' {
                                i += 1;
                            }
                            let rest: String = chars[b..i].iter().collect();
                            i = (i + 1).min(chars.len());
                            text = format!("{}{}", &text[1..], rest);
                        } else if text.starts_with('"') && text.ends_with('"') && text.len() >= 2 {
                            text = text[1..text.len() - 1].to_string();
                        }
                    }
                }
            }
        }
        if !text.is_empty() {
            out.push(Keyword {
                role,
                mode,
                column,
                text,
            });
        }
    }
    out
}

/// Builds the match expression for a find query into `b`. `None` when the query has no keyword.
pub fn find_expr(q: &FindQuery, schema: &Schema, b: &mut SpecBuilder) -> Option<MatchExpr> {
    if q.text.trim().is_empty() {
        return None;
    }
    if q.parser == FindParser::Exact {
        let t = q.text.trim();
        let t = t
            .strip_prefix('"')
            .and_then(|x| x.strip_suffix('"'))
            .filter(|x| !x.is_empty())
            .unwrap_or(t);
        return Some(MatchExpr::Term(b.term(t, default_mode(q), Target::Visible)));
    }
    let kws = keywords(q, schema);
    if kws.is_empty() {
        return None;
    }
    let mut required = Vec::new();
    let mut excluded = Vec::new();
    let mut optional = Vec::new();
    for k in &kws {
        let target = k.column.map_or(Target::Visible, Target::Column);
        let term = MatchExpr::Term(b.term(&k.text, k.mode, target));
        match (k.role, q.parser) {
            (Role::Excluded, _) => excluded.push(term),
            (Role::Required, _) => required.push(term),
            (Role::Optional, _) => optional.push(term),
            (Role::Plain, FindParser::And) => required.push(term),
            (Role::Plain, FindParser::Mixed) if k.column.is_some() => required.push(term),
            (Role::Plain, _) => optional.push(term),
        }
    }
    let mut parts = required.clone();
    parts.extend(excluded.into_iter().map(|e| MatchExpr::Not(Box::new(e))));
    let group_constrains = q.parser == FindParser::Mixed || required.is_empty();
    if !optional.is_empty() && group_constrains {
        parts.push(if optional.len() == 1 {
            optional.remove(0)
        } else {
            MatchExpr::Or(optional)
        });
    }
    Some(match parts.len() {
        1 => parts.remove(0),
        _ => MatchExpr::And(parts),
    })
}
