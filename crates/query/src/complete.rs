//! Completion for the Filter Editor's text view (F-07): column names inside `[...]`, and column
//! names, functions, and keywords after a word prefix. Pure text in, suggestions out: the caller
//! supplies the column names and applies a chosen item by replacing `from..to` with its `insert`.
//!
//! Offsets are UTF-16 code units, the unit JavaScript string indexes use, so the UI passes its
//! caret straight in and slices its text with what comes back.

/// What kind of thing a suggestion is (the UI picks a glyph from this).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Column,
    Function,
    Keyword,
}

/// One suggestion: shown as `label`, applied as `insert`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub label: String,
    pub kind: CompletionKind,
    pub insert: String,
}

/// The suggestions and the range of the text they replace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completions {
    pub from: usize,
    pub to: usize,
    pub items: Vec<Completion>,
}

/// The most suggestions one call returns.
pub const MAX_ITEMS: usize = 50;

/// The v1 functions in DevExpress's capitalization (SPEC section 3.6.1). A test pins this list to
/// `funcs::is_supported` so the two cannot drift.
pub const FUNCTION_NAMES: &[&str] = &[
    "Contains",
    "StartsWith",
    "EndsWith",
    "Len",
    "Lower",
    "Upper",
    "Substring",
    "Trim",
    "Concat",
    "Replace",
    "CharIndex",
    "PadLeft",
    "PadRight",
    "Insert",
    "Remove",
    "Reverse",
    "ToStr",
    "IsNullOrEmpty",
    "ExactIn",
    "Iif",
    "IsNull",
    "GetDate",
    "GetYear",
    "GetMonth",
    "GetDay",
    "GetHour",
    "GetMinute",
    "GetSecond",
    "GetMilliSecond",
    "GetDayOfWeek",
    "GetDayOfYear",
    "GetTimeOfDay",
    "AddDays",
    "AddHours",
    "AddMinutes",
    "AddSeconds",
    "AddMilliSeconds",
    "AddMonths",
    "AddYears",
    "AddTicks",
    "DateDiffYear",
    "DateDiffMonth",
    "DateDiffDay",
    "DateDiffHour",
    "DateDiffMinute",
    "DateDiffSecond",
    "DateDiffMilliSecond",
    "DateDiffTick",
    "IsSameDay",
    "InDateRange",
    "Today",
    "Now",
    "UtcNow",
    "LocalDateTimeToday",
    "LocalDateTimeYesterday",
    "IsThisWeek",
    "IsThisMonth",
    "IsThisYear",
    "IsLastMonth",
    "IsLastYear",
    "IsJanuary",
    "IsFebruary",
    "IsMarch",
    "IsApril",
    "IsMay",
    "IsJune",
    "IsJuly",
    "IsAugust",
    "IsSeptember",
    "IsOctober",
    "IsNovember",
    "IsDecember",
    "Abs",
    "Round",
    "Floor",
    "Ceiling",
    "Power",
    "Sqr",
    "ToInt",
    "ToLong",
    "ToDouble",
    "ToDecimal",
];

const KEYWORDS: &[&str] = &[
    "And",
    "Or",
    "Not",
    "In",
    "Between",
    "Like",
    "Is Null",
    "Is Not Null",
    "True",
    "False",
    "Null",
];

/// `[Name]` with the characters the bracket syntax escapes (`\`, `[`, `]`) escaped.
pub fn bracketed(name: &str) -> String {
    let mut s = String::with_capacity(name.len() + 2);
    s.push('[');
    for c in name.chars() {
        if matches!(c, '\\' | '[' | ']') {
            s.push('\\');
        }
        s.push(c);
    }
    s.push(']');
    s
}

fn escape_inside(name: &str) -> String {
    let b = bracketed(name);
    b[1..b.len() - 1].to_string()
}

fn is_word(u: u16) -> bool {
    char::from_u32(u as u32).is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// What the caret is inside, found by scanning the text before it.
enum Context {
    /// After an unclosed `[`: the column name typed so far starts at this unit offset.
    Bracket(usize),
    /// Inside a string or date literal: nothing to suggest.
    Literal,
    Code,
}

fn context(units: &[u16], caret: usize) -> Context {
    let mut i = 0;
    let mut bracket: Option<usize> = None;
    let mut quote = false;
    let mut hash = false;
    while i < caret {
        let u = units[i];
        if let Some(_start) = bracket {
            if u == b'\\' as u16 {
                i += 2;
                continue;
            }
            if u == b']' as u16 {
                bracket = None;
            }
        } else if quote {
            if u == b'\'' as u16 {
                quote = false; // a doubled quote reopens on the next unit
            }
        } else if hash {
            if u == b'#' as u16 {
                hash = false;
            }
        } else if u == b'[' as u16 {
            bracket = Some(i + 1);
        } else if u == b'\'' as u16 {
            quote = true;
        } else if u == b'#' as u16 {
            hash = true;
        }
        i += 1;
    }
    match bracket {
        Some(s) => Context::Bracket(s),
        None if quote || hash => Context::Literal,
        None => Context::Code,
    }
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn text_of(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// Suggestions for `text` with the caret at `caret` (UTF-16 units; clamped to the text).
/// With `force` (Ctrl+Space) an empty word still lists everything; otherwise a word needs at
/// least one character, so plain typing is never interrupted by a list.
pub fn complete(text: &str, caret: usize, columns: &[&str], force: bool) -> Completions {
    let units = utf16(text);
    let caret = caret.min(units.len());
    let none = Completions {
        from: caret,
        to: caret,
        items: Vec::new(),
    };
    match context(&units, caret) {
        Context::Literal => none,
        Context::Bracket(start) => {
            // Typed prefix, unescaped for matching.
            let typed = text_of(&units[start..caret]).replace('\\', "");
            let needle = typed.to_lowercase();
            let mut items: Vec<Completion> = columns
                .iter()
                .filter(|c| c.to_lowercase().starts_with(&needle))
                .chain(columns.iter().filter(|c| {
                    !c.to_lowercase().starts_with(&needle) && c.to_lowercase().contains(&needle)
                }))
                .map(|c| Completion {
                    label: (*c).to_string(),
                    kind: CompletionKind::Column,
                    insert: format!("{}]", escape_inside(c)),
                })
                .collect();
            items.truncate(MAX_ITEMS);
            // An existing closing bracket right after the caret is replaced with the insert's own.
            let to = if units.get(caret) == Some(&(b']' as u16)) {
                caret + 1
            } else {
                caret
            };
            Completions {
                from: start,
                to,
                items,
            }
        }
        Context::Code => {
            let mut start = caret;
            while start > 0 && is_word(units[start - 1]) {
                start -= 1;
            }
            if start == caret && !force {
                return none;
            }
            let prefix = text_of(&units[start..caret]).to_lowercase();
            // Keywords and functions match from the first letter; columns anywhere in the name.
            let begins = |s: &str| s.to_lowercase().starts_with(&prefix);
            let mut items = Vec::new();
            for k in KEYWORDS.iter().filter(|k| begins(k)) {
                items.push(Completion {
                    label: (*k).to_string(),
                    kind: CompletionKind::Keyword,
                    insert: (*k).to_string(),
                });
            }
            for f in FUNCTION_NAMES.iter().filter(|f| begins(f)) {
                items.push(Completion {
                    label: (*f).to_string(),
                    kind: CompletionKind::Function,
                    insert: format!("{f}("),
                });
            }
            for c in columns
                .iter()
                .filter(|c| prefix.is_empty() || c.to_lowercase().contains(&prefix))
            {
                items.push(Completion {
                    label: (*c).to_string(),
                    kind: CompletionKind::Column,
                    insert: bracketed(c),
                });
            }
            items.truncate(MAX_ITEMS);
            Completions {
                from: start,
                to: caret,
                items,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLS: &[&str] = &["FileName", "ParentPath", "Tag", "Line", "Weird]Name"];

    fn labels(c: &Completions) -> Vec<&str> {
        c.items.iter().map(|i| i.label.as_str()).collect()
    }

    #[test]
    fn function_list_matches_the_parser() {
        for f in FUNCTION_NAMES {
            assert!(crate::funcs::is_supported(&f.to_lowercase()), "{f}");
        }
        let mut lower: Vec<String> = FUNCTION_NAMES.iter().map(|f| f.to_lowercase()).collect();
        lower.sort();
        lower.dedup();
        assert_eq!(lower.len(), FUNCTION_NAMES.len(), "duplicates");
        let mut every: Vec<&str> = crate::funcs::supported_names().to_vec();
        every.sort_unstable();
        let mut listed: Vec<&str> = lower.iter().map(String::as_str).collect();
        listed.sort_unstable();
        assert_eq!(
            listed, every,
            "the completion list and the parser's function set differ"
        );
    }

    #[test]
    fn every_listed_function_parses() {
        for f in FUNCTION_NAMES {
            let src = format!("{f}([A])");
            let n = crate::parse(&src).unwrap();
            assert!(
                !matches!(n, timeline_reviewer_core::FilterNode::Unsupported { .. }),
                "{f} is unsupported"
            );
        }
    }

    #[test]
    fn inside_brackets_columns_complete_and_close() {
        let text = "[Fil";
        let c = complete(text, 4, COLS, false);
        assert_eq!((c.from, c.to), (1, 4));
        assert_eq!(c.items[0].label, "FileName");
        assert_eq!(c.items[0].insert, "FileName]");
        // A bracket already closed after the caret is consumed by the insert.
        let c = complete("[Fil]", 4, COLS, false);
        assert_eq!((c.from, c.to), (1, 5));
    }

    #[test]
    fn bracket_names_escape_their_own_brackets() {
        let c = complete("[Wei", 4, COLS, false);
        assert_eq!(c.items[0].insert, "Weird\\]Name]");
        let parsed = crate::parse(&format!("[{}", c.items[0].insert)).unwrap();
        assert_eq!(
            parsed,
            timeline_reviewer_core::FilterNode::Column {
                name: "Weird]Name".into()
            }
        );
    }

    #[test]
    fn bracket_contains_match_follows_prefix_matches() {
        let c = complete("[Path", 5, COLS, false);
        assert_eq!(labels(&c), ["ParentPath"]);
        let c = complete("[a", 2, COLS, false);
        assert_eq!(labels(&c)[0], "FileName"); // no name starts with "a"; the contains matches keep column order
    }

    #[test]
    fn words_complete_keywords_functions_and_columns() {
        let c = complete("[A] = 1 an", 10, COLS, false);
        assert_eq!((c.from, c.to), (8, 10));
        assert_eq!(labels(&c)[0], "And");
        let c = complete("Sta", 3, COLS, false);
        assert_eq!(c.items[0].label, "StartsWith");
        assert_eq!(c.items[0].insert, "StartsWith(");
        let c = complete("pat", 3, COLS, false);
        assert!(
            c.items
                .iter()
                .any(|i| i.label == "ParentPath" && i.insert == "[ParentPath]")
        );
    }

    #[test]
    fn nothing_inside_literals_or_without_a_word() {
        assert!(complete("[A] = 'Fil", 10, COLS, false).items.is_empty());
        assert!(complete("[A] = #2020", 11, COLS, false).items.is_empty());
        assert!(complete("[A] = ", 6, COLS, false).items.is_empty());
        assert!(!complete("[A] = ", 6, COLS, true).items.is_empty());
    }

    #[test]
    fn a_closed_literal_and_a_closed_bracket_do_not_block() {
        assert!(!complete("[A] = 'x' an", 12, COLS, false).items.is_empty());
        assert!(!complete("[Tag] an", 8, COLS, false).items.is_empty());
        // A doubled quote stays inside the literal.
        assert!(
            complete("[A] = 'it''s Fil", 16, COLS, false)
                .items
                .is_empty()
        );
    }

    #[test]
    fn offsets_count_utf16_units() {
        // U+1F600 is two UTF-16 units.
        let text = "[A] = '\u{1F600}' an";
        let caret = text.encode_utf16().count();
        let c = complete(text, caret, COLS, false);
        assert_eq!(c.to, caret);
        assert_eq!(c.from, caret - 2);
    }

    #[test]
    fn the_caret_is_clamped() {
        assert!(complete("", 99, COLS, false).items.is_empty());
        assert_eq!(complete("a", 99, COLS, false).to, 1);
    }
}
