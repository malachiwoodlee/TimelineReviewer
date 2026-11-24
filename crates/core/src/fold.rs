// Ported in part from dotnet/runtime v10.0.0 (MIT, Copyright (c) .NET Foundation and Contributors).
// See licenses/LICENSE-dotnet-runtime.txt. Modified: reimplemented in Rust.
//! The one case-insensitive comparison rule (SPEC §3.6.3, decided 2026-11-17): .NET's `StringComparison.OrdinalIgnoreCase`, the rule Find across files uses.
//! The query crate (Rust and SQL paths) uses it; the ingest crate borrows [`fold_char`] for NTFS folder order. SQL calls
//! the `tl_fold` function that the query crate's `udf::register_functions` registers, and that
//! function calls [`fold`].
//!
//! The rule, from dotnet/runtime (MIT), tag v10.0.0 = commit
//! `60629d14374c56f1cb51819049ad1fa529307f8d` (identical in v9.0.0, `9d5a6a9a`):
//! - `System.Private.CoreLib/src/System/Globalization/OrdinalCasing.Icu.cs`: each UTF-16 code
//!   unit goes through a 256-entry page table (`ToUpper`), and a well-formed surrogate pair goes
//!   through `CharUnicodeInfo.ToUpper(uint)` (`CompareStringIgnoreCase`, `IndexOf`,
//!   `SurrogateCasing`). Both are the simple, one-to-one uppercase mapping of Unicode 16.0.
//! - `src/native/libs/System.Globalization.Native/pal_common.c`
//!   (`GlobalizationNative_InitOrdinalCasingPage`) fills each BMP page with ICU `u_toupper`, then
//!   overrides U+0131 (dotless i) and U+017F (long s) to map to themselves, so neither matches
//!   `I` or `S`.
//!
//! So: no normalization and no multi-character mappings (`ß` and `ẞ` match only themselves and
//! not `ss`; `e` + U+0301 does not match `é`); the Kelvin sign U+212A does not match `k`
//! (it is already an uppercase letter); `σ`, `ς`, and `Σ` all match; `ɤ` U+0264 matches `Ɤ`
//! U+A7CB. The table comes from `crates/query/tools/gen_fold.py`. The ICU version on a Windows host can
//! differ for letters Unicode added recently (UNVERIFIED, Q8). Ordering by this rule compares
//! the folded **code points** ([`ordinal_ignore_case_cmp`]), not UTF-16 code units: in
//! `OrdinalCasing.Icu.cs` `CompareStringIgnoreCase` decodes a surrogate pair to one code point
//! and compares it with the other side's code unit, so a BMP char (even U+E000..U+FFFF) sorts
//! before a supplementary character. [`fold_utf16`] stays for callers that need the units.
//! (The functions keep the name `fold`: the "folded" form of a string is its uppercase-mapped
//! form.)

use crate::fold_table::SIMPLE_UPPER;
pub use crate::fold_table::UNICODE_VERSION;

/// Maps one code point.
pub fn fold_char(c: char) -> char {
    let cp = c as u32;
    // ASCII fast path.
    if cp < 0x80 {
        return c.to_ascii_uppercase();
    }
    match SIMPLE_UPPER.binary_search_by_key(&cp, |&(from, _)| from) {
        Ok(i) => char::from_u32(SIMPLE_UPPER[i].1).unwrap_or(c),
        Err(_) => c,
    }
}

/// Maps a string code point by code point.
pub fn fold(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_uppercase();
    }
    s.chars().map(fold_char).collect()
}

/// The folded form of `s` as UTF-16 code units: what .NET `OrdinalIgnoreCase` compares.
pub fn fold_utf16(s: &str) -> Vec<u16> {
    fold(s).encode_utf16().collect()
}

/// `string.Compare(a, b, StringComparison.OrdinalIgnoreCase)` as an `Ordering`: the folded
/// code points compared numerically (Rust's `str` order is code point order). A BMP char below
/// a surrogate pair returns -1 in .NET (`OrdinalCasing.Icu.cs`), which UTF-16 order would flip
/// for U+E000..U+FFFF.
pub fn ordinal_ignore_case_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    fold(a).cmp(&fold(b))
}

/// Writes the mapped form of `s` into `out` (reusable buffer for hot loops).
pub fn fold_into(s: &str, out: &mut String) {
    out.clear();
    out.extend(s.chars().map(fold_char));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_latin1_greek_cyrillic() {
        assert_eq!(fold("HeLLo"), "HELLO");
        assert_eq!(fold("àéîõü"), "ÀÉÎÕÜ");
        assert_eq!(fold("αβγδ σ ς"), "ΑΒΓΔ Σ Σ");
        assert_eq!(fold("привет"), "ПРИВЕТ");
        assert_eq!(fold("ÉMILE"), fold("émile"));
    }

    #[test]
    fn dotnet_ordinal_exceptions_and_special_letters() {
        // Exceptions pal_common.c applies to page 0x0100.
        assert_eq!(fold_char('\u{131}'), '\u{131}'); // ı does not match I
        assert_eq!(fold_char('\u{17F}'), '\u{17F}'); // ſ does not match S
        assert_ne!(fold("ſ"), fold("s"));
        assert_ne!(fold("ı"), fold("i"));
        assert_eq!(fold_char('\u{130}'), '\u{130}'); // İ has no simple uppercase
        // Kelvin sign: already uppercase, so it does not match k or K.
        assert_eq!(fold_char('\u{212A}'), '\u{212A}');
        assert_ne!(fold("\u{212A}"), fold("k"));
        assert_ne!(fold("\u{212A}"), fold("K"));
        // ß and ẞ stay themselves (no simple uppercase).
        assert_eq!(fold_char('ß'), 'ß');
        assert_eq!(fold_char('\u{1E9E}'), '\u{1E9E}');
        assert_ne!(fold("ß"), fold("\u{1E9E}"));
        // Sigma: all three forms match.
        assert_eq!(fold("ς"), fold("σ"));
        assert_eq!(fold("σ"), fold("Σ"));
        // Unicode 16: ɤ U+0264 pairs with Ɤ U+A7CB; Garay (supplementary) pairs up too.
        assert_eq!(fold_char('\u{264}'), '\u{A7CB}');
        assert_eq!(fold_char('\u{10D70}'), '\u{10D50}');
        // Latin-1 oddities from OrdinalCasing.s_basicLatin.
        assert_eq!(fold_char('\u{B5}'), '\u{39C}');
        assert_eq!(fold_char('\u{FF}'), '\u{178}');
        assert_eq!(fold_char('\u{F7}'), '\u{F7}');
        // Titlecase digraphs map to the uppercase digraph.
        assert_eq!(fold_char('\u{1C5}'), '\u{1C4}');
    }

    #[test]
    fn code_point_order_puts_bmp_before_surrogate_pairs() {
        use std::cmp::Ordering::*;
        // U+FF21 (fullwidth A) is a BMP char above the surrogate range; U+10400 is a pair
        // (D801 DC00). .NET returns -1 for BMP vs pair: code point order, not UTF-16 order.
        assert_eq!(ordinal_ignore_case_cmp("\u{FF21}", "\u{10400}"), Less);
        assert_eq!(ordinal_ignore_case_cmp("\u{10428}", "\u{E000}"), Greater);
        assert_eq!(ordinal_ignore_case_cmp("a", "B"), Less);
        assert_eq!(ordinal_ignore_case_cmp("abc", "ABC"), Equal);
        assert_eq!(fold_utf16("\u{10428}"), vec![0xD801, 0xDC00]);
    }

    #[test]
    fn ascii_stays_ascii_and_non_ascii_never_becomes_ascii() {
        // Lets the ASCII fast paths be provably identical to the general path.
        for cp in 0..=0x10FFFFu32 {
            if let Some(c) = char::from_u32(cp) {
                assert_eq!(fold_char(c).is_ascii(), c.is_ascii(), "{cp:04X}");
            }
        }
    }

    #[test]
    fn no_multi_char_mappings_and_no_normalization() {
        // ß has no simple uppercase; its full uppercase "SS" is not used.
        assert_eq!(fold("ß"), "ß");
        assert_ne!(fold("ß"), fold("ss"));
        // e + combining acute is not é.
        assert_ne!(fold("e\u{301}"), fold("é"));
        // Dotless i stays itself (.NET's ordinal exception).
        assert_eq!(fold("ı"), "ı");
    }

    #[test]
    fn table_is_sorted_and_idempotent() {
        assert!(SIMPLE_UPPER.windows(2).all(|w| w[0].0 < w[1].0));
        for &(from, _) in SIMPLE_UPPER.iter() {
            let f = fold_char(char::from_u32(from).unwrap());
            assert_eq!(fold_char(f), f, "{from:04X}");
        }
    }
}
