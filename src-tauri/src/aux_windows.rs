//! The windows beside the main one: the Cell contents viewers (D-05, G-26) and the super timeline
//! Details window (D-04). Each is a webview of the same page, told apart by the `window` query
//! parameter; the page asks for its content with a command once it has loaded.
//!
//! A test build (`e2e`) creates them hidden and records each in the dialog record (`kind` "window"),
//! so a run never puts a window on the user's screen; the page inside still loads and answers.

use crate::platform::OwnWebContext;
use crate::state::Shared;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{
    AppHandle, Emitter, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

/// Label prefix of the Cell contents windows; each gets a number.
pub const CELL_PREFIX: &str = "cell-viewer-";
/// Label of the one Details window.
pub const DETAILS_LABEL: &str = "super-details";
/// Event the Details window listens to: a new entry to show.
pub const DETAILS_UPDATE_EVENT: &str = "details-update";
/// Event the main window listens to: Previous record (false) or Next record (true).
pub const DETAILS_NAV_EVENT: &str = "details-nav";

/// What a Cell contents window shows: the cell's display text in the grid's font.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellPayload {
    pub text: String,
    pub font_name: String,
    pub font_size: String,
}

/// What the Details window needs on load: the entry now showing and the always-on-top setting.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailsState {
    pub entry: Option<Value>,
    pub on_top: bool,
}

#[derive(Default)]
pub struct Windows {
    cells: Mutex<HashMap<String, CellPayload>>,
    seq: AtomicU64,
    details: Mutex<Option<Value>>,
}

impl Windows {
    fn next_label(&self) -> String {
        format!(
            "{CELL_PREFIX}{}",
            self.seq.fetch_add(1, Ordering::SeqCst) + 1
        )
    }

    pub fn put_cell(&self, label: &str, p: CellPayload) {
        self.cells
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(label.to_owned(), p);
    }

    pub fn cell(&self, label: &str) -> Option<CellPayload> {
        self.cells
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(label)
            .cloned()
    }

    fn drop_cell(&self, label: &str) {
        self.cells
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(label);
    }

    fn set_entry(&self, v: Option<Value>) {
        *self.details.lock().unwrap_or_else(|e| e.into_inner()) = v;
    }

    fn entry(&self) -> Option<Value> {
        self.details
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// Size TLE gives the viewer (client area) and the smallest it can be resized to.
pub const CELL_SIZE: (f64, f64) = (814.0, 448.0);
pub const CELL_MIN: (f64, f64) = (792.0, 448.0);
/// Size TLE gives the Details window.
pub const DETAILS_SIZE: (f64, f64) = (1231.0, 728.0);

/// The window is going away: its content is released. Closing the Details window hides it instead
/// (D-04), which the caller handles before this.
pub fn on_destroyed<R: Runtime>(app: &AppHandle<R>, label: &str) {
    if label.starts_with(CELL_PREFIX)
        && let Some(w) = app.try_state::<Windows>()
    {
        w.drop_cell(label);
    }
}

#[cfg(feature = "e2e")]
fn record<R: Runtime>(app: &AppHandle<R>, title: &str, text: &str) {
    if let Some(sh) = app.try_state::<std::sync::Arc<Shared>>() {
        sh.record_dialog("window", title, text);
    }
}

#[cfg(not(feature = "e2e"))]
fn record<R: Runtime>(_app: &AppHandle<R>, _title: &str, _text: &str) {}

/// Windows show unless this is a test build.
const SHOWN: bool = cfg!(not(feature = "e2e"));

/// Takes the app menu bar off a sub-window on Linux. Tauri gives every window built without its
/// own menu the app-wide one (tauri 2.12.5 `window/mod.rs`, `WindowBuilder::build`), but TLE's
/// sub-windows have no menu bar, and the fixed-size Settings and Quick help windows would clip.
/// Every sub-window builder builds hidden (`.visible(false)`), calls this, and only then shows the
/// window, so the bar never paints even for a frame (the removal is queued on the main thread, and
/// a window shown at build time could paint before it runs). macOS has one app-wide menu bar
/// (never per window), so nothing changes there. Copy in a sub-window is WebKit's own Ctrl+C.
pub(crate) fn no_menu<R: Runtime>(w: &WebviewWindow<R>) -> tauri::Result<()> {
    #[cfg(target_os = "linux")]
    w.remove_menu()?;
    #[cfg(not(target_os = "linux"))]
    let _ = w;
    Ok(())
}

fn page(window: &str) -> WebviewUrl {
    WebviewUrl::App(format!("index.html?window={window}").into())
}

/// Opens a Cell contents window with `p`.
pub fn open_cell<R: Runtime>(app: &AppHandle<R>, p: CellPayload) -> tauri::Result<String> {
    let windows = app.state::<Windows>();
    let label = windows.next_label();
    record(app, "Cell contents", &p.text);
    windows.put_cell(&label, p);
    let w = WebviewWindowBuilder::new(app, &label, page("cell"))
        .title("Cell contents")
        .inner_size(CELL_SIZE.0, CELL_SIZE.1)
        .min_inner_size(CELL_MIN.0, CELL_MIN.1)
        .resizable(true)
        .theme(crate::menu::saved_theme(app))
        .center()
        // Dropped files open in the main window only (X13).
        .disable_drag_drop_handler()
        .incognito(crate::platform::INCOGNITO)
        .own_web_context(app, &label)
        .visible(false)
        .build()?;
    no_menu(&w)?;
    if SHOWN {
        w.show()?;
    }
    Ok(label)
}

fn details_window<R: Runtime>(app: &AppHandle<R>) -> Option<WebviewWindow<R>> {
    app.get_webview_window(DETAILS_LABEL)
}

/// The window title an entry carries (D-04: "Details for super timeline entry. Line # N, Inode: M").
fn entry_title(entry: &Value) -> String {
    entry
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Details")
        .to_owned()
}

/// Shows the Details window for `entry` (creating it on first use) and brings it to the front.
pub fn show_details<R: Runtime>(
    app: &AppHandle<R>,
    entry: Value,
    on_top: bool,
) -> tauri::Result<()> {
    let windows = app.state::<Windows>();
    windows.set_entry(Some(entry.clone()));
    if let Some(w) = details_window(app) {
        let _ = w.set_title(&entry_title(&entry));
        let _ = app.emit_to(DETAILS_LABEL, DETAILS_UPDATE_EVENT, entry);
        if SHOWN {
            w.show()?;
            w.unminimize()?;
            w.set_focus()?;
        }
        return Ok(());
    }
    let title = entry_title(&entry);
    record(app, &title, &entry.to_string());
    let w = WebviewWindowBuilder::new(app, DETAILS_LABEL, page("details"))
        .title(&title)
        .inner_size(DETAILS_SIZE.0, DETAILS_SIZE.1)
        .resizable(true)
        .theme(crate::menu::saved_theme(app))
        .center()
        .always_on_top(on_top)
        .disable_drag_drop_handler()
        .incognito(crate::platform::INCOGNITO)
        .own_web_context(app, DETAILS_LABEL)
        .visible(false)
        .build()?;
    no_menu(&w)?;
    if SHOWN {
        w.show()?;
    }
    Ok(())
}

/// The shown entry changed (the grid focus moved, or a record was chosen with Previous or Next).
/// Nothing happens while the window is hidden: it loads the entry when it is shown again.
pub fn update_details<R: Runtime>(app: &AppHandle<R>, entry: Value) {
    let windows = app.state::<Windows>();
    windows.set_entry(Some(entry.clone()));
    if let Some(w) = details_window(app)
        && (w.is_visible().unwrap_or(false) || !SHOWN)
    {
        let _ = w.set_title(&entry_title(&entry));
        let _ = app.emit_to(DETAILS_LABEL, DETAILS_UPDATE_EVENT, entry);
    }
}

/// Hides the window and forgets the entry (the active tab is not a super timeline any more).
pub fn clear_details<R: Runtime>(app: &AppHandle<R>) {
    app.state::<Windows>().set_entry(None);
    if let Some(w) = details_window(app) {
        let _ = w.hide();
    }
}

fn sh<'a>(s: &'a tauri::State<'_, std::sync::Arc<Shared>>) -> &'a Shared {
    s
}

// ---- commands ---------------------------------------------------------------------------------

/// Clicking a cell twice (G-26): opens a Cell contents window for `text`, in the grid's font.
#[tauri::command]
pub async fn open_cell_viewer(
    app: AppHandle,
    shared: tauri::State<'_, std::sync::Arc<Shared>>,
    text: String,
) -> Result<String, String> {
    let s = sh(&shared).engine.tle_settings();
    open_cell(
        &app,
        CellPayload {
            text,
            font_name: s.font_name,
            font_size: s.font_size,
        },
    )
    .map_err(|e| e.to_string())
}

/// The Cell contents page asks for its text and font.
#[tauri::command]
pub async fn cell_viewer_payload(
    window: WebviewWindow,
    windows: tauri::State<'_, Windows>,
) -> Result<Option<CellPayload>, String> {
    Ok(windows.cell(window.label()))
}

/// Tools ▸ Show Details and clicking a super timeline row twice.
#[tauri::command]
pub async fn show_details_window(
    app: AppHandle,
    shared: tauri::State<'_, std::sync::Arc<Shared>>,
    entry: Value,
) -> Result<(), String> {
    let on_top = sh(&shared).engine.tle_settings().details_on_top;
    show_details(&app, entry, on_top).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_details_window(app: AppHandle, entry: Value) -> Result<(), String> {
    update_details(&app, entry);
    Ok(())
}

#[tauri::command]
pub async fn clear_details_window(app: AppHandle) -> Result<(), String> {
    clear_details(&app);
    Ok(())
}

/// The Details page asks for the entry and the always-on-top setting when it loads.
#[tauri::command]
pub async fn details_window_state(
    windows: tauri::State<'_, Windows>,
    shared: tauri::State<'_, std::sync::Arc<Shared>>,
) -> Result<DetailsState, String> {
    Ok(DetailsState {
        entry: windows.entry(),
        on_top: sh(&shared).engine.tle_settings().details_on_top,
    })
}

/// "Always on top": applies now and keeps the choice for the settings file (`DetailsOnTop`).
#[tauri::command]
pub async fn set_details_on_top(
    app: AppHandle,
    shared: tauri::State<'_, std::sync::Arc<Shared>>,
    on: bool,
) -> Result<(), String> {
    let mut s = sh(&shared).engine.tle_settings();
    s.details_on_top = on;
    sh(&shared).engine.update_tle_settings(s);
    if let Some(w) = details_window(&app) {
        w.set_always_on_top(on).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Previous record and Next record move the grid focus, which is the main window's: it hears this
/// and moves it.
#[tauri::command]
pub async fn details_window_nav(app: AppHandle, forward: bool) -> Result<(), String> {
    app.emit_to("main", DETAILS_NAV_EVENT, forward)
        .map_err(|e| e.to_string())
}

/// Esc: the window goes behind the others. A webview cannot reorder windows, so the main window
/// takes focus, which puts it in front.
#[tauri::command]
pub async fn details_window_back(app: AppHandle) -> Result<(), String> {
    if SHOWN && let Some(w) = app.get_webview_window("main") {
        w.set_focus().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> CellPayload {
        CellPayload {
            text: text.into(),
            font_name: "Consolas".into(),
            font_size: "12".into(),
        }
    }

    use syn::visit::Visit;

    /// What the guard tests know about one `WebviewWindowBuilder::new(` site.
    struct Site {
        name: String,
        incognito: bool,
        /// `.own_web_context(..)` in the chain (a data folder of its own on Linux, tle-ry9.47).
        own_context: bool,
        /// The label argument of `WebviewWindowBuilder::new(..)` and of `.own_web_context(..)`,
        /// as `arg_text` reads them.
        new_label: String,
        own_label: Option<String>,
        hidden: bool,
        built: bool,
        /// A `no_menu(&w)` statement after the builder's statement.
        menu_after: bool,
        /// A `.show()` after that, and the `if` condition it sits under (`None`: unconditional).
        shown: Option<Option<String>>,
    }

    /// `true` when `meta` (the inside of `cfg(..)`) holds only in a test build.
    fn test_only(meta: &syn::Meta) -> bool {
        match meta {
            syn::Meta::Path(p) => p.is_ident("test"),
            syn::Meta::List(l) => {
                let Ok(args) = l.parse_args_with(
                    syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
                ) else {
                    return false;
                };
                if l.path.is_ident("all") {
                    args.iter().any(test_only)
                } else if l.path.is_ident("any") {
                    !args.is_empty() && args.iter().all(test_only)
                } else {
                    false
                }
            }
            syn::Meta::NameValue(_) => false,
        }
    }

    /// `#[cfg(test)]` (or a `cfg` that implies it) among `attrs`.
    fn is_test_gated(attrs: &[syn::Attribute]) -> bool {
        attrs.iter().any(|a| {
            a.path().is_ident("cfg") && a.parse_args::<syn::Meta>().is_ok_and(|m| test_only(&m))
        })
    }

    fn is_builder_new(e: &syn::Expr) -> bool {
        let syn::Expr::Call(c) = e else { return false };
        let syn::Expr::Path(p) = &*c.func else {
            return false;
        };
        let segs: Vec<_> = p
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect();
        segs.ends_with(&["WebviewWindowBuilder".to_owned(), "new".to_owned()])
    }

    fn is_call_to(e: &syn::Expr, name: &str) -> bool {
        let syn::Expr::Call(c) = e else { return false };
        let syn::Expr::Path(p) = &*c.func else {
            return false;
        };
        p.path.segments.last().is_some_and(|s| s.ident == name)
    }

    /// Counts builder calls in non-test code (items gated on `cfg(test)` are not entered).
    #[derive(Default)]
    struct Count(usize);

    impl<'a> Visit<'a> for Count {
        fn visit_expr(&mut self, e: &'a syn::Expr) {
            if is_builder_new(e) {
                self.0 += 1;
            }
            syn::visit::visit_expr(self, e);
        }
        fn visit_item_mod(&mut self, i: &'a syn::ItemMod) {
            if !is_test_gated(&i.attrs) {
                syn::visit::visit_item_mod(self, i);
            }
        }
        fn visit_item_fn(&mut self, i: &'a syn::ItemFn) {
            if !is_test_gated(&i.attrs) {
                syn::visit::visit_item_fn(self, i);
            }
        }
        fn visit_item_impl(&mut self, i: &'a syn::ItemImpl) {
            if !is_test_gated(&i.attrs) {
                syn::visit::visit_item_impl(self, i);
            }
        }
        fn visit_impl_item_fn(&mut self, i: &'a syn::ImplItemFn) {
            if !is_test_gated(&i.attrs) {
                syn::visit::visit_impl_item_fn(self, i);
            }
        }
        fn visit_item_const(&mut self, i: &'a syn::ItemConst) {
            if !is_test_gated(&i.attrs) {
                syn::visit::visit_item_const(self, i);
            }
        }
        fn visit_item_static(&mut self, i: &'a syn::ItemStatic) {
            if !is_test_gated(&i.attrs) {
                syn::visit::visit_item_static(self, i);
            }
        }
    }

    /// Finds whatever `want` picks in an expression tree (and counts it).
    struct Find<'a, F: Fn(&syn::Expr) -> bool> {
        want: F,
        hits: Vec<&'a syn::Expr>,
    }

    impl<'a, F: Fn(&syn::Expr) -> bool> Visit<'a> for Find<'a, F> {
        fn visit_expr(&mut self, e: &'a syn::Expr) {
            if (self.want)(e) {
                self.hits.push(e);
            }
            syn::visit::visit_expr(self, e);
        }
    }

    fn stmt_exprs(s: &syn::Stmt) -> Vec<&syn::Expr> {
        match s {
            syn::Stmt::Local(l) => l.init.iter().map(|i| &*i.expr).collect(),
            syn::Stmt::Expr(e, _) => vec![e],
            _ => Vec::new(),
        }
    }

    fn hits_in(s: &syn::Stmt, want: impl Fn(&syn::Expr) -> bool) -> Vec<&syn::Expr> {
        let mut f = Find {
            want,
            hits: Vec::new(),
        };
        for e in stmt_exprs(s) {
            f.visit_expr(e);
        }
        f.hits
    }

    fn is_show(e: &syn::Expr) -> bool {
        matches!(e, syn::Expr::MethodCall(m) if m.method == "show" && m.args.is_empty())
    }

    /// The method names and arguments of the chain that starts at a builder call (outermost last).
    fn chain_from(e: &syn::Expr) -> Option<Vec<(&syn::ExprMethodCall, String)>> {
        let mut out = Vec::new();
        let mut cur = e;
        loop {
            match cur {
                syn::Expr::Try(t) => cur = &t.expr,
                syn::Expr::Paren(p) => cur = &p.expr,
                syn::Expr::MethodCall(m) => {
                    out.push((m, m.method.to_string()));
                    cur = &m.receiver;
                }
                c if is_builder_new(c) => {
                    out.reverse();
                    return Some(out);
                }
                _ => return None,
            }
        }
    }

    /// An argument as text, for comparing two of them: a path reads as its segments, `&x` as `x`,
    /// a string literal as its value, anything else as `<other>`.
    fn arg_text(e: &syn::Expr) -> String {
        match e {
            syn::Expr::Reference(r) => arg_text(&r.expr),
            syn::Expr::Paren(p) => arg_text(&p.expr),
            syn::Expr::Path(p) => p
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>()
                .join("::"),
            syn::Expr::Lit(l) => match &l.lit {
                syn::Lit::Str(s) => format!("\"{}\"", s.value()),
                _ => "<other>".to_owned(),
            },
            _ => "<other>".to_owned(),
        }
    }

    /// The label (second) argument of the `WebviewWindowBuilder::new(..)` that starts a chain.
    fn new_label(e: &syn::Expr) -> Option<String> {
        let mut cur = e;
        loop {
            match cur {
                syn::Expr::Try(t) => cur = &t.expr,
                syn::Expr::Paren(p) => cur = &p.expr,
                syn::Expr::MethodCall(m) => cur = &m.receiver,
                syn::Expr::Call(c) if is_builder_new(cur) => {
                    return c.args.iter().nth(1).map(arg_text);
                }
                _ => return None,
            }
        }
    }

    fn is_path(e: &syn::Expr, want: &[&str]) -> bool {
        let syn::Expr::Path(p) = e else { return false };
        let segs: Vec<String> = p
            .path
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect();
        segs == want
    }

    /// How an `if` condition reads, for the show check.
    fn cond_text(e: &syn::Expr) -> String {
        match e {
            syn::Expr::Path(p) => p
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>()
                .join("::"),
            syn::Expr::Macro(m) => format!(
                "{}!({})",
                m.mac
                    .path
                    .segments
                    .last()
                    .map(|s| s.ident.to_string())
                    .unwrap_or_default(),
                m.mac.tokens.to_string().replace(' ', "")
            ),
            syn::Expr::Unary(u) if matches!(u.op, syn::UnOp::Not(_)) => {
                format!("!{}", cond_text(&u.expr))
            }
            _ => "<other>".to_owned(),
        }
    }

    /// Reads one function body: its builder statement and what follows it.
    fn site_in_block(name: String, block: &syn::Block) -> Result<Option<Site>, String> {
        let at: Vec<usize> = block
            .stmts
            .iter()
            .enumerate()
            .filter(|(_, s)| !hits_in(s, is_builder_new).is_empty())
            .map(|(i, _)| i)
            .collect();
        let Some(&first) = at.first() else {
            return Ok(None);
        };
        let mut total = Count::default();
        total.visit_block(block);
        if at.len() != 1 || total.0 != 1 {
            return Err(format!(
                "{name}: expected one builder statement, found {}",
                total.0
            ));
        }
        let mut site = Site {
            name,
            incognito: false,
            own_context: false,
            new_label: String::new(),
            own_label: None,
            hidden: false,
            built: false,
            menu_after: false,
            shown: None,
        };
        let stmt = &block.stmts[first];
        for e in stmt_exprs(stmt) {
            let mut chains = Find {
                want: |x: &syn::Expr| matches!(x, syn::Expr::MethodCall(_)),
                hits: vec![],
            };
            chains.visit_expr(e);
            let best = chains
                .hits
                .into_iter()
                .filter_map(|h| chain_from(h).map(|c| (h, c)))
                .max_by_key(|(_, c)| c.len());
            let Some((head, chain)) = best else { continue };
            if let Some(l) = new_label(head) {
                site.new_label = l;
            }
            for (m, n) in &chain {
                match n.as_str() {
                    "incognito" => {
                        site.incognito |= m
                            .args
                            .first()
                            .is_some_and(|a| is_path(a, &["crate", "platform", "INCOGNITO"]));
                    }
                    "own_web_context" => {
                        site.own_context = true;
                        site.own_label = m.args.iter().nth(1).map(arg_text);
                    }
                    "visible" => {
                        site.hidden |= m.args.first().is_some_and(|a| {
                            matches!(a, syn::Expr::Lit(l) if matches!(&l.lit, syn::Lit::Bool(b) if !b.value))
                        });
                    }
                    "build" => site.built = true,
                    _ => {}
                }
            }
        }
        let rest = &block.stmts[first + 1..];
        let Some(menu) = rest
            .iter()
            .position(|s| !hits_in(s, |e| is_call_to(e, "no_menu")).is_empty())
        else {
            return Ok(Some(site));
        };
        site.menu_after = true;
        for s in &rest[menu + 1..] {
            if hits_in(s, is_show).is_empty() {
                continue;
            }
            let cond = match s {
                syn::Stmt::Expr(syn::Expr::If(i), _) => {
                    // Only the then-branch counts as "shown under this condition".
                    let in_then = i
                        .then_branch
                        .stmts
                        .iter()
                        .any(|t| !hits_in(t, is_show).is_empty());
                    Some(if in_then {
                        cond_text(&i.cond)
                    } else {
                        "<else>".to_owned()
                    })
                }
                syn::Stmt::Expr(e, _)
                    if is_show(e) || matches!(e, syn::Expr::Try(t) if is_show(&t.expr)) =>
                {
                    None
                }
                _ => Some("<other>".to_owned()),
            };
            site.shown = Some(cond);
            break;
        }
        Ok(Some(site))
    }

    /// Every builder site in `src`'s non-test code. A builder anywhere but a plain function body
    /// (a closure in a static, say) is an error: the guard could not read it.
    fn sites_in(file: &str, src: &str) -> Result<Vec<Site>, String> {
        let ast = syn::parse_file(src).map_err(|e| format!("{file}: {e}"))?;
        if is_test_gated(&ast.attrs) {
            return Ok(Vec::new());
        }
        fn walk(
            file: &str,
            items: &[syn::Item],
            out: &mut Vec<Site>,
            seen: &mut usize,
        ) -> Result<(), String> {
            for it in items {
                match it {
                    syn::Item::Fn(f) if !is_test_gated(&f.attrs) => {
                        if let Some(s) =
                            site_in_block(format!("{file} fn {}", f.sig.ident), &f.block)?
                        {
                            out.push(s);
                            *seen += 1;
                        }
                    }
                    syn::Item::Mod(m) if !is_test_gated(&m.attrs) => {
                        if let Some((_, inner)) = &m.content {
                            walk(file, inner, out, seen)?;
                        }
                    }
                    syn::Item::Impl(i) if !is_test_gated(&i.attrs) => {
                        for ii in &i.items {
                            if let syn::ImplItem::Fn(f) = ii
                                && !is_test_gated(&f.attrs)
                                && let Some(s) =
                                    site_in_block(format!("{file} fn {}", f.sig.ident), &f.block)?
                            {
                                out.push(s);
                                *seen += 1;
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(())
        }
        let mut out = Vec::new();
        let mut seen = 0;
        walk(file, &ast.items, &mut out, &mut seen)?;
        let mut all = Count::default();
        all.visit_file(&ast);
        if all.0 != seen {
            return Err(format!(
                "{file}: {} builder(s), {seen} in plain functions",
                all.0
            ));
        }
        Ok(out)
    }

    /// The source text before the file's trailing `#[cfg(test)] mod` (every file here ends with
    /// its test mod). Used to count `WebviewWindowBuilder::new(` as text, apart from the parse.
    fn non_test_text(src: &str) -> &str {
        src.find("\n#[cfg(test)]\nmod ").map_or(src, |i| &src[..i])
    }

    /// Every `.rs` file under `dir`, subfolders included (a builder in `platform/` or any later
    /// module is still guarded).
    fn rs_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(rs_files(&p));
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
        out.sort();
        out
    }

    fn builder_sites() -> Vec<Site> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut out = Vec::new();
        for p in rs_files(&dir) {
            let src = std::fs::read_to_string(&p).unwrap();
            let name = p.strip_prefix(&dir).unwrap().to_string_lossy().into_owned();
            let sites = sites_in(&name, &src).unwrap();
            // A builder syn could not see (inside a macro call or a `macro_rules!` body) would
            // show up here as text with no chain.
            let text = non_test_text(&src)
                .matches("WebviewWindowBuilder::new(")
                .count();
            assert_eq!(
                text,
                sites.len(),
                "{name}: {text} builder(s) in the non-test text, {} read by the guard",
                sites.len()
            );
            out.extend(sites);
        }
        out
    }

    /// Every builder passes `platform::INCOGNITO`.
    fn check_incognito(sites: &[Site]) -> Result<(), String> {
        for s in sites {
            if !s.incognito {
                return Err(format!("{} is not incognito", s.name));
            }
        }
        Ok(())
    }

    /// Every builder gives its webview a web context of its own (tle-ry9.47): without it, a second
    /// incognito window never gets the `tauri://` scheme and shows "The URL can't be shown".
    fn check_own_context(sites: &[Site]) -> Result<(), String> {
        for s in sites {
            if !s.own_context {
                return Err(format!("{} shares the main window's data folder", s.name));
            }
            if s.own_label.as_deref() != Some(s.new_label.as_str()) {
                return Err(format!(
                    "{} builds label `{}` but gives the context label `{}`",
                    s.name,
                    s.new_label,
                    s.own_label.as_deref().unwrap_or("<none>")
                ));
            }
        }
        Ok(())
    }

    /// Each builder builds hidden, drops the menu after `build()`, and shows afterwards: always, or
    /// only under the non-e2e condition (a test build creates its windows hidden). An inverted
    /// condition would show windows in tests and never in the app.
    fn check_menu(sites: &[Site]) -> Result<(), String> {
        for s in sites {
            let n = &s.name;
            if !s.hidden {
                return Err(format!("{n} is built visible"));
            }
            if !s.built {
                return Err(format!("{n} has no build()"));
            }
            if !s.menu_after {
                return Err(format!(
                    "{n} keeps the app menu: no no_menu(&w) after build()"
                ));
            }
            let Some(cond) = &s.shown else {
                return Err(format!("{n} is never shown after no_menu"));
            };
            if let Some(c) = cond
                && c != "SHOWN"
                && c != "cfg!(not(feature=\"e2e\"))"
            {
                return Err(format!("{n} shows on `{c}`, not the non-e2e condition"));
            }
        }
        Ok(())
    }

    #[test]
    fn every_window_builder_opens_its_webview_incognito() {
        // On Linux every webview is ephemeral (C21): each builder passes `platform::INCOGNITO`.
        let sites = builder_sites();
        assert!(sites.len() >= 5, "{} builders found", sites.len());
        check_incognito(&sites).unwrap();
    }

    #[test]
    fn every_window_builder_gets_its_own_web_context() {
        let sites = builder_sites();
        assert!(sites.len() >= 5, "{} builders found", sites.len());
        check_own_context(&sites).unwrap();
    }

    #[test]
    fn each_label_gets_its_own_data_folder_under_the_app_folder() {
        use crate::platform::window_data_dir;
        let base = std::path::Path::new("/data/app");
        let labels = [
            "find",
            "settings",
            "details",
            "quick-help-1",
            "quick-help-2",
            "cell-1",
        ];
        let dirs: std::collections::HashSet<_> =
            labels.iter().map(|l| window_data_dir(base, l, 1)).collect();
        assert_eq!(dirs.len(), labels.len(), "one folder per label");
        for d in &dirs {
            assert!(d.starts_with(base) && d != base, "{d:?}");
        }
    }

    #[test]
    fn two_opens_of_one_label_get_different_folders() {
        // tauri-runtime-wry never drops a context-store entry when its window closes (tauri#14626),
        // so Settings, destroyed on close and rebuilt under the same label, must not reuse a folder.
        use crate::platform::{next_window_open, window_data_dir};
        let base = std::path::Path::new("/data/app");
        let (a, b) = (next_window_open(), next_window_open());
        assert_ne!(a, b);
        assert_ne!(
            window_data_dir(base, "settings", a),
            window_data_dir(base, "settings", b)
        );
        // The label and the count cannot run together into another label's folder.
        assert_ne!(
            window_data_dir(base, "cell-1", 11),
            window_data_dir(base, "cell-11", 1)
        );
    }

    #[test]
    fn every_sub_window_builder_drops_the_app_menu_before_it_shows() {
        // Tauri hands the app menu to every window built without its own; TLE's sub-windows have
        // none. Each builder builds hidden, calls `no_menu(&w)`, then shows, so the bar never
        // paints. The main window (which has no `WebviewWindowBuilder::new` here, it comes from
        // tauri.conf) keeps the menu.
        let sites = builder_sites();
        assert!(sites.len() >= 5, "{} builders found", sites.len());
        check_menu(&sites).unwrap();
        // `no_menu` removes the menu on Linux only (macOS has one app-wide menu bar), and `SHOWN`
        // is the non-e2e condition the check accepts. Both are read from the parsed source.
        let ast = syn::parse_file(include_str!("aux_windows.rs")).unwrap();
        let no_menu = ast
            .items
            .iter()
            .find_map(|i| match i {
                syn::Item::Fn(f) if f.sig.ident == "no_menu" => Some(f),
                _ => None,
            })
            .expect("fn no_menu");
        let linux_only = no_menu.block.stmts.iter().any(|s| {
            matches!(s, syn::Stmt::Expr(syn::Expr::Try(t), _)
            if matches!(&*t.expr, syn::Expr::MethodCall(m) if m.method == "remove_menu")
            && t.attrs.iter().any(|a| {
                a.path().is_ident("cfg")
                    && a.meta.require_list().is_ok_and(|l| {
                        l.tokens.to_string().replace(' ', "") == "target_os=\"linux\""
                    })
            }))
        });
        assert!(linux_only, "no_menu must remove the menu on Linux only");
        let shown = ast
            .items
            .iter()
            .find_map(|i| match i {
                syn::Item::Const(c) if c.ident == "SHOWN" => Some(cond_text(&c.expr)),
                _ => None,
            })
            .expect("const SHOWN");
        assert_eq!(
            shown, "cfg!(not(feature=\"e2e\"))",
            "SHOWN is not the non-e2e condition"
        );
    }

    /// A builder site that passes every check, as source text.
    const GOOD: &str = "fn open() {\n    let w = WebviewWindowBuilder::new(a, b, c)\n        .incognito(crate::platform::INCOGNITO)\n        .own_web_context(app, &b)\n        .visible(false)\n        .build()?;\n    no_menu(&w)?;\n    if SHOWN {\n        w.show()?;\n    }\n}\n";

    fn menu_of(src: &str) -> Result<(), String> {
        check_menu(&sites_in("f.rs", src)?)
    }

    #[test]
    fn the_guards_pass_a_good_builder_and_catch_an_inverted_show() {
        let ok = sites_in("f.rs", GOOD).unwrap();
        assert_eq!(ok.len(), 1);
        check_incognito(&ok).unwrap();
        check_own_context(&ok).unwrap();
        check_menu(&ok).unwrap();
        for bad in [
            GOOD.replace("if SHOWN", "if !SHOWN"),
            GOOD.replace("if SHOWN", "if cfg!(feature = \"e2e\")"),
            GOOD.replace("if SHOWN", "if true"),
        ] {
            let err = menu_of(&bad).unwrap_err();
            assert!(err.contains("not the non-e2e condition"), "{err}");
        }
        // An unconditional show and the non-e2e cfg! form both pass.
        menu_of(&GOOD.replace("if SHOWN", "if cfg!(not(feature = \"e2e\"))")).unwrap();
        let bare = "fn open() {\n    let w = WebviewWindowBuilder::new(a, b, c)\n        .incognito(crate::platform::INCOGNITO)\n        .visible(false)\n        .build()?;\n    no_menu(&w)?;\n    w.show()?;\n}\n";
        menu_of(bare).unwrap();
        // Dropping each step is caught.
        for (cut, want) in [
            ("no_menu(&w)?;", "no no_menu"),
            (".visible(false)", "built visible"),
            ("w.show()?;", "never shown"),
        ] {
            let err = menu_of(&GOOD.replace(cut, "")).unwrap_err();
            assert!(err.contains(want), "{err}");
        }
        let noinc = GOOD.replace(".incognito(crate::platform::INCOGNITO)", "");
        assert!(check_incognito(&sites_in("f.rs", &noinc).unwrap()).is_err());
        let noctx = GOOD.replace("\n        .own_web_context(app, &b)", "");
        assert!(check_own_context(&sites_in("f.rs", &noctx).unwrap()).is_err());
        // A label that is not the builder's own is caught (a copy-paste from another window).
        let other = GOOD.replace(".own_web_context(app, &b)", ".own_web_context(app, LABEL)");
        let err = check_own_context(&sites_in("f.rs", &other).unwrap()).unwrap_err();
        assert!(err.contains("builds label `b`"), "{err}");
        // The menu dropped after the show is not "before it shows".
        let swapped = GOOD.replace(
            "no_menu(&w)?;\n    if SHOWN {\n        w.show()?;\n    }",
            "if SHOWN {\n        w.show()?;\n    }\n    no_menu(&w)?;",
        );
        assert!(menu_of(&swapped).is_err());
    }

    #[test]
    fn a_builder_inside_a_macro_is_counted_as_text_but_not_read() {
        // syn keeps a macro's body as opaque tokens, so no chain comes out of it: the text count
        // in `builder_sites` is what fails.
        let src = format!(
            "{GOOD}\nmacro_rules! m {{ () => {{ WebviewWindowBuilder::new(a, b, c) }} }}\nfn f() {{ m!(); dbg!(WebviewWindowBuilder::new(a, b, c)); }}\n#[cfg(test)]\nmod t {{ const X: &str = \"WebviewWindowBuilder::new(\"; }}\n"
        );
        assert_eq!(sites_in("f.rs", &src).unwrap().len(), 1);
        let text = non_test_text(&src)
            .matches("WebviewWindowBuilder::new(")
            .count();
        assert_eq!(
            text, 3,
            "the test mod's text is cut out, the macros' is not"
        );
    }

    #[test]
    fn test_only_code_is_skipped_and_nothing_else() {
        // Raw strings, block comments and other attributes inside a test mod cannot hide a later
        // builder: the source is parsed, not scanned.
        let bad = GOOD.replace("no_menu(&w)?;", "");
        let tricks = [
            "#[cfg(test)]\nmod h {\n    const S: &str = r#\"a\"{\"#;\n}\n",
            "#[cfg(test)]\nmod h {\n    const S: &str = r\"\\\";\n}\n",
            "#[cfg(test)]\nmod h {\n    /* { */\n    fn f() {}\n}\n",
            "#[cfg(test)]\n#[allow(dead_code)]\nmod h {\n    fn f() { let _ = '{'; }\n}\n",
            "#[cfg(test)]\nfn helper() { let _ = \"}\"; }\n",
            "#[cfg(test)]\npub(crate) mod h {\n    mod n { fn f() { let _ = b'{'; } }\n}\n",
        ];
        for t in tricks {
            let src = format!("{t}\n{bad}");
            let err = menu_of(&src).unwrap_err();
            assert!(err.contains("no no_menu"), "{t}: {err}");
            // And the same prefix with a good builder passes.
            menu_of(&format!("{t}\n{GOOD}")).unwrap();
        }
        // A builder inside a test mod is not checked; one inside cfg(not(test)) is.
        let in_test = format!("#[cfg(test)]\nmod t {{\n{bad}}}\n");
        assert!(sites_in("f.rs", &in_test).unwrap().is_empty());
        let not_test = format!("#[cfg(not(test))]\nmod t {{\n{bad}}}\n");
        assert_eq!(sites_in("f.rs", &not_test).unwrap().len(), 1);
        assert!(menu_of(&not_test).is_err());
        // A builder the guard cannot read is an error, not a pass.
        let hidden = "static B: fn() = || { WebviewWindowBuilder::new(a, b, c); };\n";
        assert!(sites_in("f.rs", hidden).is_err());
    }

    #[test]
    fn each_cell_window_gets_its_own_label_and_text() {
        let w = Windows::default();
        let (a, b) = (w.next_label(), w.next_label());
        assert_ne!(a, b);
        assert!(a.starts_with(CELL_PREFIX) && b.starts_with(CELL_PREFIX));
        w.put_cell(&a, p("one"));
        w.put_cell(&b, p("two"));
        assert_eq!(w.cell(&a), Some(p("one")));
        assert_eq!(w.cell(&b), Some(p("two")));
        w.drop_cell(&a);
        assert_eq!(w.cell(&a), None);
        assert_eq!(w.cell(&b), Some(p("two")));
    }

    #[test]
    fn the_details_entry_is_kept_until_cleared() {
        let w = Windows::default();
        assert_eq!(w.entry(), None);
        w.set_entry(Some(serde_json::json!({"title": "t"})));
        assert_eq!(w.entry().unwrap()["title"], "t");
        w.set_entry(None);
        assert_eq!(w.entry(), None);
    }

    #[test]
    fn the_cell_viewer_opens_at_tles_size() {
        assert_eq!(CELL_SIZE, (814.0, 448.0));
        assert_eq!(DETAILS_SIZE, (1231.0, 728.0));
        assert!(CELL_MIN.0 <= CELL_SIZE.0 && CELL_MIN.1 <= CELL_SIZE.1);
    }

    #[test]
    fn the_title_comes_from_the_entry() {
        let e =
            serde_json::json!({"title": "Details for super timeline entry. Line # 3, Inode: 9"});
        assert_eq!(
            entry_title(&e),
            "Details for super timeline entry. Line # 3, Inode: 9"
        );
        assert_eq!(entry_title(&serde_json::json!({})), "Details");
    }

    #[test]
    fn the_payload_goes_to_the_page_in_camel_case() {
        let v = serde_json::to_value(p("x")).unwrap();
        assert_eq!(v["fontName"], "Consolas");
        assert_eq!(v["fontSize"], "12");
    }
}
