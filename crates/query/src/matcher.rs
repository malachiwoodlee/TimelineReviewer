//! Matcher spec (SPEC §3.6.3): what the planner hands the engine's Rust search. Folded
//! terms, match modes, the columns each term scans after alphabet pruning, and a boolean
//! expression over the terms. The planner never turns display text into SQL `contains`.
//!
//! `MatcherSpec::matches_row` is the reference implementation of the semantics (used by the
//! M4 tests and available to the engine); the engine may replace the inner loop with an
//! `aho-corasick` automaton as long as it returns the same answer.

use crate::fold;
use crate::schema::Schema;
use std::collections::BTreeSet;
use timeline_reviewer_core::ColumnType;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TermMode {
    Contains,
    StartsWith,
    EndsWith,
    /// `%` any run, `_` any one character; matches the whole display text.
    Like,
    Equals,
}

/// Characters (and whole words) a column's display text can contain (alphabet pruning).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Alphabet {
    /// Text columns: always scanned.
    Any,
    /// A piece of the term is admitted when all its characters are in the set.
    Chars(BTreeSet<char>),
    /// Chars, or the piece is a substring of one of the words (Double: `nan`, `inf`, `-inf`).
    CharsOrWords(BTreeSet<char>, Vec<String>),
    /// The piece must be a substring of one of the words (Bool: `true`, `false`).
    Words(Vec<String>),
}

fn set(chars: &str) -> BTreeSet<char> {
    chars.chars().map(fold::fold_char).collect()
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|w| fold::fold(w)).collect()
}

const MONTHS_FULL: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
const DAYS_FULL: [&str; 7] = [
    "sunday",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
];

impl Alphabet {
    /// The alphabet for a column type. `date_format` is the live .NET-style display format
    /// (Ticks columns follow it).
    pub fn for_type(ty: ColumnType, date_format: &str) -> Alphabet {
        match ty {
            ColumnType::Text => Alphabet::Any,
            ColumnType::Int64 | ColumnType::UInt64 => Alphabet::Chars(set("-0123456789")),
            ColumnType::Double => {
                Alphabet::CharsOrWords(set("-+.e0123456789"), words(&["nan", "inf", "-inf"]))
            }
            ColumnType::Bool => Alphabet::Words(words(&["true", "false"])),
            ColumnType::Ticks => Alphabet::Chars(ticks_alphabet(date_format)),
            ColumnType::Duration => Alphabet::Chars(set("-0123456789:.")),
        }
    }

    fn admits_piece(&self, piece: &str) -> bool {
        match self {
            Alphabet::Any => true,
            Alphabet::Chars(cs) => piece.chars().all(|c| cs.contains(&c)),
            Alphabet::CharsOrWords(cs, words) => {
                piece.chars().all(|c| cs.contains(&c)) || words.iter().any(|w| w.contains(piece))
            }
            Alphabet::Words(words) => words.iter().any(|w| w.contains(piece)),
        }
    }

    /// Exact necessary condition: false means the term cannot occur in this column's display
    /// text, so the column is skipped. `folded` is the folded term.
    pub fn admits(&self, folded: &str, mode: TermMode) -> bool {
        if matches!(self, Alphabet::Any) {
            return true;
        }
        match mode {
            TermMode::Like => folded
                .split(['%', '_'])
                .filter(|p| !p.is_empty())
                .all(|p| self.admits_piece(p)),
            _ => self.admits_piece(folded),
        }
    }
}

/// Folded characters that can appear in a timestamp rendered with a .NET-style format.
pub fn ticks_alphabet(fmt: &str) -> BTreeSet<char> {
    let mut out = set("0123456789");
    let chars: Vec<char> = fmt.chars().collect();
    let mut i = 0;
    let add_words = |out: &mut BTreeSet<char>, words: &[&str], abbr: bool| {
        for w in words {
            let w: String = if abbr {
                w.chars().take(3).collect()
            } else {
                (*w).to_string()
            };
            out.extend(w.chars().map(fold::fold_char));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\'' | '"' => {
                i += 1;
                while i < chars.len() && chars[i] != c {
                    out.extend(fold::fold_char(chars[i]).to_string().chars());
                    i += 1;
                }
                i += 1;
            }
            '\\' => {
                if let Some(&n) = chars.get(i + 1) {
                    out.insert(fold::fold_char(n));
                }
                i += 2;
            }
            '%' => i += 1,
            'y' | 'M' | 'd' | 'H' | 'h' | 'm' | 's' | 'f' | 'F' | 't' | 'z' | 'K' | 'g' => {
                let mut j = i;
                while j < chars.len() && chars[j] == c {
                    j += 1;
                }
                let run = j - i;
                match c {
                    'M' if run >= 3 => add_words(&mut out, &MONTHS_FULL, run == 3),
                    'd' if run >= 3 => add_words(&mut out, &DAYS_FULL, run == 3),
                    't' => out.extend(set(if run == 1 { "ap" } else { "apm" })),
                    'z' | 'K' => out.extend(set("+-:z")),
                    'g' => out.extend(set("a.d.")),
                    _ => {}
                }
                i = j;
            }
            other => {
                out.insert(fold::fold_char(other));
                i += 1;
            }
        }
    }
    out
}

/// One column the spec can scan, with its alphabet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchColumn {
    pub name: String,
    pub ty: ColumnType,
    pub alphabet: Alphabet,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchTerm {
    /// Uppercase-mapped (§3.6.3). `Like` terms keep `%` and `_`.
    pub folded: String,
    pub mode: TermMode,
    /// Indexes into `MatcherSpec::columns` the engine scans, after alphabet pruning.
    pub scan: Vec<usize>,
    /// Candidate columns the alphabet removed (kept so tests and tooling can show why).
    pub pruned: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MatchExpr {
    True,
    Term(usize),
    /// A `<>` comparison on one column: true when the cell is not NULL and does not satisfy the
    /// term. (`Not(Term)` is true for a NULL cell; a comparison with NULL is false, so `<>`
    /// must not use it.)
    Ne(usize),
    And(Vec<MatchExpr>),
    Or(Vec<MatchExpr>),
    Not(Box<MatchExpr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatcherSpec {
    /// The tab's display format, fixed when the tab opened (Z-01, X9). Ticks alphabets were
    /// pruned with it; the engine must format timestamps with the same string.
    pub date_format: String,
    pub columns: Vec<MatchColumn>,
    pub terms: Vec<MatchTerm>,
    pub expr: MatchExpr,
}

/// Which columns a term looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Every visible column (S-05).
    Visible,
    /// One column, by index into the schema.
    Column(usize),
}

pub struct SpecBuilder<'a> {
    schema: &'a Schema,
    date_format: &'a str,
    columns: Vec<MatchColumn>,
    /// schema index -> index in `columns`
    col_map: Vec<(usize, usize)>,
    terms: Vec<MatchTerm>,
}

impl<'a> SpecBuilder<'a> {
    pub fn new(schema: &'a Schema, date_format: &'a str) -> Self {
        Self {
            schema,
            date_format,
            columns: Vec::new(),
            col_map: Vec::new(),
            terms: Vec::new(),
        }
    }

    fn column(&mut self, schema_idx: usize) -> usize {
        if let Some(&(_, m)) = self.col_map.iter().find(|(s, _)| *s == schema_idx) {
            return m;
        }
        let def = &self.schema.columns[schema_idx];
        self.columns.push(MatchColumn {
            name: def.name.clone(),
            ty: def.ty,
            alphabet: Alphabet::for_type(def.ty, self.date_format),
        });
        let m = self.columns.len() - 1;
        self.col_map.push((schema_idx, m));
        m
    }

    /// Adds a term (the caller passes the raw text; it is folded here). Identical terms share
    /// an id. The term's scan list is the target's columns after alphabet pruning.
    pub fn term(&mut self, text: &str, mode: TermMode, target: Target) -> usize {
        let folded = fold::fold(text);
        let candidates: Vec<usize> = match target {
            Target::Visible => (0..self.schema.columns.len())
                .filter(|&i| self.schema.columns[i].visible)
                .collect(),
            Target::Column(i) => vec![i],
        };
        let cols: Vec<usize> = candidates.into_iter().map(|i| self.column(i)).collect();
        let (scan, pruned): (Vec<usize>, Vec<usize>) = cols
            .iter()
            .partition(|&&c| self.columns[c].alphabet.admits(&folded, mode));
        let term = MatchTerm {
            folded,
            mode,
            scan,
            pruned,
        };
        if let Some(i) = self.terms.iter().position(|t| *t == term) {
            return i;
        }
        self.terms.push(term);
        self.terms.len() - 1
    }

    pub fn finish(self, expr: MatchExpr) -> MatcherSpec {
        MatcherSpec {
            date_format: self.date_format.to_string(),
            columns: self.columns,
            terms: self.terms,
            expr,
        }
    }
}

fn like_match(pat: &[char], text: &[char]) -> bool {
    // Iterative wildcard match with backtracking to the last `%`.
    let (mut p, mut t) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while t < text.len() {
        if p < pat.len() && (pat[p] == '_' || (pat[p] != '%' && pat[p] == text[t])) {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == '%' {
            star = Some(p);
            mark = t;
            p += 1;
        } else if let Some(s) = star {
            p = s + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == '%' {
        p += 1;
    }
    p == pat.len()
}

/// Whether `folded_text` satisfies a term.
pub fn term_matches(term: &MatchTerm, folded_text: &str) -> bool {
    match term.mode {
        TermMode::Contains => folded_text.contains(&term.folded),
        TermMode::StartsWith => folded_text.starts_with(&term.folded),
        TermMode::EndsWith => folded_text.ends_with(&term.folded),
        TermMode::Equals => folded_text == term.folded,
        TermMode::Like => {
            let p: Vec<char> = term.folded.chars().collect();
            let t: Vec<char> = folded_text.chars().collect();
            like_match(&p, &t)
        }
    }
}

impl MatcherSpec {
    /// Evaluates the spec on one row. `display(i)` returns the display text of
    /// `self.columns[i]` (None for a null cell); it is folded here, once per column.
    pub fn matches_row(&self, display: &dyn Fn(usize) -> Option<String>) -> bool {
        let mut cache: Vec<Option<Option<String>>> = vec![None; self.columns.len()];
        let mut term_cache: Vec<Option<bool>> = vec![None; self.terms.len()];
        self.eval(&self.expr, display, &mut cache, &mut term_cache)
    }

    fn eval(
        &self,
        e: &MatchExpr,
        display: &dyn Fn(usize) -> Option<String>,
        cache: &mut Vec<Option<Option<String>>>,
        tc: &mut Vec<Option<bool>>,
    ) -> bool {
        match e {
            MatchExpr::True => true,
            MatchExpr::Term(i) => {
                if let Some(v) = tc[*i] {
                    return v;
                }
                let term = &self.terms[*i];
                let mut hit = false;
                for &c in &term.scan {
                    let folded = cache[c].get_or_insert_with(|| display(c).map(|s| fold::fold(&s)));
                    if let Some(text) = folded
                        && term_matches(term, text)
                    {
                        hit = true;
                        break;
                    }
                }
                tc[*i] = Some(hit);
                hit
            }
            MatchExpr::Ne(i) => {
                let hit = self.eval(&MatchExpr::Term(*i), display, cache, tc);
                let term = &self.terms[*i];
                let non_null = term.scan.iter().chain(&term.pruned).any(|&c| {
                    cache[c]
                        .get_or_insert_with(|| display(c).map(|s| fold::fold(&s)))
                        .is_some()
                });
                non_null && !hit
            }
            MatchExpr::And(v) => v.iter().all(|x| self.eval(x, display, cache, tc)),
            MatchExpr::Or(v) => v.iter().any(|x| self.eval(x, display, cache, tc)),
            MatchExpr::Not(x) => !self.eval(x, display, cache, tc),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fold;

    #[test]
    fn alphabets_prune_exactly() {
        let int = Alphabet::for_type(ColumnType::Int64, "");
        assert!(int.admits(&fold::fold("-123"), TermMode::Contains));
        assert!(!int.admits(&fold::fold("1a"), TermMode::Contains));
        let dbl = Alphabet::for_type(ColumnType::Double, "");
        assert!(dbl.admits(&fold::fold("1.5e"), TermMode::Contains));
        assert!(dbl.admits(&fold::fold("nan"), TermMode::Equals));
        assert!(dbl.admits(&fold::fold("-inf"), TermMode::Contains));
        assert!(!dbl.admits(&fold::fold("hello"), TermMode::Contains));
        let b = Alphabet::for_type(ColumnType::Bool, "");
        assert!(b.admits(&fold::fold("tru"), TermMode::Contains));
        assert!(b.admits(&fold::fold("alse"), TermMode::Contains));
        assert!(!b.admits(&fold::fold("yes"), TermMode::Contains));
        let dur = Alphabet::for_type(ColumnType::Duration, "");
        assert!(dur.admits(&fold::fold("01:02.5"), TermMode::Contains));
        assert!(!dur.admits(&fold::fold(" "), TermMode::Contains));
        // Like: only the literal pieces count.
        assert!(int.admits(&fold::fold("1%2_3"), TermMode::Like));
        assert!(!int.admits(&fold::fold("1%x"), TermMode::Like));
    }

    #[test]
    fn ticks_alphabet_follows_the_date_format() {
        let a = ticks_alphabet("yyyy-MM-dd HH:mm:ss.fffffff");
        assert_eq!(a, set("0123456789- :."));
        let b = ticks_alphabet("MMM d, yyyy h:mm tt");
        assert!(b.contains(&'J') && b.contains(&'A') && b.contains(&'P') && b.contains(&'M'));
        assert!(b.contains(&',') && !b.contains(&'-') && !b.contains(&'X'));
        let c = ticks_alphabet("dddd MMMM yyyy");
        assert!(c.contains(&'W') && !c.contains(&'Z') && c.contains(&'Y'));
        let d = ticks_alphabet("yyyy-MM-dd'T'HH:mm:ss");
        assert!(d.contains(&'T'));
        // A term with a letter prunes under the default format, scans under MMM.
        let ticks_default = Alphabet::for_type(ColumnType::Ticks, "yyyy-MM-dd HH:mm:ss.fffffff");
        let ticks_mmm = Alphabet::for_type(ColumnType::Ticks, "MMM dd yyyy");
        assert!(!ticks_default.admits(&fold::fold("jan"), TermMode::Contains));
        assert!(ticks_mmm.admits(&fold::fold("jan"), TermMode::Contains));
    }

    #[test]
    fn like_semantics() {
        let t = |p: &str, s: &str| {
            let term = MatchTerm {
                folded: p.into(),
                mode: TermMode::Like,
                scan: vec![],
                pruned: vec![],
            };
            term_matches(&term, s)
        };
        assert!(t("ma%", "madrid"));
        assert!(!t("ma%", "germany"));
        assert!(t("%ma", "kostroma"));
        assert!(t("%ma%", "omaha"));
        assert!(t("m_d", "mad"));
        assert!(!t("m_d", "maad"));
        assert!(t("%", ""));
    }
}
