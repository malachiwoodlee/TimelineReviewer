//! `cargo xtask gen-wintz` (the time zone notes): Windows-shaped time zone
//! rules from IANA tzdata, keyed by Windows zone ID through CLDR.
//!
//! Inputs, all vendored: `third_party/tzdata` (a tzdata release, converted to rearguard form so
//! DST saves are positive, as Windows models them) and `third_party/cldr` (`windowsZones.xml`
//! and `bcp47/timezone.xml`). The rules come from the golden IANA zone of each Windows zone
//! (CLDR territory 001). The generator compiles the tzdata with the host's `zic` into TZif and
//! reads the transitions and the POSIX footer from that, so the rule parser stays out of this
//! file. Output is deterministic: sorted, no clock, no absolute paths.

mod anchor;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const OUT: &str = "crates/core/src/wintz_data.rs";
const TZDATA: &str = "third_party/tzdata";
const CLDR: &str = "third_party/cldr";
const FILES: &[&str] = &[
    "africa",
    "antarctica",
    "asia",
    "australasia",
    "europe",
    "northamerica",
    "southamerica",
    "etcetera",
    "backward",
];
/// `zic -b fat` writes explicit transitions through 2037, then the footer rule takes over.
const LAST_EXPLICIT_YEAR: i64 = 2037;

// ---- calendar, on days since 1970-01-01 ----

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn dim(y: i64, m: i64) -> i64 {
    days_from_civil(
        if m == 12 { y + 1 } else { y },
        if m == 12 { 1 } else { m + 1 },
        1,
    ) - days_from_civil(y, m, 1)
}

/// Sunday = 0.
fn dow(days: i64) -> i64 {
    (days + 4).rem_euclid(7)
}

const DAY: i64 = 86_400;

// ---- Windows-shaped model ----

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tt {
    None,
    Fixed { m: i64, d: i64, tod: i64 },
    Float { m: i64, w: i64, dow: i64, tod: i64 },
}

/// The year-boundary marker: "the year begins (ends) in DST" (TIMEZONES.md section 2.2).
const MARKER: Tt = Tt::Fixed { m: 1, d: 1, tod: 0 };

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Entry {
    delta_min: i64,
    base_min: i64,
    start: Tt,
    end: Tt,
}

/// `TransitionTimeToDateTime` as seconds of wall time since 1970-01-01.
fn tt_wall(year: i64, tt: Tt) -> i64 {
    match tt {
        Tt::None => 0,
        Tt::Fixed { m, d, tod } => days_from_civil(year, m, d.min(dim(year, m))) * DAY + tod,
        Tt::Float {
            m,
            w,
            dow: want,
            tod,
        } => {
            if w <= 4 {
                let first = days_from_civil(year, m, 1);
                let mut delta = want - dow(first);
                if delta < 0 {
                    delta += 7;
                }
                (first + delta + 7 * (w - 1)) * DAY + tod
            } else {
                let last = days_from_civil(year, m, dim(year, m));
                let mut delta = dow(last) - want;
                if delta < 0 {
                    delta += 7;
                }
                (last - delta) * DAY + tod
            }
        }
    }
}

// ---- TZif ----

#[derive(Debug)]
struct Tz {
    /// `(utoff seconds, isdst)`.
    types: Vec<(i64, bool)>,
    /// `(unix time, type index)`.
    trans: Vec<(i64, usize)>,
    footer: String,
}

fn be32(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize
}

fn parse_tzif(b: &[u8]) -> Result<Tz, String> {
    if b.len() < 44 || &b[0..4] != b"TZif" || b[4] < b'2' {
        return Err("not a TZif version 2+ file".into());
    }
    let counts = |h: usize| {
        (
            be32(b, h + 20),
            be32(b, h + 24),
            be32(b, h + 28),
            be32(b, h + 32),
            be32(b, h + 36),
            be32(b, h + 40),
        )
    };
    let (isut, isstd, leap, time, typ, chars) = counts(0);
    let v1 = time * 4 + time + typ * 6 + chars + leap * 8 + isstd + isut;
    let h2 = 44 + v1;
    let (isut, isstd, leap, time, typ, chars) = counts(h2);
    let mut p = h2 + 44;
    let mut trans = Vec::with_capacity(time);
    let times = p;
    p += time * 8;
    let idx = p;
    p += time;
    for i in 0..time {
        let t = i64::from_be_bytes(
            b[times + i * 8..times + i * 8 + 8]
                .try_into()
                .map_err(|_| "short")?,
        );
        trans.push((t, b[idx + i] as usize));
    }
    let mut types = Vec::with_capacity(typ);
    for i in 0..typ {
        let at = p + i * 6;
        let off = i32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        types.push((i64::from(off), b[at + 4] != 0));
    }
    p += typ * 6 + chars + leap * 12 + isstd + isut;
    let footer = String::from_utf8_lossy(&b[p..])
        .trim_matches('\n')
        .to_string();
    Ok(Tz {
        types,
        trans,
        footer,
    })
}

impl Tz {
    /// Type in effect at a unix time (type 0 before the first transition).
    fn type_at(&self, t: i64) -> usize {
        let i = self.trans.partition_point(|(tt, _)| *tt <= t);
        if i == 0 { 0 } else { self.trans[i - 1].1 }
    }

    /// The standard offset next to a type. A standard type is its own; a DST type takes the
    /// nearest standard type before it, then after it. `pos` is the index of the transition
    /// that made `ty` current (`None` for the initial type).
    fn std_of(&self, ty: usize, pos: Option<usize>) -> i64 {
        let (off, dst) = self.types[ty];
        if !dst {
            return off;
        }
        let at = pos.unwrap_or(0);
        for j in (0..at).rev() {
            let (o, d) = self.types[self.trans[j].1];
            if !d {
                return o;
            }
        }
        for j in pos.map_or(0, |p| p + 1)..self.trans.len() {
            let (o, d) = self.types[self.trans[j].1];
            if !d {
                return o;
            }
        }
        off - 3600
    }
}

// ---- POSIX footer ----

#[derive(Debug)]
struct Foot {
    /// Standard offset, seconds east.
    std: i64,
    /// DST offset, seconds east, and the start and end rules.
    dst: Option<(i64, Tt, Tt)>,
}

fn parse_footer(s: &str) -> Option<Foot> {
    let b = s.as_bytes();
    let mut i = 0;
    fn name(b: &[u8], i: &mut usize) -> Option<()> {
        if *b.get(*i)? == b'<' {
            while *b.get(*i)? != b'>' {
                *i += 1;
            }
            *i += 1;
        } else {
            let s = *i;
            while b.get(*i).is_some_and(u8::is_ascii_alphabetic) {
                *i += 1;
            }
            if *i == s {
                return None;
            }
        }
        Some(())
    }
    // `[+-]h[:m[:s]]`, as seconds (POSIX: positive is west of Greenwich).
    fn time(b: &[u8], i: &mut usize) -> Option<i64> {
        let mut sign = 1;
        match b.get(*i) {
            Some(b'-') => {
                sign = -1;
                *i += 1;
            }
            Some(b'+') => *i += 1,
            _ => {}
        }
        let mut parts = [0_i64; 3];
        for (n, part) in parts.iter_mut().enumerate() {
            let s = *i;
            while b.get(*i).is_some_and(u8::is_ascii_digit) {
                *i += 1;
            }
            if *i == s {
                return None;
            }
            *part = std::str::from_utf8(&b[s..*i]).ok()?.parse().ok()?;
            if n < 2 && b.get(*i) == Some(&b':') {
                *i += 1;
            } else {
                break;
            }
        }
        Some(sign * (parts[0] * 3600 + parts[1] * 60 + parts[2]))
    }
    fn rule(b: &[u8], i: &mut usize) -> Option<Tt> {
        if *b.get(*i)? != b'M' {
            return None;
        }
        *i += 1;
        let mut nums = [0_i64; 3];
        for (n, v) in nums.iter_mut().enumerate() {
            let s = *i;
            while b.get(*i).is_some_and(u8::is_ascii_digit) {
                *i += 1;
            }
            *v = std::str::from_utf8(&b[s..*i]).ok()?.parse().ok()?;
            if n < 2 {
                if *b.get(*i)? != b'.' {
                    return None;
                }
                *i += 1;
            }
        }
        let tod = if b.get(*i) == Some(&b'/') {
            *i += 1;
            time(b, i)?
        } else {
            7200
        };
        Some(Tt::Float {
            m: nums[0],
            w: nums[1],
            dow: nums[2],
            tod,
        })
    }
    name(b, &mut i)?;
    let std = -time(b, &mut i)?;
    if i >= b.len() {
        return Some(Foot { std, dst: None });
    }
    name(b, &mut i)?;
    let dst = if matches!(b.get(i), Some(b',') | None) {
        std + 3600
    } else {
        -time(b, &mut i)?
    };
    if b.get(i) != Some(&b',') {
        return None;
    }
    i += 1;
    let start = rule(b, &mut i)?;
    if b.get(i) != Some(&b',') {
        return None;
    }
    i += 1;
    let end = rule(b, &mut i)?;
    Some(Foot {
        std,
        dst: Some((dst, start, end)),
    })
}

// ---- per-year classification ----

#[derive(Clone, Copy, Debug)]
enum Raw {
    NoDst {
        offset: i64,
    },
    /// `on_wall` is on the standard clock, `off_wall` on the daylight clock.
    Pair {
        std: i64,
        dst: i64,
        on_wall: i64,
        off_wall: i64,
    },
    OnlyOn {
        std: i64,
        dst: i64,
        on_wall: i64,
    },
    OnlyOff {
        std: i64,
        dst: i64,
        off_wall: i64,
    },
    /// A standard-offset change: `o1` to `o2`, at `wall_old` on the old clock.
    Shift {
        o1: i64,
        o2: i64,
        wall_old: i64,
    },
}

struct Ev {
    t: i64,
    before: (i64, bool),
    after: (i64, bool),
    std_before: i64,
    std_after: i64,
}

/// Classifies the transitions that fall in local year `y`. The flag is true when the year has
/// more transitions than a Windows rule can hold and the result is a best fit.
fn classify(tz: &Tz, y: i64) -> (Raw, bool) {
    let mut evs = Vec::new();
    for (i, &(t, ty)) in tz.trans.iter().enumerate() {
        let (before, std_before) = if i == 0 {
            (tz.types[0], tz.std_of(0, None))
        } else {
            (
                tz.types[tz.trans[i - 1].1],
                tz.std_of(tz.trans[i - 1].1, Some(i - 1)),
            )
        };
        let after = tz.types[ty];
        if before == after {
            continue;
        }
        let (year, _, _) = civil_from_days((t + before.0).div_euclid(DAY));
        if year == y {
            evs.push(Ev {
                t,
                before,
                after,
                std_before,
                std_after: tz.std_of(ty, Some(i)),
            });
        }
    }
    let toggle = |e: &Ev| e.before.1 != e.after.1;
    let on_ev = |e: &Ev| Raw::OnlyOn {
        std: e.std_before,
        dst: e.after.0,
        on_wall: e.t + e.std_before,
    };
    let off_ev = |e: &Ev| Raw::OnlyOff {
        std: e.std_after,
        dst: e.before.0,
        off_wall: e.t + e.before.0,
    };
    match evs.len() {
        0 => {
            let t = days_from_civil(y, 1, 1) * DAY;
            (
                Raw::NoDst {
                    offset: tz.types[tz.type_at(t)].0,
                },
                false,
            )
        }
        1 => {
            let e = &evs[0];
            if toggle(e) {
                (if e.after.1 { on_ev(e) } else { off_ev(e) }, false)
            } else {
                (
                    Raw::Shift {
                        o1: e.before.0,
                        o2: e.after.0,
                        wall_old: e.t + e.before.0,
                    },
                    false,
                )
            }
        }
        n => {
            let on = evs.iter().find(|e| toggle(e) && e.after.1);
            let off = evs.iter().rev().find(|e| toggle(e) && !e.after.1);
            let clean = n == 2
                && on.is_some()
                && off.is_some()
                && on.map(|e| e.std_before) == off.map(|e| e.std_after);
            let raw = match (on, off) {
                (Some(a), Some(b)) => Raw::Pair {
                    std: a.std_before,
                    dst: a.after.0,
                    on_wall: a.t + a.std_before,
                    off_wall: b.t + b.before.0,
                },
                (Some(a), None) => on_ev(a),
                (None, Some(b)) => off_ev(b),
                (None, None) => {
                    let e = &evs[0];
                    Raw::Shift {
                        o1: e.before.0,
                        o2: e.after.0,
                        wall_old: e.t + e.before.0,
                    }
                }
            };
            (raw, !clean)
        }
    }
}

impl Raw {
    fn on_wall(&self) -> Option<i64> {
        match *self {
            Raw::Pair { on_wall, .. } | Raw::OnlyOn { on_wall, .. } => Some(on_wall),
            _ => None,
        }
    }

    fn off_wall(&self) -> Option<i64> {
        match *self {
            Raw::Pair { off_wall, .. } | Raw::OnlyOff { off_wall, .. } => Some(off_wall),
            Raw::Shift { wall_old, .. } => Some(wall_old),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Start,
    End,
}

/// The transition rule for a wall time in year `y`. A footer rule that reproduces the wall time
/// wins. Otherwise a floating "nth weekday" rule, unless the same slot in the neighboring years
/// lands on a different weekday (a fixed date).
fn shape(wall: i64, y: i64, role: Role, foot: Option<Tt>, raws: &BTreeMap<i64, Raw>) -> Tt {
    if let Some(f) = foot {
        let Tt::Float { tod, .. } = f else {
            unreachable!()
        };
        if (0..DAY).contains(&tod) && tt_wall(y, f) == wall {
            return f;
        }
    }
    let days = wall.div_euclid(DAY);
    let tod = wall.rem_euclid(DAY);
    let (_, m, d) = civil_from_days(days);
    let (yy, _, _) = civil_from_days(days);
    let my_dow = dow(days);
    let slot = |r: &Raw| match role {
        Role::Start => r.on_wall(),
        Role::End => r.off_wall(),
    };
    let mut same_month = 0;
    let mut same_dow = 0;
    for ny in [y - 1, y + 1] {
        if let Some(w) = raws.get(&ny).and_then(slot) {
            let nd = w.div_euclid(DAY);
            if civil_from_days(nd).1 == m {
                same_month += 1;
                if dow(nd) == my_dow {
                    same_dow += 1;
                }
            }
        }
    }
    if same_month > 0 && same_dow < same_month {
        return Tt::Fixed { m, d, tod };
    }
    let w = if d + 7 > dim(yy, m) {
        5
    } else {
        (d - 1) / 7 + 1
    };
    Tt::Float {
        m,
        w,
        dow: my_dow,
        tod,
    }
}

fn entry_of(raw: Raw, y: i64, base: i64, foot: Option<&Foot>, raws: &BTreeMap<i64, Raw>) -> Entry {
    let (f_start, f_end) = match foot.and_then(|f| f.dst) {
        Some((_, s, e)) => (Some(s), Some(e)),
        None => (None, None),
    };
    let min = |secs: i64| secs / 60;
    match raw {
        Raw::NoDst { offset } => Entry {
            delta_min: 0,
            base_min: min(offset - base),
            start: Tt::None,
            end: Tt::None,
        },
        Raw::Pair {
            std,
            dst,
            on_wall,
            off_wall,
        } => Entry {
            delta_min: min(dst - std),
            base_min: min(std - base),
            start: shape(on_wall, y, Role::Start, f_start, raws),
            end: shape(off_wall, y, Role::End, f_end, raws),
        },
        Raw::OnlyOn { std, dst, on_wall } => Entry {
            delta_min: min(dst - std),
            base_min: min(std - base),
            start: shape(on_wall, y, Role::Start, f_start, raws),
            end: MARKER,
        },
        Raw::OnlyOff { std, dst, off_wall } => Entry {
            delta_min: min(dst - std),
            base_min: min(std - base),
            start: MARKER,
            end: shape(off_wall, y, Role::End, f_end, raws),
        },
        Raw::Shift { o1, o2, wall_old } => Entry {
            delta_min: min(o1 - o2),
            base_min: min(o2 - base),
            start: MARKER,
            end: shape(wall_old, y, Role::End, None, raws),
        },
    }
}

/// Rule spans for one zone: `(first year, last year, entry)`, merged, first year 0 for
/// `MinValue` and last year 0 for `MaxValue`.
struct Spans {
    base_secs: i64,
    spans: Vec<(i64, i64, Entry)>,
    weird: bool,
}

fn build_spans(tz: &Tz, anchor: i64) -> Spans {
    let foot = parse_footer(&tz.footer);
    let base = foot.as_ref().map_or_else(
        || {
            tz.trans
                .iter()
                .rev()
                .map(|(_, ty)| tz.types[*ty])
                .find(|(_, d)| !d)
                .map_or(tz.types[0].0, |(o, _)| o)
        },
        |f| f.std,
    );
    let mut raws = BTreeMap::new();
    let mut weird = false;
    // One year before the anchor and after the last, so the neighbor test has both sides.
    for y in (anchor - 1)..=(LAST_EXPLICIT_YEAR + 1) {
        let (r, w) = classify(tz, y);
        if (anchor..=LAST_EXPLICIT_YEAR).contains(&y) {
            weird |= w;
        }
        raws.insert(y, r);
    }
    let mut entries: Vec<(i64, Entry)> = (anchor..=LAST_EXPLICIT_YEAR)
        .map(|y| (y, entry_of(raws[&y], y, base, foot.as_ref(), &raws)))
        .collect();
    // From the year after the last explicit transition on, the footer rule runs forever. A
    // footer time outside one day (Israel's "26:00") can't be one rule, so the last explicit
    // year's shape stretches instead.
    let last = entries.last().map(|(_, e)| *e);
    let tail = match foot.as_ref().and_then(|f| f.dst.map(|d| (f.std, d))) {
        Some((std, (dst, s, e)))
            if matches!((s, e), (Tt::Float { tod: a, .. }, Tt::Float { tod: b, .. })
                if (0..DAY).contains(&a) && (0..DAY).contains(&b)) =>
        {
            Some(Entry {
                delta_min: (dst - std) / 60,
                base_min: (std - base) / 60,
                start: s,
                end: e,
            })
        }
        Some(_) => last,
        None => foot.as_ref().map(|f| Entry {
            delta_min: 0,
            base_min: (f.std - base) / 60,
            start: Tt::None,
            end: Tt::None,
        }),
    };
    if let Some(t) = tail {
        entries.push((LAST_EXPLICIT_YEAR + 1, t));
    }
    let mut spans: Vec<(i64, i64, Entry)> = Vec::new();
    for (y, e) in entries {
        match spans.last_mut() {
            Some((_, last_year, prev)) if *prev == e => *last_year = y,
            _ => spans.push((y, y, e)),
        }
    }
    if let Some(first) = spans.first_mut() {
        first.0 = 0;
    }
    if let Some(last) = spans.last_mut() {
        last.1 = 0;
    }
    // A zone with no rules at all and the base offset needs no span.
    if spans.len() == 1
        && spans[0].2
            == (Entry {
                delta_min: 0,
                base_min: 0,
                start: Tt::None,
                end: Tt::None,
            })
    {
        spans.clear();
    }
    Spans {
        base_secs: base,
        spans,
        weird,
    }
}

// ---- CLDR ----

struct Cldr {
    /// Windows ID to golden IANA zone (territory 001).
    golden: BTreeMap<String, String>,
    /// IANA name to Windows ID, with every alias.
    iana: BTreeMap<String, String>,
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let pat = format!("{name}=\"");
    let s = tag.find(&pat)? + pat.len();
    let e = tag[s..].find('"')?;
    Some(&tag[s..s + e])
}

fn parse_cldr(windows_zones: &str, bcp47: &str, backward: &str) -> Cldr {
    let mut golden = BTreeMap::new();
    let mut iana: BTreeMap<String, String> = BTreeMap::new();
    let mut rows: Vec<(String, String, String)> = Vec::new();
    for chunk in windows_zones.split("<mapZone").skip(1) {
        let tag = chunk.split("/>").next().unwrap_or("");
        if let (Some(w), Some(t), Some(ty)) = (
            attr(tag, "other"),
            attr(tag, "territory"),
            attr(tag, "type"),
        ) {
            rows.push((w.to_string(), t.to_string(), ty.to_string()));
        }
    }
    // Territory 001 first, so the golden zone wins a name that several territories list.
    for pass in [true, false] {
        for (w, t, ty) in &rows {
            if (t == "001") != pass {
                continue;
            }
            if pass {
                golden.insert(w.clone(), ty.split(' ').next().unwrap_or("").to_string());
            }
            for name in ty.split(' ') {
                iana.entry(name.to_string()).or_insert_with(|| w.clone());
            }
        }
    }
    // bcp47 alias groups: the first name is canonical, the rest are aliases of it.
    for chunk in bcp47.split("<type ").skip(1) {
        let tag = chunk.split('>').next().unwrap_or("");
        let Some(list) = attr(tag, "alias") else {
            continue;
        };
        let names: Vec<&str> = list.split(' ').collect();
        if let Some(w) = names.iter().find_map(|n| iana.get(*n).cloned()) {
            for n in names {
                iana.entry(n.to_string()).or_insert_with(|| w.clone());
            }
        }
    }
    // tzdata `backward` links (US/Eastern and friends) follow their target.
    for line in backward.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() >= 3
            && f[0] == "Link"
            && let Some(w) = iana.get(f[1]).cloned()
        {
            iana.entry(f[2].to_string()).or_insert(w);
        }
    }
    Cldr { golden, iana }
}

// ---- driver ----

fn run_cmd(cmd: &mut Command, what: &str) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("{what}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{what} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// Compiles the vendored tzdata (rearguard form) with `zic` into `dir/out`.
fn compile_tzdata(root: &Path, zic: &str, dir: &Path) -> Result<PathBuf, String> {
    let src = dir.join("src");
    let out = dir.join("out");
    std::fs::create_dir_all(&src).map_err(|e| e.to_string())?;
    let tzdata = root.join(TZDATA);
    for f in FILES {
        let o = Command::new("awk")
            .args(["-v", "DATAFORM=rearguard", "-f"])
            .arg(tzdata.join("ziguard.awk"))
            .arg(tzdata.join(f))
            .output()
            .map_err(|e| format!("awk: {e}"))?;
        if !o.status.success() {
            return Err(format!(
                "awk ziguard {f}: {}",
                String::from_utf8_lossy(&o.stderr)
            ));
        }
        std::fs::write(src.join(f), o.stdout).map_err(|e| e.to_string())?;
    }
    let mut cmd = Command::new(zic);
    cmd.args(["-b", "fat", "-d"]).arg(&out);
    for f in FILES {
        cmd.arg(src.join(f));
    }
    run_cmd(&mut cmd, zic)?;
    Ok(out)
}

fn tt_code(t: Tt) -> String {
    match t {
        Tt::None => "TransitionTime::NONE".to_string(),
        Tt::Fixed { m, d, tod } => format!("fixed({m}, {d}, {tod})"),
        Tt::Float { m, w, dow, tod } => format!("floating({m}, {w}, {dow}, {tod})"),
    }
}

/// The generated source.
pub fn generate(root: &Path, zic: &str) -> Result<String, String> {
    let read = |p: &str| std::fs::read_to_string(root.join(p)).map_err(|e| format!("{p}: {e}"));
    let tz_version = read(&format!("{TZDATA}/version"))?.trim().to_string();
    let cldr_version = read(&format!("{CLDR}/VERSION"))?.trim().to_string();
    let cldr = parse_cldr(
        &read(&format!("{CLDR}/common/supplemental/windowsZones.xml"))?,
        &read(&format!("{CLDR}/common/bcp47/timezone.xml"))?,
        &read(&format!("{TZDATA}/backward"))?,
    );
    let dir = std::env::temp_dir().join(format!("wintz-gen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let out = compile_tzdata(root, zic, &dir);
    let result = out.and_then(|out| {
        let mut zones = String::new();
        let mut unrepresentable = BTreeSet::new();
        for (win, golden) in &cldr.golden {
            let bytes = std::fs::read(out.join(golden)).map_err(|e| format!("{win} ({golden}): {e}"))?;
            let tz = parse_tzif(&bytes).map_err(|e| format!("{win} ({golden}): {e}"))?;
            let sp = build_spans(&tz, anchor::anchor_year(win));
            if sp.weird {
                unrepresentable.insert(win.clone());
            }
            writeln!(zones, "    WinZone {{").unwrap();
            writeln!(zones, "        id: {win:?},").unwrap();
            writeln!(zones, "        base: secs({}),", sp.base_secs).unwrap();
            if sp.spans.is_empty() {
                writeln!(zones, "        rules: &[],").unwrap();
            } else {
                writeln!(zones, "        rules: &[").unwrap();
                for (a, b, e) in &sp.spans {
                    writeln!(
                        zones,
                        "            rule({a}, {b}, {}, {}, {}, {}),",
                        e.delta_min,
                        e.base_min,
                        tt_code(e.start),
                        tt_code(e.end)
                    )
                    .unwrap();
                }
                writeln!(zones, "        ],").unwrap();
            }
            writeln!(zones, "    }},").unwrap();
        }
        let mut s = String::new();
        writeln!(s, "// @generated by `cargo xtask gen-wintz`. Do not edit.").unwrap();
        writeln!(s, "//! Windows-shaped time zone rules (the time zone notes).").unwrap();
        writeln!(
            s,
            "//! Rules: IANA tzdata {tz_version} (public domain), rearguard form, from the golden zone of each Windows"
        )
        .unwrap();
        writeln!(
            s,
            "//! zone. Zone IDs and the IANA mapping: Unicode CLDR {cldr_version} (Unicode License v3)."
        )
        .unwrap();
        writeln!(s, "//! Anchor years: xtask/src/wintz_gen/anchor.rs.\n").unwrap();
        writeln!(s, "use crate::wintz::{{TransitionTime, WinZone, fixed, floating, rule, secs}};\n").unwrap();
        writeln!(s, "/// Sorted by Windows zone ID.").unwrap();
        writeln!(s, "#[rustfmt::skip]\npub static ZONES: &[WinZone] = &[\n{zones}];\n").unwrap();
        writeln!(
            s,
            "/// Windows zones with a year that has more transitions than one rule holds (Morocco's\n/// Ramadan suspension, for example). The rules are a best fit for those years.\n#[rustfmt::skip]\npub static UNREPRESENTABLE: &[&str] = &["
        )
        .unwrap();
        for w in &unrepresentable {
            writeln!(s, "    {w:?},").unwrap();
        }
        writeln!(s, "];\n").unwrap();
        writeln!(s, "/// IANA name (with CLDR and tzdata aliases) to Windows zone ID, sorted by IANA name.").unwrap();
        writeln!(s, "#[rustfmt::skip]\npub static IANA_TO_WINDOWS: &[(&str, &str)] = &[").unwrap();
        for (name, win) in &cldr.iana {
            if cldr.golden.contains_key(win) {
                writeln!(s, "    ({name:?}, {win:?}),").unwrap();
            }
        }
        writeln!(s, "];").unwrap();
        Ok(s)
    });
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// Writes `crates/core/src/wintz_data.rs`, or with `check` fails on any difference.
pub fn run(root: &Path, check: bool, zic: &str) -> Result<usize, String> {
    let text = generate(root, zic)?;
    let path = root.join(OUT);
    if check {
        let have = std::fs::read_to_string(&path).map_err(|e| format!("{OUT}: {e}"))?;
        if have != text {
            return Err(format!("{OUT} differs from the generated output"));
        }
    } else {
        std::fs::write(&path, &text).map_err(|e| format!("{OUT}: {e}"))?;
    }
    Ok(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for d in [-1, 0, 19_000, 20_000, -719_468] {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
        assert_eq!(dow(days_from_civil(2024, 3, 10)), 0);
    }

    #[test]
    fn footer_forms() {
        let f = parse_footer("EST5EDT,M3.2.0,M11.1.0").unwrap();
        assert_eq!(f.std, -18_000);
        let (dst, s, e) = f.dst.unwrap();
        assert_eq!(dst, -14_400);
        assert_eq!(
            s,
            Tt::Float {
                m: 3,
                w: 2,
                dow: 0,
                tod: 7200
            }
        );
        assert_eq!(
            e,
            Tt::Float {
                m: 11,
                w: 1,
                dow: 0,
                tod: 7200
            }
        );
        let f = parse_footer("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0").unwrap();
        assert_eq!(f.std, 37_800);
        assert_eq!(f.dst.unwrap().0, 39_600);
        let f = parse_footer("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        assert_eq!(
            f.dst.unwrap().2,
            Tt::Float {
                m: 10,
                w: 5,
                dow: 0,
                tod: 10_800
            }
        );
        let f = parse_footer("IST-5:30").unwrap();
        assert!(f.dst.is_none());
        assert_eq!(f.std, 19_800);
        assert!(parse_footer("IST-1GMT0,J10/25,J3/25").is_none());
    }

    #[test]
    fn floating_wall_times() {
        // 2024-03-10 is the second Sunday of March.
        let t = Tt::Float {
            m: 3,
            w: 2,
            dow: 0,
            tod: 7200,
        };
        assert_eq!(tt_wall(2024, t), days_from_civil(2024, 3, 10) * DAY + 7200);
        let last = Tt::Float {
            m: 10,
            w: 5,
            dow: 0,
            tod: 0,
        };
        assert_eq!(tt_wall(2024, last), days_from_civil(2024, 10, 27) * DAY);
    }
}
