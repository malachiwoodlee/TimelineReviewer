//! Function semantics shared by the SQL compiler (`sql`) and the Rust evaluator (`eval`).
//!
//! Both back ends follow one static typing rule set so their row sets agree (SPEC §3.6.1):
//! an argument of the wrong type makes the call NULL in both; NULL in means NULL out, except
//! `Concat` (NULL is empty), `IsNullOrEmpty`, `IsNull`, and `Iif`'s condition (NULL is false).
//! Text comparisons ignore case (F-13): both sides go through `tl_fold`, the SQL function
//! that calls the Rust rule in `fold` (.NET `OrdinalIgnoreCase`); DuckDB's own `upper`,
//! `lower`, and `ILIKE` are never used for a comparison. `Upper` and `Lower` call
//! `tl_to_upper` and `tl_to_lower`, which wrap `casing::to_upper`/`to_lower`, the functions the
//! evaluator calls: .NET `char.ToUpperInvariant`/`ToLowerInvariant` per code point, one-to-one
//! (`Upper('straße')` is `STRAßE`). Whether DevExpress's `Upper`/`Lower` use that rule is
//! UNVERIFIED (Q8). Date
//! functions work on .NET ticks, UTC.
//!
//! Choices the DevExpress page doesn't pin down (marked UNVERIFIED in the M4 report):
//! `CharIndex` is zero-based (-1 when absent); `DateDiff*` count boundaries crossed (SQL
//! Server style); `Round` is banker's rounding (.NET `Math.Round`); `Trim` strips space, tab,
//! CR, LF; weeks start on `Clock::week_start`.

use crate::casing;
use crate::datetime::*;
use crate::fold;
use crate::schema::Clock;
use timeline_reviewer_core::{Ticks, Value};

/// Static type of a compiled expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    /// The `null` literal, or anything that can only be NULL.
    Null,
    Text,
    Int,
    UInt,
    Dbl,
    Bool,
    Ticks,
    Dur,
}

impl Ty {
    pub fn is_num(self) -> bool {
        matches!(self, Ty::Int | Ty::UInt | Ty::Dbl)
    }

    pub fn sql_name(self) -> &'static str {
        match self {
            Ty::Null => "BIGINT",
            Ty::Text => "VARCHAR",
            Ty::Int | Ty::Ticks | Ty::Dur => "BIGINT",
            Ty::UInt => "UBIGINT",
            Ty::Dbl => "DOUBLE",
            Ty::Bool => "BOOLEAN",
        }
    }
}

/// A compiled SQL expression and its static type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sx {
    pub sql: String,
    pub ty: Ty,
}

impl Sx {
    pub fn new(sql: impl Into<String>, ty: Ty) -> Self {
        Self {
            sql: sql.into(),
            ty,
        }
    }

    pub fn null() -> Self {
        Self::new("NULL", Ty::Null)
    }

    /// A NULL of a known type.
    pub fn typed_null(ty: Ty) -> Self {
        if ty == Ty::Null {
            Self::null()
        } else {
            Self::new(format!("CAST(NULL AS {})", ty.sql_name()), ty)
        }
    }
}

/// SQL helper macros the planner's SQL calls. The store runs this once per connection.
pub const MACROS_SQL: &str = "\
CREATE OR REPLACE MACRO tl_fdiv(a, b) AS (a - ((a % b) + b) % b) // b;\
CREATE OR REPLACE MACRO tl_fmod(a, b) AS ((a % b) + b) % b;\
CREATE OR REPLACE MACRO tl_rng(v) AS CASE WHEN v BETWEEN 0 AND 3155378975999999999 THEN v END;";

/// The store's `tl_ts(ticks)` macro (`crates/store`, SPEC 3.4.3) has no range check, so the
/// planner always calls it as `tl_ts(tl_rng(x))`: out-of-range ticks give NULL, and the
/// store's truncating `t // 10` is exact for non-negative ticks. The store defines `tl_ts`;
/// `MACROS_SQL` defines the helpers the planner's SQL calls (`tl_fdiv`, `tl_fmod`, `tl_rng`).
/// This is the store's text, kept here so the query tests can run without the store crate.
pub const STORE_TL_TS_MACRO_SQL: &str = "CREATE OR REPLACE MACRO tl_ts(t) AS (TIMESTAMP '0001-01-01 00:00:00' + to_microseconds(t // 10));";

fn ts(x: &str) -> String {
    format!("tl_ts(tl_rng({x}))")
}

const SUPPORTED: &[&str] = &[
    // String
    "contains",
    "startswith",
    "endswith",
    "len",
    "lower",
    "upper",
    "substring",
    "trim",
    "concat",
    "replace",
    "charindex",
    "padleft",
    "padright",
    "insert",
    "remove",
    "reverse",
    "tostr",
    "isnullorempty",
    // Ours, not DevExpress's: `ExactIn(text, v1, v2, ...)` compares exactly (case-sensitive), which
    // the column popup's checkboxes mean; `=` and `In` ignore case (F-13).
    "exactin",
    // Logical
    "iif",
    "isnull",
    // Date
    "getdate",
    "getyear",
    "getmonth",
    "getday",
    "gethour",
    "getminute",
    "getsecond",
    "getmillisecond",
    "getdayofweek",
    "getdayofyear",
    "gettimeofday",
    "adddays",
    "addhours",
    "addminutes",
    "addseconds",
    "addmilliseconds",
    "addmonths",
    "addyears",
    "addticks",
    "datediffyear",
    "datediffmonth",
    "datediffday",
    "datediffhour",
    "datediffminute",
    "datediffsecond",
    "datediffmillisecond",
    "datedifftick",
    "issameday",
    "indaterange",
    "today",
    "now",
    "utcnow",
    "localdatetimetoday",
    "localdatetimeyesterday",
    "isthisweek",
    "isthismonth",
    "isthisyear",
    "islastmonth",
    "islastyear",
    "isjanuary",
    "isfebruary",
    "ismarch",
    "isapril",
    "ismay",
    "isjune",
    "isjuly",
    "isaugust",
    "isseptember",
    "isoctober",
    "isnovember",
    "isdecember",
    // Math
    "abs",
    "round",
    "floor",
    "ceiling",
    "power",
    "sqr",
    "toint",
    "tolong",
    "todouble",
    "todecimal",
];

const MONTHS: [&str; 12] = [
    "isjanuary",
    "isfebruary",
    "ismarch",
    "isapril",
    "ismay",
    "isjune",
    "isjuly",
    "isaugust",
    "isseptember",
    "isoctober",
    "isnovember",
    "isdecember",
];

/// Every v1 function name, lower-cased (the Filter Editor's completion list is pinned to it).
pub fn supported_names() -> &'static [&'static str] {
    SUPPORTED
}

/// True for a v1 function name (lower-cased). Everything else parses to `Unsupported`.
pub fn is_supported(lower: &str) -> bool {
    SUPPORTED.contains(&lower)
}

const TRIM_SQL: &str = "E' \\t\\n\\r'";
const TRIM_CHARS: [char; 4] = [' ', '\t', '\n', '\r'];
const TPD: &str = "864000000000";

/// (start, end) tick range for the calendar-relative tests, from the clock.
fn week_range(c: &Clock) -> (i64, i64) {
    let days = c.now_ticks.div_euclid(TICKS_PER_DAY);
    let dow = (days + 1).rem_euclid(7);
    let back = (dow - c.week_start as i64).rem_euclid(7);
    (
        (days - back) * TICKS_PER_DAY,
        (days - back + 7) * TICKS_PER_DAY,
    )
}

fn month_range(c: &Clock, offset: i64) -> (i64, i64) {
    let (y, m, _) = civil_from_days(c.now_ticks.div_euclid(TICKS_PER_DAY));
    let total = y * 12 + (m - 1) + offset;
    let (y0, m0) = (total.div_euclid(12), total.rem_euclid(12) + 1);
    let (y1, m1) = ((total + 1).div_euclid(12), (total + 1).rem_euclid(12) + 1);
    (
        days_from_civil(y0, m0, 1) * TICKS_PER_DAY,
        days_from_civil(y1, m1, 1) * TICKS_PER_DAY,
    )
}

fn year_range(c: &Clock, offset: i64) -> (i64, i64) {
    let (y, _, _) = civil_from_days(c.now_ticks.div_euclid(TICKS_PER_DAY));
    (
        days_from_civil(y + offset, 1, 1) * TICKS_PER_DAY,
        days_from_civil(y + offset + 1, 1, 1) * TICKS_PER_DAY,
    )
}

fn today(c: &Clock) -> i64 {
    c.now_ticks.div_euclid(TICKS_PER_DAY) * TICKS_PER_DAY
}

fn bigint(n: i64) -> String {
    format!("CAST({n} AS BIGINT)")
}

fn varchar_of(a: &Sx) -> Option<String> {
    match a.ty {
        Ty::Text => Some(a.sql.clone()),
        Ty::Int | Ty::UInt | Ty::Dbl => Some(format!("CAST({} AS VARCHAR)", a.sql)),
        Ty::Bool => Some(format!("CASE WHEN {} THEN 'True' ELSE 'False' END", a.sql)),
        _ => None,
    }
}

const TWO_63: f64 = 9_223_372_036_854_775_808.0;
const NUM_RE: &str = "[+-]?[0-9]+(\\.[0-9]+)?";
const INT_RE: &str = "[+-]?[0-9]{1,18}";

/// Compiles an evaluated-argument function call (everything except `Iif` and the one-argument
/// `IsNull`, which `sql` handles because they take predicates). `name` is lower-cased.
pub fn compile_call(name: &str, a: &[Sx], clock: &Clock) -> Sx {
    use Ty::*;
    let n = a.len();
    let tys: Vec<Ty> = a.iter().map(|x| x.ty).collect();
    let s = |i: usize| a[i].sql.as_str();
    let is_t = |i: usize| tys[i] == Text;
    let is_i = |i: usize| tys[i] == Int;
    let is_tk = |i: usize| tys[i] == Ticks;
    let x = |sql: String, ty: Ty| Sx::new(sql, ty);
    match (name, n) {
        ("contains", 2) if is_t(0) && is_t(1) => x(
            format!("contains(tl_fold({}), tl_fold({}))", s(0), s(1)),
            Bool,
        ),
        ("startswith", 2) if is_t(0) && is_t(1) => x(
            format!("starts_with(tl_fold({}), tl_fold({}))", s(0), s(1)),
            Bool,
        ),
        ("endswith", 2) if is_t(0) && is_t(1) => x(
            format!("ends_with(tl_fold({}), tl_fold({}))", s(0), s(1)),
            Bool,
        ),
        ("contains" | "startswith" | "endswith", 2) => Sx::typed_null(Bool),
        ("exactin", k) if k >= 2 && tys.iter().all(|t| *t == Text) => {
            let list = (1..k).map(s).collect::<Vec<_>>().join(", ");
            x(format!("coalesce({} IN ({list}), FALSE)", s(0)), Bool)
        }
        ("exactin", _) => Sx::typed_null(Bool),
        ("len", 1) if is_t(0) => x(format!("CAST(length({}) AS BIGINT)", s(0)), Int),
        ("lower", 1) if is_t(0) => x(format!("tl_to_lower({})", s(0)), Text),
        ("upper", 1) if is_t(0) => x(format!("tl_to_upper({})", s(0)), Text),
        ("substring", 2) if is_t(0) && is_i(1) => x(
            format!("substr({}, try(greatest({}, 0) + 1))", s(0), s(1)),
            Text,
        ),
        ("substring", 3) if is_t(0) && is_i(1) && is_i(2) => x(
            format!(
                "substr({}, try(greatest({}, 0) + 1), greatest({}, 0))",
                s(0),
                s(1),
                s(2)
            ),
            Text,
        ),
        ("trim", 1) if is_t(0) => x(format!("trim({}, {TRIM_SQL})", s(0)), Text),
        ("concat", _) if n >= 1 => {
            let parts: Vec<String> = a
                .iter()
                .map(|v| varchar_of(v).unwrap_or_else(|| "NULL".to_string()))
                .collect();
            x(format!("concat({})", parts.join(", ")), Text)
        }
        ("replace", 3) if is_t(0) && is_t(1) && is_t(2) => {
            x(format!("replace({}, {}, {})", s(0), s(1), s(2)), Text)
        }
        ("charindex", 2 | 3) if is_t(0) && is_t(1) && (n == 2 || is_i(2)) => {
            if n == 2 {
                x(
                    format!(
                        "CAST(instr(tl_fold({1}), tl_fold({0})) - 1 AS BIGINT)",
                        s(0),
                        s(1)
                    ),
                    Int,
                )
            } else {
                x(
                    format!(
                        "CASE WHEN {st} < 0 OR {st} > length({s}) THEN CAST(-1 AS BIGINT) \
                         WHEN instr(tl_fold(substr({s}, {st} + 1)), tl_fold({f})) = 0 THEN CAST(-1 AS BIGINT) \
                         ELSE CAST(instr(tl_fold(substr({s}, {st} + 1)), tl_fold({f})) - 1 + {st} AS BIGINT) END",
                        f = s(0),
                        s = s(1),
                        st = s(2)
                    ),
                    Int,
                )
            }
        }
        ("padleft" | "padright", 2 | 3) if is_t(0) && is_i(1) && (n == 2 || is_t(2)) => {
            let f = if name == "padleft" { "lpad" } else { "rpad" };
            let pad = if n == 3 {
                s(2).to_string()
            } else {
                "' '".to_string()
            };
            x(
                format!(
                    "CASE WHEN length({s}) >= {w} THEN {s} WHEN length({p}) <> 1 THEN NULL \
                     ELSE {f}({s}, CAST({w} AS INTEGER), {p}) END",
                    s = s(0),
                    w = s(1),
                    p = pad
                ),
                Text,
            )
        }
        ("insert", 3) if is_t(0) && is_i(1) && is_t(2) => x(
            format!(
                "CASE WHEN {st} BETWEEN 0 AND length({s}) THEN substr({s}, 1, {st}) || {v} || substr({s}, {st} + 1) END",
                s = s(0),
                st = s(1),
                v = s(2)
            ),
            Text,
        ),
        ("remove", 2) if is_t(0) && is_i(1) => x(
            format!(
                "CASE WHEN {st} BETWEEN 0 AND length({s}) THEN substr({s}, 1, {st}) END",
                s = s(0),
                st = s(1)
            ),
            Text,
        ),
        ("remove", 3) if is_t(0) && is_i(1) && is_i(2) => x(
            format!(
                "CASE WHEN {st} BETWEEN 0 AND length({s}) AND {c} >= 0 \
                 THEN substr({s}, 1, {st}) || substr({s}, try({st} + {c} + 1)) END",
                s = s(0),
                st = s(1),
                c = s(2)
            ),
            Text,
        ),
        ("reverse", 1) if is_t(0) => x(format!("reverse({})", s(0)), Text),
        ("tostr", 1) => match varchar_of(&a[0]) {
            Some(v) => x(v, Text),
            None => Sx::typed_null(Text),
        },
        ("isnullorempty", 1) => match tys[0] {
            Null => x("TRUE".into(), Bool),
            Text => x(format!("({0} IS NULL OR {0} = '')", s(0)), Bool),
            _ => x(format!("({} IS NULL)", s(0)), Bool),
        },
        // Dates.
        ("getdate", 1) if is_tk(0) => x(format!("(tl_fdiv({}, {TPD}) * {TPD})", s(0)), Ticks),
        ("gettimeofday", 1) if is_tk(0) => {
            x(format!("({0} - tl_fdiv({0}, {TPD}) * {TPD})", s(0)), Dur)
        }
        ("getyear", 1) if is_tk(0) => x(format!("CAST(year({}) AS BIGINT)", ts(s(0))), Int),
        ("getmonth", 1) if is_tk(0) => x(format!("CAST(month({}) AS BIGINT)", ts(s(0))), Int),
        ("getday", 1) if is_tk(0) => x(format!("CAST(day({}) AS BIGINT)", ts(s(0))), Int),
        ("getdayofyear", 1) if is_tk(0) => {
            x(format!("CAST(dayofyear({}) AS BIGINT)", ts(s(0))), Int)
        }
        ("gethour", 1) if is_tk(0) => {
            x(format!("tl_fmod(tl_fdiv({}, 36000000000), 24)", s(0)), Int)
        }
        ("getminute", 1) if is_tk(0) => {
            x(format!("tl_fmod(tl_fdiv({}, 600000000), 60)", s(0)), Int)
        }
        ("getsecond", 1) if is_tk(0) => x(format!("tl_fmod(tl_fdiv({}, 10000000), 60)", s(0)), Int),
        ("getmillisecond", 1) if is_tk(0) => {
            x(format!("tl_fmod(tl_fdiv({}, 10000), 1000)", s(0)), Int)
        }
        ("getdayofweek", 1) if is_tk(0) => {
            x(format!("tl_fmod(tl_fdiv({}, {TPD}) + 1, 7)", s(0)), Int)
        }
        (
            "adddays" | "addhours" | "addminutes" | "addseconds" | "addmilliseconds" | "addticks",
            2,
        ) if is_tk(0) && is_i(1) => {
            let unit = match name {
                "adddays" => TICKS_PER_DAY,
                "addhours" => TICKS_PER_HOUR,
                "addminutes" => TICKS_PER_MINUTE,
                "addseconds" => TICKS_PER_SECOND,
                "addmilliseconds" => TICKS_PER_MS,
                _ => 1,
            };
            x(format!("tl_rng(try({} + {} * {unit}))", s(0), s(1)), Ticks)
        }
        ("addmonths" | "addyears", 2) if is_tk(0) && is_i(1) => {
            let (months, lim) = if name == "addyears" {
                (format!("{} * 12", s(1)), 10_000)
            } else {
                (s(1).to_string(), 120_000)
            };
            x(
                format!(
                    "CASE WHEN {tts} IS NOT NULL AND {n} BETWEEN -{lim} AND {lim} THEN \
                     tl_rng(try(date_diff('day', DATE '0001-01-01', \
                     CAST(CAST({tts} AS DATE) + to_months(CAST({m} AS INTEGER)) AS DATE)) * {TPD} \
                     + ({t} % {TPD}))) END",
                    tts = ts(s(0)),
                    t = s(0),
                    n = s(1),
                    m = months
                ),
                Ticks,
            )
        }
        ("datediffyear", 2) if is_tk(0) && is_tk(1) => x(
            format!("CAST(year({}) - year({}) AS BIGINT)", ts(s(1)), ts(s(0))),
            Int,
        ),
        ("datediffmonth", 2) if is_tk(0) && is_tk(1) => x(
            format!(
                "CAST((year({tb}) - year({ta})) * 12 + month({tb}) - month({ta}) AS BIGINT)",
                ta = ts(s(0)),
                tb = ts(s(1))
            ),
            Int,
        ),
        (
            "datediffday"
            | "datediffhour"
            | "datediffminute"
            | "datediffsecond"
            | "datediffmillisecond",
            2,
        ) if is_tk(0) && is_tk(1) => {
            let unit = match name {
                "datediffday" => TICKS_PER_DAY,
                "datediffhour" => TICKS_PER_HOUR,
                "datediffminute" => TICKS_PER_MINUTE,
                "datediffsecond" => TICKS_PER_SECOND,
                _ => TICKS_PER_MS,
            };
            x(
                format!("(tl_fdiv({}, {unit}) - tl_fdiv({}, {unit}))", s(1), s(0)),
                Int,
            )
        }
        ("datedifftick", 2) if is_tk(0) && is_tk(1) => x(format!("try({} - {})", s(1), s(0)), Int),
        ("issameday", 2) if is_tk(0) && is_tk(1) => x(
            format!("(tl_fdiv({}, {TPD}) = tl_fdiv({}, {TPD}))", s(0), s(1)),
            Bool,
        ),
        ("indaterange", 3) if is_tk(0) && is_tk(1) && is_tk(2) => x(
            format!("({0} >= {1} AND {0} < {2})", s(0), s(1), s(2)),
            Bool,
        ),
        ("today" | "localdatetimetoday", 0) => x(bigint(today(clock)), Ticks),
        ("localdatetimeyesterday", 0) => x(bigint(today(clock) - TICKS_PER_DAY), Ticks),
        ("now" | "utcnow", 0) => x(bigint(clock.now_ticks), Ticks),
        ("isthisweek" | "isthismonth" | "isthisyear" | "islastmonth" | "islastyear", 1)
            if is_tk(0) =>
        {
            let (lo, hi) = match name {
                "isthisweek" => week_range(clock),
                "isthismonth" => month_range(clock, 0),
                "isthisyear" => year_range(clock, 0),
                "islastmonth" => month_range(clock, -1),
                _ => year_range(clock, -1),
            };
            x(format!("({0} >= {lo} AND {0} < {hi})", s(0)), Bool)
        }
        (m, 1) if is_tk(0) && MONTHS.contains(&m) => {
            let k = MONTHS.iter().position(|v| *v == m).unwrap() + 1;
            x(format!("(month({}) = {k})", ts(s(0))), Bool)
        }
        // Math.
        ("abs", 1) => match tys[0] {
            Int => x(format!("try(abs({}))", s(0)), Int),
            UInt => x(s(0).to_string(), UInt),
            Dbl => x(format!("abs({})", s(0)), Dbl),
            t => Sx::typed_null(t),
        },
        ("round", 1 | 2) if (n == 1 || is_i(1)) && tys[0].is_num() => match tys[0] {
            Dbl => {
                let d = if n == 2 {
                    s(1).to_string()
                } else {
                    "0".to_string()
                };
                x(format!("round_even({}, CAST({d} AS INTEGER))", s(0)), Dbl)
            }
            t => x(s(0).to_string(), t),
        },
        ("floor" | "ceiling", 1) if tys[0].is_num() => match tys[0] {
            Dbl => x(
                format!(
                    "{}({})",
                    if name == "floor" { "floor" } else { "ceil" },
                    s(0)
                ),
                Dbl,
            ),
            t => x(s(0).to_string(), t),
        },
        ("power", 2) if tys[0].is_num() && tys[1].is_num() => x(
            format!(
                "try(pow(CAST({} AS DOUBLE), CAST({} AS DOUBLE)))",
                s(0),
                s(1)
            ),
            Dbl,
        ),
        ("sqr", 1) if tys[0].is_num() => x(format!("try(sqrt(CAST({} AS DOUBLE)))", s(0)), Dbl),
        ("toint" | "tolong", 1) => match tys[0] {
            Int | Ticks | Dur => x(s(0).to_string(), Int),
            UInt => x(format!("try(CAST({} AS BIGINT))", s(0)), Int),
            Dbl => x(format!("try(CAST(round_even({}, 0) AS BIGINT))", s(0)), Int),
            Bool => x(
                format!(
                    "CASE WHEN {} THEN CAST(1 AS BIGINT) ELSE CAST(0 AS BIGINT) END",
                    s(0)
                ),
                Int,
            ),
            Text => x(
                format!(
                    "CASE WHEN regexp_full_match(trim({0}, {TRIM_SQL}), '{INT_RE}') \
                     THEN CAST(trim({0}, {TRIM_SQL}) AS BIGINT) END",
                    s(0)
                ),
                Int,
            ),
            Null => Sx::typed_null(Int),
        },
        ("todouble" | "todecimal", 1) => match tys[0] {
            Dbl => x(s(0).to_string(), Dbl),
            Int | UInt => x(format!("CAST({} AS DOUBLE)", s(0)), Dbl),
            Bool => x(
                format!("CASE WHEN {} THEN 1.0::DOUBLE ELSE 0.0::DOUBLE END", s(0)),
                Dbl,
            ),
            Text => x(
                format!(
                    "CASE WHEN regexp_full_match(trim({0}, {TRIM_SQL}), '{NUM_RE}') \
                     THEN CAST(trim({0}, {TRIM_SQL}) AS DOUBLE) END",
                    s(0)
                ),
                Dbl,
            ),
            _ => Sx::typed_null(Dbl),
        },
        _ => Sx::null(),
    }
}

// ---------------------------------------------------------------------------------------------
// Rust evaluator side.

fn to_str(v: &Value) -> Option<String> {
    match v {
        Value::Text(s) => Some(s.clone()),
        Value::Int64(n) => Some(n.to_string()),
        Value::UInt64(n) => Some(n.to_string()),
        Value::Double(d) => Some(double_text(*d)),
        Value::Bool(true) => Some("True".into()),
        Value::Bool(false) => Some("False".into()),
        _ => None,
    }
}

/// `CAST(double AS VARCHAR)`-compatible text for ordinary magnitudes.
pub fn double_text(d: f64) -> String {
    if d.is_nan() {
        return "NaN".into();
    }
    if d.is_infinite() {
        return if d > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    let s = format!("{d}");
    if s.contains('.') { s } else { format!("{s}.0") }
}

fn int(v: &Value) -> Option<i64> {
    match v {
        Value::Int64(n) => Some(*n),
        _ => None,
    }
}

fn tk(v: &Value) -> Option<i64> {
    match v {
        Value::Ticks(t) => Some(t.0),
        _ => None,
    }
}

fn text(v: &Value) -> Option<&str> {
    match v {
        Value::Text(s) => Some(s),
        _ => None,
    }
}

pub fn num_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Int64(n) => Some(*n as f64),
        Value::UInt64(n) => Some(*n as f64),
        Value::Double(d) => Some(*d),
        _ => None,
    }
}

fn ticks(t: i64) -> Value {
    Value::Ticks(Ticks(t))
}

fn rng(t: Option<i64>) -> Value {
    match t {
        Some(t) if in_range(t) => ticks(t),
        _ => Value::Null,
    }
}

fn opt_int(n: Option<i64>) -> Value {
    n.map_or(Value::Null, Value::Int64)
}

fn chars_len(s: &str) -> i64 {
    s.chars().count() as i64
}

fn char_substr(s: &str, from0: i64, len: Option<i64>) -> String {
    let from0 = from0.max(0) as usize;
    let it = s.chars().skip(from0);
    match len {
        Some(l) => it.take(l.max(0) as usize).collect(),
        None => it.collect(),
    }
}

pub fn round_digits(d: f64, digits: i64) -> f64 {
    if digits == 0 {
        return d.round_ties_even();
    }
    let p = 10f64.powi(digits.clamp(-300, 300) as i32);
    let r = (d * p).round_ties_even() / p;
    if r.is_finite() { r } else { d }
}

/// Evaluates a function call on already-evaluated arguments. `name` is lower-cased.
pub fn eval_call(name: &str, a: &[Value], clock: &Clock) -> Value {
    let n = a.len();
    let null = Value::Null;
    // NULL in means NULL out, except for these.
    if !matches!(name, "concat" | "isnullorempty" | "tostr")
        && a.iter().any(|v| matches!(v, Value::Null))
    {
        return Value::Null;
    }
    match (name, n) {
        ("contains", 2) | ("startswith", 2) | ("endswith", 2) => match (text(&a[0]), text(&a[1])) {
            (Some(x), Some(y)) => {
                let (x, y) = (fold::fold(x), fold::fold(y));
                Value::Bool(match name {
                    "contains" => x.contains(&y),
                    "startswith" => x.starts_with(&y),
                    _ => x.ends_with(&y),
                })
            }
            _ => null,
        },
        ("exactin", k) if k >= 2 => match text(&a[0]) {
            Some(x) => Value::Bool(a[1..].iter().any(|v| text(v) == Some(x))),
            None => null,
        },
        ("len", 1) => text(&a[0]).map_or(null, |s| Value::Int64(chars_len(s))),
        ("lower", 1) => text(&a[0]).map_or(null, |s| Value::Text(casing::to_lower(s))),
        ("upper", 1) => text(&a[0]).map_or(null, |s| Value::Text(casing::to_upper(s))),
        ("substring", 2) => match (text(&a[0]), int(&a[1])) {
            (Some(s), Some(st)) => Value::Text(char_substr(s, st, None)),
            _ => null,
        },
        ("substring", 3) => match (text(&a[0]), int(&a[1]), int(&a[2])) {
            (Some(s), Some(st), Some(l)) => Value::Text(char_substr(s, st, Some(l))),
            _ => null,
        },
        ("trim", 1) => text(&a[0]).map_or(null, |s| {
            Value::Text(s.trim_matches(&TRIM_CHARS[..]).to_string())
        }),
        ("concat", _) if n >= 1 => {
            Value::Text(a.iter().map(|v| to_str(v).unwrap_or_default()).collect())
        }
        ("replace", 3) => match (text(&a[0]), text(&a[1]), text(&a[2])) {
            (Some(s), Some(f), Some(r)) => Value::Text(if f.is_empty() {
                s.to_string()
            } else {
                s.replace(f, r)
            }),
            _ => null,
        },
        ("charindex", 2) | ("charindex", 3) => {
            let (Some(f), Some(s)) = (text(&a[0]), text(&a[1])) else {
                return null;
            };
            let start = if n == 3 {
                match int(&a[2]) {
                    Some(v) => v,
                    None => return null,
                }
            } else {
                0
            };
            let len = chars_len(s);
            if start < 0 || start > len {
                return Value::Int64(-1);
            }
            let hay: Vec<char> = fold::fold(s).chars().collect();
            let pat: Vec<char> = fold::fold(f).chars().collect();
            let from = start as usize;
            if pat.is_empty() {
                return Value::Int64(start);
            }
            let found = (from..hay.len().saturating_sub(pat.len() - 1))
                .find(|&i| hay[i..i + pat.len()] == pat[..]);
            Value::Int64(found.map_or(-1, |i| i as i64))
        }
        ("padleft" | "padright", 2 | 3) => {
            let (Some(s), Some(w)) = (text(&a[0]), int(&a[1])) else {
                return null;
            };
            let pad = if n == 3 {
                match text(&a[2]) {
                    Some(p) => p.to_string(),
                    None => return null,
                }
            } else {
                " ".to_string()
            };
            let len = chars_len(s);
            if len >= w {
                return Value::Text(s.to_string());
            }
            if chars_len(&pad) != 1 {
                return null;
            }
            let fill: String =
                std::iter::repeat_n(pad.chars().next().unwrap(), (w - len) as usize).collect();
            Value::Text(if name == "padleft" {
                format!("{fill}{s}")
            } else {
                format!("{s}{fill}")
            })
        }
        ("insert", 3) => match (text(&a[0]), int(&a[1]), text(&a[2])) {
            (Some(s), Some(st), Some(v)) if (0..=chars_len(s)).contains(&st) => {
                Value::Text(format!(
                    "{}{}{}",
                    char_substr(s, 0, Some(st)),
                    v,
                    char_substr(s, st, None)
                ))
            }
            _ => null,
        },
        ("remove", 2) => match (text(&a[0]), int(&a[1])) {
            (Some(s), Some(st)) if (0..=chars_len(s)).contains(&st) => {
                Value::Text(char_substr(s, 0, Some(st)))
            }
            _ => null,
        },
        ("remove", 3) => match (text(&a[0]), int(&a[1]), int(&a[2])) {
            (Some(s), Some(st), Some(c)) if (0..=chars_len(s)).contains(&st) && c >= 0 => {
                match st.checked_add(c) {
                    Some(end) => Value::Text(format!(
                        "{}{}",
                        char_substr(s, 0, Some(st)),
                        char_substr(s, end, None)
                    )),
                    None => null,
                }
            }
            _ => null,
        },
        ("reverse", 1) => text(&a[0]).map_or(null, |s| Value::Text(s.chars().rev().collect())),
        ("tostr", 1) => to_str(&a[0]).map_or(null, Value::Text),
        ("isnullorempty", 1) => Value::Bool(match &a[0] {
            Value::Null => true,
            Value::Text(s) => s.is_empty(),
            _ => false,
        }),
        // Dates.
        ("getdate", 1) => {
            tk(&a[0]).map_or(null, |t| ticks(t.div_euclid(TICKS_PER_DAY) * TICKS_PER_DAY))
        }
        ("gettimeofday", 1) => {
            tk(&a[0]).map_or(null, |t| Value::Duration(t.rem_euclid(TICKS_PER_DAY)))
        }
        ("getyear", 1) => tk(&a[0])
            .and_then(ymd)
            .map_or(null, |(y, _, _)| Value::Int64(y)),
        ("getmonth", 1) => tk(&a[0])
            .and_then(ymd)
            .map_or(null, |(_, m, _)| Value::Int64(m)),
        ("getday", 1) => tk(&a[0])
            .and_then(ymd)
            .map_or(null, |(_, _, d)| Value::Int64(d)),
        ("getdayofyear", 1) => opt_int(tk(&a[0]).and_then(day_of_year)),
        ("gethour", 1) => tk(&a[0]).map_or(null, |t| {
            Value::Int64(t.div_euclid(TICKS_PER_HOUR).rem_euclid(24))
        }),
        ("getminute", 1) => tk(&a[0]).map_or(null, |t| {
            Value::Int64(t.div_euclid(TICKS_PER_MINUTE).rem_euclid(60))
        }),
        ("getsecond", 1) => tk(&a[0]).map_or(null, |t| {
            Value::Int64(t.div_euclid(TICKS_PER_SECOND).rem_euclid(60))
        }),
        ("getmillisecond", 1) => tk(&a[0]).map_or(null, |t| {
            Value::Int64(t.div_euclid(TICKS_PER_MS).rem_euclid(1000))
        }),
        ("getdayofweek", 1) => tk(&a[0]).map_or(null, |t| {
            Value::Int64((t.div_euclid(TICKS_PER_DAY) + 1).rem_euclid(7))
        }),
        (
            "adddays" | "addhours" | "addminutes" | "addseconds" | "addmilliseconds" | "addticks",
            2,
        ) => {
            let (Some(t), Some(k)) = (tk(&a[0]), int(&a[1])) else {
                return null;
            };
            let unit = match name {
                "adddays" => TICKS_PER_DAY,
                "addhours" => TICKS_PER_HOUR,
                "addminutes" => TICKS_PER_MINUTE,
                "addseconds" => TICKS_PER_SECOND,
                "addmilliseconds" => TICKS_PER_MS,
                _ => 1,
            };
            rng(k.checked_mul(unit).and_then(|d| t.checked_add(d)))
        }
        ("addmonths" | "addyears", 2) => {
            let (Some(t), Some(k)) = (tk(&a[0]), int(&a[1])) else {
                return null;
            };
            let months = if name == "addyears" {
                if k.abs() > 10_000 {
                    return null;
                }
                k * 12
            } else {
                k
            };
            add_months(t, months).map_or(null, ticks)
        }
        ("datediffyear", 2) => match (tk(&a[0]).and_then(ymd), tk(&a[1]).and_then(ymd)) {
            (Some(x), Some(y)) => Value::Int64(y.0 - x.0),
            _ => null,
        },
        ("datediffmonth", 2) => match (tk(&a[0]).and_then(ymd), tk(&a[1]).and_then(ymd)) {
            (Some(x), Some(y)) => Value::Int64((y.0 - x.0) * 12 + y.1 - x.1),
            _ => null,
        },
        (
            "datediffday"
            | "datediffhour"
            | "datediffminute"
            | "datediffsecond"
            | "datediffmillisecond",
            2,
        ) => {
            let (Some(x), Some(y)) = (tk(&a[0]), tk(&a[1])) else {
                return null;
            };
            let unit = match name {
                "datediffday" => TICKS_PER_DAY,
                "datediffhour" => TICKS_PER_HOUR,
                "datediffminute" => TICKS_PER_MINUTE,
                "datediffsecond" => TICKS_PER_SECOND,
                _ => TICKS_PER_MS,
            };
            Value::Int64(y.div_euclid(unit) - x.div_euclid(unit))
        }
        ("datedifftick", 2) => match (tk(&a[0]), tk(&a[1])) {
            (Some(x), Some(y)) => opt_int(y.checked_sub(x)),
            _ => null,
        },
        ("issameday", 2) => match (tk(&a[0]), tk(&a[1])) {
            (Some(x), Some(y)) => {
                Value::Bool(x.div_euclid(TICKS_PER_DAY) == y.div_euclid(TICKS_PER_DAY))
            }
            _ => null,
        },
        ("indaterange", 3) => match (tk(&a[0]), tk(&a[1]), tk(&a[2])) {
            (Some(t), Some(lo), Some(hi)) => Value::Bool(t >= lo && t < hi),
            _ => null,
        },
        ("today" | "localdatetimetoday", 0) => ticks(today(clock)),
        ("localdatetimeyesterday", 0) => ticks(today(clock) - TICKS_PER_DAY),
        ("now" | "utcnow", 0) => ticks(clock.now_ticks),
        ("isthisweek" | "isthismonth" | "isthisyear" | "islastmonth" | "islastyear", 1) => {
            let Some(t) = tk(&a[0]) else { return null };
            let (lo, hi) = match name {
                "isthisweek" => week_range(clock),
                "isthismonth" => month_range(clock, 0),
                "isthisyear" => year_range(clock, 0),
                "islastmonth" => month_range(clock, -1),
                _ => year_range(clock, -1),
            };
            Value::Bool(t >= lo && t < hi)
        }
        (m, 1) if MONTHS.contains(&m) => match tk(&a[0]).and_then(ymd) {
            Some((_, mo, _)) => {
                Value::Bool(mo as usize == MONTHS.iter().position(|v| *v == m).unwrap() + 1)
            }
            None => null,
        },
        // Math.
        ("abs", 1) => match &a[0] {
            Value::Int64(v) => opt_int(v.checked_abs()),
            Value::UInt64(_) => a[0].clone(),
            Value::Double(d) => Value::Double(d.abs()),
            _ => null,
        },
        ("round", 1 | 2) => {
            let digits = if n == 2 {
                match int(&a[1]) {
                    Some(d) => d,
                    None => return null,
                }
            } else {
                0
            };
            match &a[0] {
                Value::Double(d) => Value::Double(round_digits(*d, digits)),
                Value::Int64(_) | Value::UInt64(_) => a[0].clone(),
                _ => null,
            }
        }
        ("floor" | "ceiling", 1) => match &a[0] {
            Value::Double(d) => Value::Double(if name == "floor" { d.floor() } else { d.ceil() }),
            Value::Int64(_) | Value::UInt64(_) => a[0].clone(),
            _ => null,
        },
        ("power", 2) => match (num_f64(&a[0]), num_f64(&a[1])) {
            (Some(x), Some(y)) => {
                let r = x.powf(y);
                // DuckDB's pow returns NaN or infinity here rather than raising; so do we.
                Value::Double(r)
            }
            _ => null,
        },
        ("sqr", 1) => match num_f64(&a[0]) {
            Some(x) if x >= 0.0 => Value::Double(x.sqrt()),
            _ => null,
        },
        ("toint" | "tolong", 1) => match &a[0] {
            Value::Int64(v) | Value::Duration(v) => Value::Int64(*v),
            Value::Ticks(t) => Value::Int64(t.0),
            Value::UInt64(v) => i64::try_from(*v).map_or(null, Value::Int64),
            Value::Double(d) => {
                let r = d.round_ties_even();
                if r.is_finite() && (-TWO_63..TWO_63).contains(&r) {
                    Value::Int64(r as i64)
                } else {
                    null
                }
            }
            Value::Bool(b) => Value::Int64(*b as i64),
            Value::Text(s) => {
                let t = s.trim_matches(&TRIM_CHARS[..]);
                let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
                if (1..=18).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) {
                    t.parse::<i64>().map_or(null, Value::Int64)
                } else {
                    null
                }
            }
            _ => null,
        },
        ("todouble" | "todecimal", 1) => match &a[0] {
            Value::Double(d) => Value::Double(*d),
            Value::Int64(v) => Value::Double(*v as f64),
            Value::UInt64(v) => Value::Double(*v as f64),
            Value::Bool(b) => Value::Double(*b as i64 as f64),
            Value::Text(s) => {
                let t = s.trim_matches(&TRIM_CHARS[..]);
                let body = t.strip_prefix(['+', '-']).unwrap_or(t);
                let (ip, fp) = body
                    .split_once('.')
                    .map_or((body, None), |(i, f)| (i, Some(f)));
                let digits = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
                if digits(ip) && fp.is_none_or(digits) {
                    t.parse::<f64>().map_or(null, Value::Double)
                } else {
                    null
                }
            }
            _ => null,
        },
        _ => null,
    }
}
