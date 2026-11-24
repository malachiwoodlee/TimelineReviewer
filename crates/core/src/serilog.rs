// Derived from Serilog v4.2.0 (https://github.com/serilog/serilog), Copyright Serilog Contributors,
// licensed under the Apache License, Version 2.0 (licenses/LICENSE-Serilog.txt). This file is a Rust
// reimplementation of Serilog's message-template parsing, argument binding and rendering, written
// after reading that source, and it is MODIFIED from the original: it is not Serilog code, it covers
// only what TLE's Messages window uses, and it models .NET number and date formatting that Serilog
// delegates to the runtime. Serilog v4.2.0 ships no NOTICE file. Formatting rules also follow
// dotnet/runtime v10.0.0 (MIT, Copyright (c) .NET Foundation and Contributors; licenses/LICENSE-dotnet-runtime.txt).
//! Serilog message-template rendering, as TLE's Messages window gets it.
//!
//! TLE logs through Serilog, and its message sink writes `arg1.RenderMessage(null)
//! .Replace("\r\n", "")`.
//! [`render`] is `LogEvent.RenderMessage(null)` for a template and its arguments, and
//! [`render_for_sink`] adds the sink's `Replace`.
//!
//! Serilog 4.4.0 (bundled in TLE, net10.0; verified identical to 4.2.0 on the tested cases).
//!
//! Source (Apache-2.0, <https://github.com/serilog/serilog>), read at tag v4.2.0: `Parsing/
//! MessageTemplateParser.cs` (tokenizer), `Events/MessageTemplate.cs` (named vs positional),
//! `Capturing/PropertyBinder.cs` (argument binding), `Rendering/MessageTemplateRenderer.cs` and
//! `Rendering/Padding.cs` (token rendering), `Events/ScalarValue.cs` (value rendering). TLE
//! ships Serilog inside `TimelineExplorer.exe`; the exe carries `ISetLoggingFailureListener`
//! and `Capturing.TrimConfiguration`, which first appear in 4.1.0, so it is a 4.x build at or
//! after 4.1.0. The exact patch is not recorded in the exe's strings (UNVERIFIED).
//!
//! Rules implemented:
//! - `{{` and `}}` are literal braces. An unterminated `{`, an empty `{}`, or a tag whose name,
//!   format, or alignment is invalid stays in the output as literal text.
//! - A tag is `{[@|$]Name[,alignment][:format]}`. A name is `Letter|_` then letters, digits,
//!   `_`, and `.` between identifier parts; all-digit names that fit `int` are positional.
//! - Binding: a template with only positional tags binds `{N}` to argument N. A name is
//!   positional only when `int.TryParse(name, NumberStyles.None)` succeeds (`PropertyToken`
//!   ctor), so `{2147483648}` is a named tag. Any other template binds named tags to the
//!   arguments in order. Extra arguments are kept under `__<index>` (`PropertyBinder`), tags
//!   with no argument print their raw text (`{Name:N0}`), and with no arguments at all every
//!   tag prints raw. A name used twice keeps its **last** value: `Logger.Write` builds
//!   `new LogEvent(..)` from the bound properties, and `LogEvent.cs` sets
//!   `_properties[name] = value` for each in order. Positional tags assign by index the same
//!   way, so `{0} {$0}` renders both with the `$0` value.
//! - A number format that .NET rejects throws `FormatException` from `IFormattable.ToString`
//!   (`ScalarValue.Render` has no catch). TLE's message sink calls `RenderMessage`, and Serilog's
//!   `SafeAggregateSink` (`LoggerConfiguration.CreateLogger` wraps every sink in it) catches the
//!   exception and writes to SelfLog, so the event never reaches the Messages list. [`try_render`]
//!   returns `Err` for that case; [`render`] returns an empty string. (`Emit` has already
//!   incremented its its pending counter counter by then; the counter is not modeled.) The
//!   rejected shapes follow `Number.ParseFormatSpecifier` and `NumberToString` (dotnet/runtime
//!   v10.0.0): a standard letter that the type does not support (`l`, `Z9`, `D2` on a double)
//!   or more than 9 precision digits. A letter followed by a non-digit is a custom format.
//!   Date formats are not checked.
//! - Strings render as `"..."` with `"` escaped as `\"`, unless the tag's format is `l`
//!   (then raw). Null is `null`. Booleans are `True` and `False`.
//! - Numbers and dates go through the .NET format with a null provider, which Serilog turns
//!   into `CultureInfo.InvariantCulture` (`ScalarValue.Render`: `formatProvider ??
//!   CultureInfo.InvariantCulture`), not the current culture. For `N0` the result is the same
//!   as en-US.
//! - `{@Name}` on a scalar renders as the scalar. `{$Name}` renders `value.ToString` as a
//!   quoted string. Alignment pads with spaces (`,10` right-aligns, `,-10` left-aligns).
//! - Number formats: `G`/none, `N<n>`, `F<n>`, `D<n>`, `X<n>`/`x<n>`, `B<n>` for integers;
//!   `G`/none, `N<n>`, `F<n>` for doubles. `X` and `B` use the argument's declared width
//!   (`Int32` -1 gives `FFFFFFFF`, `Int64` -1 gives 16 `F`s). Other valid standard letters
//!   (`C`, `E`, `P`, `R`, and `G<n>`) and custom shapes this module does not model fall back to
//!   the plain number. Date formats: `G` (default), `g`, `d`, `D`, `s`, `o`, `u`, `t`,
//!   `T`, and custom patterns (`yyyy`, `MM`, `dd`, `HH`, `mm`, `ss`, `f`/`F`, `tt`, quoted
//!   literals). A date format outside those falls back to the default rendering.
//! - Double rounding for `N`/`F` is half to even on the exact binary value. `Dragon4`
//!   (`Number.Dragon4.cs`, v10.0.0, "if we are directly in the middle, round towards the even
//!   digit") produces the digits, and `RoundNumber` does not round a correctly rounded
//!   floating-point buffer again (`ShouldRoundUp`). So `2.5:N0` is `2`, `0.125:F2` is `0.12`,
//!   `1234.5:N0` is `1,234`, and `0.5:F0` is `0`. A negative that rounds to zero keeps its
//!   sign (`RoundNumber` clears `IsNegative` only for non-floating kinds): `-0.001:F2` is
//!   `-0.00`.
//! - The default double rendering is `core::numfmt::format_double` (invariant), the one
//!   verified formatter that export also calls: scientific only when the scale is above
//!   `max(digits, 17)` or below -3, so `1e15` is `1000000000000000` and `1e17` is `1E+17`.
//! - M16 note: TLE's message sink increments its pending counter before `RenderMessage`, so
//!   an event whose rendering throws is dropped but still counts. See
//!   [`EMIT_COUNTS_BEFORE_RENDER`].
//!
//! Not modeled: structures, sequences, dictionaries, custom `IFormatProvider`s, `:j`, and the
//! `l`/`j` message-level format.

use std::collections::HashMap;

/// TLE's plugin-failure handling: `Log.Information` with the matched plugin's `FileDescription`
/// (a string, so it renders quoted). Logged after a partial failure too, once the plugin matched.
/// Plugin matching belongs to the file-type layer (M9), not ingest, so the template lives here
/// for that layer to emit through [`render_for_sink`].
pub const FOUND_PLUGIN_TEMPLATE: &str = "Found plugin with description {FileDescription}";

/// One typed log argument.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Null,
    Str(String),
    Bool(bool),
    /// A .NET `long`. `:X` and `:B` print 64 bits for a negative value.
    Int(i64),
    /// A .NET `int`. `:X` and `:B` print 32 bits for a negative value.
    Int32(i32),
    /// Any unsigned .NET integer type.
    UInt(u64),
    Double(f64),
    /// A `DateTime` as .NET ticks (100 ns since 0001-01-01), Kind unspecified.
    DateTime(i64),
}

impl From<&str> for Arg {
    fn from(s: &str) -> Self {
        Arg::Str(s.to_string())
    }
}
impl From<String> for Arg {
    fn from(s: String) -> Self {
        Arg::Str(s)
    }
}
impl From<&String> for Arg {
    fn from(s: &String) -> Self {
        Arg::Str(s.clone())
    }
}
impl From<bool> for Arg {
    fn from(v: bool) -> Self {
        Arg::Bool(v)
    }
}
impl From<i64> for Arg {
    fn from(v: i64) -> Self {
        Arg::Int(v)
    }
}
impl From<i32> for Arg {
    fn from(v: i32) -> Self {
        Arg::Int32(v)
    }
}
impl From<u64> for Arg {
    fn from(v: u64) -> Self {
        Arg::UInt(v)
    }
}
impl From<u32> for Arg {
    fn from(v: u32) -> Self {
        Arg::UInt(v.into())
    }
}
impl From<usize> for Arg {
    fn from(v: usize) -> Self {
        Arg::UInt(v as u64)
    }
}
impl From<f64> for Arg {
    fn from(v: f64) -> Self {
        Arg::Double(v)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Destructuring {
    Default,
    Destructure,
    Stringify,
}

#[derive(Clone, Debug)]
struct Property {
    name: String,
    raw: String,
    format: Option<String>,
    /// (left-aligned, width)
    alignment: Option<(bool, usize)>,
    destructuring: Destructuring,
}

#[derive(Clone, Debug)]
enum Token {
    Text(String),
    Prop(Property),
}

/// `PropertyToken` ctor: `int.TryParse(name, NumberStyles.None, Invariant)` succeeds (ASCII
/// digits only, value at most `i32::MAX`) and the position is not negative.
fn positional(name: &str) -> Option<usize> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    name.parse::<i32>().ok().map(|p| p as usize)
}

/// `MessageTemplateParser.ParseTextToken`: text up to the next property, with `{{` and `}}`
/// collapsed. Returns the text and the index where the next token starts.
fn parse_text(t: &[char], start: usize) -> (String, usize) {
    let Some(rel) = t[start..].iter().position(|&c| c == '{' || c == '}') else {
        return (t[start..].iter().collect(), t.len());
    };
    let mut i = start + rel;
    let ch = t[i];
    i += 1;
    let mut acc: String;
    if ch == '{' {
        if i < t.len() && t[i] == '{' {
            acc = t[start..i].iter().collect();
            i += 1;
        } else {
            return (t[start..i - 1].iter().collect(), i - 1);
        }
    } else {
        acc = t[start..i].iter().collect();
        if i < t.len() && t[i] == '}' {
            i += 1;
        }
    }
    while i < t.len() {
        let ch = t[i];
        i += 1;
        if ch == '{' {
            if i < t.len() && t[i] == '{' {
                acc.push(ch);
                i += 1;
            } else {
                return (acc, i - 1);
            }
        } else {
            acc.push(ch);
            if ch == '}' && i < t.len() && t[i] == '}' {
                i += 1;
            }
        }
    }
    (acc, i)
}

/// `TrySplitTagContent`: (name with hint, format, alignment), or `None` when malformed.
#[allow(clippy::type_complexity)]
fn split_tag(tag: &str) -> Option<(String, Option<String>, Option<String>)> {
    let fd = tag.find(':');
    let ad = tag.find(',');
    let sub = |from: usize| tag[from..].to_string();
    match (fd, ad) {
        (None, None) => Some((tag.to_string(), None, None)),
        (Some(f), None) => {
            let format = (f != tag.len() - 1).then(|| sub(f + 1));
            Some((tag[..f].to_string(), format, None))
        }
        (Some(f), Some(a)) if a > f => {
            let format = (f != tag.len() - 1).then(|| sub(f + 1));
            Some((tag[..f].to_string(), format, None))
        }
        (None, Some(a)) => {
            if a == tag.len() - 1 {
                return None;
            }
            Some((tag[..a].to_string(), None, Some(sub(a + 1))))
        }
        (Some(f), Some(a)) => {
            if a + 1 == f {
                return None;
            }
            let align = tag[a + 1..f].to_string();
            let format = (f != tag.len() - 1).then(|| sub(f + 1));
            Some((tag[..a].to_string(), format, Some(align)))
        }
    }
}

// Generated by tools/gen_net_chars.py (.NET `char.IsLetter` and `char.IsDigit` code units).
#[rustfmt::skip]
#[path = "net_chars.rs"]
mod net_chars;

fn in_ranges(table: &[(u16, u16)], u: u16) -> bool {
    table
        .binary_search_by(|&(lo, hi)| {
            if u < lo {
                std::cmp::Ordering::Greater
            } else if u > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// .NET `char.IsLetter` on one UTF-16 code unit: Lu, Ll, Lt, Lm, or Lo. A surrogate half is
/// never a letter, so a supplementary letter such as `U+1D400` is not one either.
fn is_net_letter(u: u16) -> bool {
    in_ranges(&net_chars::LETTERS, u)
}

/// .NET `char.IsDigit`: Nd only (not `²`, not `Ⅷ`).
fn is_net_digit(u: u16) -> bool {
    in_ranges(&net_chars::DIGITS, u)
}

/// `MessageTemplateParser.ParsePropertyToken`'s name check, in .NET terms: the tests run on
/// UTF-16 code units with `char.IsLetter` and `char.IsDigit` (Serilog 4.2.0), not Rust's
/// `is_alphabetic` and `is_numeric`. A name that starts with a digit must be all digits;
/// otherwise identifier parts of `Letter|_` then letters, digits, `_`, separated by `.`.
fn valid_name(name: &str) -> bool {
    let units: Vec<u16> = name.encode_utf16().collect();
    let Some(&first) = units.first() else {
        return false;
    };
    if is_net_digit(first) {
        return units.iter().all(|&u| is_net_digit(u));
    }
    let mut begin = true;
    for &u in &units {
        if begin {
            if is_net_letter(u) || u == u16::from(b'_') {
                begin = false;
            } else {
                return false;
            }
        } else if is_net_letter(u) || is_net_digit(u) || u == u16::from(b'_') {
        } else if u == u16::from(b'.') {
            begin = true;
        } else {
            return false;
        }
    }
    !begin
}

/// `ParsePropertyToken`: `start` is at the `{`. Returns the token and the next index.
fn parse_property(t: &[char], start: usize) -> (Token, usize) {
    let Some(rel) = t[start + 1..].iter().position(|&c| c == '}') else {
        return (Token::Text(t[start..].iter().collect()), t.len());
    };
    let end = start + 1 + rel;
    let next = end + 1;
    let raw: String = t[start..next].iter().collect();
    let text = || Token::Text(raw.clone());
    let tag: String = t[start + 1..end].iter().collect();
    if tag.is_empty() {
        return (text(), next);
    }
    let Some((name_d, format, alignment)) = split_tag(&tag) else {
        return (text(), next);
    };
    let (mut name, mut destructuring) = (name_d.as_str(), Destructuring::Default);
    if let Some(c) = name.chars().next() {
        let hint = match c {
            '@' => Some(Destructuring::Destructure),
            '$' => Some(Destructuring::Stringify),
            _ => None,
        };
        if let Some(h) = hint {
            destructuring = h;
            name = &name[1..];
        }
    }
    if name.is_empty() || !valid_name(name) {
        return (text(), next);
    }
    let alignment = match alignment {
        None => None,
        Some(a) => {
            if a.starts_with('+') {
                return (text(), next);
            }
            // int.TryParse(AllowLeadingSign, Invariant): optional '-', then ASCII digits.
            let digits = a.strip_prefix('-').unwrap_or(&a);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return (text(), next);
            }
            let Ok(w) = a.parse::<i64>() else {
                return (text(), next);
            };
            if w.unsigned_abs() > i32::MAX as u64 {
                return (text(), next);
            }
            Some((a.starts_with('-'), w.unsigned_abs() as usize))
        }
    };
    (
        Token::Prop(Property {
            name: name.to_string(),
            raw,
            format,
            alignment,
            destructuring,
        }),
        next,
    )
}

fn tokenize(template: &str) -> Vec<Token> {
    if template.is_empty() {
        return vec![Token::Text(String::new())];
    }
    let t: Vec<char> = template.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    loop {
        let (text, next) = parse_text(&t, i);
        if next > i {
            out.push(Token::Text(text));
        }
        i = next;
        if i == t.len() {
            break;
        }
        let (tok, next) = parse_property(&t, i);
        if next > i {
            out.push(tok);
        }
        i = next;
        if i == t.len() {
            break;
        }
    }
    out
}

/// `PropertyValueConverter.CreatePropertyValue` for the scalar types: what the arg becomes
/// under the tag's destructuring hint.
fn bind(arg: &Arg, d: Destructuring) -> Arg {
    match (d, arg) {
        (_, Arg::Null) => Arg::Null,
        (Destructuring::Stringify, a) => Arg::Str(to_string_default(a)),
        (_, a) => a.clone(),
    }
}

/// TLE's message sink runs an atomic increment of its pending counter and the 20,000 cap check before
/// `RenderMessage`. A dropped event (see [`try_render`]) therefore
/// still counts toward the cap and is never enqueued or decremented. M16's Messages window
/// models the counter; this crate only renders.
pub const EMIT_COUNTS_BEFORE_RENDER: bool = true;

/// A number format .NET rejects with `FormatException` (see the module notes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatError;

/// `LogEvent.RenderMessage(null)` for `template` and `args`, or `Err` when a number format
/// throws, in which case Serilog drops the event.
pub fn try_render(template: &str, args: &[Arg]) -> Result<String, FormatError> {
    let tokens = tokenize(template);
    let props: Vec<&Property> = tokens
        .iter()
        .filter_map(|t| match t {
            Token::Prop(p) => Some(p),
            Token::Text(_) => None,
        })
        .collect();
    // MessageTemplate: all-positional (and at least one tag) binds by index; else by order.
    let all_positional = !props.is_empty() && props.iter().all(|p| positional(&p.name).is_some());
    // LogEvent: `_properties[name] = value` in order, so the last value for a name wins.
    let mut bound: HashMap<String, Arg> = HashMap::new();
    if !args.is_empty() {
        if all_positional {
            // `result[position] = ConstructProperty(token, args[position])`: the last token
            // for a position wins, and the property carries that token's name.
            let mut slots: HashMap<usize, (&str, Arg)> = HashMap::new();
            for p in &props {
                if let Some(pos) = positional(&p.name)
                    && let Some(a) = args.get(pos)
                {
                    slots.insert(pos, (p.name.as_str(), bind(a, p.destructuring)));
                }
            }
            for (name, a) in slots.into_values() {
                bound.insert(name.to_string(), a);
            }
        } else {
            for (i, a) in args.iter().enumerate() {
                match props.get(i) {
                    Some(p) => bound.insert(p.name.clone(), bind(a, p.destructuring)),
                    // Arguments past the last tag: `new("__" + i, CreatePropertyValue(value))`.
                    None => bound.insert(format!("__{i}"), bind(a, Destructuring::Default)),
                };
            }
        }
    }
    let mut out = String::new();
    for t in &tokens {
        match t {
            Token::Text(s) => out.push_str(s),
            Token::Prop(p) => {
                let Some(v) = bound.get(p.name.as_str()) else {
                    out.push_str(&p.raw);
                    continue;
                };
                let mut s = String::new();
                render_scalar(v, p.format.as_deref(), &mut s)?;
                match p.alignment {
                    Some((left, width)) if s.encode_utf16().count() < width => {
                        let pad = " ".repeat(width - s.encode_utf16().count());
                        if left {
                            out.push_str(&s);
                            out.push_str(&pad);
                        } else {
                            out.push_str(&pad);
                            out.push_str(&s);
                        }
                    }
                    _ => out.push_str(&s),
                }
            }
        }
    }
    Ok(out)
}

/// [`try_render`] with a dropped event as an empty string. Every template this app logs uses
/// fixed, valid formats, so the `Err` case does not arise for them.
pub fn render(template: &str, args: &[Arg]) -> String {
    try_render(template, args).unwrap_or_default()
}

/// The `Message` text TLE's TLE's message sink stores: the rendered message with every CRLF
/// pair removed. A bare CR or LF stays. `Err` when Serilog would drop the event.
pub fn try_render_for_sink(template: &str, args: &[Arg]) -> Result<String, FormatError> {
    try_render(template, args).map(|s| strip_crlf(&s))
}

/// [`try_render_for_sink`] with a dropped event as an empty string.
pub fn render_for_sink(template: &str, args: &[Arg]) -> String {
    strip_crlf(&render(template, args))
}

/// `.Replace("\r\n", "")`.
pub fn strip_crlf(s: &str) -> String {
    s.replace("\r\n", "")
}

/// `ScalarValue.Render(value, output, format, null)`.
fn render_scalar(v: &Arg, format: Option<&str>, out: &mut String) -> Result<(), FormatError> {
    match v {
        Arg::Null => out.push_str("null"),
        Arg::Str(s) => {
            if format == Some("l") {
                out.push_str(s);
            } else {
                out.push('"');
                out.push_str(&s.replace('"', "\\\""));
                out.push('"');
            }
        }
        Arg::Bool(b) => out.push_str(if *b { "True" } else { "False" }),
        Arg::Int(i) => out.push_str(&fmt_int(i128::from(*i), 64, format)?),
        Arg::Int32(i) => out.push_str(&fmt_int(i128::from(*i), 32, format)?),
        Arg::UInt(u) => out.push_str(&fmt_int(i128::from(*u), 64, format)?),
        Arg::Double(d) => out.push_str(&fmt_double(*d, format)?),
        Arg::DateTime(t) => out.push_str(&fmt_datetime(*t, format)),
    }
    Ok(())
}

/// `value.ToString` as `{$Name}` calls it.
fn to_string_default(a: &Arg) -> String {
    let mut s = String::new();
    match a {
        Arg::Str(x) => s.push_str(x),
        // No format string, so no `FormatException` is possible.
        other => drop(render_scalar(other, None, &mut s)),
    }
    s
}

/// The most precision digits this module will expand. .NET accepts up to 999,999,999 and
/// would allocate gigabytes; past this bound the plain number is printed instead.
const MAX_PRECISION: usize = 100_000;

/// A parsed numeric format string.
enum Spec {
    /// A standard format: letter and optional precision.
    Std(char, Option<usize>),
    /// A custom format (anything that is not letter plus digits).
    Custom,
}

/// `Number.ParseFormatSpecifier` (dotnet/runtime v10.0.0, `Number.Formatting.Common.cs`):
/// a leading ASCII letter followed only by digits is a standard format, and a precision past
/// 999,999,999 throws. A letter followed by anything else, or any other first character, is a
/// custom format. A NUL ends the specifier.
fn parse_spec(format: Option<&str>) -> Result<Spec, FormatError> {
    let f: Vec<char> = format.unwrap_or("").chars().collect();
    let Some(&c) = f.first() else {
        return Ok(Spec::Std('G', None));
    };
    if c == '\0' {
        return Ok(Spec::Std('G', None));
    }
    if !c.is_ascii_alphabetic() {
        return Ok(Spec::Custom);
    }
    let mut n: usize = 0;
    let mut i = 1;
    while i < f.len() && f[i].is_ascii_digit() {
        if n >= 100_000_000 {
            return Err(FormatError);
        }
        n = n * 10 + f[i] as usize - '0' as usize;
        i += 1;
    }
    if i >= f.len() || f[i] == '\0' {
        return Ok(Spec::Std(c, (f.len() > 1).then_some(n)));
    }
    Ok(Spec::Custom)
}

fn group3(digits: &str) -> String {
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// An integer through `Int32/Int64/UInt64.ToString(format, Invariant)`. `width` is the
/// declared bit width, which `X` and `B` use for negative values (`hexMask` in
/// `Number.FormatInt32`). The standard letters .NET accepts for integers are C, D, E, F, G, N,
/// P, R, X, and B (either case); any other letter throws.
fn fmt_int(v: i128, width: u32, format: Option<&str>) -> Result<String, FormatError> {
    let neg = v < 0;
    let digits = v.unsigned_abs().to_string();
    let sign = if neg { "-" } else { "" };
    let (c, prec) = match parse_spec(format)? {
        Spec::Std(c, p) => (c, p),
        Spec::Custom => return Ok(custom_int(v, format.unwrap_or(""))),
    };
    if !matches!(
        c.to_ascii_uppercase(),
        'C' | 'D' | 'E' | 'F' | 'G' | 'N' | 'P' | 'R' | 'X' | 'B'
    ) {
        return Err(FormatError);
    }
    if prec.is_some_and(|p| p > MAX_PRECISION) {
        return Ok(v.to_string());
    }
    let frac = |p: usize| {
        if p > 0 {
            format!(".{}", "0".repeat(p))
        } else {
            String::new()
        }
    };
    Ok(match c {
        'N' | 'n' => format!("{sign}{}{}", group3(&digits), frac(prec.unwrap_or(2))),
        'F' | 'f' => format!("{sign}{digits}{}", frac(prec.unwrap_or(2))),
        'D' | 'd' => {
            let p = prec.unwrap_or(0);
            format!("{sign}{digits:0>p$}")
        }
        'X' | 'x' | 'B' | 'b' => {
            // A negative value prints its two's complement at the declared width.
            let bits = match (neg, width) {
                (false, _) => v as u64,
                (true, 32) => u64::from(v as i32 as u32),
                (true, _) => v as i64 as u64,
            };
            let p = prec.unwrap_or(0);
            match c {
                'X' => format!("{bits:0>p$X}"),
                'x' => format!("{bits:0>p$x}"),
                _ => format!("{bits:0>p$b}"),
            }
        }
        // G, C, E, P, R: not modeled beyond the plain number.
        _ => v.to_string(),
    })
}

/// A custom numeric format of `0`, `#`, `,` and `.` placeholders only (`000`, `#,##0`, `0.00`).
/// Anything else (literals, `%`, `;` sections, `E` exponents) falls back to the plain number.
fn custom_int(v: i128, f: &str) -> String {
    if f.is_empty() || !f.chars().all(|c| matches!(c, '0' | '#' | ',' | '.')) {
        return v.to_string();
    }
    let (ipart, fpart) = f.split_once('.').unwrap_or((f, ""));
    if fpart.contains(',') || ipart.is_empty() && fpart.is_empty() {
        return v.to_string();
    }
    let min_digits = ipart.chars().filter(|&c| c == '0').count();
    // A comma between two digit placeholders groups by thousands.
    let t = ipart.trim_end_matches(',');
    let grouped = t.trim_start_matches(',').contains(',');
    let mut digits = v.unsigned_abs().to_string();
    if digits == "0" && min_digits == 0 {
        digits.clear();
    }
    while digits.len() < min_digits {
        digits.insert(0, '0');
    }
    if grouped {
        digits = group3(&digits);
    }
    let mut out = String::new();
    if v < 0 {
        out.push('-');
    }
    out.push_str(&digits);
    let zeros = fpart.chars().filter(|&c| c == '0').count();
    if zeros > 0 {
        out.push('.');
        out.push_str(&"0".repeat(zeros));
    }
    out
}

/// Rounds the exact decimal expansion of `|d|` to `p` decimals, half to even on an exact tie
/// (`Dragon4`: "directly in the middle, round towards the even digit"). Returns (integer
/// digits, fraction digits).
fn exact_round(d: f64, p: usize) -> (String, String) {
    let exact = format!("{:.1100}", d.abs());
    let (int_part, frac_part) = exact.split_once('.').unwrap_or((&exact, ""));
    let mut digits: Vec<u8> = int_part.bytes().chain(frac_part.bytes().take(p)).collect();
    // Pad if the expansion is shorter than p (cannot happen at 1100 digits, kept for safety).
    while digits.len() < int_part.len() + p {
        digits.push(b'0');
    }
    // The digits after the cut: more than half when the first is above 5, or is 5 with any
    // nonzero digit after it; exactly half otherwise when it is 5.
    let rest = frac_part.as_bytes().get(p..).unwrap_or(&[]);
    let round_up = match rest.first() {
        Some(&b) if b > b'5' => true,
        Some(&b'5') => {
            let last_odd = digits.last().is_some_and(|&b| (b - b'0') % 2 == 1);
            rest[1..].iter().any(|&b| b != b'0') || last_odd
        }
        _ => false,
    };
    if round_up {
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.insert(0, b'1');
                break;
            }
            i -= 1;
            if digits[i] == b'9' {
                digits[i] = b'0';
            } else {
                digits[i] += 1;
                break;
            }
        }
    }
    let int_len = digits.len() - p;
    let s = String::from_utf8(digits).unwrap_or_default();
    (s[..int_len].to_string(), s[int_len..].to_string())
}

/// `double.ToString(format, Invariant)`. NaN and the infinities return before .NET parses the
/// format, so they never throw. The standard letters .NET accepts for doubles are C, E, F, G,
/// N, P, and R (either case); any other letter (`D`, `X`, `B`, `l`, `Z`) throws.
fn fmt_double(d: f64, format: Option<&str>) -> Result<String, FormatError> {
    if d.is_nan() {
        return Ok("NaN".to_string());
    }
    if d.is_infinite() {
        return Ok(if d < 0.0 { "-Infinity" } else { "Infinity" }.to_string());
    }
    // `number.IsNegative` follows the sign bit, and `RoundNumber` keeps it for floating-point
    // values, so a negative that rounds to zero prints `-0.00` (.NET Core 3.0 and later).
    let sign = if d.is_sign_negative() { "-" } else { "" };
    let spec = parse_spec(format)?;
    if let Spec::Std(c, prec) = spec {
        if !matches!(
            c.to_ascii_uppercase(),
            'C' | 'E' | 'F' | 'G' | 'N' | 'P' | 'R'
        ) {
            return Err(FormatError);
        }
        if matches!(c, 'N' | 'n' | 'F' | 'f') && prec.is_none_or(|p| p <= MAX_PRECISION) {
            let p = prec.unwrap_or(2);
            let (int, frac) = exact_round(d, p);
            let int = if matches!(c, 'N' | 'n') {
                group3(&int)
            } else {
                int
            };
            return Ok(if p > 0 {
                format!("{sign}{int}.{frac}")
            } else {
                format!("{sign}{int}")
            });
        }
    }
    // G (any precision), C, E, P, R, and custom formats: not modeled beyond the shortest form,
    // which is the shared invariant `double.ToString` (`numfmt`, also used by export).
    Ok(crate::numfmt::format_double(
        d,
        crate::numfmt::Culture::Invariant,
    ))
}

const TICKS_PER_SEC: i64 = 10_000_000;
const TICKS_PER_DAY: i64 = 86_400 * TICKS_PER_SEC;
/// Days from 0001-01-01 to 1970-01-01.
const UNIX_DAYS: i64 = 719_162;
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

struct Civil {
    y: i64,
    mo: usize,
    d: i64,
    h: i64,
    mi: i64,
    s: i64,
    frac: i64, // ticks within the second, 0..10_000_000
    dow: usize,
}

fn civil(ticks: i64) -> Civil {
    let days = ticks.div_euclid(TICKS_PER_DAY);
    let rem = ticks.rem_euclid(TICKS_PER_DAY);
    let z = days - UNIX_DAYS + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let secs = rem / TICKS_PER_SEC;
    Civil {
        y,
        mo: (m - 1) as usize,
        d,
        h: secs / 3600,
        mi: secs % 3600 / 60,
        s: secs % 60,
        frac: rem % TICKS_PER_SEC,
        // 0001-01-01 is a Monday.
        dow: ((days + 1).rem_euclid(7)) as usize,
    }
}

/// `DateTime.ToString(format, InvariantCulture)`.
fn fmt_datetime(ticks: i64, format: Option<&str>) -> String {
    let c = civil(ticks);
    let f = format.unwrap_or("");
    let pattern = match f {
        "" | "G" => "MM/dd/yyyy HH:mm:ss".to_string(),
        "g" => "MM/dd/yyyy HH:mm".to_string(),
        "d" => "MM/dd/yyyy".to_string(),
        "D" => "dddd, dd MMMM yyyy".to_string(),
        "s" => "yyyy'-'MM'-'dd'T'HH':'mm':'ss".to_string(),
        "o" | "O" => "yyyy'-'MM'-'dd'T'HH':'mm':'ss'.'fffffff".to_string(),
        "u" => "yyyy'-'MM'-'dd HH':'mm':'ss'Z'".to_string(),
        "t" => "HH:mm".to_string(),
        "T" => "HH:mm:ss".to_string(),
        other if other.chars().count() == 1 && other != "%" => "MM/dd/yyyy HH:mm:ss".to_string(),
        other => other.strip_prefix('%').unwrap_or(other).to_string(),
    };
    custom_datetime(&c, &pattern)
}

fn custom_datetime(c: &Civil, pattern: &str) -> String {
    let p: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < p.len() {
        let ch = p[i];
        let run = p[i..].iter().take_while(|&&x| x == ch).count();
        match ch {
            'y' => {
                let v = c.y;
                match run {
                    1 => out.push_str(&format!("{}", v % 100)),
                    2 => out.push_str(&format!("{:02}", v % 100)),
                    n => out.push_str(&format!("{v:0>n$}")),
                }
            }
            'M' => match run {
                1 => out.push_str(&(c.mo + 1).to_string()),
                2 => out.push_str(&format!("{:02}", c.mo + 1)),
                3 => out.push_str(&MONTHS[c.mo][..3]),
                _ => out.push_str(MONTHS[c.mo]),
            },
            'd' => match run {
                1 => out.push_str(&c.d.to_string()),
                2 => out.push_str(&format!("{:02}", c.d)),
                3 => out.push_str(&DAYS[c.dow][..3]),
                _ => out.push_str(DAYS[c.dow]),
            },
            'H' => out.push_str(&pad_num(c.h, run)),
            'h' => out.push_str(&pad_num(if c.h % 12 == 0 { 12 } else { c.h % 12 }, run)),
            'm' => out.push_str(&pad_num(c.mi, run)),
            's' => out.push_str(&pad_num(c.s, run)),
            'f' | 'F' => {
                let n = run.min(7);
                let digits = format!("{:07}", c.frac);
                let part = &digits[..n];
                if ch == 'f' {
                    out.push_str(part);
                } else {
                    out.push_str(part.trim_end_matches('0'));
                }
            }
            't' => {
                let am = c.h < 12;
                let s = if am { "AM" } else { "PM" };
                out.push_str(if run == 1 { &s[..1] } else { s });
            }
            ':' | '/' => out.push(ch),
            '\'' | '"' => {
                let mut j = i + 1;
                while j < p.len() && p[j] != ch {
                    out.push(p[j]);
                    j += 1;
                }
                i = j + 1;
                continue;
            }
            '\\' => {
                if let Some(&n) = p.get(i + 1) {
                    out.push(n);
                }
                i += 2;
                continue;
            }
            other => {
                for _ in 0..run {
                    out.push(other);
                }
            }
        }
        i += run;
    }
    out
}

fn pad_num(v: i64, run: usize) -> String {
    if run == 1 {
        v.to_string()
    } else {
        format!("{v:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(t: &str, a: &[Arg]) -> String {
        render(t, a)
    }

    #[test]
    fn strings_are_quoted_and_escaped() {
        // Serilog README: Log.Information("Hello, {Name}!", "world")
        assert_eq!(r("Hello, {Name}!", &["world".into()]), "Hello, \"world\"!");
        assert_eq!(
            r("Got {Msg}", &["He said \"hi\"".into()]),
            "Got \"He said \\\"hi\\\"\""
        );
        // A backslash is not escaped.
        assert_eq!(r("{P}", &["C:\\x".into()]), "\"C:\\x\"");
        assert_eq!(r("{P:l}", &["a\"b".into()]), "a\"b");
        assert_eq!(r("{P}", &["".into()]), "\"\"");
    }

    #[test]
    fn null_and_bool() {
        assert_eq!(
            r("{A} {B} {C}", &[Arg::Null, true.into(), false.into()]),
            "null True False"
        );
    }

    #[test]
    fn escapes_and_malformed_tags() {
        assert_eq!(r("{{x}} {A}", &[1.into()]), "{x} 1");
        assert_eq!(r("a}}b", &[]), "a}b");
        assert_eq!(r("a}b", &[]), "a}b");
        assert_eq!(r("{", &[]), "{");
        assert_eq!(r("x {", &[]), "x {");
        assert_eq!(r("{}", &[1.into()]), "{}");
        assert_eq!(r("{ A}", &[1.into()]), "{ A}");
        assert_eq!(r("{A B}", &[1.into()]), "{A B}");
        assert_eq!(r("{A,}", &[1.into()]), "{A,}");
        assert_eq!(r("{A,+3}", &[1.into()]), "{A,+3}");
        assert_eq!(r("{{{A}}}", &[1.into()]), "{1}");
        assert_eq!(r("{@}", &[1.into()]), "{@}");
        assert_eq!(r("{A.}", &[1.into()]), "{A.}");
        assert_eq!(r("{A.B}", &[1.into()]), "1");
    }

    #[test]
    fn unbound_and_extra_arguments() {
        assert_eq!(r("{A} {B:N0}", &[1.into()]), "1 {B:N0}");
        assert_eq!(r("{A}", &[1.into(), 2.into()]), "1");
        assert_eq!(r("{A} {B,5}", &[]), "{A} {B,5}");
        // A repeated name keeps the last value (LogEvent.cs `_properties[name] = value`).
        assert_eq!(r("{A} {A}", &[1.into(), 2.into()]), "2 2");
        assert_eq!(
            r("{A} {B} {A}", &["x".into(), "y".into(), "z".into()]),
            "\"z\" \"y\" \"z\""
        );
        // Extra arguments are kept as `__<index>`, which a tag of that name then reads.
        assert_eq!(r("{__1}", &[1.into(), 2.into()]), "2");
    }

    #[test]
    fn repeated_positional_last_wins() {
        // Same position twice: the last token's destructuring applies to both.
        assert_eq!(r("{0} {$0}", &[5.into()]), "\"5\" \"5\"");
        assert_eq!(r("{$0} {0}", &[5.into()]), "5 5");
        // `{00}` and `{0}` both assign position 0; the last name owns the property.
        assert_eq!(r("{00} {0}", &[5.into()]), "{00} 5");
    }

    #[test]
    fn positional_name_must_fit_int32() {
        // int.TryParse fails for 2147483648, so the tag is named and binds by order.
        assert_eq!(r("{2147483648}", &[7.into()]), "7");
        assert_eq!(r("{2147483647}", &[7.into()]), "{2147483647}");
        // All tags positional-looking but one is named: bound by order, by name.
        assert_eq!(r("{0} {2147483648}", &[1.into(), 2.into()]), "1 2");
    }

    #[test]
    fn bad_number_formats_drop_the_event() {
        // FormatException from ToString(format) escapes ScalarValue.Render; SafeAggregateSink
        // catches it, so there is no message.
        for f in ["l", "Z9", "j", "Q"] {
            assert_eq!(
                try_render(&format!("{{N:{f}}}"), &[5.into()]),
                Err(FormatError),
                "{f}"
            );
            assert_eq!(
                try_render(&format!("{{N:{f}}}"), &[5.5f64.into()]),
                Err(FormatError),
                "{f}"
            );
        }
        assert_eq!(render("{N:Z9}", &[5.into()]), "");
        assert_eq!(
            try_render_for_sink("x {N:Z9}", &[5.into()]),
            Err(FormatError)
        );
        // D, X, and B are integer-only; a double throws.
        assert_eq!(try_render("{N:D2}", &[1.5f64.into()]), Err(FormatError));
        assert_eq!(try_render("{N:X}", &[1.5f64.into()]), Err(FormatError));
        // More than 9 precision digits throws; leading zeros do not count.
        assert_eq!(try_render("{N:F1234567890}", &[5.into()]), Err(FormatError));
        assert_eq!(
            try_render("{N:F000000000002}", &[5.into()]),
            Ok("5.00".to_string())
        );
        // NaN returns before the format is parsed.
        assert_eq!(
            try_render("{N:l}", &[f64::NAN.into()]),
            Ok("NaN".to_string())
        );
        // Strings, bools, and null ignore the format.
        assert_eq!(try_render("{N:Z9}", &["s".into()]), Ok("\"s\"".to_string()));
        assert_eq!(try_render("{N:Z9}", &[true.into()]), Ok("True".to_string()));
        // A letter followed by a non-digit is a custom format, which never throws.
        assert!(try_render("{N:Zx}", &[5.into()]).is_ok());
        // Valid standard letters not modeled here still render.
        assert!(try_render("{N:C2}", &[5.into()]).is_ok());
        assert!(try_render("{N:e3}", &[5.5f64.into()]).is_ok());
    }

    #[test]
    fn hex_and_binary_use_the_declared_width() {
        assert_eq!(r("{S:X}", &[Arg::Int32(-1)]), "FFFFFFFF");
        assert_eq!(r("{S:x8}", &[(-2i32).into()]), "fffffffe");
        assert_eq!(r("{S:X}", &[Arg::Int(-1)]), "FFFFFFFFFFFFFFFF");
        assert_eq!(r("{S:X2}", &[Arg::Int32(255)]), "FF");
        assert_eq!(r("{S:B8}", &[5i32.into()]), "00000101");
        assert_eq!(r("{S:B}", &[Arg::Int32(-1)]), "1".repeat(32));
    }

    #[test]
    fn positional_and_mixed() {
        assert_eq!(r("{1} {0}", &["a".into(), "b".into()]), "\"b\" \"a\"");
        assert_eq!(r("{0} {0}", &["a".into()]), "\"a\" \"a\"");
        assert_eq!(r("{2}", &["a".into()]), "{2}");
        // Mixed positional and named is bound by order, by name.
        assert_eq!(r("{0} {N}", &[5.into(), 6.into()]), "5 6");
    }

    #[test]
    fn alignment() {
        // Serilog's own tests: {Name,10} right-aligns, {Name,-10} left-aligns.
        assert_eq!(r("[{N,6}]", &[42.into()]), "[    42]");
        assert_eq!(r("[{N,-6}]", &[42.into()]), "[42    ]");
        assert_eq!(r("[{N,2}]", &[12345.into()]), "[12345]");
        assert_eq!(r("[{N,8:N0}]", &[1234567.into()]), "[1,234,567]");
        assert_eq!(r("[{S,-7}]", &["ab".into()]), "[\"ab\"   ]");
    }

    #[test]
    fn destructuring_hints() {
        assert_eq!(r("{@A}", &["x".into()]), "\"x\"");
        assert_eq!(r("{@A}", &[3.into()]), "3");
        assert_eq!(r("{$A}", &[3.into()]), "\"3\"");
        assert_eq!(r("{$A}", &[true.into()]), "\"True\"");
        assert_eq!(r("{$A}", &[Arg::Null]), "null");
    }

    #[test]
    fn integer_formats() {
        // TLE's {Size:N0}.
        assert_eq!(r("{S:N0}", &[12_345_678u64.into()]), "12,345,678");
        assert_eq!(r("{S:N0}", &[0u64.into()]), "0");
        assert_eq!(r("{S:N0}", &[999u64.into()]), "999");
        assert_eq!(r("{S:N0}", &[1000u64.into()]), "1,000");
        assert_eq!(r("{S:N0}", &[(-1234567i64).into()]), "-1,234,567");
        assert_eq!(r("{S:N}", &[1234i64.into()]), "1,234.00");
        assert_eq!(r("{S:N3}", &[1234i64.into()]), "1,234.000");
        assert_eq!(r("{S:F1}", &[7i64.into()]), "7.0");
        assert_eq!(r("{S:D5}", &[42i64.into()]), "00042");
        assert_eq!(r("{S:D5}", &[(-42i64).into()]), "-00042");
        assert_eq!(r("{S:000}", &[5i64.into()]), "005");
        assert_eq!(r("{S:#,##0}", &[1234567i64.into()]), "1,234,567");
        assert_eq!(r("{S:0.00}", &[7i64.into()]), "7.00");
        assert_eq!(r("{S:X}", &[255i64.into()]), "FF");
        assert_eq!(r("{S:x4}", &[255i64.into()]), "00ff");
        assert_eq!(r("{S}", &[u64::MAX.into()]), "18446744073709551615");
        assert_eq!(
            r("{S:N0}", &[u64::MAX.into()]),
            "18,446,744,073,709,551,615"
        );
    }

    #[test]
    fn double_rendering() {
        assert_eq!(r("{D}", &[1.5f64.into()]), "1.5");
        assert_eq!(r("{D}", &[100.0f64.into()]), "100");
        assert_eq!(r("{D}", &[0.1f64.into()]), "0.1");
        assert_eq!(r("{D}", &[(-2.25f64).into()]), "-2.25");
        assert_eq!(r("{D}", &[1e15f64.into()]), "1000000000000000");
        assert_eq!(r("{D}", &[1e16f64.into()]), "10000000000000000");
        assert_eq!(r("{D}", &[1e17f64.into()]), "1E+17");
        assert_eq!(r("{D}", &[123456789012345.0f64.into()]), "123456789012345");
        assert_eq!(
            r("{D}", &[1.2345678901234568e17f64.into()]),
            "1.2345678901234568E+17"
        );
        assert_eq!(r("{D}", &[0.0001f64.into()]), "0.0001");
        assert_eq!(r("{D}", &[0.00001f64.into()]), "1E-05");
        assert_eq!(r("{D}", &[f64::NAN.into()]), "NaN");
        assert_eq!(r("{D}", &[f64::INFINITY.into()]), "Infinity");
        assert_eq!(r("{D}", &[f64::NEG_INFINITY.into()]), "-Infinity");
        // Exact ties round half to even (Dragon4); non-ties round to nearest.
        assert_eq!(r("{D:N0}", &[1234.5f64.into()]), "1,234");
        assert_eq!(r("{D:N0}", &[1235.5f64.into()]), "1,236");
        assert_eq!(r("{D:N0}", &[2.5f64.into()]), "2");
        assert_eq!(r("{D:N0}", &[3.5f64.into()]), "4");
        assert_eq!(r("{D:N0}", &[0.5f64.into()]), "0");
        assert_eq!(r("{D:N0}", &[1.5f64.into()]), "2");
        assert_eq!(r("{D:F2}", &[0.125f64.into()]), "0.12");
        assert_eq!(r("{D:F2}", &[0.375f64.into()]), "0.38");
        assert_eq!(r("{D:F1}", &[0.25f64.into()]), "0.2");
        assert_eq!(r("{D:F1}", &[0.35f64.into()]), "0.3"); // 0.35 is below the tie in binary
        assert_eq!(r("{D:F0}", &[(-2.5f64).into()]), "-2");
        assert_eq!(r("{D:F2}", &[1.005f64.into()]), "1.00");
        assert_eq!(r("{D:N2}", &[1234567.891f64.into()]), "1,234,567.89");
        assert_eq!(r("{D:F1}", &[0.05f64.into()]), "0.1");
        assert_eq!(r("{D:F2}", &[2.675f64.into()]), "2.67");
        assert_eq!(r("{D:F0}", &[999.5f64.into()]), "1000");
        // A negative that rounds to zero keeps its sign (.NET Core 3.0 and later).
        assert_eq!(r("{D:F2}", &[(-0.001f64).into()]), "-0.00");
        assert_eq!(r("{D:N0}", &[(-0.4f64).into()]), "-0");
        assert_eq!(r("{D:F2}", &[(-0.0f64).into()]), "-0.00");
    }

    #[test]
    fn datetime_rendering() {
        // 2024-03-05T14:07:09.1234567: 738_949 days from year 1 to 2024-03-05 (a Tuesday).
        let days = 738_949i64;
        let t = days * TICKS_PER_DAY + (14 * 3600 + 7 * 60 + 9) * TICKS_PER_SEC + 1_234_567;
        assert_eq!(r("{T}", &[Arg::DateTime(t)]), "03/05/2024 14:07:09");
        assert_eq!(
            r("{T:o}", &[Arg::DateTime(t)]),
            "2024-03-05T14:07:09.1234567"
        );
        assert_eq!(
            r("{T:yyyy-MM-dd HH:mm:ss}", &[Arg::DateTime(t)]),
            "2024-03-05 14:07:09"
        );
        assert_eq!(r("{T:s}", &[Arg::DateTime(t)]), "2024-03-05T14:07:09");
        assert_eq!(r("{T:D}", &[Arg::DateTime(t)]), "Tuesday, 05 March 2024");
        assert_eq!(r("{T:h:mm tt}", &[Arg::DateTime(t)]), "2:07 PM");
        assert_eq!(r("{T:fff}", &[Arg::DateTime(t)]), "123");
        assert_eq!(r("{T:FFF}", &[Arg::DateTime(0)]), "");
        assert_eq!(r("{T:d}", &[Arg::DateTime(0)]), "01/01/0001");
        // The DateTime inside a quoted default: a string arg that looks like a date stays quoted.
        assert_eq!(r("{T}", &["01/01/0001".into()]), "\"01/01/0001\"");
    }

    #[test]
    fn sink_strips_crlf_pairs_only() {
        assert_eq!(strip_crlf("a\r\nb"), "ab");
        assert_eq!(strip_crlf("a\rb"), "a\rb");
        assert_eq!(strip_crlf("a\nb"), "a\nb");
        assert_eq!(strip_crlf("a\n\rb"), "a\n\rb");
        assert_eq!(strip_crlf("a\r\r\nb"), "a\rb");
        assert_eq!(strip_crlf("\r\n\r\n"), "");
        // The strip runs after rendering, so a CRLF inside an argument goes too.
        assert_eq!(
            render_for_sink("Raw: {R}", &["x\r\ny".into()]),
            "Raw: \"xy\""
        );
        assert_eq!(
            render_for_sink("Raw: {R}", &["x\ny\rz".into()]),
            "Raw: \"x\ny\rz\""
        );
    }

    #[test]
    fn found_plugin_line() {
        assert_eq!(
            render_for_sink(FOUND_PLUGIN_TEMPLATE, &["Generic CSV".into()]),
            "Found plugin with description \"Generic CSV\""
        );
    }

    #[test]
    fn empty_template_and_unicode() {
        assert_eq!(r("", &[1.into()]), "");
        assert_eq!(r("é {Ünï}", &["ü".into()]), "é \"ü\"");
        assert_eq!(r("[{A,5}]", &["é".into()]), "[  \"é\"]");
    }

    // Serilog 4.2.0 tests each UTF-16 code unit with `char.IsLetter` (Lu/Ll/Lt/Lm/Lo) and
    // `char.IsDigit` (Nd). Rust's `is_alphabetic`/`is_numeric` would accept all of these.
    #[test]
    fn property_names_follow_dotnet_letter_and_digit() {
        let a: &[Arg] = &["x".into()];
        // Not a name: `²` is No, `Ⅷ` is Nl, `𝐀` is a surrogate pair, `ा` is Mc.
        for raw in ["{²}", "{A²}", "{Ⅷ}", "{𝐀}", "{_ा}", "{A𝐀}"] {
            assert_eq!(r(raw, a), raw, "{raw}");
        }
        // A name: Lu/Ll/Lo letters and Nd digits (`٣` is ARABIC-INDIC DIGIT THREE; it is not an
        // ASCII digit, so the all-digit name is a named tag, not positional).
        for tag in ["{Ünï}", "{名前}", "{٣}", "{a٣}", "{_٣}", "{ǅ}", "{ʰ}"] {
            assert_eq!(r(tag, a), "\"x\"", "{tag}");
        }
        assert_eq!(r("{1x}", a), "{1x}");
    }
}
