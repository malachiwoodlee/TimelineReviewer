//! Text ordering for sorts and groups (SPEC §3.4.2, G-04). UNVERIFIED (Q8): which comparison
//! TimelineExplorer's grid uses when you click a text header.
//!
//! G-04: no code in TimelineExplorer.dll changes sort options, so sorting is the grid
//! library's default for string columns, and that is not code this project reads. The most likely rule is .NET culture-aware comparison under the current
//! culture (`String.Compare`/`Comparer<string>.Default`), which on .NET 5+ is ICU collation.
//! Rule chosen here: the Unicode Collation Algorithm with the CLDR root collation (what ICU
//! uses for `en-US` and other cultures without a tailoring), tertiary strength, non-ignorable
//! punctuation. So `a` sorts before `B`, `a` before `A` (tertiary: lower case first), `é` after
//! `e` and before `f`.
//!
//! Departure D-30: numbers inside text compare by value ("natural" order). A run of ASCII
//! digits, with an optional `.digits` fraction and, only when the run starts the value, a
//! leading minus, is one number. Numbers compare by value (`file2` before `file10`, `9.09%`
//! before `16.67%`, `8.45` before `8.5`: the fraction compares digit by digit, left-aligned);
//! leading zeros and trailing fraction zeros don't count (`007` ties with `7`); everything
//! around the numbers keeps the collation above. A value with no ASCII digit orders exactly as
//! the plain collation does.
//!
//! Implemented with ICU4X (`icu_collator`, compiled data), which produces byte sort keys that
//! compare bytewise exactly as the collator compares strings, so SQL can `ORDER BY` them
//! (`tl_sortkey`). Each number is first rewritten as text the collator orders by value (see
//! [`numeric_form`]), so the key stays one ordinary collation key and sorts stay fast.
//! Strings that collate equal (differing only in ignorable characters, or in leading zeros)
//! tie; the planner breaks ties by line number, as a stable sort would.
//!
//! This rule is only for ordering. Equality, Contains, and Like never use it: they use the
//! ordinal rule in `fold`.

use icu_collator::options::CollatorOptions;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use std::cmp::Ordering;
use std::sync::OnceLock;

/// Most integer digits a number's key keeps; a longer run compares by its first digits.
const MAX_INT_DIGITS: usize = 9999;

fn collator() -> &'static CollatorBorrowed<'static> {
    static C: OnceLock<CollatorBorrowed<'static>> = OnceLock::new();
    C.get_or_init(|| {
        Collator::try_new(CollatorPreferences::default(), CollatorOptions::default())
            .expect("compiled collation data is always present")
    })
}

/// The sort key of `s`: comparing two keys bytewise gives [`compare`] of the strings.
pub fn sort_key(s: &str) -> Vec<u8> {
    let mut key = Vec::with_capacity(s.len() * 2 + 8);
    let Ok(()) = match numeric_form(s) {
        Some(t) => collator().write_sort_key_to(t.as_str(), &mut key),
        None => collator().write_sort_key_to(s, &mut key),
    };
    key
}

/// Order of two strings: collation with numbers compared by value (D-30).
pub fn compare(a: &str, b: &str) -> Ordering {
    sort_key(a).cmp(&sort_key(b))
}

/// `s` with every number rewritten as text the collator orders by value, or `None` when `s`
/// has no ASCII digit (it then collates as is). Each number becomes a length code, its digits,
/// and an end mark, built from ASCII digits and punctuation, which collate in a fixed order
/// (punctuation, then digits, then letters). Positive: `<len><int digits>`, then `.<fraction
/// digits>` when the fraction is non-zero, then `_`; a shorter integer part is smaller, equal
/// lengths compare digit by digit, a missing fraction (`_`) is below a present one (`.`), and
/// a fraction that ends early is below one that continues (`_` is below every digit). Negative
/// (a minus that starts the value): `-` then the same code with every digit complemented
/// (`9 - d`), a fraction mark `x` and an end mark `z` that sort above digits: larger
/// magnitude orders first, and no fraction is above a fraction. The leading `-` and a code
/// that starts with a digit keep every negative number below every positive one.
fn numeric_form(s: &str) -> Option<String> {
    let b = s.as_bytes();
    if !b.iter().any(u8::is_ascii_digit) {
        return None;
    }
    let digits_end =
        |from: usize| from + b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut out = String::with_capacity(s.len() + 16);
    let mut i = 0;
    while i < b.len() {
        let neg = i == 0 && b[0] == b'-' && b.get(1).is_some_and(u8::is_ascii_digit);
        let start = i + usize::from(neg);
        if b[start].is_ascii_digit() {
            let mut end = digits_end(start);
            let int = &s[start..end];
            let mut frac = "";
            if b.get(end) == Some(&b'.') && b.get(end + 1).is_some_and(u8::is_ascii_digit) {
                let fend = digits_end(end + 1);
                frac = &s[end + 1..fend];
                end = fend;
            }
            push_number(&mut out, neg, int, frac);
            i = end;
        } else {
            let ch = s[i..].chars().next().expect("i is on a char boundary");
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Some(out)
}

/// Appends the by-value text of one number (see [`numeric_form`]).
fn push_number(out: &mut String, neg: bool, int: &str, frac: &str) {
    let int = int.trim_start_matches('0');
    let int = &int[..int.len().min(MAX_INT_DIGITS)];
    let frac = frac.trim_end_matches('0');
    // Zero has no sign.
    let neg = neg && !(int.is_empty() && frac.is_empty());
    // One digit for an integer part of up to 8 digits, else `9` and the length in four digits;
    // no code is a prefix of another.
    let len = if int.len() < 9 {
        format!("{}", int.len())
    } else {
        format!("9{:04}", int.len())
    };
    let push = |out: &mut String, digits: &str| {
        for c in digits.chars() {
            out.push(if neg {
                char::from(b'9' - (c as u8 - b'0'))
            } else {
                c
            });
        }
    };
    if neg {
        out.push('-');
    }
    push(out, &len);
    push(out, int);
    match (neg, frac.is_empty()) {
        (false, true) => out.push('_'),
        (false, false) => {
            out.push('.');
            push(out, frac);
            out.push('_');
        }
        (true, true) => out.push('z'),
        (true, false) => {
            out.push('x');
            push(out, frac);
            out.push('z');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sorts_before_b_in_both_cases() {
        assert_eq!(compare("a", "B"), Ordering::Less);
        assert_eq!(compare("A", "b"), Ordering::Less);
        assert_eq!(compare("a", "A"), Ordering::Less); // lower case first at tertiary level
        assert_eq!(compare("é", "f"), Ordering::Less);
        assert_eq!(compare("e", "é"), Ordering::Less);
        assert_eq!(compare("10", "9"), Ordering::Greater); // numbers compare by value (D-30)
        assert_eq!(compare("abc", "ab"), Ordering::Greater);
    }

    #[test]
    fn keys_order_like_the_collator_without_digits() {
        let words = [
            "", "a", "A", "b", "B", "ab", "Ab", "é", "e", "f", "Z", "z", "ß", "ss", "straße",
            "strasse", "\u{212A}", "k", "K", "σ", "ς", "Σ", "日本", "😀", "a b", "a-b", "a_b",
            "ab ", "-", "-a", "a.", "٣",
        ];
        for x in words {
            for y in words {
                assert_eq!(compare(x, y), collator().compare(x, y), "{x:?} vs {y:?}");
            }
        }
    }

    /// `values` must be strictly ascending under [`compare`].
    fn assert_ascending(values: &[&str]) {
        for (i, x) in values.iter().enumerate() {
            for y in &values[i + 1..] {
                assert_eq!(compare(x, y), Ordering::Less, "{x:?} < {y:?}");
                assert_eq!(compare(y, x), Ordering::Greater, "{y:?} > {x:?}");
            }
        }
    }

    #[test]
    fn numbers_inside_text_compare_by_value() {
        assert_ascending(&["0.00%", "8.57%", "9.09%", "16.67%"]);
        assert_ascending(&["file2", "file10", "file10a"]);
        assert_ascending(&["a2b", "a10b"]);
        assert_ascending(&["file2b", "file10a"]);
        // The fraction compares left-aligned, digit by digit.
        assert_ascending(&["8", "8.45", "8.5", "8.51", "9"]);
        assert_ascending(&["x8", "x8.45", "x8.5%", "x8.51", "x9"]);
        assert_ascending(&["1", "2", "9", "10", "99", "100", "123456789", "1234567890"]);
        assert_ascending(&["a", "a1", "a2", "a10", "b"]);
        assert_ascending(&["", "0", "1", "a"]);
    }

    #[test]
    fn a_leading_minus_is_a_sign_only_when_the_number_starts_the_value() {
        assert_ascending(&[
            "-100", "-10", "-9", "-1.5", "-1", "-0.5", "0", "0.5", "1", "10",
        ]);
        assert_ascending(&["-8.51", "-8.5", "-8.45", "-8"]);
        // Mid-value minus is text: `a-10` follows `a-9` by value, and both follow `a`.
        assert_ascending(&["a", "a-9", "a-10"]);
        // A range is two numbers and a hyphen, not a negative.
        assert_ascending(&["1-2", "1-10", "2-1"]);
    }

    #[test]
    fn equal_values_tie_and_case_rules_still_apply() {
        assert_eq!(compare("007", "7"), Ordering::Equal);
        assert_eq!(compare("8.50", "8.5"), Ordering::Equal);
        assert_eq!(compare("0.00", "0"), Ordering::Equal);
        assert_eq!(compare("-0", "0"), Ordering::Equal);
        assert_eq!(compare("File2", "file2"), Ordering::Greater);
        assert_ascending(&["file2", "File2", "file10"]);
        assert_ascending(&["a", "B", "c1", "C2"]);
    }

    #[test]
    fn empty_and_digit_free_values_are_unchanged() {
        assert!(numeric_form("").is_none());
        assert!(numeric_form("abc-.").is_none());
        assert_eq!(sort_key(""), sort_key(""));
        assert_ascending(&["", "a"]);
    }

    #[test]
    fn huge_digit_runs_do_not_panic() {
        let big = "9".repeat(20_000);
        let small = "9".repeat(5_000);
        assert_eq!(compare(&small, &big), Ordering::Less);
        let _ = sort_key(&format!("-{big}.{big}x"));
    }
}
