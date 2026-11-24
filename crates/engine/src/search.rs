//! Search (design d, SPEC 3.2 rule 8, 3.3): the Rust matcher over the record index. Each row is
//! materialized, its display text built on the page-builder format path, and the planner's
//! `MatcherSpec` evaluated on it. The hit set is a per-generation bitset (bit = Line) that the
//! view pushes into `s<id>_g<gen>` when the SQL needs it.
//!
//! Find across files is one multi-pattern pass per file: each row's `ToString` text (S-10),
//! folded, through one aho-corasick automaton for every term (S-09).

use crate::model::Doc;
use aho_corasick::{AhoCorasick, MatchKind};
use arrow::array::{Array, AsArray};
use arrow::datatypes::{Int64Type, UInt32Type, UInt64Type};
use rayon::prelude::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use timeline_reviewer_core::ipc::IpcError;
use timeline_reviewer_core::{ColumnType, RecordRef, RowValues, Ticks, Value, fold};
use timeline_reviewer_filetypes::model::LoaderKind;
use timeline_reviewer_filetypes::tostring;
use timeline_reviewer_query::MatcherSpec;
use timeline_reviewer_query::matcher::{MatchExpr, TermMode};
use timeline_reviewer_store::{Conn, StoreError};

/// Lines per parallel chunk: a multiple of 64 so chunks own whole bitset words.
const CHUNK_LINES: usize = 16_384;

pub fn bitset_words(rows: u32) -> usize {
    rows as usize / 64 + 1
}

pub fn bit(bits: &[u64], line: u32) -> bool {
    bits.get((line / 64) as usize)
        .is_some_and(|w| w >> (line % 64) & 1 == 1)
}

/// Set bits in ascending order: the hit Lines.
pub fn lines_of(bits: &[u64]) -> Vec<u32> {
    let mut out = Vec::with_capacity(bits.iter().map(|w| w.count_ones() as usize).sum());
    for (wi, &w) in bits.iter().enumerate() {
        let mut w = w;
        while w != 0 {
            let b = w.trailing_zeros();
            out.push(wi as u32 * 64 + b);
            w &= w - 1;
        }
    }
    out
}

/// Per-column folding with an ASCII fast path: the fold is a per-code-point simple uppercase,
/// which for ASCII is `to_ascii_uppercase`.
fn fast_fold(s: &str) -> String {
    if s.is_ascii() {
        s.to_ascii_uppercase()
    } else {
        fold::fold(s)
    }
}

/// What the bulk pass answered from the typed columns (M20): per term, the lines where a typed
/// column's display text matched, and which spec columns that covers. Those columns are never
/// parsed from the source text again, so a digit or date term only materializes the text columns,
/// and only for rows the prefilter cannot settle.
struct Bulk {
    /// `cols[c]`: spec column `c` is answered by `hits`.
    cols: Vec<bool>,
    /// Per term, the set of lines a covered column matched (`None`: the term scans no covered column).
    hits: Vec<Option<Vec<u64>>>,
}

fn has_ne(e: &MatchExpr) -> bool {
    match e {
        MatchExpr::Ne(_) => true,
        MatchExpr::And(v) | MatchExpr::Or(v) => v.iter().any(has_ne),
        MatchExpr::Not(x) => has_ne(x),
        MatchExpr::True | MatchExpr::Term(_) => false,
    }
}

/// Matches every term against the display text of each typed column it scans, straight from the
/// store's typed table (Int64, UInt64 and Ticks columns; the cell's kind is the column's, so a
/// `z` or `K` in the date format, which needs the per-cell kind, takes the row path). The display
/// text comes from the same `Doc::display_into` every other path uses. `None` when nothing
/// qualifies, or when the expression has a `Ne` node, which needs every column's null state.
/// A store query a newer view stopped is `Err(Stale)` when `stale()` says this build is out of
/// date: the caller drops the build instead of running the slow row pass for a view nobody shows.
/// An interrupt that landed on a build still current (it can arrive late) is retried.
fn bulk_pass(
    doc: &Doc,
    spec: &MatcherSpec,
    conn: &Conn,
    cols: &[Option<usize>],
    used: &[bool],
    stale: &dyn Fn() -> bool,
) -> Result<Option<Bulk>, Stale> {
    if doc.date_format.contains(['z', 'K']) || has_ne(&spec.expr) {
        return Ok(None);
    }
    let mut covered = vec![false; spec.columns.len()];
    for (k, col) in cols.iter().enumerate() {
        if let Some(c) = *col
            && used[k]
            && matches!(
                doc.cols[c].ty,
                ColumnType::Int64 | ColumnType::UInt64 | ColumnType::Ticks
            )
        {
            covered[k] = true;
        }
    }
    if !covered.iter().any(|b| *b) {
        return Ok(None);
    }
    let words = bitset_words(doc.rows());
    let atomic: Vec<Option<Vec<AtomicU64>>> = spec
        .terms
        .iter()
        .map(|t| {
            t.scan
                .iter()
                .any(|&c| covered[c])
                .then(|| (0..words).map(|_| AtomicU64::new(0)).collect())
        })
        .collect();
    for (k, _) in covered.iter().enumerate().filter(|(_, b)| **b) {
        let Some(c) = cols[k] else {
            return Ok(None);
        };
        let ty = doc.cols[c].ty;
        let terms: Vec<usize> = spec
            .terms
            .iter()
            .enumerate()
            .filter(|(_, t)| t.scan.contains(&k))
            .map(|(i, _)| i)
            .collect();
        // Not routed through `note_store_error` (tle-ry9.35 V4, on purpose): a failed column
        // read makes `retry_interrupted` answer `Ok(None)`, and the search falls back to the
        // row pass, which loses no result. A dead disk still shows up on the next view build.
        let Some(batches) =
            retry_interrupted(|| conn.column_batches(doc.id, &doc.cols[c].name), stale)?
        else {
            return Ok(None);
        };
        batches.par_iter().for_each(|b| {
            let lines = b.column(0).as_primitive::<UInt32Type>();
            let mut buf = String::new();
            for i in 0..b.num_rows() {
                let v = match ty {
                    ColumnType::Int64 => {
                        let a = b.column(1).as_primitive::<Int64Type>();
                        if a.is_null(i) {
                            continue;
                        }
                        Value::Int64(a.value(i))
                    }
                    ColumnType::Ticks => {
                        let a = b.column(1).as_primitive::<Int64Type>();
                        if a.is_null(i) {
                            continue;
                        }
                        Value::Ticks(Ticks(a.value(i)))
                    }
                    _ => {
                        let a = b.column(1).as_primitive::<UInt64Type>();
                        if a.is_null(i) {
                            continue;
                        }
                        Value::UInt64(a.value(i))
                    }
                };
                buf.clear();
                doc.display_into(c, &v, None, &mut buf);
                if buf.is_ascii() {
                    buf.make_ascii_uppercase();
                } else {
                    buf = fold::fold(&buf);
                }
                let line = lines.value(i);
                for &ti in &terms {
                    if timeline_reviewer_query::matcher::term_matches(&spec.terms[ti], &buf)
                        && let Some(bits) = &atomic[ti]
                    {
                        bits[(line / 64) as usize].fetch_or(1 << (line % 64), Ordering::Relaxed);
                    }
                }
            }
        });
    }
    let hits = atomic
        .into_iter()
        .map(|o| o.map(|v| v.into_iter().map(AtomicU64::into_inner).collect()))
        .collect();
    Ok(Some(Bulk {
        cols: covered,
        hits,
    }))
}

/// A build a newer view has replaced.
struct Stale;

/// Runs a store query, trying again when an interrupt stopped it and this build is still the
/// current one (the interrupt of a newer view can land late). `Err(Stale)` when an interrupt hit
/// a build that is out of date; `Ok(None)` for any other failure, or after too many interrupts,
/// where the caller takes the slower path.
fn retry_interrupted<T>(
    mut run: impl FnMut() -> Result<T, StoreError>,
    stale: &dyn Fn() -> bool,
) -> Result<Option<T>, Stale> {
    for _ in 0..4 {
        match run() {
            Ok(v) => return Ok(Some(v)),
            Err(StoreError::Interrupted) if stale() => return Err(Stale),
            Err(StoreError::Interrupted) => {}
            Err(_) => return Ok(None),
        }
    }
    Ok(None)
}

struct RowCtx<'a> {
    doc: &'a Doc,
    row: &'a RowValues,
    kinds: &'a [timeline_reviewer_core::wintz::Kind],
    cols: &'a [Option<usize>],
    used: &'a [bool],
    folded: &'a mut [Option<Option<String>>],
    buf: String,
    line: u32,
    bulk: Option<&'a Bulk>,
}

impl RowCtx<'_> {
    /// Folded display text of `spec.columns[i]` (`None` for a null cell).
    fn text(&mut self, i: usize) -> Option<&str> {
        if self.folded[i].is_none() {
            let t = match (self.used[i], self.cols[i]) {
                (true, Some(c)) => match self.row.0.get(c) {
                    None | Some(timeline_reviewer_core::Value::Null) => None,
                    Some(v) => {
                        self.buf.clear();
                        self.doc
                            .display_into(c, v, self.kinds.get(c).copied(), &mut self.buf);
                        Some(fast_fold(&self.buf))
                    }
                },
                _ => None,
            };
            self.folded[i] = Some(t);
        }
        self.folded[i].as_ref().and_then(|t| t.as_deref())
    }
}

fn eval_expr(
    spec: &MatcherSpec,
    e: &MatchExpr,
    ctx: &mut RowCtx<'_>,
    tc: &mut [Option<bool>],
) -> bool {
    match e {
        MatchExpr::True => true,
        MatchExpr::Term(i) => {
            if let Some(v) = tc[*i] {
                return v;
            }
            let term = &spec.terms[*i];
            let mut hit = false;
            if let Some(b) = ctx.bulk
                && let Some(bits) = &b.hits[*i]
                && bit(bits, ctx.line)
            {
                hit = true;
            }
            for &c in &term.scan {
                if hit {
                    break;
                }
                // A covered column was answered by the bulk pass above.
                if ctx.bulk.is_some_and(|b| b.cols[c]) {
                    continue;
                }
                if let Some(t) = ctx.text(c)
                    && timeline_reviewer_query::matcher::term_matches(term, t)
                {
                    hit = true;
                    break;
                }
            }
            tc[*i] = Some(hit);
            hit
        }
        MatchExpr::Ne(i) => {
            let hit = eval_expr(spec, &MatchExpr::Term(*i), ctx, tc);
            let term = &spec.terms[*i];
            let non_null = term
                .scan
                .iter()
                .chain(&term.pruned)
                .any(|&c| ctx.text(c).is_some());
            non_null && !hit
        }
        MatchExpr::And(v) => v.iter().all(|x| eval_expr(spec, x, ctx, tc)),
        MatchExpr::Or(v) => v.iter().any(|x| eval_expr(spec, x, ctx, tc)),
        MatchExpr::Not(x) => !eval_expr(spec, x, ctx, tc),
    }
}

/// A cheap necessary condition for terms that can only match raw text: a term whose scanned
/// columns are all plain text columns (the alphabet pruning removed every typed column) and
/// whose text is ASCII without quote or backslash can only match a row whose record bytes
/// contain it, ASCII case aside. A record with any non-ASCII byte always passes (U+017F
/// uppercases to `S`). Rows the three-valued evaluation proves false skip the materialize.
struct Prefilter {
    /// Lowercase needle per term, or `None` when raw bytes cannot decide the term.
    needles: Vec<Option<Vec<u8>>>,
    /// Terms the bulk pass settles alone: every scanned column is covered, so the term holds
    /// exactly when its bulk bit is set, with no source text read.
    bulk_only: Vec<bool>,
    /// The bulk hit sets, by term.
    bulk_hits: Vec<Option<Vec<u64>>>,
    /// A substring searcher for needles with no letters (digits, punctuation), where case does
    /// not matter: much faster than a scan on the first byte when that byte is a common digit.
    finders: Vec<Option<memchr::memmem::Finder<'static>>>,
}

impl Prefilter {
    fn new(doc: &Doc, spec: &MatcherSpec, bulk: Option<&Bulk>) -> Self {
        let raw_text = |name: &str| -> bool {
            let Some(i) = doc.col_index(name) else {
                return false;
            };
            if doc.cols[i].ty != ColumnType::Text {
                return false;
            }
            match doc.def.loader {
                LoaderKind::Generic => true,
                LoaderKind::Shared(_) => doc.def.columns.get(i).is_some_and(|c| {
                    c.computed.is_none() && c.converter.is_none() && !c.header_names.is_empty()
                }),
                LoaderKind::HandParsed(_) => false,
            }
        };
        let covered = |c: usize| bulk.is_some_and(|b| b.cols[c]);
        let needles: Vec<Option<Vec<u8>>> = spec
            .terms
            .iter()
            .map(|t| {
                // The raw-text columns decide by needle; covered columns are the bulk bits' business.
                let ok = t.scan.iter().any(|&c| !covered(c))
                    && t.mode != TermMode::Like
                    && t.scan
                        .iter()
                        .all(|&c| covered(c) || raw_text(&spec.columns[c].name))
                    && t.folded.is_ascii()
                    && !t.folded.contains(['"', '\\'])
                    && !t.folded.is_empty();
                ok.then(|| t.folded.to_ascii_lowercase().into_bytes())
            })
            .collect();
        let bulk_only = spec
            .terms
            .iter()
            .map(|t| !t.scan.is_empty() && t.scan.iter().all(|&c| covered(c)))
            .collect();
        let bulk_hits = bulk.map_or_else(|| vec![None; spec.terms.len()], |b| b.hits.clone());
        let finders = needles
            .iter()
            .map(|n: &Option<Vec<u8>>| {
                n.as_ref()
                    .filter(|n| !n.iter().any(u8::is_ascii_alphabetic))
                    .map(|n| memchr::memmem::Finder::new(n).into_owned())
            })
            .collect();
        Self {
            needles,
            bulk_only,
            bulk_hits,
            finders,
        }
    }

    fn any(&self) -> bool {
        self.needles.iter().any(Option::is_some) || self.bulk_only.iter().any(|b| *b)
    }

    /// True when some term needs the record's bytes (a needle to look for).
    fn needs_record(&self) -> bool {
        self.needles.iter().any(Option::is_some)
    }

    fn contains(rec: &[u8], needle: &[u8]) -> bool {
        let (lo, hi) = (needle[0], needle[0].to_ascii_uppercase());
        let mut at = 0;
        while let Some(p) = memchr::memchr2(lo, hi, &rec[at..]) {
            let s = at + p;
            if rec.len() - s >= needle.len()
                && rec[s..s + needle.len()].eq_ignore_ascii_case(needle)
            {
                return true;
            }
            at = s + 1;
        }
        false
    }

    /// `Some(false)` proves the expression false for this record; `None` is unknown.
    fn eval(
        &self,
        e: &MatchExpr,
        line: u32,
        rec: &[u8],
        ascii: bool,
        memo: &mut [Option<bool>],
    ) -> Option<bool> {
        match e {
            MatchExpr::True => Some(true),
            MatchExpr::Ne(_) => None,
            MatchExpr::Term(i) => {
                // A term some covered column matched is true, whatever the other columns say.
                if let Some(bits) = &self.bulk_hits[*i]
                    && bit(bits, line)
                {
                    return Some(true);
                }
                if self.bulk_only[*i] {
                    return Some(false);
                }
                let needle = self.needles[*i].as_ref()?;
                if !ascii {
                    return None;
                }
                let r = *memo[*i].get_or_insert_with(|| match &self.finders[*i] {
                    Some(f) => f.find(rec).is_some(),
                    None => Self::contains(rec, needle),
                });
                (!r).then_some(false)
            }
            MatchExpr::And(v) => {
                let mut all_true = true;
                for x in v {
                    match self.eval(x, line, rec, ascii, memo) {
                        Some(false) => return Some(false),
                        Some(true) => {}
                        None => all_true = false,
                    }
                }
                all_true.then_some(true)
            }
            MatchExpr::Or(v) => {
                let mut all_false = true;
                for x in v {
                    match self.eval(x, line, rec, ascii, memo) {
                        Some(true) => return Some(true),
                        Some(false) => {}
                        None => all_false = false,
                    }
                }
                all_false.then_some(false)
            }
            MatchExpr::Not(x) => self.eval(x, line, rec, ascii, memo).map(|b| !b),
        }
    }
}

/// The cached hit set for `spec`, if a search already built it. Takes no connection.
pub fn cached(doc: &Doc, spec: &MatcherSpec) -> Option<Arc<Vec<u64>>> {
    doc.search_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&format!("{spec:?}"))
        .cloned()
}

/// Runs a matcher spec over every row of the tab. Cached by spec, so a sort or group change
/// that keeps the search reuses the bitset. `stale` says whether the caller's view has been
/// replaced; an interrupted typed-column query of a stale build ends it with `StaleGeneration`.
pub fn run_spec(
    doc: &Doc,
    spec: &MatcherSpec,
    conn: &Conn,
    stale: &dyn Fn() -> bool,
) -> Result<Arc<Vec<u64>>, IpcError> {
    // R-C: a tab whose source changed runs no search, and a search that ends over a changed
    // source is dropped before it reaches the cache (guard here, and again after the row pass).
    doc.guard()?;
    let key = format!("{spec:?}");
    if let Some(hit) = doc
        .search_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
    {
        return Ok(hit.clone());
    }
    let cols: Vec<Option<usize>> = spec
        .columns
        .iter()
        .map(|c| doc.col_index(&c.name))
        .collect();
    let mut used = vec![false; spec.columns.len()];
    for t in &spec.terms {
        for &c in t.scan.iter().chain(&t.pruned) {
            used[c] = true;
        }
    }
    let rows = doc.rows();
    // Typed columns answer from the store's table; the row pass below parses only what is left.
    let bulk = bulk_pass(doc, spec, conn, &cols, &used, stale)
        .map_err(|Stale| IpcError::StaleGeneration)?;
    let pre = Prefilter::new(doc, spec, bulk.as_ref());
    let needed: Vec<usize> = cols
        .iter()
        .zip(&used)
        .enumerate()
        .filter(|(k, _)| !bulk.as_ref().is_some_and(|b| b.cols[*k]))
        .filter_map(|(_, (c, u))| c.filter(|_| *u))
        .collect();
    let need_kinds = doc.date_format.contains(['z', 'K']);
    let mut bits = vec![0u64; bitset_words(rows)];
    let words_per_chunk = CHUNK_LINES / 64;
    bits.par_chunks_mut(words_per_chunk)
        .enumerate()
        .for_each(|(ci, chunk)| {
            let mut memo: Vec<Option<bool>> = vec![None; spec.terms.len()];
            let mut kinds: Vec<timeline_reviewer_core::wintz::Kind> = Vec::new();
            let mut folded: Vec<Option<Option<String>>> = vec![None; spec.columns.len()];
            let mut tmemo: Vec<Option<bool>> = vec![None; spec.terms.len()];
            let first = (ci * CHUNK_LINES) as u32;
            for off in 0..(chunk.len() * 64) as u32 {
                let line = first + off;
                if line == 0 || line > rows {
                    continue;
                }
                let mut rec_opt = None;
                if pre.any() {
                    memo.iter_mut().for_each(|m| *m = None);
                    // Only a needle needs the record's bytes; a term the bulk pass settles does not.
                    let verdict = if pre.needs_record() {
                        let Some(r) = doc.record(line) else {
                            continue;
                        };
                        let v = pre.eval(&spec.expr, line, &r, r.is_ascii(), &mut memo);
                        rec_opt = Some(r);
                        v
                    } else {
                        pre.eval(&spec.expr, line, &[], false, &mut memo)
                    };
                    match verdict {
                        Some(false) => continue,
                        // Proved true from the bulk bits alone: no need to read the row.
                        Some(true) => {
                            chunk[(off / 64) as usize] |= 1 << (off % 64);
                            continue;
                        }
                        None => {}
                    }
                }
                let rec = match rec_opt {
                    Some(r) => r,
                    None => match doc.record(line) {
                        Some(r) => r,
                        None => continue,
                    },
                };
                let mut row = RowValues::default();
                let rr = RecordRef { line, bytes: &rec };
                // Digit and date terms convert only the scanned columns (`materialize_columns`);
                // a `z` or `K` in the date format needs each cell's kind, so it converts all.
                let ok = if need_kinds {
                    doc.loader
                        .materialize_kinds(rr, doc.def, &mut row, &mut kinds)
                } else {
                    doc.loader
                        .materialize_columns(rr, doc.def, &needed, &mut row)
                };
                if ok.is_err() {
                    continue;
                }
                // Same semantics as `MatcherSpec::matches_row`, with each column's folded
                // display text built on first use and an ASCII fast path for the fold.
                let mut ctx = RowCtx {
                    doc,
                    row: &row,
                    kinds: &kinds,
                    cols: &cols,
                    used: &used,
                    folded: &mut folded,
                    buf: String::new(),
                    line,
                    bulk: bulk.as_ref(),
                };
                ctx.folded.iter_mut().for_each(|f| *f = None);
                tmemo.iter_mut().for_each(|m| *m = None);
                if eval_expr(spec, &spec.expr, &mut ctx, &mut tmemo) {
                    chunk[(off / 64) as usize] |= 1 << (off % 64);
                }
            }
        });
    doc.guard()?;
    let bits = Arc::new(bits);
    let mut cache = doc.search_cache.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= 4 {
        cache.clear();
    }
    cache.insert(key, bits.clone());
    Ok(bits)
}

/// Terms as Find across files takes them: trimmed, blanks dropped, duplicates removed ignoring
/// case (S-09). Returned in first-seen order, as typed.
pub fn clean_terms(raw: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    raw.iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty() && seen.insert(fold::fold(t)))
        .collect()
}

/// Row count per term for one file: the rows whose `ToString` text contains the term.
/// `None` for Excel files (S-08: skipped and named), and for a tab whose source changed or
/// failed (R-C, R-D): its Messages Error says why, and no count from a changed source is shown.
pub fn find_in_doc(doc: &Doc, terms: &[String]) -> Option<Vec<u64>> {
    if doc.is_excel {
        return None;
    }
    doc.guard().ok()?;
    let folded: Vec<String> = terms.iter().map(|t| fold::fold(t)).collect();
    let ac = AhoCorasick::builder()
        .match_kind(MatchKind::Standard)
        .build(&folded)
        .ok()?;
    let rows = doc.rows();
    let n = terms.len();
    let counts: Vec<u64> = (1..=rows)
        .collect::<Vec<_>>()
        .par_chunks(CHUNK_LINES)
        .map(|lines| {
            let mut local = vec![0u64; n];
            let mut hit = vec![false; n];
            for &line in lines {
                let Some(row) = doc.materialize(line) else {
                    continue;
                };
                let text = if doc.is_generic {
                    tostring::generic_find_text(&row)
                } else {
                    tostring::to_string_text(doc.def, &row)
                };
                hit.iter_mut().for_each(|h| *h = false);
                for m in ac.find_overlapping_iter(&fold::fold(&text)) {
                    hit[m.pattern().as_usize()] = true;
                }
                for (i, h) in hit.iter().enumerate() {
                    local[i] += u64::from(*h);
                }
            }
            local
        })
        .reduce(
            || vec![0u64; n],
            |mut a, b| {
                a.iter_mut().zip(b).for_each(|(x, y)| *x += y);
                a
            },
        );
    doc.guard().ok()?;
    Some(counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interrupted_stale_build_ends_and_a_current_one_retries() {
        let mut calls = 0;
        let r = retry_interrupted(
            || {
                calls += 1;
                Err::<u8, _>(StoreError::Interrupted)
            },
            &|| true,
        );
        assert!(
            r.is_err(),
            "a stale build is dropped, not run again on the slow path"
        );
        assert_eq!(calls, 1);

        let mut calls = 0;
        let r = retry_interrupted(
            || {
                calls += 1;
                if calls < 3 {
                    Err(StoreError::Interrupted)
                } else {
                    Ok(7u8)
                }
            },
            &|| false,
        );
        assert_eq!(r.ok().flatten(), Some(7));
        assert_eq!(calls, 3, "a late interrupt on a current build is retried");

        let mut calls = 0;
        let r = retry_interrupted(
            || {
                calls += 1;
                Err::<u8, _>(StoreError::Interrupted)
            },
            &|| false,
        );
        assert_eq!(
            r.ok().flatten(),
            None,
            "an endless interrupt falls back to the row pass"
        );
        assert_eq!(calls, 4);
    }
}
