//! Generic CSV delimiter rules, ported from `[TFP GenericCsv.cs:19,41-67]` (O-14, O-15).
//!
//! A path ending `.tsv` (any case, even a file named just `.tsv`) is always tab. Anything else uses the delimiter that occurs most often in the header
//! line, tried in the order `,` tab `|` `;` so a tie goes to the earlier one (and a header with
//! none of them goes to comma). The header line is the first physical line (split at CR, LF,
//! or CRLF, the way `File.ReadLines` splits) that doesn't start with `#TYPE`. Counting is
//! quote-blind, as upstream.

use std::path::Path;

/// Candidates in tie-break order.
pub const DELIMITERS: [u8; 4] = *b",\t|;";

/// The first line of `data` that doesn't start with `#TYPE`, without its terminator.
/// Empty when there is no such line.
pub fn header_line(data: &[u8]) -> &[u8] {
    let mut pos = 0;
    while pos < data.len() {
        let rest = &data[pos..];
        let end = memchr::memchr2(b'\n', b'\r', rest).unwrap_or(rest.len());
        let line = &rest[..end];
        if !line.starts_with(b"#TYPE") {
            return line;
        }
        // Step over the terminator: CRLF counts as one.
        pos += end;
        if rest[end..].starts_with(b"\r\n") {
            pos += 2;
        } else {
            pos += 1;
        }
    }
    &[]
}

/// Most frequent candidate in `header`; the earlier candidate wins a tie.
pub fn detect_delimiter(header: &[u8]) -> u8 {
    let mut best = DELIMITERS[0];
    let mut best_count: i64 = -1;
    for d in DELIMITERS {
        let count = header.iter().filter(|&&b| b == d).count() as i64;
        if count > best_count {
            best = d;
            best_count = count;
        }
    }
    best
}

/// `filename.EndsWith(".TSV", OrdinalIgnoreCase)` on the whole path, so a file named exactly
/// `.tsv` counts (Rust's `Path::extension` says it has none; .NET's `GetExtension` says `.tsv`).
pub fn is_tsv(path: &Path) -> bool {
    ends_with_ignore_case(path, b".tsv")
}

/// ASCII case-insensitive suffix test on the path's bytes.
pub fn ends_with_ignore_case(path: &Path, suffix: &[u8]) -> bool {
    let b = path.as_os_str().as_encoded_bytes();
    b.len() >= suffix.len() && b[b.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

/// The delimiter Generic CSV uses for `path` whose (already UTF-8, BOM-stripped) text is `data`.
pub fn generic_delimiter(path: &Path, data: &[u8]) -> u8 {
    if is_tsv(path) {
        b'\t'
    } else {
        detect_delimiter(header_line(data))
    }
}
