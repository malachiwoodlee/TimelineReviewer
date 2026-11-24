//! Anchor years: the first year whose rule the generator trusts for each Windows zone
//! (TIMEZONES.md section 3.5 step 2). The rule of that year stretches back to `DateTime.MinValue`,
//! the way Windows stretches its first `Dynamic DST` entry (`FirstEntry`).
//!
//! The default is 2006, the Vista dynamic-DST baseline (US Eastern's `FirstEntry` is 2006).
//! The Q8 Windows run replaces these guesses with observed
//! `FirstEntry` years. Record only the year, never the rule tables.

/// Used when a zone has no entry in [`FIRST_ENTRY`].
pub const DEFAULT_ANCHOR: i64 = 2006;

/// `(Windows zone ID, anchor year)`.
pub const FIRST_ENTRY: &[(&str, i64)] = &[
    // Assumed, not observed: AUS Eastern's first registry entry is 2007.
    ("AUS Eastern Standard Time", 2007),
];

pub fn anchor_year(windows_id: &str) -> i64 {
    FIRST_ENTRY
        .iter()
        .find(|(id, _)| *id == windows_id)
        .map_or(DEFAULT_ANCHOR, |(_, y)| *y)
}
