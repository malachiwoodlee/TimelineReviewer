// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! The Mac's time zone and region stand in for the Windows machine's (D-5, D-10): a few .NET
//! calls read the analyst's zone (`ToUniversalTime` on an unspecified time, `AssumeUniversal`
//! without `AdjustToUniversal`, `DateTime.Parse` of text with an offset) and `DateTime.TryParse`
//! reads the analyst's culture.
//!
//! The zone half is `core::wintz`: the .NET algorithms over Windows
//! zone rules, with the Mac's zone mapped to its Windows zone. This module keeps the culture half
//! and adapts [`Parsed`] to the zone step.
//!
//! The shell can pin both for a user-chosen setting (process-wide: `wintz::set_process_zone` and
//! [`set_culture_order_override`]). Tests pin them per thread with [`pin_thread`], which needs no
//! lock and cannot race another test.

use crate::dotnet::{DateOrder, Parsed};
use std::cell::Cell;
use std::sync::atomic::{AtomicU8, Ordering};
use timeline_reviewer_core::wintz::{self, ParsedText, Styles};

pub use timeline_reviewer_core::wintz::{DateTime, Kind, ParseFail, ZoneSpec};

// 0 = from the environment, 1 = month first, 2 = day first.
static ORDER_OVERRIDE: AtomicU8 = AtomicU8::new(0);

thread_local! {
    static THREAD_ORDER: Cell<Option<DateOrder>> = const { Cell::new(None) };
}

/// Restores the previous thread pins when dropped.
pub struct ThreadPin {
    _zone: wintz::ThreadPin,
    order: Option<DateOrder>,
}

impl Drop for ThreadPin {
    fn drop(&mut self) {
        THREAD_ORDER.with(|o| o.set(self.order));
    }
}

/// Pins the zone, and the culture order when given, for the calling thread only, until the guard
/// drops. A thread pin wins over the process-wide setting and the host's zone, so a test that
/// pins both never depends on the host or on another test. `order: None` leaves the culture to
/// the environment (for tests that prove a path ignores it).
pub fn pin_thread(zone: ZoneSpec, order: Option<DateOrder>) -> ThreadPin {
    ThreadPin {
        _zone: wintz::pin_thread(zone),
        order: THREAD_ORDER.with(|o| o.replace(order)),
    }
}

/// True while the calling thread has a pin.
pub fn is_thread_pinned() -> bool {
    wintz::is_thread_pinned()
}

/// Pins the culture's day/month order (`None` returns to the environment's region).
pub fn set_culture_order_override(order: Option<DateOrder>) {
    ORDER_OVERRIDE.store(
        match order {
            None => 0,
            Some(DateOrder::MonthFirst) => 1,
            Some(DateOrder::DayFirst) => 2,
        },
        Ordering::SeqCst,
    );
}

/// Day/month order of the culture matching the Mac's region. Month first for the US, the
/// Philippines, and when the region is unknown. Only the paths where the C# parses with the
/// current culture use this; CsvHelper's converters use the invariant culture (month first).
pub fn culture_order() -> DateOrder {
    if let Some(o) = THREAD_ORDER.with(Cell::get) {
        return o;
    }
    match ORDER_OVERRIDE.load(Ordering::SeqCst) {
        1 => return DateOrder::MonthFirst,
        2 => return DateOrder::DayFirst,
        _ => {}
    }
    culture_order_from_env(|k| std::env::var(k).ok())
}

/// [`culture_order`]'s environment step, over an injected lookup so tests need no process env.
pub fn culture_order_from_env(get: impl Fn(&str) -> Option<String>) -> DateOrder {
    region_from_env(get).map_or(DateOrder::MonthFirst, |id| order_for_identifier(&id))
}

/// Day/month order for a CFLocale or POSIX identifier such as `en_US`, `en_GB`, `zh-Hans_CN`, or
/// `de_DE@calendar=gregorian`. Month first for the US, the Philippines, and when the identifier
/// has no region.
pub fn order_for_identifier(id: &str) -> DateOrder {
    let base = id.split('@').next().unwrap_or(id);
    match base.rsplit_once('_').map(|(_, r)| r) {
        Some("US") | Some("PH") | None => DateOrder::MonthFirst,
        Some(_) => DateOrder::DayFirst,
    }
}

/// The one parser of the POSIX locale variables, read through `get`: the first of `LC_ALL`,
/// `LC_TIME`, `LANG` that is set and non-empty wins, even when it is `C` (POSIX: a set
/// `LC_ALL` overrides the rest). `.codeset` and `@modifier` are stripped. `C`, `POSIX`, or
/// nothing set means no region (C8).
pub fn region_from_env(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    let raw = ["LC_ALL", "LC_TIME", "LANG"]
        .into_iter()
        .find_map(|k| get(k).filter(|v| !v.is_empty()))?;
    let base = raw.split(['.', '@']).next().unwrap_or("");
    match base {
        "" | "C" | "POSIX" => None,
        b => Some(b.to_string()),
    }
}

/// The two `DateTimeStyles` the plugins pass. Neither has `AdjustToUniversal`: the C#
/// `AssumeUniversal & AdjustToUniversal` is 0, which is `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    None,
    AssumeUniversal,
}

impl Style {
    fn styles(self) -> Styles {
        match self {
            Style::None => Styles::NONE,
            Style::AssumeUniversal => Styles::ASSUME_UNIVERSAL,
        }
    }
}

impl Parsed {
    /// What `DateTime.Parse(text, culture, style)` returns for this reading of the text
    /// (`DetermineTimeZoneAdjustments`, DateTimeParse.cs:2734): text with an offset or `Z`
    /// converts to local time (Kind Local, with the ambiguous-DST bit when it applies) in both
    /// styles; text without one stays as written (Unspecified) under `None`, and
    /// `AssumeUniversal` reads it as UTC and converts it. `Err` is the parse failing with
    /// "The DateTime represented by the string '...' is out of range." (a `Parse` throws, a
    /// `TryParse` returns false).
    ///
    /// The lexer doesn't report a time-only text (no date), so that branch of the zone step
    /// (which reads `DateTime.Now`) never runs here.
    pub fn parse_result(self, style: Style) -> Result<DateTime, ParseFail> {
        wintz::local().adjust_parsed(
            ParsedText {
                ticks: self.ticks,
                offset_minutes: self.offset_minutes,
                zulu: false,
                time_only: false,
            },
            style.styles(),
        )
    }

    /// `parse_result(style)` then `ToUniversalTime`, as ticks.
    pub fn parse_to_utc_ticks(self, style: Style) -> Result<i64, ParseFail> {
        Ok(self
            .parse_result(style)?
            .to_universal_time(&wintz::local())
            .ticks)
    }
}

/// `DateTime.MinValue.ToUniversalTime` in the Local zone, as ticks: what a `ParseTimeUtc`
/// column holds for text that won't parse.
pub fn min_value_to_universal_ticks() -> i64 {
    DateTime::MIN.to_universal_time(&wintz::local()).ticks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dotnet::ticks_of;

    const EST: ZoneSpec = ZoneSpec::Windows("Eastern Standard Time");
    const GMT: ZoneSpec = ZoneSpec::Windows("GMT Standard Time");

    fn t(y: i64, mo: i64, d: i64, h: i64, mi: i64) -> i64 {
        ticks_of(y, mo, d, h, mi, 0, 0).unwrap()
    }

    fn order_of(pairs: &[(&str, &str)]) -> DateOrder {
        culture_order_from_env(|k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn c_and_posix_mean_no_region_and_do_not_fall_through() {
        // The same step culture_order runs against the process environment.
        let m = DateOrder::MonthFirst;
        assert_eq!(order_of(&[("LC_ALL", "C"), ("LANG", "en_GB.UTF-8")]), m);
        assert_eq!(
            order_of(&[("LC_TIME", "POSIX"), ("LANG", "de_DE.UTF-8")]),
            m
        );
        assert_eq!(order_of(&[("LC_ALL", "C.UTF-8")]), m);
        assert_eq!(
            order_of(&[("LC_ALL", "C.UTF-8"), ("LANG", "en_GB.UTF-8")]),
            m
        );
        // Unset, empty, and the plain cases.
        assert_eq!(order_of(&[]), m);
        assert_eq!(
            order_of(&[("LC_ALL", ""), ("LANG", "en_GB.UTF-8")]),
            DateOrder::DayFirst
        );
        assert_eq!(
            order_of(&[("LANG", "de_DE.UTF-8@euro")]),
            DateOrder::DayFirst
        );
        assert_eq!(order_of(&[("LANG", "en_US.UTF-8")]), m);
    }

    fn plain(ticks: i64) -> Parsed {
        Parsed {
            ticks,
            offset_minutes: None,
        }
    }

    #[test]
    fn named_zones_follow_their_dst_rules() {
        let _p = pin_thread(EST, Some(DateOrder::MonthFirst));
        let utc = |tk: i64| {
            Parsed {
                ticks: tk,
                offset_minutes: Some(0),
            }
            .parse_result(Style::None)
            .unwrap()
            .ticks
        };
        assert_eq!(utc(t(2024, 1, 15, 12, 0)), t(2024, 1, 15, 7, 0));
        assert_eq!(utc(t(2024, 7, 15, 12, 0)), t(2024, 7, 15, 8, 0));
        // 2024: DST began 10 March 07:00 UTC and ended 3 November 06:00 UTC.
        assert_eq!(utc(t(2024, 3, 10, 6, 59)), t(2024, 3, 10, 1, 59));
        assert_eq!(utc(t(2024, 3, 10, 7, 0)), t(2024, 3, 10, 3, 0));
        assert_eq!(utc(t(2024, 11, 3, 5, 59)), t(2024, 11, 3, 1, 59));
        assert_eq!(utc(t(2024, 11, 3, 6, 0)), t(2024, 11, 3, 1, 0));
        drop(_p);
        let _p = pin_thread(GMT, Some(DateOrder::MonthFirst));
        assert_eq!(utc(t(2024, 1, 15, 12, 0)), t(2024, 1, 15, 12, 0));
        assert_eq!(utc(t(2024, 7, 15, 12, 0)), t(2024, 7, 15, 13, 0));
        // 2024: BST began 31 March 01:00 UTC and ended 27 October 01:00 UTC.
        assert_eq!(utc(t(2024, 3, 31, 0, 59)), t(2024, 3, 31, 0, 59));
        assert_eq!(utc(t(2024, 3, 31, 1, 0)), t(2024, 3, 31, 2, 0));
        assert_eq!(utc(t(2024, 10, 27, 0, 59)), t(2024, 10, 27, 1, 59));
        assert_eq!(utc(t(2024, 10, 27, 1, 0)), t(2024, 10, 27, 1, 0));
    }

    #[test]
    fn fixed_zone_shifts_both_ways() {
        let _p = pin_thread(
            ZoneSpec::Fixed { minutes: -300 },
            Some(DateOrder::MonthFirst),
        );
        let wall = 637_000_000_000_000_000_i64;
        let utc = plain(wall).parse_to_utc_ticks(Style::None).unwrap();
        assert_eq!(utc, wall + 5 * 3600 * 10_000_000);
        let local = plain(wall).parse_result(Style::AssumeUniversal).unwrap();
        assert_eq!(local.ticks, wall - 5 * 3600 * 10_000_000);
    }

    #[test]
    fn min_value_to_universal_time_depends_on_the_zone() {
        let p = pin_thread(EST, Some(DateOrder::MonthFirst));
        assert_eq!(min_value_to_universal_ticks(), t(1, 1, 1, 5, 0));
        drop(p);
        let _p = pin_thread(GMT, Some(DateOrder::MonthFirst));
        assert_eq!(min_value_to_universal_ticks(), 0);
        drop(_p);
        // East of UTC the value clamps at MinValue instead of underflowing.
        let _p = pin_thread(
            ZoneSpec::Fixed { minutes: 120 },
            Some(DateOrder::MonthFirst),
        );
        assert_eq!(min_value_to_universal_ticks(), 0);
    }

    #[test]
    fn parse_result_follows_datetime_parse_rules() {
        let _p = pin_thread(EST, Some(DateOrder::MonthFirst));
        let wall = t(2024, 7, 1, 10, 0);
        let off = Parsed {
            ticks: wall,
            offset_minutes: Some(120),
        };
        assert_eq!(
            plain(wall).parse_result(Style::None).unwrap(),
            DateTime::new(wall, Kind::Unspecified)
        );
        // 10:00+02:00 is 08:00 UTC, 04:00 in New York in July.
        assert_eq!(
            off.parse_result(Style::None).unwrap(),
            DateTime::new(t(2024, 7, 1, 4, 0), Kind::Local)
        );
        assert_eq!(
            plain(wall).parse_result(Style::AssumeUniversal).unwrap(),
            DateTime::new(t(2024, 7, 1, 6, 0), Kind::Local)
        );
        // AssumeUniversal then ToUniversalTime returns the written time.
        assert_eq!(
            plain(wall)
                .parse_to_utc_ticks(Style::AssumeUniversal)
                .unwrap(),
            wall
        );
    }

    /// The review's bug: a UTC text in the repeated hour came out an hour early.
    #[test]
    fn utc_text_in_the_fall_back_hour_is_unchanged() {
        let _p = pin_thread(EST, Some(DateOrder::MonthFirst));
        let wall = t(2024, 11, 3, 6, 30);
        let z = Parsed {
            ticks: wall,
            offset_minutes: Some(0),
        };
        assert_eq!(z.parse_to_utc_ticks(Style::None).unwrap(), wall);
        assert_eq!(
            plain(wall)
                .parse_to_utc_ticks(Style::AssumeUniversal)
                .unwrap(),
            wall
        );
        // The daylight copy of the hour keeps its flag and round-trips too.
        let early = t(2024, 11, 3, 5, 30);
        let l = plain(early).parse_result(Style::AssumeUniversal).unwrap();
        assert_eq!(l.kind, Kind::LocalAmbiguousDst);
        assert_eq!(
            plain(early)
                .parse_to_utc_ticks(Style::AssumeUniversal)
                .unwrap(),
            early
        );
    }

    #[test]
    fn year_one_wraps_and_the_far_end_fails() {
        let _p = pin_thread(EST, Some(DateOrder::MonthFirst));
        // 0001-01-01 00:00 read as UTC is 19:00 the same day in New York; ToUniversalTime
        // then gives 0001-01-02 00:00 (the extra day, DateTimeParse.cs:2923).
        let utc = plain(0).parse_to_utc_ticks(Style::AssumeUniversal).unwrap();
        assert_eq!(utc, t(1, 1, 2, 0, 0));
        drop(_p);
        let _p = pin_thread(ZoneSpec::Windows("AUS Eastern Standard Time"), None);
        let late = plain(t(9999, 12, 31, 23, 0));
        assert_eq!(
            late.parse_result(Style::AssumeUniversal),
            Err(ParseFail::DateOutOfRange)
        );
    }
}
