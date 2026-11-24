//! `Int32.TryParse` as TimelineExplorer calls it for the mactime `Meta` custom sort (G-05,
//! item 8: TLE's Meta parse, `NumberStyles.Integer`, current culture).
//!
//! `NumberStyles.Integer` = `AllowLeadingWhite | AllowTrailingWhite | AllowLeadingSign`. So: optional
//! white space, an optional single sign, one or more ASCII digits, optional white space, and
//! nothing else (.NET also tolerates trailing NUL characters after the digits and white space).
//! White space is U+0009 to U+000D and U+0020 (`Number.IsWhite`). No decimal point, exponent, hex
//! prefix, thousands separator, or underscore; no non-ASCII digits. The value must fit `Int32`.
//! The culture's own sign strings (a few cultures write the minus as U+2212) are not modeled
//! (UNVERIFIED, Q8; the Mac's region is en-US for the cases that matter).

fn is_white(b: u8) -> bool {
    b == b' ' || (0x09..=0x0D).contains(&b)
}

/// `int.TryParse(s, NumberStyles.Integer, culture, out n)`.
pub fn parse_int32(s: &str) -> Option<i32> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && is_white(b[i]) {
        i += 1;
    }
    let mut neg = false;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        neg = b[i] == b'-';
        i += 1;
    }
    let digits = i;
    let mut acc: i64 = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        // Saturates well past the Int32 range; the range check below rejects it.
        acc = (acc * 10 + i64::from(b[i] - b'0')).min(1 << 40);
        i += 1;
    }
    if i == digits {
        return None;
    }
    while i < b.len() && is_white(b[i]) {
        i += 1;
    }
    while i < b.len() && b[i] == 0 {
        i += 1;
    }
    if i != b.len() {
        return None;
    }
    i32::try_from(if neg { -acc } else { acc }).ok()
}

/// G-05: the integer before the first `-` (the whole text if none), parsed like `Int32.TryParse`.
pub fn meta_number(text: &str) -> Option<i32> {
    parse_int32(text.split('-').next().unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int32_try_parse_cases() {
        for (s, want) in [
            ("", None),
            ("1.5", None),
            ("1e3", None),
            ("0x10", None),
            ("1_000", None),
            (" 7 ", Some(7)),
            ("\t7\n", Some(7)),
            ("+7", Some(7)),
            ("-7", Some(-7)),
            ("-0", Some(0)),
            ("007", Some(7)),
            ("2147483647", Some(i32::MAX)),
            ("2147483648", None),
            ("-2147483648", Some(i32::MIN)),
            ("-2147483649", None),
            ("99999999999999999999999", None),
            ("- 5", None),
            ("--5", None),
            ("+", None),
            ("5 5", None),
            ("5\u{a0}", None), // NBSP is not .NET white space for number parsing
            ("\u{663}", None), // Arabic-Indic digit three
            ("５", None),      // full-width digit
            ("7\0", Some(7)),
            ("7 \0\0", Some(7)),
            ("7\0 ", None),
            ("1,000", None),
        ] {
            assert_eq!(parse_int32(s), want, "{s:?}");
        }
    }

    #[test]
    fn meta_takes_the_text_before_the_first_dash() {
        assert_eq!(meta_number("12-128-3"), Some(12));
        assert_eq!(meta_number("7"), Some(7));
        assert_eq!(meta_number(" 7 -x"), Some(7));
        assert_eq!(meta_number("-5"), None); // empty before the dash
        assert_eq!(meta_number("x-5"), None);
        assert_eq!(meta_number(""), None);
        assert_eq!(meta_number("1.5-3"), None);
    }
}
