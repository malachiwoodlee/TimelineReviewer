//! timeline-reviewer-layouts (SPEC §3.7, §3.9): TLE's DevExpress XtraSerializer layouts
//! (read and write, lossless), the user layout store with its resolution order, and
//! `TLE_settings.xml` read and write.
//!
//! Layouts are never JSON on disk. The `~Xtra#Base64...` blobs are never decoded (§1.3.2);
//! this crate has no base64 dependency.

pub mod classify;
pub mod colors;
pub mod dx;
pub mod settings;
pub mod store;
pub mod write;
pub mod xtra;

pub use classify::{PathClass, classify_path, collect_paths};
pub use dx::{
    ColumnExtras, DirEntryResult, DxOptions, ImportError, ImportedLayout, apply_load_overrides,
    import_doc, import_dx_layout, import_layouts_dir, normalize_type_name,
};
pub use settings::{SettingsError, TleSettings, appearance_for_theme, theme_for_appearance};
pub use store::{
    BundledLayouts, LAYOUTLESS_TYPE_IDS, LayoutSource, ResolvedLayout, StoreError,
    append_missing_columns, cleanup_layouts_dir, default_layout_file_name, delete_layout,
    layouts_dir, resolve_layout, save_layout, settings_dir, type_has_layout, user_layout_file_name,
};
pub use write::{
    SCALE_FACTOR_ONE, apply_model, blank_doc, normalize_scale_factor, write_forced_options,
};
pub use xtra::{Node, XtraDoc};
