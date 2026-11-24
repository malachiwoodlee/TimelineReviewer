//! User layout store and resolution order (SPEC §3.7, D-22). User layouts are TLE's own
//! `<FileTypeID>.layout.local` XtraSerializer XML in
//! `~/Library/Application Support/TimelineReviewer/Layouts/`; bundled defaults are
//! `<FileTypeID>.layout` in `Layouts/Default`. Deleting the `.layout.local` reverts to the
//! default (L-02). Generic CSV and Excel files never get a layout, loaded or saved (X2,
//! X8).
//!
//! TLE writes a layout on every tab close, close-all, session open, and exit, changed or
//! not; `save_layout` always writes, and the caller removes global format rules from the
//! model first (they never reach a `.layout.local`).

use crate::dx::{ImportError, ImportedLayout, apply_load_overrides, import_doc};
use crate::write::{apply_model, blank_doc, normalize_scale_factor, write_forced_options};
use crate::xtra::XtraDoc;
use std::io::Write;
use std::path::{Path, PathBuf};
use thiserror::Error;
use timeline_reviewer_core::{ColumnLayout, FileTypeId, LayoutModel};

/// Type IDs that never have a layout (X2). Excel files carry no plugin type; the caller
/// skips layouts for them with `type_has_layout`'s answer of `false` at its own level.
pub const LAYOUTLESS_TYPE_IDS: [&str; 1] = ["TLEFileGenericCsv.GenericCsv"];

/// `false` for generic CSV: no layout is loaded or saved.
pub fn type_has_layout(id: &FileTypeId) -> bool {
    !LAYOUTLESS_TYPE_IDS.contains(&id.0.as_str())
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("layout I/O on {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("file type id {0:?} is not a valid layout file name")]
    BadId(String),
    #[error(transparent)]
    Import(#[from] ImportError),
}

fn io_err(path: &Path, source: std::io::Error) -> StoreError {
    StoreError::Io {
        path: path.display().to_string(),
        source,
    }
}

fn checked(id: &FileTypeId) -> Result<&str, StoreError> {
    let s = id.0.as_str();
    if s.is_empty() || s.contains(['/', '\\', '\0']) || s.starts_with('.') {
        return Err(StoreError::BadId(s.to_string()));
    }
    Ok(s)
}

/// `<FileTypeID>.layout.local` (the user copy).
pub fn user_layout_file_name(id: &FileTypeId) -> Result<String, StoreError> {
    Ok(format!("{}.layout.local", checked(id)?))
}

/// `<FileTypeID>.layout` (the bundled default).
pub fn default_layout_file_name(id: &FileTypeId) -> Result<String, StoreError> {
    Ok(format!("{}.layout", checked(id)?))
}

/// D-22: folder names under the app's data folder, as TLE names them beside its executable.
pub fn layouts_dir(app_data: &Path) -> PathBuf {
    app_data.join("Layouts")
}
pub fn settings_dir(app_data: &Path) -> PathBuf {
    app_data.join("Settings")
}

fn read_doc(path: &Path) -> Result<Option<XtraDoc>, StoreError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(XtraDoc::parse(&String::from_utf8_lossy(&bytes))?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err(path, e)),
    }
}

/// Read the user's `.layout.local` for a type.
pub fn read_user_doc(dir: &Path, id: &FileTypeId) -> Result<Option<XtraDoc>, StoreError> {
    read_doc(&dir.join(user_layout_file_name(id)?))
}

/// The folder of bundled `<FileTypeID>.layout` defaults (a Tauri resource directory).
#[derive(Clone, Debug)]
pub struct BundledLayouts {
    dir: PathBuf,
}

impl BundledLayouts {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn load_doc(&self, id: &FileTypeId) -> Result<Option<XtraDoc>, StoreError> {
        read_doc(&self.dir.join(default_layout_file_name(id)?))
    }

    /// Import the bundled default for a type, or `None` when the type has none.
    pub fn load(&self, id: &FileTypeId) -> Result<Option<ImportedLayout>, StoreError> {
        Ok(self.load_doc(id)?.map(|d| import_doc(&d, id.clone())))
    }
}

/// Write a document atomically (temp file in the same folder, then rename).
pub fn write_doc_atomic(target: &Path, doc: &XtraDoc) -> Result<(), StoreError> {
    let dir = target.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| io_err(dir, e))?;
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.tmp"));
    let mut f = std::fs::File::create(&tmp).map_err(|e| io_err(&tmp, e))?;
    f.write_all(doc.to_xml().as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| io_err(&tmp, e))?;
    std::fs::rename(&tmp, target).map_err(|e| io_err(target, e))
}

/// Save a layout as `<dir>/<FileTypeID>.layout.local`. The base document is the user's
/// existing copy, else the bundled default, else a blank layout; unknown elements and the
/// Base64 blobs in it are kept verbatim. Returns the path and any writer notes, or `None`
/// for a type without layouts. A corrupt existing copy is replaced. TLE stores the live grid
/// with `StoreAllOptions`, so the options it forces after a load are written as forced
/// (`write_forced_options`), whatever the base file held.
pub fn save_layout(
    dir: &Path,
    bundled: &BundledLayouts,
    model: &LayoutModel,
) -> Result<Option<(PathBuf, Vec<String>)>, StoreError> {
    let id = &model.file_type_id;
    if !type_has_layout(id) {
        return Ok(None);
    }
    let mut doc = match read_user_doc(dir, id) {
        Ok(Some(d)) => d,
        Ok(None) | Err(StoreError::Import(_)) => bundled.load_doc(id)?.unwrap_or_else(blank_doc),
        Err(e) => return Err(e),
    };
    normalize_scale_factor(&mut doc);
    let notes = apply_model(&mut doc, model);
    // The live grid holds every forced option at its forced value (X8).
    write_forced_options(&mut doc);
    let path = dir.join(user_layout_file_name(id)?);
    write_doc_atomic(&path, &doc)?;
    Ok(Some((path, notes)))
}

/// Startup cleanup (TLE's startup): delete every `*.layout` directly in `Layouts/`, not
/// `Default/` and not `.layout.local`. Returns the names removed.
pub fn cleanup_layouts_dir(dir: &Path) -> Result<Vec<String>, StoreError> {
    let mut removed = Vec::new();
    let rd = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(removed),
        Err(e) => return Err(io_err(dir, e)),
    };
    for entry in rd {
        let path = entry.map_err(|e| io_err(dir, e))?.path();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if path.is_file() && name.ends_with(".layout") {
            std::fs::remove_file(&path).map_err(|e| io_err(&path, e))?;
            removed.push(name);
        }
    }
    removed.sort();
    Ok(removed)
}

/// Revert to the default (L-02): delete the user's `.layout.local`. `true` when removed.
pub fn delete_layout(dir: &Path, id: &FileTypeId) -> Result<bool, StoreError> {
    let path = dir.join(user_layout_file_name(id)?);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io_err(&path, e)),
    }
}

/// Where a resolved layout came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutSource {
    User,
    Bundled,
    Plain,
}

#[derive(Clone, Debug)]
pub struct ResolvedLayout {
    pub model: LayoutModel,
    pub source: LayoutSource,
    /// The import behind the model (extras, messages); `None` for a plain layout.
    pub imported: Option<ImportedLayout>,
    /// Messages-log notes, such as "Could not use layout ...".
    pub messages: Vec<String>,
}

/// Resolution order on open: the user's `.layout.local`, then the bundled default, then a
/// plain layout (Line, Tag, every column in definition order). `definition_columns` is the
/// type's full column list; columns a layout lacks go at the end (L-04). The grid options
/// TLE forces after every load are applied to the result (`apply_load_overrides`). A
/// `.layout.local` that does not parse is logged and deleted, and the default loads. Types
/// without layouts (generic CSV) resolve to a plain layout and touch no file (X2).
pub fn resolve_layout(
    user_dir: &Path,
    bundled: &BundledLayouts,
    id: &FileTypeId,
    definition_columns: &[String],
) -> Result<ResolvedLayout, StoreError> {
    let mut messages = Vec::new();
    let mut imported: Option<(ImportedLayout, LayoutSource)> = None;
    if type_has_layout(id) {
        match read_user_doc(user_dir, id) {
            Ok(Some(doc)) => imported = Some((import_doc(&doc, id.clone()), LayoutSource::User)),
            Ok(None) => {}
            Err(StoreError::Import(e)) => {
                let name = user_layout_file_name(id)?;
                messages.push(format!(
                    "Could not use layout \"{}\": \"{e}\"",
                    user_dir.join(&name).display()
                ));
                delete_layout(user_dir, id)?;
            }
            Err(e) => return Err(e),
        }
        if imported.is_none() {
            imported = bundled.load(id)?.map(|i| (i, LayoutSource::Bundled));
        }
    }
    let (model, source, imported) = match imported {
        Some((mut imp, source)) => {
            apply_load_overrides(&mut imp);
            (imp.model.clone(), source, Some(imp))
        }
        None => {
            let mut m = LayoutModel::plain(id.clone());
            m.show_auto_filter_row = true;
            m.show_group_panel = true;
            (m, LayoutSource::Plain, None)
        }
    };
    let mut model = model;
    append_missing_columns(&mut model, definition_columns);
    Ok(ResolvedLayout {
        model,
        source,
        imported,
        messages,
    })
}

/// L-04: add columns the layout does not mention, visible, at the end.
pub fn append_missing_columns(model: &mut LayoutModel, definition_columns: &[String]) {
    let mut next = model.columns.iter().map(|c| c.index + 1).max().unwrap_or(0);
    for field in definition_columns {
        if !model.columns.iter().any(|c| &c.field == field) {
            model.columns.push(ColumnLayout {
                field: field.clone(),
                visible: true,
                index: next,
                width: None,
                pinned: false,
            });
            next += 1;
        }
    }
}
