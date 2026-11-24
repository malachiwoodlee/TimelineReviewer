// Ported in part from dotnet/runtime v10.0.0 (MIT, Copyright (c) .NET Foundation and Contributors).
// See licenses/LICENSE-dotnet-runtime.txt. Modified: reimplemented in Rust.
//! .NET number text shared by the grid, export, and Find across files.

/// Whose symbols a double's text uses. TLE formats with the culture of the call site: Serilog
/// message arguments and CsvHelper use the invariant culture, while a plain `ToString` or a
/// `$"{x}"` interpolation (Find across files, `TLEFilePlugins` row `ToString`) and the grid
/// and export display use the current culture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Culture {
    /// `CultureInfo.InvariantCulture`: `Infinity`, `-Infinity`, `NaN`.
    Invariant,
    /// The analyst's culture. Every ICU-backed .NET culture (and en-US on Windows) writes
    /// `∞`, `-∞`, `NaN`. Only these three symbols follow the culture here; the decimal
    /// separator stays `.` and `G` output has no group separator.
    Current,
}

/// `double.ToString` as .NET Core 3.0+ writes it: the shortest digits that round-trip, written positionally unless the decimal point lands more than
/// `max(digit count, 17)` places right of the first digit or more than 3 places left of it,
/// then `d.dddE+XX` with at least two exponent digits. Non-finite values use .NET's spellings.
///
/// Source: dotnet/runtime `src/libraries/System.Private.CoreLib/src/System/Number.Formatting.cs`
/// (`FormatFloat`: an empty format is `G` with precision -1, so
/// `nMaxDigits = Math.Max(number.DigitsCount, TNumber.MaxRoundTripDigits)`, and
/// `Double.MaxRoundTripDigits` is 17) and `src/libraries/Common/src/System/Number.Formatting.Common.cs`
/// (`FormatGeneral`: `if (digPos > nMaxDigits || digPos < -3)` switch to scientific, with
/// `digPos = number.Scale`), both at commit 4a6440c3f03c07bbe0db6e884a17ad0b919f107a
/// (main, 2026-10-06). `Scale` is the exponent plus one: 0.0001 has scale -3 (positional),
/// 0.00001 has scale -4 (`1E-05`). A shortest round-trip double has at most 17 digits, so the
/// upper bound is always 17: 1e16 (scale 17) is `10000000000000000`, 1e17 is `1E+17`.
pub fn format_double(v: f64, culture: Culture) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return match (culture, v > 0.0) {
            (Culture::Invariant, true) => "Infinity",
            (Culture::Invariant, false) => "-Infinity",
            (Culture::Current, true) => "\u{221e}",
            (Culture::Current, false) => "-\u{221e}",
        }
        .into();
    }
    // Rust's `{:e}` gives the shortest round-trip digits as `d.ddde<exp>`.
    let sci = format!("{:e}", v.abs());
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let mut out = String::with_capacity(24);
    if v.is_sign_negative() {
        out.push('-'); // includes -0
    }
    let scale = exp + 1; // digits before the decimal point
    if !(-3..=17).contains(&scale) {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('E');
        out.push(if exp < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", exp.unsigned_abs()));
    } else if scale <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-scale) as usize));
        out.push_str(&digits);
    } else if digits.len() as i32 <= scale {
        out.push_str(&digits);
        out.extend(std::iter::repeat_n(
            '0',
            (scale - digits.len() as i32) as usize,
        ));
    } else {
        out.push_str(&digits[..scale as usize]);
        out.push('.');
        out.push_str(&digits[scale as usize..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_finite_symbols_follow_the_culture() {
        let both = |v: f64| {
            (
                format_double(v, Culture::Invariant),
                format_double(v, Culture::Current),
            )
        };
        assert_eq!(both(f64::INFINITY), ("Infinity".into(), "\u{221e}".into()));
        assert_eq!(
            both(f64::NEG_INFINITY),
            ("-Infinity".into(), "-\u{221e}".into())
        );
        assert_eq!(both(f64::NAN), ("NaN".into(), "NaN".into()));
    }

    #[test]
    fn finite_digits_do_not_depend_on_the_culture() {
        for v in [0.0, -0.0, 1.5, 1e17, 1e-5, 123_456.789] {
            assert_eq!(
                format_double(v, Culture::Invariant),
                format_double(v, Culture::Current)
            );
        }
        assert_eq!(format_double(1e21, Culture::Current), "1E+21");
        assert_eq!(format_double(-0.0, Culture::Current), "-0");
    }
}
