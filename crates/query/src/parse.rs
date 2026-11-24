//! Criteria-language lexer and parser (SPEC §3.6.1). Produces core's `FilterNode`.
//!
//! Grammar (loosest to tightest): `Or`/`||`, `And`/`&&`, `Not`/`!`, one comparison
//! (`= == != <> < <= > >=`, `[Not] In (...)`, `[Not] Between (a, b)`, `[Not] Like x`,
//! `Is [Not] Null`), `+ -`, `* / %`, unary `+ -`, primary. `Not [A] = 1` negates the whole
//! comparison. Chained `And`/`Or` flatten into one n-ary node; a parenthesized group stays a
//! nested node, so `a And (b And c)` prints and re-parses unchanged.
//!
//! Anything that looks like a call to a function outside the v1 set (aggregates such as
//! `[Products].Count`, custom functions, the Outlook-interval family) parses into an
//! `Unsupported` node holding the source text. Genuinely malformed input is a `ParseError`.
//!
//! Depth limit: the parser rejects a tree deeper than [`MAX_DEPTH`] levels (so a long
//! `1+1+1+...` chain counts), and recursion deeper than [`MAX_NEST`] (parentheses, `Not`, unary
//! minus, function arguments), with a `ParseError` before it recurses further. Every tree the
//! parser returns is at most `MAX_DEPTH` deep, so the printer, the SQL compiler, and the
//! evaluator, which recurse over the tree, never need more than a few hundred KiB of stack.
//! The 190 bundled layouts hold 81 criteria strings; the deepest tree among them is 3 levels
//! deep (`A = 'x' And B = 'y'`), so 64 leaves room for any filter a person writes. The limit is
//! also what keeps a debug build inside a 2 MiB stack: the parser costs about 8 KiB per level of
//! nesting there.
//!
//! Bracketed column names: `\` starts an escape inside `[...]`. `\]` is `]`, `\[` is `[`, `\\` is
//! `\`, and `\t`, `\n`, `\r` are tab, line feed, and carriage return. Any other backslash stays
//! as written. DevExpress's public `CriteriaOperator.FormatPropertyName` documentation shows
//! `foo<TAB>tab` formatted as `[foo\ttab]`, so a backslash escape is the documented form; the
//! docs don't list the other escapes, so `\]`, `\[`, and `\\` are inferred (UNVERIFIED, Q8).

use crate::datetime;
use crate::funcs;
use std::fmt;
use timeline_reviewer_core::{ArithOp, CompareOp, FilterNode, Ticks, Value};

/// The deepest tree `parse` accepts (see the module docs).
pub const MAX_DEPTH: usize = 64;

/// The deepest recursion the parser itself takes. Parentheses add no tree nodes, and the printer
/// wraps each level of a deep tree in one pair, so text the printer writes for a tree of
/// `MAX_DEPTH` levels nests up to twice that (`Not (Not (...))`) and must still parse back.
pub const MAX_NEST: usize = 2 * MAX_DEPTH;

/// Calls `f` on each direct child of `n`.
fn for_each_child<'a>(n: &'a FilterNode, f: &mut impl FnMut(&'a FilterNode)) {
    match n {
        FilterNode::And { children } | FilterNode::Or { children } => children.iter().for_each(f),
        FilterNode::Not { child } => f(child),
        FilterNode::Compare { left, right, .. } | FilterNode::Arithmetic { left, right, .. } => {
            f(left);
            f(right);
        }
        FilterNode::In { operand, values } => {
            f(operand);
            values.iter().for_each(f);
        }
        FilterNode::Between { operand, low, high } => {
            f(operand);
            f(low);
            f(high);
        }
        FilterNode::Like { operand, pattern } => {
            f(operand);
            f(pattern);
        }
        FilterNode::IsNull { operand } => f(operand),
        FilterNode::Function { args, .. } => args.iter().for_each(f),
        FilterNode::Literal { .. } | FilterNode::Column { .. } | FilterNode::Unsupported { .. } => {
        }
    }
}

/// Depth of a tree (a leaf is 1), computed without recursion so it is safe on any tree.
pub fn ast_depth(root: &FilterNode) -> usize {
    let mut max = 0;
    let mut stack: Vec<(&FilterNode, usize)> = vec![(root, 1)];
    while let Some((n, d)) = stack.pop() {
        max = max.max(d);
        for_each_child(n, &mut |c| stack.push((c, d + 1)));
    }
    max
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    /// Byte offset into the source.
    pub pos: usize,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte {}", self.message, self.pos)
    }
}

impl std::error::Error for ParseError {}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Ident(String),
    Col(String),
    Str(String),
    Lit(Value),
    Op(&'static str),
    /// A `[...[...]...]` bracket group (aggregate filter): only meaningful inside Unsupported.
    Raw,
}

#[derive(Clone, Debug)]
struct Tok {
    kind: Kind,
    start: usize,
    end: usize,
}

fn err<T>(message: impl Into<String>, pos: usize) -> Result<T, ParseError> {
    Err(ParseError {
        message: message.into(),
        pos,
    })
}

fn lex(src: &str) -> Result<Vec<Tok>, ParseError> {
    let b = src.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        let mut push = |kind: Kind, end: usize| {
            toks.push(Tok { kind, start, end });
            end
        };
        match c {
            b'[' => {
                // Matching bracket, counting nesting. A backslash escapes the next character.
                let mut depth = 0;
                let mut j = i;
                let mut nested = false;
                while j < b.len() {
                    match b[j] {
                        b'\\' => j += 1,
                        b'[' => {
                            depth += 1;
                            if depth > 1 {
                                nested = true;
                            }
                        }
                        b']' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                if j >= b.len() {
                    return err("unterminated [column]", i);
                }
                i = if nested {
                    push(Kind::Raw, j + 1)
                } else {
                    push(Kind::Col(unescape_name(&src[i + 1..j])), j + 1)
                };
            }
            b'\'' => {
                let mut j = i + 1;
                let mut s = String::new();
                loop {
                    if j >= b.len() {
                        return err("unterminated string", i);
                    }
                    if b[j] == b'\'' {
                        if j + 1 < b.len() && b[j + 1] == b'\'' {
                            s.push('\'');
                            j += 2;
                            continue;
                        }
                        j += 1;
                        break;
                    }
                    let ch = src[j..].chars().next().unwrap();
                    s.push(ch);
                    j += ch.len_utf8();
                }
                // `'a'c` char literal: the suffix is ignored.
                if j < b.len()
                    && b[j] == b'c'
                    && !b
                        .get(j + 1)
                        .is_some_and(|n| n.is_ascii_alphanumeric() || *n == b'_')
                {
                    j += 1;
                }
                i = push(Kind::Str(s), j);
            }
            b'#' => {
                let Some(rel) = src[i + 1..].find('#') else {
                    return err("unterminated #date#", i);
                };
                let body = &src[i + 1..i + 1 + rel];
                let end = i + 1 + rel + 1;
                let lit =
                    if let Some(inner) = body.strip_prefix('!').and_then(|x| x.strip_suffix('!')) {
                        if inner.contains(':') && !inner.contains('-') && !inner.contains('/') {
                            datetime::parse_time(inner).map(Value::Duration)
                        } else {
                            datetime::parse_datetime(inner).map(|t| Value::Ticks(Ticks(t)))
                        }
                    } else {
                        datetime::parse_datetime(body).map(|t| Value::Ticks(Ticks(t)))
                    };
                let Some(v) = lit else {
                    return err(format!("bad date literal #{body}#"), i);
                };
                i = push(Kind::Lit(v), end);
            }
            b'{' => {
                let Some(rel) = src[i + 1..].find('}') else {
                    return err("unterminated {guid}", i);
                };
                let body = &src[i + 1..i + 1 + rel];
                i = push(Kind::Lit(Value::Text(body.to_string())), i + 1 + rel + 1);
            }
            b'0'..=b'9' => {
                let mut j = i;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                let mut is_float = false;
                if j + 1 < b.len() && b[j] == b'.' && b[j + 1].is_ascii_digit() {
                    is_float = true;
                    j += 1;
                    while j < b.len() && b[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                if j < b.len() && (b[j] == b'e' || b[j] == b'E') {
                    let mut k = j + 1;
                    if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
                        k += 1;
                    }
                    if k < b.len() && b[k].is_ascii_digit() {
                        while k < b.len() && b[k].is_ascii_digit() {
                            k += 1;
                        }
                        is_float = true;
                        j = k;
                    }
                }
                let text = &src[i..j];
                // Suffixes (`m`, `f`, `s`, `b`, `L`, ...) are ignored.
                let mut end = j;
                while end < b.len() && b[end].is_ascii_alphabetic() {
                    end += 1;
                }
                let double = |text: &str| -> Result<Value, ParseError> {
                    match text.parse::<f64>() {
                        Ok(d) if d.is_finite() => Ok(Value::Double(d)),
                        Ok(_) => err(format!("number {text} is out of range"), i),
                        Err(_) => err(format!("bad number {text}"), i),
                    }
                };
                let v = if is_float {
                    double(text)?
                } else if let Ok(n) = text.parse::<i64>() {
                    Value::Int64(n)
                } else if let Ok(n) = text.parse::<u64>() {
                    Value::UInt64(n)
                } else {
                    double(text)?
                };
                i = push(Kind::Lit(v), end);
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let mut j = i;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                    j += 1;
                }
                i = push(Kind::Ident(src[i..j].to_string()), j);
            }
            _ => {
                let two = src.get(i..i + 2).unwrap_or("");
                let (op, len): (&'static str, usize) = match two {
                    "==" => ("==", 2),
                    "!=" => ("!=", 2),
                    "<>" => ("<>", 2),
                    "<=" => ("<=", 2),
                    ">=" => (">=", 2),
                    "&&" => ("&&", 2),
                    "||" => ("||", 2),
                    _ => match c {
                        b'=' => ("=", 1),
                        b'<' => ("<", 1),
                        b'>' => (">", 1),
                        b'!' => ("!", 1),
                        b'+' => ("+", 1),
                        b'-' => ("-", 1),
                        b'*' => ("*", 1),
                        b'/' => ("/", 1),
                        b'%' => ("%", 1),
                        b'(' => ("(", 1),
                        b')' => (")", 1),
                        b',' => (",", 1),
                        b'.' => (".", 1),
                        _ => {
                            let ch = src[i..].chars().next().unwrap();
                            return err(format!("unexpected character {ch:?}"), i);
                        }
                    },
                };
                i = push(Kind::Op(op), i + len);
            }
        }
    }
    Ok(toks)
}

/// Resolves the escapes in a bracketed column name (see the module docs).
fn unescape_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.peek() {
            Some(']') => out.push(']'),
            Some('[') => out.push('['),
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            _ => {
                out.push('\\');
                continue;
            }
        }
        it.next();
    }
    out
}

struct Parser<'a> {
    src: &'a str,
    toks: Vec<Tok>,
    pos: usize,
    /// Recursion depth of `or`/`not`/`unary`.
    nest: usize,
}

/// Parses a criteria string into one `FilterNode`.
pub fn parse(src: &str) -> Result<FilterNode, ParseError> {
    let toks = lex(src)?;
    if toks.is_empty() {
        return err("empty criteria", 0);
    }
    let mut p = Parser {
        src,
        toks,
        pos: 0,
        nest: 0,
    };
    let node = p.or()?;
    if let Some(t) = p.toks.get(p.pos) {
        return err("unexpected trailing input", t.start);
    }
    Ok(node)
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Kind> {
        self.toks.get(self.pos).map(|t| &t.kind)
    }

    fn here(&self) -> usize {
        self.toks.get(self.pos).map_or(self.src.len(), |t| t.start)
    }

    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Kind::Op(o)) if *o == op)
    }

    fn is_kw(&self, kw: &str) -> bool {
        matches!(self.peek(), Some(Kind::Ident(s)) if s.eq_ignore_ascii_case(kw))
    }

    fn is_kw_at(&self, offset: usize, kw: &str) -> bool {
        matches!(self.toks.get(self.pos + offset).map(|t| &t.kind),
                 Some(Kind::Ident(s)) if s.eq_ignore_ascii_case(kw))
    }

    fn expect_op(&mut self, op: &str) -> Result<(), ParseError> {
        if self.is_op(op) {
            self.pos += 1;
            Ok(())
        } else {
            err(format!("expected `{op}`"), self.here())
        }
    }

    fn too_deep<T>(&self) -> Result<T, ParseError> {
        err(
            format!("expression nests deeper than the limit of {MAX_DEPTH} levels"),
            self.here(),
        )
    }

    /// Fails when `node` is deeper than [`MAX_DEPTH`]. Every node the parser builds passes
    /// through here, so no subtree it holds is deeper than the limit.
    fn built(&self, node: FilterNode) -> Result<FilterNode, ParseError> {
        if ast_depth(&node) > MAX_DEPTH {
            self.too_deep()
        } else {
            Ok(node)
        }
    }

    /// Runs one recursive rule one level deeper.
    fn nested<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, ParseError>,
    ) -> Result<T, ParseError> {
        if self.nest >= MAX_NEST {
            return self.too_deep();
        }
        self.nest += 1;
        let r = f(self);
        self.nest -= 1;
        r
    }

    fn or(&mut self) -> Result<FilterNode, ParseError> {
        self.nested(Self::or_chain)
    }

    fn or_chain(&mut self) -> Result<FilterNode, ParseError> {
        let first = self.and()?;
        if !(self.is_kw("or") || self.is_op("||")) {
            return Ok(first);
        }
        let mut children = vec![first];
        while self.is_kw("or") || self.is_op("||") {
            self.pos += 1;
            children.push(self.and()?);
        }
        self.built(FilterNode::Or { children })
    }

    fn and(&mut self) -> Result<FilterNode, ParseError> {
        let first = self.not()?;
        if !(self.is_kw("and") || self.is_op("&&")) {
            return Ok(first);
        }
        let mut children = vec![first];
        while self.is_kw("and") || self.is_op("&&") {
            self.pos += 1;
            children.push(self.not()?);
        }
        self.built(FilterNode::And { children })
    }

    fn not(&mut self) -> Result<FilterNode, ParseError> {
        if self.is_kw("not") || self.is_op("!") {
            self.pos += 1;
            let child = self.nested(Self::not)?;
            return self.built(FilterNode::Not {
                child: Box::new(child),
            });
        }
        self.comparison()
    }

    // The recursive rules (`or` ... `primary`) keep their stack frames small by moving the
    // non-recursive tails into helpers: a debug build gives every temporary its own slot, and a
    // frame that holds a whole `match` over node shapes costs kilobytes per nesting level.
    fn comparison(&mut self) -> Result<FilterNode, ParseError> {
        let left = self.additive()?;
        self.comparison_tail(left)
    }

    fn comparison_tail(&mut self, left: FilterNode) -> Result<FilterNode, ParseError> {
        let cmp = match self.peek() {
            Some(Kind::Op("=" | "==")) => Some(CompareOp::Eq),
            Some(Kind::Op("!=" | "<>")) => Some(CompareOp::Ne),
            Some(Kind::Op("<")) => Some(CompareOp::Lt),
            Some(Kind::Op("<=")) => Some(CompareOp::Le),
            Some(Kind::Op(">")) => Some(CompareOp::Gt),
            Some(Kind::Op(">=")) => Some(CompareOp::Ge),
            _ => None,
        };
        if let Some(cmp) = cmp {
            self.pos += 1;
            let right = self.additive()?;
            return self.built(FilterNode::Compare {
                cmp,
                left: Box::new(left),
                right: Box::new(right),
            });
        }
        if self.is_kw("is") {
            self.pos += 1;
            let negate = if self.is_kw("not") {
                self.pos += 1;
                true
            } else {
                false
            };
            if !self.is_kw("null") {
                return err("expected `Null` after `Is`", self.here());
            }
            self.pos += 1;
            let node = FilterNode::IsNull {
                operand: Box::new(left),
            };
            return self.built(wrap_not(node, negate));
        }
        // `[Not] In|Between|Like`
        let negate = self.is_kw("not")
            && (self.is_kw_at(1, "in") || self.is_kw_at(1, "between") || self.is_kw_at(1, "like"));
        let at = if negate { 1 } else { 0 };
        if self.is_kw_at(at, "in") {
            self.pos += at + 1;
            self.expect_op("(")?;
            let mut values = Vec::new();
            if !self.is_op(")") {
                loop {
                    values.push(self.or()?);
                    if self.is_op(",") {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
            }
            self.expect_op(")")?;
            let node = FilterNode::In {
                operand: Box::new(left),
                values,
            };
            return self.built(wrap_not(node, negate));
        }
        if self.is_kw_at(at, "between") {
            self.pos += at + 1;
            self.expect_op("(")?;
            let low = self.additive()?;
            self.expect_op(",")?;
            let high = self.additive()?;
            self.expect_op(")")?;
            let node = FilterNode::Between {
                operand: Box::new(left),
                low: Box::new(low),
                high: Box::new(high),
            };
            return self.built(wrap_not(node, negate));
        }
        if self.is_kw_at(at, "like") {
            self.pos += at + 1;
            let pattern = self.additive()?;
            let node = FilterNode::Like {
                operand: Box::new(left),
                pattern: Box::new(pattern),
            };
            return self.built(wrap_not(node, negate));
        }
        Ok(left)
    }

    fn additive(&mut self) -> Result<FilterNode, ParseError> {
        let mut left = self.multiplicative()?;
        loop {
            let arith = if self.is_op("+") {
                ArithOp::Add
            } else if self.is_op("-") {
                ArithOp::Sub
            } else {
                return Ok(left);
            };
            self.pos += 1;
            let right = self.multiplicative()?;
            left = self.built(FilterNode::Arithmetic {
                arith,
                left: Box::new(left),
                right: Box::new(right),
            })?;
        }
    }

    fn multiplicative(&mut self) -> Result<FilterNode, ParseError> {
        let mut left = self.unary()?;
        loop {
            let arith = if self.is_op("*") {
                ArithOp::Mul
            } else if self.is_op("/") {
                ArithOp::Div
            } else if self.is_op("%") {
                ArithOp::Mod
            } else {
                return Ok(left);
            };
            self.pos += 1;
            let right = self.unary()?;
            left = self.built(FilterNode::Arithmetic {
                arith,
                left: Box::new(left),
                right: Box::new(right),
            })?;
        }
    }

    fn unary(&mut self) -> Result<FilterNode, ParseError> {
        if self.is_op("+") {
            self.pos += 1;
            return self.nested(Self::unary);
        }
        if self.is_op("-") {
            self.pos += 1;
            let operand = self.nested(Self::unary)?;
            return self.negate(operand);
        }
        self.primary()
    }

    /// Folds a negated numeric literal, so `-5` is one literal (and prints as one).
    fn negate(&self, operand: FilterNode) -> Result<FilterNode, ParseError> {
        self.built(match operand {
            FilterNode::Literal {
                value: Value::Int64(n),
            } if n != i64::MIN => lit(Value::Int64(-n)),
            FilterNode::Literal {
                value: Value::UInt64(n),
            } if n == 1u64 << 63 => lit(Value::Int64(i64::MIN)),
            FilterNode::Literal {
                value: Value::Double(d),
            } => lit(Value::Double(-d)),
            other => FilterNode::Arithmetic {
                arith: ArithOp::Sub,
                left: Box::new(lit(Value::Int64(0))),
                right: Box::new(other),
            },
        })
    }

    fn primary(&mut self) -> Result<FilterNode, ParseError> {
        if self.is_op("(") {
            self.pos += 1;
            let inner = self.or()?;
            self.expect_op(")")?;
            return Ok(inner);
        }
        self.atom()
    }

    fn atom(&mut self) -> Result<FilterNode, ParseError> {
        let Some(tok) = self.toks.get(self.pos).cloned() else {
            return err("unexpected end of criteria", self.src.len());
        };
        match tok.kind {
            Kind::Lit(v) => {
                self.pos += 1;
                Ok(lit(v))
            }
            Kind::Str(s) => {
                self.pos += 1;
                Ok(lit(Value::Text(s)))
            }
            Kind::Col(name) => {
                self.pos += 1;
                // `[Products].Count`, `[Categories][[ID] == 7].Exists`: aggregates.
                if self.is_op(".") || matches!(self.peek(), Some(Kind::Raw)) {
                    return self.unsupported_tail(tok.start);
                }
                Ok(FilterNode::Column { name })
            }
            Kind::Raw => err("unexpected bracket group", tok.start),
            Kind::Ident(name) => self.ident_atom(name, tok.start),
            Kind::Op(op) => err(format!("unexpected `{op}`"), tok.start),
        }
    }

    /// A bare word: `True`/`False`/`Null`, a function call, or a column name.
    fn ident_atom(&mut self, name: String, start: usize) -> Result<FilterNode, ParseError> {
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "true" => {
                self.pos += 1;
                return Ok(lit(Value::Bool(true)));
            }
            "false" => {
                self.pos += 1;
                return Ok(lit(Value::Bool(false)));
            }
            "null" => {
                self.pos += 1;
                return Ok(lit(Value::Null));
            }
            _ => {}
        }
        self.pos += 1;
        if self.is_op("(") {
            if funcs::is_supported(&lower) {
                self.pos += 1;
                let mut args = Vec::new();
                if !self.is_op(")") {
                    loop {
                        args.push(self.or()?);
                        if self.is_op(",") {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                }
                self.expect_op(")")?;
                return self.built(FilterNode::Function { name, args });
            }
            return self.unsupported_tail(start);
        }
        if matches!(
            lower.as_str(),
            "and" | "or" | "not" | "in" | "between" | "is" | "like"
        ) {
            return err(format!("unexpected keyword `{name}`"), start);
        }
        // A bare name is a column reference (`Status = 1`).
        Ok(FilterNode::Column { name })
    }

    /// Consumes the rest of an unsupported construct (`.Name(...)`, `(...)`, `[...]` groups)
    /// and returns an `Unsupported` node spanning from `start`.
    fn unsupported_tail(&mut self, start: usize) -> Result<FilterNode, ParseError> {
        loop {
            if self.is_op("(") {
                self.skip_parens()?;
            } else if self.is_op(".") {
                self.pos += 1;
                match self.peek() {
                    Some(Kind::Ident(_)) => self.pos += 1,
                    _ => return err("expected a member name after `.`", self.here()),
                }
            } else if matches!(self.peek(), Some(Kind::Raw)) {
                self.pos += 1;
            } else {
                break;
            }
        }
        let end = self.toks[self.pos - 1].end;
        Ok(FilterNode::Unsupported {
            text: self.src[start..end].trim().to_string(),
        })
    }

    fn skip_parens(&mut self) -> Result<(), ParseError> {
        let open = self.here();
        let mut depth = 0;
        while let Some(t) = self.toks.get(self.pos) {
            match t.kind {
                Kind::Op("(") => depth += 1,
                Kind::Op(")") => {
                    depth -= 1;
                    if depth == 0 {
                        self.pos += 1;
                        return Ok(());
                    }
                }
                _ => {}
            }
            self.pos += 1;
        }
        err("unbalanced parentheses", open)
    }
}

fn lit(value: Value) -> FilterNode {
    FilterNode::Literal { value }
}

fn wrap_not(node: FilterNode, negate: bool) -> FilterNode {
    if negate {
        FilterNode::Not {
            child: Box::new(node),
        }
    } else {
        node
    }
}
