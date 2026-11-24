//! The 68 test vectors of vectors, per zone, plus the fall-back
//! hour regression found in review. Inputs are `data/vec.txt` and expected outputs are
//! `data/vec.expected`, the output of the reference port `netwin.py` over the same
//! file, so the script and the Rust share one input. Every test pins its zone; none reads the
//! host's.

use timeline_reviewer_core::wintz::{
    self, DateTime, Kind, ParseFail, ParsedText, Styles, TICKS_PER_HOUR, TICKS_PER_MINUTE,
    TICKS_PER_SECOND, WinZone, ZoneSpec, ticks_of_date,
};

const VEC: &str = include_str!("data/vec.txt");
const EXPECTED: &str = include_str!("data/vec.expected");

fn zone_id(key: &str) -> &'static str {
    match key {
        "EST" => "Eastern Standard Time",
        "GMT" => "GMT Standard Time",
        "AUS" => "AUS Eastern Standard Time",
        "LHO" => "Lord Howe Standard Time",
        "IST" => "India Standard Time",
        "MST" => "US Mountain Standard Time",
        k => panic!("unknown zone key {k}"),
    }
}

fn ticks(text: &str) -> i64 {
    let y: i64 = text[0..4].parse().unwrap();
    let mo: i64 = text[5..7].parse().unwrap();
    let d: i64 = text[8..10].parse().unwrap();
    let h: i64 = text[11..13].parse().unwrap();
    let mi: i64 = text[14..16].parse().unwrap();
    let s: i64 = text[17..19].parse().unwrap();
    ticks_of_date(y, mo, d) + h * TICKS_PER_HOUR + mi * TICKS_PER_MINUTE + s * TICKS_PER_SECOND
}

fn fmt_ticks(t: i64) -> String {
    let (y, m, d) = wintz::ymd_of_days(t.div_euclid(wintz::TICKS_PER_DAY));
    let r = t.rem_euclid(wintz::TICKS_PER_DAY);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        r / TICKS_PER_HOUR,
        r % TICKS_PER_HOUR / TICKS_PER_MINUTE,
        r % TICKS_PER_MINUTE / TICKS_PER_SECOND
    )
}

fn kind_text(dt: DateTime) -> String {
    let k = match dt.kind.public() {
        Kind::Unspecified => "Unspecified",
        Kind::Utc => "Utc",
        _ => "Local",
    };
    if dt.is_ambiguous_daylight_saving_time() {
        format!("{k} amb")
    } else {
        k.to_string()
    }
}

/// The three offset-bearing displays of the table: `zzz` and `K`.
fn display(z: &WinZone, dt: DateTime) -> String {
    format!(
        "{} {} zzz={} K='{}'",
        fmt_ticks(dt.ticks),
        kind_text(dt),
        z.format_offset_z(dt, 3, false),
        z.format_k(dt)
    )
}

fn run_line(line: &str) -> (String, Option<String>) {
    let f: Vec<&str> = line.split('|').collect();
    let (zk, op, text, off, style) = (f[0], f[1], f[2], f[3], f[4]);
    let _pin = wintz::pin_thread(ZoneSpec::Windows(zone_id(zk)));
    let z = wintz::local();
    if op == "minutc" {
        let r = DateTime::MIN.to_universal_time(&z);
        return (format!("{} {}", r.ticks, kind_text(r)), None);
    }
    let styles = match style {
        "none" => Styles::NONE,
        "au" => Styles::ASSUME_UNIVERSAL,
        "adj" => Styles::ADJUST_TO_UNIVERSAL,
        "auadj" => Styles::ASSUME_UNIVERSAL | Styles::ADJUST_TO_UNIVERSAL,
        s => panic!("style {s}"),
    };
    let p = ParsedText {
        ticks: ticks(text),
        offset_minutes: (off != "-").then(|| off.parse().unwrap()),
        zulu: false,
        time_only: false,
    };
    let parsed = match z.adjust_parsed(p, styles) {
        Ok(d) => d,
        Err(ParseFail::DateOutOfRange) => return ("FAIL".into(), None),
        Err(e) => panic!("{e:?}"),
    };
    let result = if op.ends_with("_utc") {
        parsed.to_universal_time(&z)
    } else {
        parsed
    };
    (
        format!("{} {}", result.ticks, kind_text(result)),
        Some(display(&z, parsed)),
    )
}

/// Runs every vector of one zone key against the reference output; returns how many ran.
fn check_zone(key: &str) -> usize {
    let inputs: Vec<&str> = VEC
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let expected: Vec<&str> = EXPECTED.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(inputs.len(), expected.len());
    let (mut bad, mut n) = (Vec::new(), 0);
    for (inp, exp) in inputs.iter().zip(&expected) {
        let (line, rest) = exp.split_once(" => ").unwrap();
        assert_eq!(line, *inp, "vec.txt and vec.expected are out of step");
        if !inp.starts_with(&format!("{key}|")) {
            continue;
        }
        n += 1;
        let (result, shown) = run_line(inp);
        let want_result = if rest == "FAIL" {
            "FAIL".to_string()
        } else {
            rest.split(" [").next().unwrap().to_string()
        };
        let mut ok = result == want_result;
        if let (Some(shown), false) = (&shown, rest == "FAIL") {
            // `parsed=<wall> <kind> zzz=<zzz> K='<k>'`
            ok &= shown == rest.split(" parsed=").nth(1).unwrap();
        }
        if !ok {
            bad.push(format!("{inp}\n  got  {result} / {shown:?}\n  want {rest}"));
        }
    }
    assert!(
        bad.is_empty(),
        "{} vectors differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
    n
}

#[test]
fn vectors_us_eastern() {
    assert_eq!(check_zone("EST"), 36);
}

#[test]
fn vectors_gmt_standard() {
    assert_eq!(check_zone("GMT"), 7);
}

#[test]
fn vectors_aus_eastern() {
    assert_eq!(check_zone("AUS"), 11);
}

#[test]
fn vectors_lord_howe() {
    assert_eq!(check_zone("LHO"), 6);
}

#[test]
fn vectors_india() {
    assert_eq!(check_zone("IST"), 4);
}

#[test]
fn vectors_us_mountain() {
    assert_eq!(check_zone("MST"), 4);
}

/// Per zone, the table's headline results as literals (ticks from TIMEZONES.md section 4.2),
/// so a wrong `vec.expected` can't hide a wrong module.
#[test]
fn headline_values_per_zone() {
    let cases: &[(&str, &str, i64, &str)] = &[
        // Eastern: gap and fall-back hour are standard time for an Unspecified value.
        (
            "EST",
            "EST|none_utc|2024-03-10 02:30:00|-|none",
            638_456_526_000_000_000,
            "Utc",
        ),
        (
            "EST",
            "EST|none_utc|2024-11-03 01:30:00|-|none",
            638_662_122_000_000_000,
            "Utc",
        ),
        // 1850 is daylight time on Windows: the 2006 rule stretches back to MinValue.
        (
            "EST",
            "EST|none_utc|1850-06-01 12:00:00|-|none",
            583_618_752_000_000_000,
            "Utc",
        ),
        (
            "EST",
            "EST|minutc|0001-01-01 00:00:00|-|none",
            180_000_000_000,
            "Utc",
        ),
        (
            "EST",
            "EST|au_utc|0001-01-01 00:00:00|-|au",
            864_000_000_000,
            "Utc",
        ),
        (
            "GMT",
            "GMT|none_utc|2024-10-27 01:30:00|-|none",
            638_655_894_000_000_000,
            "Utc",
        ),
        ("GMT", "GMT|minutc|0001-01-01 00:00:00|-|none", 0, "Utc"),
        (
            "AUS",
            "AUS|none_utc|1601-01-01 00:00:00|-|none",
            504_910_836_000_000_000,
            "Utc",
        ),
        (
            "AUS",
            "AUS|none_utc|2024-04-07 02:30:00|-|none",
            638_480_178_000_000_000,
            "Utc",
        ),
        (
            "LHO",
            "LHO|none_utc|2024-04-07 01:45:00|-|none",
            638_480_133_000_000_000,
            "Utc",
        ),
        (
            "LHO",
            "LHO|au|2024-07-01 00:00:00|-|au",
            638_554_266_000_000_000,
            "Local",
        ),
        (
            "IST",
            "IST|none_utc|2024-07-01 10:00:00|-|none",
            638_554_050_000_000_000,
            "Utc",
        ),
        (
            "MST",
            "MST|none_utc|2024-03-10 02:30:00|-|none",
            638_456_598_000_000_000,
            "Utc",
        ),
        (
            "MST",
            "MST|minutc|0001-01-01 00:00:00|-|none",
            252_000_000_000,
            "Utc",
        ),
    ];
    for (_, line, t, kind) in cases {
        let (got, _) = run_line(line);
        assert_eq!(got, format!("{t} {kind}"), "{line}");
    }
}

#[test]
fn min_value_displays_the_zone_offset_with_no_kind_text() {
    for (id, zzz) in [
        ("Eastern Standard Time", "-05:00"),
        ("AUS Eastern Standard Time", "+11:00"),
        ("India Standard Time", "+05:30"),
        ("US Mountain Standard Time", "-07:00"),
        ("GMT Standard Time", "+00:00"),
    ] {
        let _p = wintz::pin_thread(ZoneSpec::Windows(id));
        let z = wintz::local();
        assert_eq!(z.format_offset_z(DateTime::MIN, 3, false), zzz, "{id}");
        assert_eq!(z.format_k(DateTime::MIN), "", "{id}");
    }
}

/// The review's bug: "2024-11-03T06:30Z" is a UTC text, and its ToUniversalTime is 06:30Z.
/// 06:30Z is 01:30 standard time in New York, which the repeated hour made ambiguous.
#[test]
fn utc_text_in_the_repeated_hour_round_trips() {
    let _p = wintz::pin_thread(ZoneSpec::Windows("Eastern Standard Time"));
    let z = wintz::local();
    let wall = ticks("2024-11-03 06:30:00");
    let p = ParsedText {
        ticks: wall,
        offset_minutes: Some(0),
        zulu: true,
        time_only: false,
    };
    for style in [Styles::NONE, Styles::ASSUME_UNIVERSAL] {
        let local = z.adjust_parsed(p, style).unwrap();
        assert_eq!(local.kind, Kind::Local);
        assert_eq!(local.ticks, ticks("2024-11-03 01:30:00"));
        assert_eq!(local.to_universal_time(&z).ticks, wall);
    }
    // The same text with no offset, as AssumeUniversal: the same instant.
    let bare = ParsedText {
        offset_minutes: None,
        zulu: false,
        ..p
    };
    let local = z.adjust_parsed(bare, Styles::ASSUME_UNIVERSAL).unwrap();
    assert_eq!(local.to_universal_time(&z).ticks, wall);
    // 05:30Z is the daylight copy: flagged, and it round-trips too.
    let early = ParsedText {
        ticks: ticks("2024-11-03 05:30:00"),
        ..bare
    };
    let local = z.adjust_parsed(early, Styles::ASSUME_UNIVERSAL).unwrap();
    assert_eq!(local.kind, Kind::LocalAmbiguousDst);
    assert_eq!(local.to_universal_time(&z).ticks, early.ticks);
    // Dropping the flag (as a stored tick count does) takes standard time: an hour late.
    let unflagged = DateTime::new(local.ticks, Kind::Unspecified);
    assert_eq!(unflagged.to_universal_time(&z).ticks, wall);
}

#[test]
fn to_local_time_treats_unspecified_as_utc_and_clamps() {
    let z = WinZone::by_id("Eastern Standard Time").unwrap();
    let u = DateTime::new(ticks("2024-07-01 12:00:00"), Kind::Unspecified).to_local_time(&z);
    assert_eq!(u.ticks, ticks("2024-07-01 08:00:00"));
    assert_eq!(u.kind, Kind::Local);
    // West of UTC the value at MinValue clamps to MinValue.
    assert_eq!(DateTime::MIN.to_local_time(&z).ticks, 0);
    let east = WinZone::by_id("AUS Eastern Standard Time").unwrap();
    let max = DateTime::new(wintz::MAX_TICKS, Kind::Utc).to_local_time(&east);
    assert_eq!(max.ticks, wintz::MAX_TICKS);
}

#[test]
fn a_time_only_text_takes_the_current_offset() {
    // 14:00 with no date, AssumeUniversal: the zone offset on the pinned "now" applies.
    let _p = wintz::pin_thread(ZoneSpec::Windows("Eastern Standard Time"));
    let z = wintz::local();
    let _n = wintz::pin_now(ticks("2024-07-15 12:00:00"));
    let p = ParsedText {
        ticks: 14 * TICKS_PER_HOUR,
        offset_minutes: None,
        zulu: false,
        time_only: true,
    };
    let d = z.adjust_parsed(p, Styles::ASSUME_UNIVERSAL).unwrap();
    assert_eq!(d.ticks, 10 * TICKS_PER_HOUR); // 14:00Z in July Eastern is 10:00
    let _n = wintz::pin_now(ticks("2024-01-15 12:00:00"));
    let d = z.adjust_parsed(p, Styles::ASSUME_UNIVERSAL).unwrap();
    assert_eq!(d.ticks, 9 * TICKS_PER_HOUR);
}

#[test]
fn every_zone_in_the_table_resolves_and_the_tables_are_sorted() {
    assert!(wintz::ZONES.windows(2).all(|w| w[0].id < w[1].id));
    assert!(wintz::IANA_TO_WINDOWS.windows(2).all(|w| w[0].0 < w[1].0));
    for (iana, win) in wintz::IANA_TO_WINDOWS {
        assert!(
            WinZone::by_id(win).is_some(),
            "{iana} maps to unknown {win}"
        );
    }
    // Rules are ordered, whole-year spans that start at MinValue and end at MaxValue.
    for z in wintz::ZONES {
        if let (Some(a), Some(b)) = (z.rules.first(), z.rules.last()) {
            assert_eq!(a.date_start, 0, "{}", z.id);
            assert_eq!(b.date_end, ticks_of_date(9999, 12, 31), "{}", z.id);
        }
        for w in z.rules.windows(2) {
            assert_eq!(
                w[0].date_end + wintz::TICKS_PER_DAY,
                w[1].date_start,
                "{}",
                z.id
            );
        }
    }
}

#[test]
fn unrepresentable_zones_are_listed() {
    assert!(wintz::UNREPRESENTABLE.contains(&"Morocco Standard Time"));
    assert!(!wintz::UNREPRESENTABLE.contains(&"Eastern Standard Time"));
}

/// Marker years: Russia 2011 changed its standard offset (the table encodes it as a rule that
/// starts in DST), and Windows rules like that must read the neighbor years.
#[test]
fn marker_rules_resolve_across_the_year_boundary() {
    let z = WinZone::by_id("Russian Standard Time").unwrap();
    // UTC+3 until 2011-03-27 02:00, then UTC+4 until 2014-10-26, then UTC+3 again.
    let off = |s: &str| z.utc_offset(ticks(s)).offset / TICKS_PER_HOUR;
    assert_eq!(off("2010-12-31 23:00:00"), 3);
    assert_eq!(off("2012-01-15 12:00:00"), 4);
    assert_eq!(off("2016-01-15 12:00:00"), 3);
}
