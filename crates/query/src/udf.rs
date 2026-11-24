//! DuckDB scalar functions that put the Rust rules into SQL (SPEC §3.2 rule 7, one
//! implementation). The planner's SQL never uses DuckDB's own `upper`, `lower`, `ILIKE`, or
//! text ordering, because DuckDB's Unicode tables and collation differ from .NET's. It calls
//! these instead, and each one is a thin wrapper over the Rust function the evaluator uses.
//!
//! | SQL function            | Rust rule                                                        |
//! |-------------------------|------------------------------------------------------------------|
//! | `tl_fold(text)`         | `fold::fold`: .NET `OrdinalIgnoreCase` (compare, Contains, ...)  |
//! | `tl_like(text, pat)`    | `matcher::term_matches` in Like mode, on folded text             |
//! | `tl_sortkey(text)`      | `collate::sort_key` (BLOB; bytewise order = collation order)     |
//! | `tl_meta_int(text)`     | `numparse::meta_number` (`Int32.TryParse`, G-05)                 |
//! | `tl_to_upper(text)`     | `casing::to_upper` (`Upper`: .NET ToUpperInvariant per char)  |
//! | `tl_to_lower(text)`     | `casing::to_lower` (`Lower`: .NET ToLowerInvariant per char)  |
//!
//! All six return NULL for a NULL argument. [`register_functions`] must run on every store
//! connection (`StoreConfig::init_conn`); it is safe to call again on a connection whose
//! database already has the functions.

use crate::casing;
use crate::collate;
use crate::fold;
use crate::matcher::{MatchTerm, TermMode, term_matches};
use crate::numparse;
use duckdb::Connection;
use duckdb::core::{DataChunkHandle, FlatVector, Inserter, LogicalTypeHandle, LogicalTypeId};
use duckdb::ffi::{duckdb_string_t, duckdb_string_t_data, duckdb_string_t_length};
use duckdb::vscalar::{ScalarFunctionSignature, VScalar};
use duckdb::vtab::arrow::WritableVector;
use std::borrow::Cow;
use std::error::Error;

type Res = Result<(), Box<dyn Error>>;

/// The SQL function names [`register_functions`] defines.
pub const FUNCTION_NAMES: [&str; 6] = [
    "tl_fold",
    "tl_like",
    "tl_sortkey",
    "tl_meta_int",
    "tl_to_upper",
    "tl_to_lower",
];

fn text_of(raw: &duckdb_string_t) -> Cow<'_, str> {
    // SAFETY: `raw` is a live DuckDB string; the length and data accessors read it in place
    // (inlined strings point into `raw` itself, so no copy is made).
    let bytes = unsafe {
        let len = duckdb_string_t_length(*raw) as usize;
        let ptr = duckdb_string_t_data(std::ptr::from_ref(raw).cast_mut());
        std::slice::from_raw_parts(ptr.cast::<u8>(), len)
    };
    String::from_utf8_lossy(bytes)
}

/// One text argument: its vector (for the validity mask) and its values.
struct TextArg<'a> {
    vec: &'a FlatVector<'a>,
    data: &'a [duckdb_string_t],
}

impl<'a> TextArg<'a> {
    fn new(vec: &'a FlatVector<'a>, len: usize) -> Self {
        // SAFETY: DuckDB passes VARCHAR columns as `duckdb_string_t` arrays of `len` rows.
        let data = unsafe { vec.as_slice_with_len::<duckdb_string_t>(len) };
        Self { vec, data }
    }

    fn get(&self, row: usize) -> Option<Cow<'a, str>> {
        if self.vec.row_is_null(row as u64) {
            None
        } else {
            Some(text_of(&self.data[row]))
        }
    }
}

fn varchar() -> LogicalTypeHandle {
    LogicalTypeId::Varchar.into()
}

fn write_text(output: &mut dyn WritableVector, rows: impl Iterator<Item = Option<String>>) {
    let mut out = output.flat_vector();
    for (row, v) in rows.enumerate() {
        match v {
            Some(s) => out.insert(row, s.as_str()),
            None => out.set_null(row),
        }
    }
}

macro_rules! text_to_text {
    ($name:ident, $f:expr) => {
        struct $name;
        impl VScalar for $name {
            type State = ();
            fn invoke(_: &(), input: &mut DataChunkHandle, output: &mut dyn WritableVector) -> Res {
                let len = input.len();
                let v = input.flat_vector(0);
                let a = TextArg::new(&v, len);
                let f: fn(&str) -> String = $f;
                write_text(output, (0..len).map(|r| a.get(r).map(|s| f(&s))));
                Ok(())
            }
            fn signatures() -> Vec<ScalarFunctionSignature> {
                vec![ScalarFunctionSignature::exact(vec![varchar()], varchar())]
            }
        }
    };
}

text_to_text!(TlFold, fold::fold);
text_to_text!(TlToUpper, casing::to_upper);
text_to_text!(TlToLower, casing::to_lower);

struct TlSortKey;
impl VScalar for TlSortKey {
    type State = ();
    fn invoke(_: &(), input: &mut DataChunkHandle, output: &mut dyn WritableVector) -> Res {
        let len = input.len();
        let v = input.flat_vector(0);
        let a = TextArg::new(&v, len);
        let mut out = output.flat_vector();
        for row in 0..len {
            match a.get(row) {
                Some(s) => out.insert(row, collate::sort_key(&s).as_slice()),
                None => out.set_null(row),
            }
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![varchar()],
            LogicalTypeId::Blob.into(),
        )]
    }
}

struct TlMetaInt;
impl VScalar for TlMetaInt {
    type State = ();
    fn invoke(_: &(), input: &mut DataChunkHandle, output: &mut dyn WritableVector) -> Res {
        let len = input.len();
        let v = input.flat_vector(0);
        let a = TextArg::new(&v, len);
        let vals: Vec<Option<i32>> = (0..len)
            .map(|r| a.get(r).and_then(|s| numparse::meta_number(&s)))
            .collect();
        let mut out = output.flat_vector();
        // SAFETY: the INTEGER result vector holds `len` i32 slots.
        let slots = unsafe { out.as_mut_slice_with_len::<i32>(len) };
        for (slot, v) in slots.iter_mut().zip(&vals) {
            *slot = v.unwrap_or(0);
        }
        for (row, v) in vals.iter().enumerate() {
            if v.is_none() {
                out.set_null(row);
            }
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![varchar()],
            LogicalTypeId::Integer.into(),
        )]
    }
}

struct TlLike;
impl VScalar for TlLike {
    type State = ();
    fn invoke(_: &(), input: &mut DataChunkHandle, output: &mut dyn WritableVector) -> Res {
        let len = input.len();
        let (v0, v1) = (input.flat_vector(0), input.flat_vector(1));
        let (text, pat) = (TextArg::new(&v0, len), TextArg::new(&v1, len));
        let mut term = MatchTerm {
            folded: String::new(),
            mode: TermMode::Like,
            scan: vec![],
            pruned: vec![],
        };
        let mut last_pat: Option<String> = None;
        let vals: Vec<Option<bool>> = (0..len)
            .map(|r| {
                let (t, p) = (text.get(r)?, pat.get(r)?);
                if last_pat.as_deref() != Some(&*p) {
                    term.folded = fold::fold(&p);
                    last_pat = Some(p.into_owned());
                }
                Some(term_matches(&term, &fold::fold(&t)))
            })
            .collect();
        let mut out = output.flat_vector();
        // SAFETY: the BOOLEAN result vector holds `len` one-byte slots.
        let slots = unsafe { out.as_mut_slice_with_len::<bool>(len) };
        for (slot, v) in slots.iter_mut().zip(&vals) {
            *slot = v.unwrap_or(false);
        }
        for (row, v) in vals.iter().enumerate() {
            if v.is_none() {
                out.set_null(row);
            }
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![varchar(), varchar()],
            LogicalTypeId::Boolean.into(),
        )]
    }
}

fn defined(conn: &Connection) -> duckdb::Result<usize> {
    let n: i64 = conn.query_row(
        "SELECT count(DISTINCT function_name) FROM duckdb_functions() \
         WHERE function_name IN ('tl_fold','tl_like','tl_sortkey','tl_meta_int','tl_to_upper','tl_to_lower')",
        [],
        |r| r.get(0),
    )?;
    Ok(n as usize)
}

/// Registers the `tl_*` functions on `conn`'s database. Functions live in the database's
/// catalog, so every connection cloned from it sees them; the store still calls this on each
/// connection (`StoreConfig::init_conn`), and a second call finds them and does nothing.
pub fn register_functions(conn: &Connection) -> duckdb::Result<()> {
    if defined(conn)? == FUNCTION_NAMES.len() {
        return Ok(());
    }
    let reg = || -> duckdb::Result<()> {
        conn.register_scalar_function::<TlFold>("tl_fold")?;
        conn.register_scalar_function::<TlLike>("tl_like")?;
        conn.register_scalar_function::<TlSortKey>("tl_sortkey")?;
        conn.register_scalar_function::<TlMetaInt>("tl_meta_int")?;
        conn.register_scalar_function::<TlToUpper>("tl_to_upper")?;
        conn.register_scalar_function::<TlToLower>("tl_to_lower")?;
        Ok(())
    };
    match reg() {
        Ok(()) => Ok(()),
        // Another connection registered first (a race between two workers).
        Err(_) if defined(conn)? == FUNCTION_NAMES.len() => Ok(()),
        Err(e) => Err(e),
    }
}
