//! Row pages (SPEC 3.14, path A): view positions -> records -> display text -> Arrow IPC.
//! Also the style table, format-rule evaluation, Highlight-mode spans, the copy builder, and
//! the sparse tall-row list for `*Zone*` columns (G-13).

use crate::model::Doc;
use crate::view::{GROUP_BIT, Snapshot};
use arrow::array::{
    ArrayRef, BinaryBuilder, BooleanBuilder, RecordBatch, StringBuilder, UInt8Builder,
    UInt16Builder, UInt32Builder,
};
use arrow::datatypes::{DataType, Field, Schema};
use arrow_ipc::writer::StreamWriter;
use rayon::prelude::*;
use serde::Serialize;
use std::sync::Arc;
use timeline_reviewer_core::fold::fold_char;
use timeline_reviewer_core::ipc::{
    FetchPageRequest, FetchTallRowsRequest, IpcError, StreamEvent, TallRows, encode_tall_rows,
    page_columns as pc,
};
use timeline_reviewer_core::{FilterNode, FormatRule, Value};
use timeline_reviewer_query::matcher::{MatchExpr, TermMode};
use timeline_reviewer_query::{Clock, Evaluator, Row};

/// .NET `N0` for counts (`1,234`).
pub fn n0(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// One entry of the per-snapshot style table. Index 0 is "no style".
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleEntry {
    pub background: Option<String>,
    pub text: Option<String>,
    pub bold: bool,
    pub italic: bool,
    /// The rule's font, replacing the grid font on the cells it formats. `None` keeps the grid
    /// font. A bold-only rule carries Tahoma 8.25 pt (825 centipoints), as its layout does.
    pub font_family: Option<String>,
    pub font_size_centipoints: Option<u32>,
    pub strikeout: bool,
    pub underline: bool,
}

impl StyleEntry {
    /// The style a rule's appearance draws with.
    pub fn from_appearance(a: &timeline_reviewer_core::Appearance) -> Self {
        let f = a.font.as_ref();
        let has_font = a.bold || f.is_some();
        StyleEntry {
            background: a.background.clone(),
            text: a.text.clone(),
            bold: a.bold,
            italic: f.is_some_and(|f| f.italic),
            font_family: has_font.then(|| {
                f.and_then(|f| f.family.clone())
                    .unwrap_or_else(|| "Tahoma".into())
            }),
            font_size_centipoints: has_font
                .then(|| f.and_then(|f| f.size_centipoints).unwrap_or(825)),
            strikeout: f.is_some_and(|f| f.strikeout),
            underline: f.is_some_and(|f| f.underline),
        }
    }

    /// Nothing set: draws as the grid does.
    pub fn is_empty(&self) -> bool {
        *self == StyleEntry::default()
    }

    /// This style with `over` on top: `over`'s back and text colors where it sets them, and its
    /// font when it has one (family, size, and bold, italic, strikeout, underline are one
    /// attribute). This is the merge of matching rules in order (a later rule wins per
    /// attribute) and of a cell's style over its row's.
    pub fn overlay(&self, over: &StyleEntry) -> StyleEntry {
        let mut out = self.clone();
        if over.background.is_some() {
            out.background.clone_from(&over.background);
        }
        if over.text.is_some() {
            out.text.clone_from(&over.text);
        }
        if over.font_family.is_some() {
            out.bold = over.bold;
            out.italic = over.italic;
            out.font_family.clone_from(&over.font_family);
            out.font_size_centipoints = over.font_size_centipoints;
            out.strikeout = over.strikeout;
            out.underline = over.underline;
        }
        out
    }
}

/// The style table of a file's live rules: the rules' own styles in rule order from index 1, then
/// every merged style a page build interned (several rules matching one row). Index 0 is "no
/// style". Each page carries the table as it was when the page was built.
#[derive(Default)]
pub struct StylePool {
    pub entries: Vec<StyleEntry>,
    index: std::collections::HashMap<StyleEntry, u16>,
}

impl StylePool {
    /// A pool holding `seeds` (index 0 is the empty style).
    pub fn seeded(seeds: Vec<StyleEntry>) -> Self {
        StylePool {
            entries: seeds,
            index: Default::default(),
        }
    }

    /// The index of `e`, adding it when new; an empty style is 0.
    pub fn intern(&mut self, e: StyleEntry) -> u16 {
        if e.is_empty() {
            return 0;
        }
        if let Some(i) = self.entries.iter().position(|x| *x == e) {
            return i as u16;
        }
        if let Some(i) = self.index.get(&e) {
            return *i;
        }
        let Ok(i) = u16::try_from(self.entries.len()) else {
            return 0;
        };
        self.entries.push(e.clone());
        self.index.insert(e, i);
        i
    }
}

/// Which cells an aggregate rule (Unique/Duplicate Rules) formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AggKind {
    Duplicate,
    Unique,
}

/// A cell's value as the aggregate rules compare it: the stored value itself, not its display
/// text, so two distinct values that display alike stay two values. Doubles compare by bits
/// with `-0.0` and `0.0` (and every NaN) alike, as the store's GROUP BY does.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AggKey {
    Text(String),
    Int(i64),
    UInt(u64),
    Double(u64),
    Bool(bool),
    Ticks(i64),
    Duration(i64),
}

/// The key of a non-null value.
pub fn agg_key(v: &Value) -> Option<AggKey> {
    Some(match v {
        Value::Null => return None,
        Value::Text(s) => AggKey::Text(s.clone()),
        Value::Int64(n) => AggKey::Int(*n),
        Value::UInt64(n) => AggKey::UInt(*n),
        Value::Double(d) => AggKey::Double(if *d == 0.0 {
            0
        } else if d.is_nan() {
            f64::NAN.to_bits()
        } else {
            d.to_bits()
        }),
        Value::Bool(b) => AggKey::Bool(*b),
        Value::Ticks(t) => AggKey::Ticks(t.0),
        Value::Duration(n) => AggKey::Duration(*n),
    })
}

/// The values of one column that occur more than once in the file.
pub type AggSet = std::collections::HashSet<AggKey>;

/// Reports a Unique/Duplicate set that could not be built (the rules on it match nothing).
pub type AggErrorFn = Arc<dyn Fn(&IpcError) + Send + Sync>;

/// An aggregate rule's whole-column knowledge: every value that occurs more than once in the
/// file. `keys` is `None` until the set is built (and for good when the query failed): a rule
/// without its set matches nothing.
pub struct Agg {
    pub kind: AggKind,
    /// The column whose values are compared (the rule's `column`, not its apply-to column).
    pub source: usize,
    pub keys: Option<Arc<AggSet>>,
}

/// A format rule parsed once at load or when the layout changes.
pub struct CompiledRule {
    /// The criteria; an aggregate rule carries an empty placeholder and uses `agg`.
    pub node: FilterNode,
    /// Column index for a cell rule; `None` when the column is unknown or the rule colors the row.
    pub column: Option<usize>,
    pub apply_to_row: bool,
    pub style: u16,
    pub appearance: timeline_reviewer_core::Appearance,
    /// What the rule draws with (its seed in the [`StylePool`]).
    pub entry: StyleEntry,
    pub agg: Option<Agg>,
}

impl CompiledRule {
    /// Whether the rule formats this row. `ev.display` supplies the display text of typed cells.
    pub fn matches(&self, ev: &Evaluator, row: &Row) -> bool {
        match &self.agg {
            None => ev.matches(&self.node, row),
            Some(a) => {
                let Some(keys) = &a.keys else {
                    return false;
                };
                row.values
                    .get(a.source)
                    .and_then(agg_key)
                    .is_some_and(|k| keys.contains(&k) == (a.kind == AggKind::Duplicate))
            }
        }
    }
}

/// The merged styles of every rule matching one row: the row rules' merge, and per column the
/// cell rules' merge. Rules run in order and a later rule wins per attribute.
#[derive(Default)]
pub struct RowStyles {
    pub row: Option<StyleEntry>,
    pub cells: Vec<(usize, StyleEntry)>,
}

impl RowStyles {
    /// The style of column `col`: its cell merge over the row merge, per attribute.
    pub fn for_column(&self, col: usize) -> Option<StyleEntry> {
        let cell = self.cells.iter().find(|(c, _)| *c == col).map(|(_, s)| s);
        match (&self.row, cell) {
            (Some(r), Some(c)) => Some(r.overlay(c)),
            (Some(r), None) => Some(r.clone()),
            (None, Some(c)) => Some(c.clone()),
            (None, None) => None,
        }
    }
}

/// Evaluates `rules` against one row. The page builder and the export use this one function, so
/// the grid and the workbook draw the same style.
pub fn row_styles(rules: &[CompiledRule], ev: &Evaluator, row: &Row) -> RowStyles {
    let mut out = RowStyles::default();
    for r in rules {
        if !r.apply_to_row && r.column.is_none() {
            continue;
        }
        if !r.matches(ev, row) {
            continue;
        }
        if r.apply_to_row {
            out.row = Some(match &out.row {
                Some(a) => a.overlay(&r.entry),
                None => r.entry.clone(),
            });
        } else if let Some(c) = r.column {
            match out.cells.iter_mut().find(|(x, _)| *x == c) {
                Some((_, a)) => *a = a.overlay(&r.entry),
                None => out.cells.push((c, r.entry.clone())),
            }
        }
    }
    out
}

/// Compiles the enabled rules of a layout: expression rules, and the Unique/Duplicate kinds
/// (their value sets stay empty until [`attach_cached`] or the background build gives them).
/// Rules of other kinds are skipped.
pub fn compile_rules(
    doc_cols: &[crate::model::ColMeta],
    rules: &[FormatRule],
) -> (Vec<CompiledRule>, Vec<StyleEntry>) {
    let mut out = Vec::new();
    let mut styles = vec![StyleEntry::default()];
    let col_of = |name: &str| {
        doc_cols
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(name))
    };
    for r in rules.iter().filter(|r| r.enabled) {
        let agg_kind = match r.kind.as_str() {
            timeline_reviewer_core::FORMAT_RULE_KIND_DUPLICATE => Some(AggKind::Duplicate),
            timeline_reviewer_core::FORMAT_RULE_KIND_UNIQUE => Some(AggKind::Unique),
            _ => None,
        };
        let (node, agg) = if let Some(kind) = agg_kind {
            let Some(source) = col_of(&r.column) else {
                continue;
            };
            (
                FilterNode::Unsupported {
                    text: String::new(),
                },
                Some(Agg {
                    kind,
                    source,
                    keys: None,
                }),
            )
        } else {
            let Some(expr) = r.expression.as_deref() else {
                continue;
            };
            let Ok(node) = timeline_reviewer_query::parse(expr) else {
                continue;
            };
            (node, None)
        };
        let entry = StyleEntry::from_appearance(&r.appearance);
        styles.push(entry.clone());
        out.push(CompiledRule {
            entry,
            node,
            // The appearance goes to `ColumnApplyTo` when the rule has one, else to `Column`.
            column: col_of(r.column_apply_to.as_deref().unwrap_or(&r.column)),
            apply_to_row: r.apply_to_row,
            style: (styles.len() - 1) as u16,
            appearance: r.appearance.clone(),
            agg,
        });
    }
    (out, styles)
}

/// Display text of a typed cell, as the page builder shows it.
pub(crate) fn display_key(doc: &Doc, v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::Ticks(_) => Some(timeline_reviewer_export::display_text(v, &doc.fmt)),
        v => timeline_reviewer_query::eval::default_display(v),
    }
}

/// Gives each aggregate rule in `rules` the value set this file has already built for its column.
pub fn attach_cached(doc: &Doc, rules: &mut [CompiledRule]) {
    let sets = doc.agg_sets.lock().unwrap_or_else(|e| e.into_inner());
    for r in rules.iter_mut() {
        if let Some(a) = &mut r.agg
            && let Some(k) = sets.get(&a.source)
        {
            a.keys = Some(k.clone());
        }
    }
}

/// Compiles `format_rules` into the doc's live rules and style pool. A Unique/Duplicate rule gets
/// its column's set at once when the file has built it; otherwise it matches nothing while a
/// background thread builds the set (see [`start_aggregate_build`]).
pub fn install_rules(doc: &Arc<Doc>, format_rules: &[FormatRule], on_error: AggErrorFn) {
    let (mut rules, seeds) = compile_rules(&doc.cols, format_rules);
    attach_cached(doc, &mut rules);
    *doc.styles.lock().unwrap_or_else(|e| e.into_inner()) = StylePool::seeded(seeds);
    *doc.rules.write().unwrap_or_else(|e| e.into_inner()) = rules;
    start_aggregate_build(doc, on_error);
}

/// Whether no Unique/Duplicate set is being built now (the live rules have their sets, or a
/// failed build left them matching nothing).
pub fn aggregates_ready(doc: &Doc) -> bool {
    doc.agg_building
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_empty()
}

/// Builds, on a background thread, the value set of every source column the live aggregate rules
/// need and the file has not built: one `GROUP BY ... HAVING count(*) > 1` per column over the
/// whole file (not the filtered view). Each finished set goes into the file's cache and into the
/// live rules on that column, and a `StyleChanged` event tells the UI to fetch its pages again.
/// Until then, and for good when the query fails (`on_error` reports it), those rules match nothing.
pub fn start_aggregate_build(doc: &Arc<Doc>, on_error: AggErrorFn) {
    // A set a running build finished while these rules were being installed reaches them here.
    attach_cached(
        doc,
        &mut doc.rules.write().unwrap_or_else(|e| e.into_inner()),
    );
    let wanted: Vec<usize> = {
        let rules = doc.rules.read().unwrap_or_else(|e| e.into_inner());
        let sets = doc.agg_sets.lock().unwrap_or_else(|e| e.into_inner());
        let mut building = doc.agg_building.lock().unwrap_or_else(|e| e.into_inner());
        let mut v: Vec<usize> = rules
            .iter()
            .filter_map(|r| r.agg.as_ref().map(|a| a.source))
            .filter(|c| !sets.contains_key(c) && !building.contains(c))
            .collect();
        v.sort_unstable();
        v.dedup();
        building.extend(v.iter().copied());
        v
    };
    if wanted.is_empty() {
        return;
    }
    let d = doc.clone();
    let spawned = std::thread::Builder::new()
        .name("tlr-aggsets".into())
        .spawn(move || {
            #[cfg(target_os = "macos")]
            // SAFETY: sets the QoS class of this thread only.
            unsafe {
                libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
            }
            #[cfg(target_os = "linux")]
            // SAFETY: Linux keeps nice per thread, so who 0 lowers this thread only (C12).
            unsafe {
                libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            }
            for (i, &c) in wanted.iter().enumerate() {
                let built = loop {
                    if d.sk.cancel.load(std::sync::atomic::Ordering::SeqCst) {
                        // The file closed: nothing to build for.
                        let mut b = d.agg_building.lock().unwrap_or_else(|e| e.into_inner());
                        wanted[i..].iter().for_each(|c| {
                            b.remove(c);
                        });
                        return;
                    }
                    // A view build that interrupted the statement gets the connection first: wait
                    // while it is paused for or running, as the sort-key build does. The mutex is
                    // not fair, so re-locking at once could win it back and run the whole
                    // statement again under the waiting view.
                    while (d.sk.pause.load(std::sync::atomic::Ordering::SeqCst)
                        || d.inflight.load(std::sync::atomic::Ordering::SeqCst) > 0)
                        && !d.sk.cancel.load(std::sync::atomic::Ordering::SeqCst)
                    {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    let conn = d.conn.lock().unwrap_or_else(|e| e.into_inner());
                    // The close may have run between the checks above and the lock: its table is
                    // gone, and there is nothing to build for.
                    if d.sk.cancel.load(std::sync::atomic::Ordering::SeqCst) {
                        continue;
                    }
                    // Not routed through `note_store_error` (tle-ry9.35 V4, on purpose): a failure
                    // here already logs its own Warning below, and the rule matches nothing.
                    match conn.duplicate_values(d.id, &d.cols[c].name) {
                        // A newer view stopped the statement: the build goes on afterwards.
                        Err(timeline_reviewer_store::StoreError::Interrupted) => continue,
                        r => break r,
                    }
                };
                match built {
                    Ok(values) => {
                        let set: Arc<AggSet> =
                            Arc::new(values.iter().filter_map(agg_key).collect());
                        d.agg_sets
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(c, set.clone());
                        for r in d
                            .rules
                            .write()
                            .unwrap_or_else(|e| e.into_inner())
                            .iter_mut()
                        {
                            if let Some(a) = &mut r.agg
                                && a.source == c
                            {
                                a.keys = Some(set.clone());
                            }
                        }
                        d.agg_building
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&c);
                        d.sink.emit(StreamEvent::StyleChanged { file_id: d.id });
                    }
                    Err(err) => {
                        d.agg_building
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&c);
                        // A file closed under the statement fails it on the dropped table: no
                        // error for Messages then.
                        if !d.sk.cancel.load(std::sync::atomic::Ordering::SeqCst) {
                            on_error(&failed(err));
                        }
                    }
                }
            }
        });
    if spawned.is_err() {
        // No thread: the rules stay without their sets and match nothing.
        let mut b = doc.agg_building.lock().unwrap_or_else(|e| e.into_inner());
        b.clear();
    }
}

/// The file's style table now: the rules' styles in rule order, then the merged styles pages
/// have used. Pages carry their own copy; this is for callers that hold no page.
pub fn style_table(doc: &Doc) -> Vec<StyleEntry> {
    doc.styles
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entries
        .clone()
}

/// Metadata key of the style table a page carries (JSON array of style entries).
pub const STYLES_META: &str = "styles";

fn page_schema(cols: &[String], styles_json: String) -> Arc<Schema> {
    let mut f: Vec<Field> = cols
        .iter()
        .map(|c| Field::new(c, DataType::Utf8, false))
        .collect();
    f.push(Field::new(pc::LINE, DataType::UInt32, false));
    f.push(Field::new(pc::TAG, DataType::Boolean, false));
    f.push(Field::new(pc::KIND, DataType::UInt8, false));
    f.push(Field::new(pc::DEPTH, DataType::UInt8, false));
    f.push(Field::new(pc::GROUP_LABEL, DataType::Utf8, false));
    f.push(Field::new(pc::EXPANDED, DataType::Boolean, false));
    f.push(Field::new(pc::ROW_STYLE, DataType::UInt16, false));
    f.push(Field::new(pc::CELL_STYLE, DataType::Binary, false));
    f.push(Field::new(pc::HIGHLIGHTS, DataType::Binary, false));
    let meta = std::collections::HashMap::from([(STYLES_META.to_string(), styles_json)]);
    Arc::new(Schema::new_with_metadata(f, meta))
}

#[derive(Clone, Copy)]
enum Req {
    Line,
    Tag,
    Col(usize),
    Unknown,
}

fn resolve(doc: &Doc, name: &str) -> Req {
    let name = pc::field_name(name);
    if !doc.is_excel && name.eq_ignore_ascii_case("line") {
        Req::Line
    } else if !doc.is_excel && name.eq_ignore_ascii_case("tag") {
        Req::Tag
    } else {
        doc.col_index(name).map_or(Req::Unknown, Req::Col)
    }
}

fn utf16_offsets(text: &str) -> Vec<u32> {
    let mut v = Vec::with_capacity(text.chars().count() + 1);
    let mut at = 0u32;
    for c in text.chars() {
        v.push(at);
        at += c.len_utf16() as u32;
    }
    v.push(at);
    v
}

/// Terms that highlight: those not under a `Not`.
fn positive_terms(e: &MatchExpr, out: &mut Vec<usize>) {
    match e {
        MatchExpr::Term(i) => out.push(*i),
        MatchExpr::And(v) | MatchExpr::Or(v) => v.iter().for_each(|x| positive_terms(x, out)),
        MatchExpr::True | MatchExpr::Ne(_) | MatchExpr::Not(_) => {}
    }
}

/// Highlight spans in UTF-16 units: (start, length) of each occurrence of `term` in `text`.
fn spans(text: &str, term: &[char], mode: TermMode) -> Vec<(u32, u32)> {
    if term.is_empty() {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().map(fold_char).collect();
    let offs = utf16_offsets(text);
    let mut out = Vec::new();
    let mut push = |s: usize| out.push((offs[s], offs[s + term.len()] - offs[s]));
    match mode {
        TermMode::Contains => {
            let mut i = 0;
            while i + term.len() <= chars.len() {
                if chars[i..i + term.len()] == *term {
                    push(i);
                    i += term.len();
                } else {
                    i += 1;
                }
            }
        }
        TermMode::StartsWith if chars.starts_with(term) => push(0),
        TermMode::EndsWith if chars.ends_with(term) => push(chars.len() - term.len()),
        TermMode::Equals if chars == term => push(0),
        _ => {}
    }
    out
}

/// One page of the view. The change guard (amendment 12.7 R-C) runs before the page builds and
/// after it: a page built over a changed source is thrown away, so no page shows a byte from a
/// file other than the one that was opened.
pub fn build_page(doc: &Doc, snap: &Snapshot, req: &FetchPageRequest) -> Result<Vec<u8>, IpcError> {
    doc.guard()?;
    let page = build_page_rows(doc, snap, req)?;
    doc.guard()?;
    Ok(page)
}

fn build_page_rows(
    doc: &Doc,
    snap: &Snapshot,
    req: &FetchPageRequest,
) -> Result<Vec<u8>, IpcError> {
    let total = snap.flat.len() as u64;
    let start = req.start.min(total);
    let end = (start + u64::from(req.count)).min(total);
    let n = (end - start) as usize;
    let reqs: Vec<Req> = req.columns.iter().map(|c| resolve(doc, c)).collect();
    let mut cols: Vec<StringBuilder> = (0..reqs.len()).map(|_| StringBuilder::new()).collect();
    let (mut line_b, mut tag_b, mut kind_b, mut depth_b) = (
        UInt32Builder::with_capacity(n),
        BooleanBuilder::with_capacity(n),
        UInt8Builder::with_capacity(n),
        UInt8Builder::with_capacity(n),
    );
    let (mut label_b, mut exp_b, mut rstyle_b) = (
        StringBuilder::new(),
        BooleanBuilder::with_capacity(n),
        UInt16Builder::with_capacity(n),
    );
    let (mut cstyle_b, mut hl_b) = (BinaryBuilder::new(), BinaryBuilder::new());
    let rules = doc.rules.read().unwrap_or_else(|e| e.into_inner());
    // Highlight plan: (requested column position, folded term chars, mode).
    let mut hl_terms: Vec<(usize, Vec<char>, TermMode)> = Vec::new();
    if let Some(spec) = &snap.highlight {
        let mut ids = Vec::new();
        positive_terms(&spec.expr, &mut ids);
        for t in ids {
            let term = &spec.terms[t];
            let chars: Vec<char> = term.folded.chars().collect();
            for &sc in &term.scan {
                let name = &spec.columns[sc].name;
                if let Some(p) = req
                    .columns
                    .iter()
                    .position(|c| c.eq_ignore_ascii_case(name))
                {
                    hl_terms.push((p, chars.clone(), term.mode));
                }
            }
        }
    }
    let schema = crate::view::schema_of(doc);
    let clock = Clock::new(0);
    let disp = |v: &Value| -> Option<String> {
        match v {
            Value::Null => None,
            Value::Ticks(_) => Some(timeline_reviewer_export::display_text(v, &doc.fmt)),
            v => timeline_reviewer_query::eval::default_display(v),
        }
    };
    let mut ev = Evaluator::new(&schema, clock);
    ev.display = &disp;
    let mut text = String::new();
    for pos in start as usize..end as usize {
        let entry = snap.flat[pos];
        if entry & GROUP_BIT != 0 {
            let (level, idx) = snap.node_level(entry & !GROUP_BIT);
            let node = (entry & !GROUP_BIT) as usize;
            for c in &mut cols {
                c.append_value("");
            }
            line_b.append_value(0);
            tag_b.append_value(false);
            kind_b.append_value(1);
            depth_b.append_value(level as u8);
            label_b.append_value(&snap.levels[level][idx].label);
            exp_b.append_value(snap.expanded[node]);
            rstyle_b.append_value(0);
            cstyle_b.append_value(vec![0u8; reqs.len() * 2]);
            hl_b.append_value([]);
            continue;
        }
        let line = snap.lines[entry as usize];
        let (row, kinds) = doc.materialize_k(line).unzip();
        let kinds: Vec<_> = kinds.unwrap_or_default();
        let mut cell_styles = vec![0u16; reqs.len()];
        let mut row_style = 0u16;
        let tagged = doc.is_tagged(line);
        if let (Some(row), false) = (&row, rules.is_empty()) {
            // Every matching rule merges, a later rule winning per attribute; the merged styles
            // go into the style pool, and the page carries the pool.
            let rs = row_styles(
                &rules,
                &ev,
                &Row {
                    values: &row.0,
                    line,
                    tagged,
                },
            );
            if rs.row.is_some() || !rs.cells.is_empty() {
                let mut pool = doc.styles.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(s) = rs.row {
                    row_style = pool.intern(s);
                }
                for (c, s) in rs.cells {
                    let idx = pool.intern(s);
                    for (i, q) in reqs.iter().enumerate() {
                        if matches!(q, Req::Col(x) if *x == c) {
                            cell_styles[i] = idx;
                        }
                    }
                }
            }
        }
        let mut hl: Vec<u8> = Vec::new();
        for (i, q) in reqs.iter().enumerate() {
            text.clear();
            match q {
                Req::Line => text.push_str(&line.to_string()),
                Req::Tag => text.push_str(if tagged { "True" } else { "False" }),
                Req::Col(c) => {
                    if let Some(v) = row.as_ref().and_then(|r| r.0.get(*c)) {
                        doc.display_into(*c, v, kinds.get(*c).copied(), &mut text);
                    }
                }
                Req::Unknown => {}
            }
            for (p, term, mode) in &hl_terms {
                if *p == i {
                    for (s, l) in spans(&text, term, *mode) {
                        hl.extend_from_slice(&(i as u16).to_le_bytes());
                        hl.extend_from_slice(&s.to_le_bytes());
                        hl.extend_from_slice(&l.to_le_bytes());
                    }
                }
            }
            cols[i].append_value(&text);
        }
        line_b.append_value(line);
        tag_b.append_value(tagged);
        kind_b.append_value(0);
        depth_b.append_value(snap.levels.len() as u8);
        label_b.append_value("");
        exp_b.append_value(false);
        rstyle_b.append_value(row_style);
        cstyle_b.append_value(
            cell_styles
                .iter()
                .flat_map(|s| s.to_le_bytes())
                .collect::<Vec<u8>>(),
        );
        hl_b.append_value(hl);
    }
    let mut arrays: Vec<ArrayRef> = cols
        .iter_mut()
        .map(|c| Arc::new(c.finish()) as ArrayRef)
        .collect();
    arrays.push(Arc::new(line_b.finish()));
    arrays.push(Arc::new(tag_b.finish()));
    arrays.push(Arc::new(kind_b.finish()));
    arrays.push(Arc::new(depth_b.finish()));
    arrays.push(Arc::new(label_b.finish()));
    arrays.push(Arc::new(exp_b.finish()));
    arrays.push(Arc::new(rstyle_b.finish()));
    arrays.push(Arc::new(cstyle_b.finish()));
    arrays.push(Arc::new(hl_b.finish()));
    let styles_json = {
        let pool = doc.styles.lock().unwrap_or_else(|e| e.into_inner());
        serde_json::to_string(&pool.entries).map_err(failed)?
    };
    let schema = page_schema(&req.columns, styles_json);
    let batch = RecordBatch::try_new(schema.clone(), arrays).map_err(failed)?;
    let mut buf = Vec::with_capacity(64 * 1024);
    {
        let mut w = StreamWriter::try_new(&mut buf, &schema).map_err(failed)?;
        w.write(&batch).map_err(failed)?;
        w.finish().map_err(failed)?;
    }
    Ok(buf)
}

fn failed(e: impl std::fmt::Display) -> IpcError {
    IpcError::Failed {
        message: e.to_string(),
    }
}

/// Tab-separated text of a rectangle of the view (G-19): positions `rows`, the named columns,
/// optionally a header line. Group rows copy their label in the first column. The change guard
/// (R-C) runs before and after: a copy over a changed source is an error, not text.
pub fn copy_text(
    doc: &Doc,
    snap: &Snapshot,
    rows: std::ops::Range<u64>,
    columns: &[String],
    headers: bool,
) -> Result<String, IpcError> {
    doc.guard()?;
    let text = copy_text_rows(doc, snap, rows, columns, headers);
    doc.guard()?;
    Ok(text)
}

fn copy_text_rows(
    doc: &Doc,
    snap: &Snapshot,
    rows: std::ops::Range<u64>,
    columns: &[String],
    headers: bool,
) -> String {
    let reqs: Vec<Req> = columns.iter().map(|c| resolve(doc, c)).collect();
    let mut out = String::new();
    if headers {
        out.push_str(&columns.join("\t"));
        out.push('\n');
    }
    let end = rows.end.min(snap.flat.len() as u64);
    for pos in rows.start..end {
        let entry = snap.flat[pos as usize];
        if entry & GROUP_BIT != 0 {
            let (l, i) = snap.node_level(entry & !GROUP_BIT);
            out.push_str(&snap.levels[l][i].label);
            out.push('\n');
            continue;
        }
        let line = snap.lines[entry as usize];
        let (row, kinds) = doc.materialize_k(line).unzip();
        let kinds: Vec<_> = kinds.unwrap_or_default();
        for (i, q) in reqs.iter().enumerate() {
            if i > 0 {
                out.push('\t');
            }
            match q {
                Req::Line => out.push_str(&line.to_string()),
                Req::Tag => out.push_str(if doc.is_tagged(line) { "True" } else { "False" }),
                Req::Col(c) => {
                    if let Some(v) = row.as_ref().and_then(|r| r.0.get(*c)) {
                        doc.display_into(*c, v, kinds.get(*c).copied(), &mut out);
                    }
                }
                Req::Unknown => {}
            }
        }
        out.push('\n');
    }
    out
}

/// Lines in a `*Zone*` cell's display text (a row with line breaks grows to fit, G-13).
fn zone_lines(text: &str) -> u16 {
    let breaks = text.bytes().filter(|&b| b == b'\n').count();
    u16::try_from(breaks + 1).unwrap_or(u16::MAX)
}

/// The sparse `(Line, line count)` list of one `*Zone*` column over the whole file. Cached per
/// column: it depends on the data, not on the view.
fn zone_sparse(doc: &Doc, col: usize) -> Result<Arc<Vec<(u32, u16)>>, IpcError> {
    let key = doc.cols[col].name.to_ascii_lowercase();
    // R-C: the pass reads every record, so the guard runs before it and after it. A pass over
    // a changed source is dropped before it reaches the cache.
    doc.guard()?;
    if let Some(v) = doc
        .zone_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
    {
        return Ok(v.clone());
    }
    let mut found: Vec<(u32, u16)> = (1..=doc.rows())
        .collect::<Vec<_>>()
        .par_chunks(16_384)
        .flat_map_iter(|lines| {
            let mut v = Vec::new();
            for &line in lines {
                if let Some(row) = doc.materialize(line)
                    && let Some(Value::Text(t)) = row.0.get(col)
                    && t.contains('\n')
                {
                    v.push((line, zone_lines(t)));
                }
            }
            v
        })
        .collect();
    doc.guard()?;
    found.sort_unstable();
    let found = Arc::new(found);
    doc.zone_cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, found.clone());
    Ok(found)
}

/// `fetch_tall_rows`: for each requested `*Zone*` column, the view positions whose cell has a
/// line break, and the line count (checklist item 10).
pub fn tall_rows(
    doc: &Doc,
    snap: &Snapshot,
    req: &FetchTallRowsRequest,
) -> Result<Vec<u8>, IpcError> {
    let mut per_col: Vec<TallRows> = Vec::new();
    for name in &req.columns {
        let mut t = TallRows::default();
        if let Some(c) = doc.col_index(name).filter(|&c| doc.cols[c].zone) {
            let sparse = zone_sparse(doc, c)?;
            if !sparse.is_empty() {
                for (pos, &e) in snap.flat.iter().enumerate() {
                    if e & GROUP_BIT != 0 {
                        continue;
                    }
                    let line = snap.lines[e as usize];
                    if let Ok(i) = sparse.binary_search_by_key(&line, |&(l, _)| l) {
                        t.rows.push(pos as u32);
                        t.lines.push(sparse[i].1);
                    }
                }
            }
        }
        per_col.push(t);
    }
    encode_tall_rows(&per_col).map_err(failed)
}
