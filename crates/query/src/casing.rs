// Ported in part from dotnet/runtime v10.0.0 (MIT, Copyright (c) .NET Foundation and Contributors).
// See licenses/LICENSE-dotnet-runtime.txt. Modified: reimplemented in Rust.
//! `Upper` and `Lower` (SQL `tl_to_upper` / `tl_to_lower`, and the Rust evaluator): .NET
//! `char.ToUpperInvariant` / `char.ToLowerInvariant` applied to each code point.
//!
//! Source, dotnet/runtime (MIT), tag v10.0.0: `TextInfo.ToUpper(char)` / `ToLower(char)`
//! (`System.Private.CoreLib/src/System/Globalization/TextInfo.cs`) call `ChangeCase`, which on
//! ICU builds reaches `GlobalizationNative_ChangeCaseInvariant`
//! (`src/native/libs/System.Globalization.Native/pal_casing.c`, lines 73-107). That function
//! maps each code point with ICU `u_toupper` / `u_tolower`, the simple one-to-one mappings of
//! UnicodeData.txt, with two overrides that match Windows: U+0131 (dotless i) upper-cases to
//! itself, and U+0130 (I with dot above) lower-cases to itself.
//!
//! So the mapping is one code point to one code point, never contextual and never longer:
//! `Upper('straße')` is `STRAßE` (U+00DF has no simple uppercase), `Lower('ΑΣ')` is `ασ`
//! (no final-sigma rule), `Lower('İ')` is `İ` (one character), and `Upper('ſ')` is `S`. Rust's
//! `str::to_uppercase` / `to_lowercase` use the full mappings and the final-sigma rule, so
//! they differ on exactly these inputs. The tables come from `tools/gen_case.py`.
//!
//! Unicode 16.0, pinned: [`UNICODE_VERSION`] and the `case_table_is_unicode_16` test fail if
//! the tables are regenerated from another version. .NET 10 on Windows may use a different
//! ICU, so letters Unicode added after its ICU shipped can map differently there
//! (UNVERIFIED, Q8).

pub use crate::case_table::UNICODE_VERSION;
use crate::case_table::{SIMPLE_LOWER, SIMPLE_UPPER};

fn map(table: &[(u32, u32)], c: char) -> char {
    match table.binary_search_by_key(&(c as u32), |&(from, _)| from) {
        Ok(i) => char::from_u32(table[i].1).unwrap_or(c),
        Err(_) => c,
    }
}

/// `char.ToUpperInvariant` for one code point.
pub fn upper_char(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_uppercase();
    }
    map(&SIMPLE_UPPER, c)
}

/// `char.ToLowerInvariant` for one code point.
pub fn lower_char(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    map(&SIMPLE_LOWER, c)
}

/// The `Upper` function: each code point through [`upper_char`].
pub fn to_upper(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_uppercase();
    }
    s.chars().map(upper_char).collect()
}

/// The `Lower` function: each code point through [`lower_char`].
pub fn to_lower(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    s.chars().map(lower_char).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_table_is_unicode_16() {
        assert_eq!(UNICODE_VERSION, "16.0.0");
        // The fold table (OrdinalIgnoreCase) must be the same Unicode version.
        assert_eq!(UNICODE_VERSION, crate::fold::UNICODE_VERSION);
        // Pairs Unicode 16.0 added: U+0264 / U+A7CB, and GARAY U+10D50 / U+10D70.
        assert_eq!(upper_char('\u{0264}'), '\u{A7CB}');
        assert_eq!(upper_char('\u{10D70}'), '\u{10D50}');
        assert_eq!(lower_char('\u{10D50}'), '\u{10D70}');
    }

    #[test]
    fn dotnet_simple_mappings() {
        assert_eq!(to_upper("straße"), "STRAßE");
        assert_eq!(to_lower("ΑΣ"), "ασ");
        assert_eq!(to_lower("İ"), "İ");
        assert_eq!(to_lower("İ").chars().count(), 1);
        assert_eq!(to_upper("ı"), "ı");
        assert_eq!(to_upper("ſ"), "S");
        assert_eq!(to_upper("ǆ"), "Ǆ");
        assert_eq!(to_upper("ŉ"), "ŉ");
        assert_eq!(to_upper("ᾀ"), "ᾈ");
        assert_eq!(to_lower("ẞ"), "ß");
        assert_eq!(to_upper("Hello, World 1"), "HELLO, WORLD 1");
        assert_eq!(to_lower("ÀÉÎÕÜ"), "àéîõü");
    }
}
