// Provenance: written from black-box measurements only (test vectors made by running the ServiceStack.Text
// DLL on inputs we chose, in crates/sessions/tests/fixtures/servicestack/). No ServiceStack source code was
// copied, and the DLL is not in this repository. ServiceStack.Text's license terms
// are at https://servicestack.net/terms; see THIRD-PARTY-NOTICES.md.
//! A behavioural emulation of the JSON reader TLE links for `.tle_sess` files:
//! ServiceStack.Text FileVersion 10.4.0, commit da90504, used through `FromJson<T>` with
//! `JsConfig.ThrowOnError` never set.
//!
//! ServiceStack.Text is AGPL. This module copies none of its code. It reproduces what the
//! library does to a given text, as measured by running that exact build (the `ServiceStack.
//! Text.dll` extracted from TLE's own bundle) on 1,800+ inputs; the generator and expected
//! outputs are in `tests/fixtures/servicestack/`. It is not a JSON parser: it accepts text a
//! real parser rejects and reads some text differently.
//!
//! What the build does, in the order this module applies it:
//!
//! 1. A top-level text whose first non-blank character is not `{` throws a
//!    `SerializationException` ([`Exc::Serialization`]); that, and only that, makes TLE fall
//!    back to the legacy `List<string>` read. An empty text returns null. Blank-only text
//!    throws an index error, which is not a `SerializationException`, so TLE's outer `catch`
//!    takes it and the legacy read never runs. Every other throw inside the object read (an
//!    unterminated string, a bad `\x` or `\u` escape: `{"SessionFiles":"`, `{{"Sessio`,
//!    `{"\u12"}`) is likewise not a `SerializationException`.
//! 2. Inside the object, each `"name": value` pair is read. A name that matches
//!    `SessionFiles` (any case) assigns the property; every other name is skipped. A property
//!    whose value fails to convert is **swallowed** and leaves the property as it was, which is
//!    the empty dictionary `SessionInfo`'s constructor made. A literal `null` assigns null.
//! 3. A property value is first cut out of the text as one token: a quoted string (quotes
//!    removed), a bracketed run (`{` or `[` to its match, or to the end of the text if it never
//!    closes), or a bare run up to `,` `}` `]` or a blank. The dictionary reader then parses that
//!    token's text, so a string value such as `"abc"` is read as the dictionary `abc`.
//! 4. The dictionary reader skips its first character blindly (the `{`), then loops:
//!    key (quoted, or bare up to the next `,` or blank with quote marks dropped), skip one character
//!    (the `:`, blind), value token, skip a `,`. A repeated key keeps its first position and
//!    takes the last value. A value whose conversion throws fails the whole dictionary. An empty
//!    key drops its pair and also swallows the next `,` and the next value token, so the text
//!    after it is read one token out of step (`{"":[1],"/b":[2]}` gives one key, `:[2]}`).
//! 5. A `List<int>` value is read from the token's text: a leading `[` and the last character
//!    are dropped, then elements split on commas and blanks (brackets and quotes group).
//!    Each element is trimmed and read as `int`: an optional sign and ASCII digits in range. A
//!    bare value such as `5` or `"1,2"` is read the same way, as a list of one or two.
//!
//! 6. Blanks between tokens are tab through CR, space, U+0085, U+00A0 and U+200B (see
//!    `is_ws`); other Unicode spaces (U+2003, U+2028, U+3000 ...) are ordinary characters.
//!    A bare `int` element drops leading Unicode white space but only tab through CR, space and
//!    NUL after it; a quoted one drops tab through CR and space at both ends.
//! 7. Strings are built from UTF-16 code units: a high and a low half written as two escapes
//!    join into one code point. A surrogate with no partner stays in TLE's .NET string as the
//!    lone half; it cannot live in a Rust `String`, so this module (like the harness's UTF-8
//!    writer) shows it as U+FFFD. TLE's behavior does not change. A blind one-character skip
//!    (the dictionary's `{` and `:`, a list's closing `]`) skips one UTF-16 unit, so over an
//!    astral character it leaves the other half behind (`{"SessionFiles":` then an emoji then
//!    `{"/a":[1]}` reads the key U+FFFD, `{/a:[1]`). `\a` and `\v` are BEL and VT. `\x` reads two hex digits (four
//!    when four or more characters remain), `\u` four, as .NET hex (`\u 41 ` is U+0041).
//!    A `List<int>` keeps quoted text as written. Bare keys and bare list elements read
//!    escapes too.
//!
//! The legacy path (a text that does not start with `{`) trims the text with Unicode white space,
//! reads it as a `List<string>` and adds each string as a key with an empty list. Its throws
//! are [`Exc`], caught by TLE's outer `catch`: an unterminated string or an escape cut off is an index error, `[` alone is
//! an argument-range error, a bad `\x`/`\u` digit run is a format error, and a null string in
//! the list makes TLE's own `ContainsKey` throw.
//!
//! **Known divergence.** A few malformed inputs differ (`tests/fixtures/servicestack/
//! known_divergent.json`, pinned exactly). Two families: an unquoted or mis-cut token (a
//! string-valued `SessionFiles`, `{SessionFiles :`, `\"` in a bare key); and a non-blank
//! Unicode space (U+2003, U+2028, U+3000) standing where a `:` or `[` is expected, which
//! makes the library cut the token somewhere this emulation does not. TLE never writes
//! either.

use std::collections::HashMap;

/// The .NET exception types the read throws, with the exact `.Message` the runtime gives.
#[derive(Debug)]
pub(crate) enum Exc {
    /// `System.Runtime.Serialization.SerializationException`: the text's first non-blank
    /// character is not `{`. It is the one object-read throw TLE's inner `catch` takes; [`load`] turns it into the legacy read, so it
    /// never leaves this module.
    Serialization,
    /// `System.IndexOutOfRangeException`: a quoted string with no closing quote, a text that
    /// is only blanks, an escape cut off by the end of the text.
    Index,
    /// `System.ArgumentOutOfRangeException`: a text that is only `[`.
    OutOfRange,
    /// `System.FormatException` from a `\x` or `\u` escape whose digits are not hex; the
    /// message quotes the digits as written.
    Format(String),
    /// `System.ArgumentNullException` from TLE's own `ContainsKey(null)`, after the library
    /// returned a list holding a null (`[null]`, `["a",]`, `[,]`). Not a `FromJson` throw.
    NullKey,
}

/// An exception thrown inside the library.
#[derive(Debug)]
pub(crate) struct Thrown(pub(crate) Exc);

impl Thrown {
    fn serialization() -> Self {
        Thrown(Exc::Serialization)
    }
    fn index() -> Self {
        Thrown(Exc::Index)
    }
    fn out_of_range() -> Self {
        Thrown(Exc::OutOfRange)
    }
    fn null_key() -> Self {
        Thrown(Exc::NullKey)
    }
    fn format(digits: &[char]) -> Self {
        Thrown(Exc::Format(digits.iter().collect()))
    }
}

type Res<T> = Result<T, Thrown>;

pub(crate) struct Entry {
    pub path: String,
    /// `None` is a null `List<int>`.
    pub tags: Option<Vec<i32>>,
}

pub(crate) enum Loaded {
    /// `FromJson<SessionInfo>` returned null (an empty text).
    NullSession,
    /// `SessionFiles` is null.
    NullFiles,
    Files(Vec<Entry>),
}

/// The library's blank test, measured over every code point below U+3100: tab through CR
/// (U+0009 to U+000D), space, U+0085, U+00A0 and U+200B. Not U+001C to U+001F, U+1680,
/// U+2000 to U+200A, U+2028, U+2029, U+202F, U+205F, U+3000 or U+FEFF.
fn is_ws(c: char) -> bool {
    matches!(
        c,
        '\u{9}'..='\u{d}' | ' ' | '\u{85}' | '\u{a0}' | '\u{200b}'
    )
}

/// The blank test the `int` reader trims with: tab through CR and space only.
fn is_int_ws(c: char) -> bool {
    matches!(c, '\u{9}'..='\u{d}' | ' ')
}

/// Text built from UTF-16 code units, the way the library's `StringBuilder` builds it. A high
/// and a low surrogate that end up adjacent form one code point, whatever wrote them
/// (`\ud83d\ude00` is U+1F600). A half with no partner stays in TLE's .NET string; it cannot live in a Rust
/// `String`, so [`Units::finish`] shows it as U+FFFD, as the harness's UTF-8 writer does. No
/// behavior changes.
#[derive(Default)]
struct Units(Vec<u16>);

impl Units {
    fn push(&mut self, c: char) {
        let mut buf = [0u16; 2];
        self.0.extend_from_slice(c.encode_utf16(&mut buf));
    }

    fn unit(&mut self, u: u16) {
        self.0.push(u);
    }

    fn finish(self) -> String {
        String::from_utf16_lossy(&self.0)
    }
}

/// A blind one-character skip, as the library does it: one UTF-16 unit. Over an astral
/// character that leaves the low half behind, which an ordinary character cannot tell from
/// U+FFFD (a lone half is neither blank nor structural, and reads out as U+FFFD), so the
/// character is replaced by U+FFFD and the position stays.
fn blind_skip(t: &mut [char], i: &mut usize) {
    match t.get_mut(*i) {
        Some(c) if u32::from(*c) > 0xffff => *c = '\u{fffd}',
        Some(_) => *i += 1,
        None => {}
    }
}

fn skip_ws(t: &[char], mut i: usize) -> usize {
    while i < t.len() && is_ws(t[i]) {
        i += 1;
    }
    i
}

/// Read a quoted string from the opening quote at `t[*i]`; leaves `*i` after the closing
/// quote. An unterminated string throws.
fn read_quoted(t: &[char], i: &mut usize, to_text_end: bool) -> Res<String> {
    let mut out = Units::default();
    *i += 1;
    let end = if to_text_end {
        t.len()
    } else {
        span_end(t, *i)
    };
    loop {
        let Some(&c) = t.get(*i) else {
            return Err(Thrown::index());
        };
        *i += 1;
        match c {
            '"' => return Ok(out.finish()),
            '\\' => push_escape(t, i, &mut out, end)?,
            c => out.push(c),
        }
    }
}

/// Where the quoted span that starts at `from` ends: its closing quote, or the end of the text.
fn span_end(t: &[char], mut from: usize) -> usize {
    while let Some(&c) = t.get(from) {
        match c {
            '"' => return from,
            '\\' => from += 2,
            _ => from += 1,
        }
    }
    t.len()
}

/// `\x` and `\u` digits as the library reads them: .NET hex, which is ASCII hex digits with
/// tab through CR and space allowed at either end (`\u 41 ` is U+0041), and no sign or `0x`.
fn hex_escape(digits: &[char]) -> Res<u16> {
    let mut d = digits;
    while let [first, rest @ ..] = d {
        if !is_int_ws(*first) {
            break;
        }
        d = rest;
    }
    while let [rest @ .., last] = d {
        if !is_int_ws(*last) {
            break;
        }
        d = rest;
    }
    if d.is_empty() || !d.iter().all(char::is_ascii_hexdigit) {
        return Err(Thrown::format(digits));
    }
    Ok(d.iter()
        .fold(0u16, |v, c| v * 16 + c.to_digit(16).unwrap_or(0) as u16))
}

/// An escape after the backslash at `t[*i - 1]`. `end` is where the string being read stops:
/// `\x` with fewer than two characters left before it stays literal text, `\x` with two or
/// three left reads two hex digits, and with four or more it reads four, as `\u` does.
fn push_escape(t: &[char], i: &mut usize, out: &mut Units, end: usize) -> Res<()> {
    let Some(&e) = t.get(*i) else {
        return Err(Thrown::index());
    };
    *i += 1;
    match e {
        'n' => out.push('\n'),
        't' => out.push('\t'),
        'r' => out.push('\r'),
        'b' => out.push('\u{8}'),
        'f' => out.push('\u{c}'),
        'a' => out.push('\u{7}'),
        'v' => out.push('\u{b}'),
        'x' if end.saturating_sub(*i) < 2 => {
            out.push('\\');
            out.push('x');
        }
        'x' => {
            // Four or more characters left: four hex digits. Two or three: two.
            let n = if end - *i >= 4 { 4 } else { 2 };
            let unit = hex_escape(&t[*i..*i + n])?;
            *i += n;
            out.unit(unit);
        }
        'u' => {
            // Fewer than four characters before the string's end: an index error, not a
            // format error.
            if end.saturating_sub(*i) < 4 {
                return Err(Thrown::index());
            }
            let digits = &t[*i..*i + 4];
            let unit = hex_escape(digits)?;
            *i += 4;
            out.unit(unit);
        }
        other => out.push(other),
    }
    Ok(())
}

/// A map key: quoted, or bare up to the next `,` (quote marks dropped, as the element reader
/// does).
fn eat_key(t: &[char], i: &mut usize, tolerant: bool) -> Res<String> {
    *i = skip_ws(t, *i);
    if t.get(*i) == Some(&'"') {
        // At the top level an unterminated quote is not an error: the name runs to the end.
        let at = *i;
        return match read_quoted(t, i, tolerant) {
            Err(Thrown(Exc::Index)) if tolerant => {
                *i = t.len();
                Ok(t[at + 1..].iter().collect())
            }
            r => r,
        };
    }
    let mut out = Units::default();
    let mut in_quote = false;
    let mut quote_at = 0;
    let mut end = t.len();
    while let Some(&c) = t.get(*i) {
        // An escape is read inside quotes and outside them.
        if c == '\\' {
            *i += 1;
            if !in_quote {
                // A bare key is cut at the next `,` or blank first; its escapes read inside
                // that run, and a backslash that ends the run stays as it is.
                end = (*i..t.len())
                    .find(|&k| t[k] == ',' || is_ws(t[k]))
                    .unwrap_or(t.len());
                if *i >= end {
                    out.push('\\');
                    continue;
                }
            }
            push_escape(t, i, &mut out, end)?;
            continue;
        }
        if in_quote {
            if c == '"' {
                in_quote = false;
                end = t.len();
            } else {
                out.push(c);
            }
        } else if c == '"' {
            in_quote = true;
            quote_at = out.0.len();
            end = span_end(t, *i + 1);
        } else if c == ',' || is_ws(c) {
            break;
        } else {
            out.push(c);
        }
        *i += 1;
    }
    // A quote opened within the first two characters of a bare key and never closed reads past
    // the end (measured: `{a"b`, `{{"S`; a quote further in, as in `{{a"b`, does not throw).
    if in_quote && quote_at <= 1 {
        return Err(Thrown::index());
    }
    Ok(out.finish())
}

/// One value token. `None` is the literal `null` or nothing at all.
fn eat_value(t: &[char], i: &mut usize, tolerant: bool) -> Res<Option<String>> {
    *i = skip_ws(t, *i);
    let Some(&c) = t.get(*i) else {
        return Ok(None);
    };
    match c {
        '"' => {
            let at = *i;
            match read_quoted(t, i, false) {
                Err(Thrown(Exc::Index)) if tolerant => {
                    *i = t.len();
                    Ok(Some(t[at + 1..].iter().collect()))
                }
                r => r.map(Some),
            }
        }
        '[' | '{' => {
            // Depth counts only the opening bracket's own kind.
            let (open, close) = if c == '[' { ('[', ']') } else { ('{', '}') };
            let start = *i;
            let mut depth = 0i32;
            let mut in_quote = false;
            while let Some(&c) = t.get(*i) {
                *i += 1;
                if in_quote {
                    if c == '\\' {
                        *i += 1;
                    } else if c == '"' {
                        in_quote = false;
                    }
                } else if c == '"' {
                    in_quote = true;
                } else if c == open {
                    depth += 1;
                } else if c == close {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            let end = (*i).min(t.len());
            Ok(Some(t[start..end].iter().collect()))
        }
        _ => {
            let start = *i;
            while let Some(&c) = t.get(*i) {
                if c == ',' || c == '}' {
                    break;
                }
                *i += 1;
            }
            let s: String = t[start..*i].iter().collect();
            let s = s.trim_end_matches(is_ws).to_string();
            Ok((!s.is_empty() && s != "null").then_some(s))
        }
    }
}

/// One list element. Three shapes, by its first character:
///
/// - `"`: a quoted string, which ends at its closing quote. A `List<int>` keeps the text as
///   written (escapes included, so it fails to convert); a `List<string>` unescapes it.
/// - `[` or `{`: a bracketed run to its match, quotes protecting what they hold and dropped.
/// - anything else: a run to a blank or `,`, quote marks dropped and escapes read. A stray `}`
///   ends it unread.
///
/// A bare `null` is a null element.
fn read_element(t: &[char], i: &mut usize, unescape: bool) -> Res<Option<(String, bool)>> {
    let mut out = Units::default();
    let mut quoted = false;
    match t.get(*i) {
        Some('"') => {
            quoted = true;
            *i += 1;
            let end = span_end(t, *i);
            loop {
                let Some(&c) = t.get(*i) else {
                    return Err(Thrown::index());
                };
                *i += 1;
                if c == '"' {
                    break;
                }
                if c != '\\' {
                    out.push(c);
                } else if unescape {
                    push_escape(t, i, &mut out, end)?;
                } else {
                    // The `int` list reads quoted text as written: the backslash stays, so
                    // the element fails to convert (and an escaped quote does not end it).
                    out.push(c);
                    if let Some(&next) = t.get(*i) {
                        out.push(next);
                        *i += 1;
                    }
                }
            }
        }
        Some(&open @ ('[' | '{')) => {
            let close = if open == '[' { ']' } else { '}' };
            let mut depth = 0i32;
            let mut in_quote = false;
            let mut end = t.len();
            while let Some(&c) = t.get(*i) {
                if c == '\\' && unescape {
                    *i += 1;
                    push_escape(t, i, &mut out, end)?;
                    continue;
                }
                *i += 1;
                if in_quote {
                    if c == '"' {
                        in_quote = false;
                        end = t.len();
                    } else {
                        out.push(c);
                    }
                } else if c == '"' {
                    in_quote = true;
                    end = span_end(t, *i);
                } else {
                    out.push(c);
                    if c == open {
                        depth += 1;
                    } else if c == close {
                        depth -= 1;
                        if depth <= 0 {
                            break;
                        }
                    }
                }
            }
            if in_quote {
                return Err(Thrown::index());
            }
        }
        _ => {
            while let Some(&c) = t.get(*i) {
                if is_ws(c) || c == ',' || c == '}' {
                    break;
                }
                *i += 1;
                if c == '"' {
                    continue;
                }
                // A backslash that ends the text, or sits before a `,`, stays as it is.
                if c == '\\' && unescape && t.get(*i).is_some_and(|&n| n != ',') {
                    push_escape(t, i, &mut out, t.len())?;
                } else {
                    out.push(c);
                }
            }
        }
    }
    let out = out.finish();
    Ok((quoted || out != "null").then_some((out, quoted)))
}

/// One element of a list: text, the literal `null`, or nothing between two commas.
#[derive(Debug, PartialEq)]
enum Elem {
    /// The text, and whether it was quoted.
    Text(String, bool),
    Null,
    Empty,
}

/// List reader. A leading `[` drops itself and the last character (assumed `]`). `unescape` is
/// true for a `List<string>` and false for a `List<int>`, whose quoted text keeps its escapes.
fn list_elements(s: &str, unescape: bool) -> Res<Vec<Elem>> {
    let mut t: Vec<char> = s.chars().collect();
    // The legacy text arrives trimmed already, and its first character is read as it stands.
    let start = if unescape { 0 } else { skip_ws(&t, 0) };
    let inner: &[char] = if t.get(start) == Some(&'[') {
        if t.len() - start < 2 {
            return Err(Thrown::out_of_range());
        }
        // The last unit goes, blind: an astral last character leaves its other half.
        let last = t.len() - 1;
        let end = if u32::from(t[last]) > 0xffff {
            t[last] = '\u{fffd}';
            last + 1
        } else {
            last
        };
        &t[start + 1..end]
    } else {
        &t[start..]
    };
    let mut out = Vec::new();
    let mut j = 0;
    loop {
        j = skip_ws(inner, j);
        if j >= inner.len() {
            break;
        }
        if inner[j] == ',' {
            out.push(Elem::Empty);
            j += 1;
            if skip_ws(inner, j) >= inner.len() {
                out.push(Elem::Empty);
            }
            continue;
        }
        let before = j;
        let elem = read_element(inner, &mut j, unescape)?;
        if j == before {
            // Nothing was read (a stray `}`): a null element, and no way past it.
            out.push(Elem::Null);
            break;
        }
        out.push(match elem {
            Some((e, quoted)) => Elem::Text(e, quoted),
            None => Elem::Null,
        });
        j = skip_ws(inner, j);
        if inner.get(j) == Some(&',') {
            j += 1;
            if skip_ws(inner, j) >= inner.len() {
                out.push(Elem::Empty);
            }
        }
    }
    Ok(out)
}

/// `int` as the library reads it: blanks trimmed, optional sign, ASCII digits, `i32` range.
fn parse_int(e: &str) -> Res<i32> {
    // Trailing blanks may include NUL, as .NET number parsing allows.
    let e = e
        .trim_start_matches(is_int_ws)
        .trim_end_matches(|c| is_int_ws(c) || c == '\0');
    let (neg, digits) = match e.as_bytes().first() {
        Some(b'-') => (true, &e[1..]),
        Some(b'+') => (false, &e[1..]),
        _ => (false, e),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Thrown::index());
    }
    let mut v: i64 = 0;
    for b in digits.bytes() {
        v = v * 10 + i64::from(b - b'0');
        if v > 1 << 32 {
            return Err(Thrown::index());
        }
    }
    i32::try_from(if neg { -v } else { v }).map_err(|_| Thrown::index())
}

fn convert_list(tok: Option<String>) -> Res<Option<Vec<i32>>> {
    let Some(s) = tok else {
        return Ok(None);
    };
    // The token is trimmed with Unicode white space, which is wider than `is_ws`.
    let s = s.trim_matches(char::is_whitespace);
    let mut out = Vec::new();
    let elems = list_elements(s, false)?;
    let n = elems.len();
    for (k, e) in elems.into_iter().enumerate() {
        match e {
            // A bare element of nothing but Unicode white space is dropped; otherwise the text
            // goes to the int reader as it stands.
            Elem::Text(e, quoted) => {
                if !quoted && e.chars().all(char::is_whitespace) {
                    continue;
                }
                let e = e.as_str();
                out.push(parse_int(e)?);
            }
            // A trailing comma leaves an empty last element, which an int list drops.
            Elem::Empty if k + 1 == n && n > 1 => {}
            Elem::Null | Elem::Empty => return Err(Thrown::index()),
        }
    }
    Ok(Some(out))
}

/// `Dictionary<string, List<int>>` from a property token's text.
fn parse_dictionary(s: &str) -> Res<Vec<Entry>> {
    let mut t: Vec<char> = s.chars().collect();
    let mut i = skip_ws(&t, 0);
    let mut out: Vec<Entry> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    if i >= t.len() {
        return Ok(out);
    }
    blind_skip(&mut t, &mut i);
    loop {
        i = skip_ws(&t, i);
        if i >= t.len() || t[i] == '}' {
            break;
        }
        let key = eat_key(&t, &mut i, false)?;
        i = skip_ws(&t, i);
        blind_skip(&mut t, &mut i);
        let tok = eat_value(&t, &mut i, false)?;
        if key.is_empty() {
            i = skip_ws(&t, i);
            if t.get(i) == Some(&',') {
                i += 1;
            }
            eat_value(&t, &mut i, false)?;
            continue;
        }
        let tags = convert_list(tok)?;
        match index.get(&key) {
            Some(&at) => out[at].tags = tags,
            None => {
                index.insert(key.clone(), out.len());
                out.push(Entry { path: key, tags });
            }
        }
        i = skip_ws(&t, i);
        if matches!(t.get(i), Some(',' | '}')) {
            i += 1;
        }
    }
    Ok(out)
}

/// `FromJson<SessionInfo>`: `Err` is the exception TLE's `catch` sees.
fn session_info(text: &str) -> Res<Loaded> {
    let mut t: Vec<char> = text.chars().collect();
    if t.is_empty() {
        return Ok(Loaded::NullSession);
    }
    let mut i = skip_ws(&t, 0);
    match t.get(i) {
        Some('{') => {}
        // Only text with a first character that is not `{` is a SerializationException.
        Some(_) => return Err(Thrown::serialization()),
        // Blank-only text reads past the end: an index error, from the object read.
        None => return Err(Thrown::index()),
    }
    i += 1;
    let mut files: Option<Vec<Entry>> = Some(Vec::new());
    loop {
        i = skip_ws(&t, i);
        if i >= t.len() || t[i] == '}' {
            break;
        }
        let name = eat_key(&t, &mut i, true)?;
        i = skip_ws(&t, i);
        // The blind skip is meant for the `:`. When it lands elsewhere the reader is out of step
        // with the text, and an unterminated string value is read to the end instead of throwing.
        let misaligned = t.get(i) != Some(&':');
        blind_skip(&mut t, &mut i);
        let tok = eat_value(&t, &mut i, misaligned)?;
        if name.eq_ignore_ascii_case("SessionFiles") {
            match tok {
                None => files = None,
                Some(s) => {
                    if let Ok(parsed) = parse_dictionary(&s) {
                        files = Some(parsed);
                    }
                }
            }
        }
        i = skip_ws(&t, i);
        if t.get(i) == Some(&',') {
            i += 1;
        }
    }
    Ok(files.map_or(Loaded::NullFiles, Loaded::Files))
}

/// TLE's session open read. The object read runs first. Only its `SerializationException`
/// (the text does not start with `{`) falls back to the legacy
/// `List<string>` read; any other throw from the object read, and every throw from the legacy
/// read, is an `Err` TLE's outer `catch` takes: it logs "Could not open
/// session" and changes nothing.
pub(crate) fn load(text: &str) -> Res<Loaded> {
    match session_info(text) {
        Err(Thrown(Exc::Serialization)) => {}
        other => return other,
    }
    // The legacy read trims the text first (Unicode white space, which is wider than `is_ws`).
    let text = text.trim_matches(char::is_whitespace);
    if text.is_empty() {
        return Err(Thrown::index());
    }
    let mut out: Vec<Entry> = Vec::new();
    for key in list_elements(text, true)? {
        let Elem::Text(key, _) = key else {
            return Err(Thrown::null_key());
        };
        if !out.iter().any(|e| e.path == key) {
            out.push(Entry {
                path: key,
                tags: Some(Vec::new()),
            });
        }
    }
    Ok(Loaded::Files(out))
}
