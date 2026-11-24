//! timeline-reviewer-filetypes: the file-type layer ported from TLEFilePlugins (SPEC §3.5).
// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.

pub mod color;
pub mod computed;
pub mod convert;
pub mod csv;
pub mod dotnet;
pub mod generic;
pub mod handparsed;
pub mod loader;
pub mod matcher;
pub mod model;
pub mod shared;
pub mod tostring;
pub mod tz;

#[rustfmt::skip]
#[allow(clippy::all)]
pub mod generated;

use loader::RecordLoader;
use model::{FileTypeDef, LoaderKind};

pub use generated::{DEFAULT_LAYOUTS, FILE_TYPES};

/// The MIT acknowledgements text that ships with the bundled layouts (About box).
pub const ACKNOWLEDGEMENTS: &str = include_str!("../assets/ACKNOWLEDGEMENTS.txt");
/// `LICENSE-TLEFilePlugins.txt`.
pub const LICENSE_TLE_FILE_PLUGINS: &str =
    include_str!("../assets/layouts/LICENSE-TLEFilePlugins.txt");

/// The bundled default layout bytes for a table entry (none for Generic CSV and the 3 Misc types).
pub fn default_layout(def: &FileTypeDef) -> Option<&'static [u8]> {
    let name = def.default_layout?;
    DEFAULT_LAYOUTS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, b)| *b)
}

/// A file claimed by a type, with the loader built from its first line.
pub struct Opened {
    pub def: &'static FileTypeDef,
    pub loader: Box<dyn RecordLoader>,
}

/// Builds the loader for a type and a file's first line (and the file, for Generic CSV).
pub fn loader_for(
    def: &'static FileTypeDef,
    path: &str,
    first_line: &str,
) -> std::io::Result<Box<dyn RecordLoader>> {
    Ok(match def.loader {
        LoaderKind::Shared(_) => Box::new(shared::MappedCsv::shared(def, first_line)),
        LoaderKind::HandParsed(id) => handparsed::loader(id, def, first_line),
        LoaderKind::Generic => Box::new(generic::GenericLoader::open(path)?),
    })
}

/// [`loader_for`] over a reader: Generic CSV reads its header from `input` instead of opening
/// `name`. The engine passes the reader over the descriptor `ingest::open` holds, so no loader
/// opens the source by path (amendment 12.7 R-B). Typed loaders need only the first line.
pub fn loader_for_input(
    def: &'static FileTypeDef,
    name: &str,
    input: &mut dyn loader::ScanInput,
    first_line: &str,
) -> std::io::Result<Box<dyn RecordLoader>> {
    Ok(match def.loader {
        LoaderKind::Generic => Box::new(generic::GenericLoader::open_input(name, input)?),
        _ => return loader_for(def, name, first_line),
    })
}

/// Reads the first line, claims the file (TLE's rule), and builds its loader.
pub fn open(path: &str) -> std::io::Result<Opened> {
    let first = matcher::read_first_line(path)?;
    let def = matcher::builtin().match_first_line(&first);
    let loader = loader_for(def, path, first.trim_start_matches('\u{feff}'))?;
    Ok(Opened { def, loader })
}
