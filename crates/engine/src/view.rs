//! Views: `ViewState` -> plan -> hit tables -> row IDs and the flattened group model.
//!
//! Every `set_view_state` takes a new generation. The query runs on the file's own connection;
//! a newer generation interrupts the running one (P16) and a stale result is dropped.

use crate::Inner;
use crate::model::Doc;
use crate::search;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use timeline_reviewer_core::ipc::{IpcError, ViewReady};
use timeline_reviewer_core::{ColumnType, FilterNode, Value, ViewState};
use timeline_reviewer_query::{Clock, ColumnDef, MatcherSpec, PlanContext, Schema, plan};
use timeline_reviewer_store::StoreError;

/// One group row of the flattened model.
#[derive(Clone, Debug)]
pub struct GroupRow {
    pub label: String,
    pub count: u64,
}

/// Flat entries are `u32`: the high bit marks a group row (the rest is the node ID); otherwise
/// the entry is a position in `Snapshot::lines`.
pub const GROUP_BIT: u32 = 0x8000_0000;

pub struct Snapshot {
    pub generation: u64,
    pub view: ViewState,
    /// Data rows in view order (group order first, then the sort).
    pub lines: Arc<Vec<u32>>,
    /// Group rows per level, in view order.
    pub levels: Arc<Vec<Vec<GroupRow>>>,
    pub level_cols: Arc<Vec<String>>,
    pub node_base: Vec<usize>,
    pub expanded: Vec<bool>,
    /// What the grid draws: group rows and the data rows under expanded groups.
    pub flat: Vec<u32>,
    pub highlight: Option<MatcherSpec>,
    pub hit_tables: Vec<String>,
    pub warnings: Vec<String>,
}

impl Snapshot {
    pub fn group_count(&self) -> u64 {
        self.levels.iter().map(|l| l.len() as u64).sum()
    }

    pub fn ready(&self) -> ViewReady {
        ViewReady {
            generation: self.generation,
            row_count: self.flat.len() as u64,
            group_count: self.group_count(),
        }
    }

    /// Node ID of a group row, or `None` for a data row.
    pub fn node_at(&self, pos: usize) -> Option<u32> {
        self.flat
            .get(pos)
            .and_then(|&e| (e & GROUP_BIT != 0).then_some(e & !GROUP_BIT))
    }

    /// `(level, index)` of a node ID.
    pub fn node_level(&self, node: u32) -> (usize, usize) {
        let node = node as usize;
        let level = self.node_base.partition_point(|&b| b <= node) - 1;
        (level, node - self.node_base[level])
    }
}

/// Flattens group rows and data rows. A node is expanded when `expanded[node]`.
pub fn flatten(
    levels: &[Vec<GroupRow>],
    base: &[usize],
    expanded: &[bool],
    rows: usize,
) -> Vec<u32> {
    if levels.is_empty() {
        return (0..rows as u32).collect();
    }
    struct Walk<'a> {
        levels: &'a [Vec<GroupRow>],
        base: &'a [usize],
        expanded: &'a [bool],
        ptr: Vec<usize>,
        data: u64,
        out: Vec<u32>,
    }
    impl Walk<'_> {
        fn visit(&mut self, k: usize, i: usize, emit: bool) {
            let node = self.base[k] + i;
            let count = self.levels[k][i].count;
            if emit {
                self.out.push(GROUP_BIT | node as u32);
            }
            let open = emit && self.expanded[node];
            if k + 1 == self.levels.len() {
                if open {
                    self.out
                        .extend((self.data..self.data + count).map(|p| p as u32));
                }
                self.data += count;
                return;
            }
            let mut taken = 0;
            while taken < count && self.ptr[k + 1] < self.levels[k + 1].len() {
                let c = self.ptr[k + 1];
                self.ptr[k + 1] += 1;
                taken += self.levels[k + 1][c].count;
                self.visit(k + 1, c, open);
            }
        }
    }
    let mut w = Walk {
        levels,
        base,
        expanded,
        ptr: vec![0; levels.len()],
        data: 0,
        out: Vec::new(),
    };
    for i in 0..levels[0].len() {
        w.ptr[0] = i + 1;
        w.visit(0, i, true);
    }
    w.out
}

fn now_ticks() -> i64 {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    621_355_968_000_000_000 + (d.as_nanos() / 100) as i64
}

pub fn schema_of(doc: &Doc) -> Schema {
    let vis = doc.visible.read().unwrap_or_else(|e| e.into_inner());
    Schema::new(
        doc.cols
            .iter()
            .zip(vis.iter())
            .map(|(c, v)| ColumnDef {
                name: c.name.clone(),
                ty: c.ty,
                visible: *v,
            })
            .collect(),
    )
}

fn failed(e: impl std::fmt::Display) -> IpcError {
    IpcError::Failed {
        message: e.to_string(),
    }
}

/// The error a store call gives a view build. An I/O failure also writes the one Messages
/// Error that names the run folder (R-D).
fn store_err(doc: &Doc, e: StoreError) -> IpcError {
    match e {
        StoreError::Interrupted => IpcError::StaleGeneration,
        e => {
            doc.note_store_error(&e);
            failed(e)
        }
    }
}

/// True when the view sorts or groups on a text column (so it needs a sort key).
fn needs_keys(doc: &Doc, view: &ViewState) -> bool {
    view.sort
        .iter()
        .map(|s| s.field.as_str())
        .chain(view.groups.iter().map(|g| g.0.as_str()))
        .any(|f| {
            doc.col_index(f)
                .is_some_and(|i| doc.cols[i].ty == ColumnType::Text)
        })
}

/// Keeps a build counted as in flight until its snapshot is installed or dropped.
pub(crate) struct BuildGuard<'a>(&'a Doc);

impl Drop for BuildGuard<'_> {
    fn drop(&mut self) {
        self.0.inflight.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The `temp.s{id}_g{gen}` hit tables a build has created. Dropped with the guard unless the
/// build installs them (`take`), so a build that errors after `hits_append` (interrupted, or
/// stale by the generation check) leaves none behind.
struct HitTables<'a> {
    doc: &'a Doc,
    names: Vec<String>,
}

impl HitTables<'_> {
    fn take(&mut self) -> Vec<String> {
        std::mem::take(&mut self.names)
    }
}

impl Drop for HitTables<'_> {
    fn drop(&mut self) {
        if self.names.is_empty() {
            return;
        }
        let conn = self.doc.conn.lock().unwrap_or_else(|e| e.into_inner());
        for t in &self.names {
            // A newer build's interrupt can land on this statement; retry a few times.
            for _ in 0..3 {
                if conn
                    .execute_batch(&format!("DROP TABLE IF EXISTS temp.{t}"))
                    .is_ok()
                {
                    break;
                }
            }
        }
    }
}

/// Takes the next generation for a build and counts the build as in flight. The two happen
/// under `gen_lock` so `reexpand` never sees one without the other.
pub(crate) fn begin(doc: &Doc) -> (u64, BuildGuard<'_>) {
    let _g = doc.gen_lock.lock().unwrap_or_else(|e| e.into_inner());
    doc.inflight.fetch_add(1, Ordering::SeqCst);
    let generation = doc.generation.fetch_add(1, Ordering::SeqCst) + 1;
    (generation, BuildGuard(doc))
}

fn alias_filter(n: &mut FilterNode) {
    use FilterNode as F;
    match n {
        F::Column { name } => {
            let alias = timeline_reviewer_core::ipc::page_columns::field_name(name);
            if alias != name.as_str() {
                *name = alias.to_string();
            }
        }
        F::And { children } | F::Or { children } => children.iter_mut().for_each(alias_filter),
        F::Not { child } => alias_filter(child),
        F::Compare { left, right, .. } | F::Arithmetic { left, right, .. } => {
            alias_filter(left);
            alias_filter(right);
        }
        F::In { operand, values } => {
            alias_filter(operand);
            values.iter_mut().for_each(alias_filter);
        }
        F::Between { operand, low, high } => {
            alias_filter(operand);
            alias_filter(low);
            alias_filter(high);
        }
        F::Like { operand, pattern } => {
            alias_filter(operand);
            alias_filter(pattern);
        }
        F::IsNull { operand } => alias_filter(operand),
        F::Function { args, .. } => args.iter_mut().for_each(alias_filter),
        F::Literal { .. } | F::Unsupported { .. } => {}
    }
}

/// Maps the wire names `__line`/`__tag` to Line/Tag in every column slot of the view, then
/// rejects a sort or group column the file does not have (the plan would drop it silently).
pub(crate) fn resolve_view(doc: &Doc, mut view: ViewState) -> Result<ViewState, IpcError> {
    use timeline_reviewer_core::ipc::page_columns::field_name;
    for s in &mut view.sort {
        s.field = field_name(&s.field).to_string();
    }
    for g in &mut view.groups {
        g.0 = field_name(&g.0).to_string();
    }
    if let Some(f) = view.filter.as_mut() {
        alias_filter(f);
    }
    let virt = |n: &str| n.eq_ignore_ascii_case("line") || n.eq_ignore_ascii_case("tag");
    if let Some(s) = view
        .sort
        .iter()
        .find(|s| !virt(&s.field) && doc.col_index(&s.field).is_none())
    {
        return Err(failed(format!("unknown sort column {}", s.field)));
    }
    if let Some(g) = view.groups.iter().find(|g| doc.col_index(&g.0).is_none()) {
        // Group levels carry typed keys of schema columns; Line and Tag have none.
        let why = if virt(&g.0) {
            "cannot group by"
        } else {
            "unknown group column"
        };
        return Err(failed(format!("{why} {}", g.0)));
    }
    Ok(view)
}

pub(crate) fn build(
    inner: &Inner,
    doc: &Arc<Doc>,
    generation: u64,
    view: ViewState,
    expanded_from: Option<&Snapshot>,
) -> Result<Snapshot, IpcError> {
    #[cfg(test)]
    inner.hook(crate::Stage::BuildStart, generation);
    let needs = needs_keys(doc, &view);
    if !needs {
        // A view that needs no key does not wait for the background build: pause it and stop
        // the statement it is running (the key build resumes afterwards).
        doc.sk.pause.store(true, Ordering::SeqCst);
    }
    doc.interrupt.interrupt();
    let mut hit_tables = HitTables {
        doc,
        names: Vec::new(),
    };
    let result = (|| {
        let conn = doc.conn.lock().unwrap_or_else(|e| e.into_inner());
        let schema = schema_of(doc);
        let date_format = doc.date_format.clone();
        let custom: Vec<&str> = doc.custom_sort.iter().map(String::as_str).collect();
        let mut tried: Vec<String> = Vec::new();
        let mut the_plan;
        loop {
            let sort_keys: Vec<String> = doc
                .cols
                .iter()
                .filter(|c| conn.sort_key_column(doc.id, &c.name).is_some())
                .map(|c| c.name.clone())
                .collect();
            let keys: Vec<&str> = sort_keys.iter().map(String::as_str).collect();
            let cx = PlanContext {
                file: doc.id,
                generation,
                schema: &schema,
                clock: Clock::new(now_ticks()),
                date_format: &date_format,
                custom_sort: &custom,
                sort_keys: &keys,
            };
            the_plan = plan(&view, &cx).map_err(failed)?;
            let todo: Vec<String> = the_plan
                .materialize
                .iter()
                .filter(|c| !tried.iter().any(|t| t.eq_ignore_ascii_case(c)))
                .cloned()
                .collect();
            if todo.is_empty() {
                break;
            }
            for c in todo {
                // A column the store cannot key falls back to `tl_sortkey(column)`.
                if let Err(e) = conn.ensure_sort_key(doc.id, &c) {
                    doc.note_store_error(&e);
                }
                tried.push(c);
            }
        }
        if doc.generation.load(Ordering::SeqCst) != generation {
            return Err(IpcError::StaleGeneration);
        }
        // Hit tables: search first (Rust), then push.
        for h in &the_plan.hits {
            let bits = search::run_spec(doc, &h.spec, &conn, &|| {
                doc.generation.load(Ordering::SeqCst) != generation
            })?;
            if doc.generation.load(Ordering::SeqCst) != generation {
                return Err(IpcError::StaleGeneration);
            }
            let lines = search::lines_of(&bits);
            // Registered before the CREATE: whatever fails after it still drops the table.
            hit_tables.names.push(h.table.clone());
            conn.execute_batch(&format!(
                "DROP TABLE IF EXISTS temp.{0}; CREATE TEMP TABLE {0}(line UINTEGER)",
                h.table
            ))
            .map_err(|e| store_err(doc, e))?;
            conn.hits_append(&h.table, &lines)
                .map_err(|e| store_err(doc, e))?;
        }
        #[cfg(test)]
        inner.hook(crate::Stage::HitsBuilt, generation);
        let params = the_plan.duck_params();
        let lines = conn
            .row_ids_with(&the_plan.rows_sql, &params)
            .map_err(|e| store_err(doc, e))?;
        // Group levels.
        let mut level_cols: Vec<String> = Vec::new();
        for g in &view.groups {
            let known = doc.col_index(&g.0).map(|i| doc.cols[i].name.clone());
            if let Some(n) = known
                && !level_cols.iter().any(|c| c.eq_ignore_ascii_case(&n))
            {
                level_cols.push(n);
            }
        }
        if level_cols.len() != the_plan.group_sql.len() {
            level_cols.clear();
        }
        let mut levels: Vec<Vec<GroupRow>> = Vec::new();
        let group_sql = if level_cols.is_empty() {
            &[][..]
        } else {
            &the_plan.group_sql[..]
        };
        for (k, sql) in group_sql.iter().enumerate() {
            let cols: Vec<usize> = level_cols[..=k]
                .iter()
                .filter_map(|c| doc.col_index(c))
                .collect();
            let mut types: Vec<ColumnType> = cols.iter().map(|&c| doc.cols[c].ty).collect();
            types.push(ColumnType::Int64);
            let rows = conn
                .query_rows_with(sql, &params, &types)
                .map_err(|e| store_err(doc, e))?;
            let last = cols.len() - 1;
            levels.push(
                rows.into_iter()
                    .map(|mut r| {
                        let n = match r.pop() {
                            Some(Value::Int64(n)) => n as u64,
                            _ => 0,
                        };
                        let key = r.pop().unwrap_or(Value::Null);
                        GroupRow {
                            label: group_label(
                                &doc.cols[cols[last]].name,
                                &doc.display(cols[last], &key),
                                n,
                            ),
                            count: n,
                        }
                    })
                    .collect(),
            );
        }
        Ok((the_plan, lines, levels, level_cols))
    })();
    if !needs {
        doc.sk.pause.store(false, Ordering::SeqCst);
    }
    let (the_plan, lines, levels, level_cols) = result?;
    if doc.generation.load(Ordering::SeqCst) != generation {
        return Err(IpcError::StaleGeneration);
    }
    let mut node_base = Vec::new();
    let mut total = 0;
    for l in &levels {
        node_base.push(total);
        total += l.len();
    }
    let mut expanded = vec![false; total];
    if let Some(prev) = expanded_from
        && prev.levels.len() == levels.len()
    {
        for (k, l) in levels.iter().enumerate() {
            for (i, g) in l.iter().enumerate() {
                if prev.levels[k].get(i).is_some_and(|p| p.label == g.label) {
                    expanded[node_base[k] + i] = prev.expanded[prev.node_base[k] + i];
                }
            }
        }
    }
    let flat = flatten(&levels, &node_base, &expanded, lines.len());
    let _ = inner;
    Ok(Snapshot {
        generation,
        view,
        lines: Arc::new(lines),
        levels: Arc::new(levels),
        level_cols: Arc::new(level_cols),
        node_base,
        expanded,
        flat,
        highlight: the_plan.highlight,
        hit_tables: hit_tables.take(),
        warnings: the_plan.warnings,
    })
}

/// A snapshot with other expansion flags: same rows, a new generation. Fails with
/// `StaleGeneration` while a view build is in flight: the flags belong to the view on screen,
/// the build is replacing it, and a generation taken now would kill the build.
pub fn reexpand(doc: &Doc, prev: &Snapshot, expanded: Vec<bool>) -> Result<Snapshot, IpcError> {
    let generation = {
        let _g = doc.gen_lock.lock().unwrap_or_else(|e| e.into_inner());
        if doc.inflight.load(Ordering::SeqCst) > 0 {
            return Err(IpcError::StaleGeneration);
        }
        doc.generation.fetch_add(1, Ordering::SeqCst) + 1
    };
    let flat = flatten(&prev.levels, &prev.node_base, &expanded, prev.lines.len());
    Ok(Snapshot {
        generation,
        view: prev.view.clone(),
        lines: prev.lines.clone(),
        levels: prev.levels.clone(),
        level_cols: prev.level_cols.clone(),
        node_base: prev.node_base.clone(),
        expanded,
        flat,
        highlight: prev.highlight.clone(),
        hit_tables: Vec::new(),
        warnings: Vec::new(),
    })
}

/// Group row text as TLE renders it: `{field}: {value}  (Count: {N0})`. The two spaces are the
/// separator plus the layout's `DisplayFormat` (` (Count: {0:N0})`); an empty value leaves
/// `Host_Name:   (Count: 2,535)`.
pub(crate) fn group_label(field: &str, value: &str, n: u64) -> String {
    format!("{field}: {value}  (Count: {})", crate::pages::n0(n))
}
