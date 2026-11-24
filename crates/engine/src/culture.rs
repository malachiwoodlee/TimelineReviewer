//! Culture from the host's region (checklist item 4). On macOS a GUI app has no `LANG`, so the
//! region comes from the preferences through CFLocale, never from the environment. On Linux it
//! comes from `LC_ALL`, `LC_TIME`, or `LANG` (C8).

#[cfg(test)]
use timeline_reviewer_filetypes::dotnet::DateOrder;
// The one region parser and the identifier-to-order rule live in filetypes::tz, which
// `culture_order` also uses.
pub use timeline_reviewer_filetypes::tz::{order_for_identifier, region_from_env};

#[cfg(target_os = "macos")]
mod cf {
    use std::ffi::{c_char, c_void};
    pub type CFTypeRef = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        pub fn CFLocaleCopyCurrent() -> CFTypeRef;
        pub fn CFLocaleGetIdentifier(l: CFTypeRef) -> CFTypeRef;
        pub fn CFStringGetCString(s: CFTypeRef, buf: *mut c_char, size: isize, encoding: u32)
        -> u8;
        pub fn CFRelease(o: CFTypeRef);
    }
    pub const UTF8: u32 = 0x0800_0100;
}

/// The current locale's identifier from CFLocale (`AppleLocale` in the preferences).
#[cfg(target_os = "macos")]
pub fn mac_locale_identifier() -> Option<String> {
    // SAFETY: CFLocaleCopyCurrent returns an owned locale (released below); the identifier is
    // borrowed from it and copied into a local buffer before the release.
    unsafe {
        let loc = cf::CFLocaleCopyCurrent();
        if loc.is_null() {
            return None;
        }
        let id = cf::CFLocaleGetIdentifier(loc);
        let mut buf = [0 as std::ffi::c_char; 128];
        let ok = !id.is_null()
            && cf::CFStringGetCString(id, buf.as_mut_ptr(), buf.len() as isize, cf::UTF8) != 0;
        let out = ok.then(|| {
            std::ffi::CStr::from_ptr(buf.as_ptr())
                .to_string_lossy()
                .into_owned()
        });
        cf::CFRelease(loc);
        out
    }
}

/// Linux: the region comes from the POSIX locale variables (C8).
#[cfg(target_os = "linux")]
pub fn mac_locale_identifier() -> Option<String> {
    region_from_env(|k| std::env::var(k).ok())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn mac_locale_identifier() -> Option<String> {
    None
}

/// Sets the filetypes culture order from the Mac's region. Returns the identifier used.
pub fn apply_mac_region() -> Option<String> {
    let id = mac_locale_identifier()?;
    timeline_reviewer_filetypes::tz::set_culture_order_override(Some(order_for_identifier(&id)));
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_decides_day_first() {
        assert_eq!(order_for_identifier("en_US"), DateOrder::MonthFirst);
        assert_eq!(order_for_identifier("en_PH"), DateOrder::MonthFirst);
        assert_eq!(order_for_identifier("en_GB"), DateOrder::DayFirst);
        assert_eq!(
            order_for_identifier("de_DE@calendar=gregorian"),
            DateOrder::DayFirst
        );
        assert_eq!(order_for_identifier("zh-Hans_CN"), DateOrder::DayFirst);
        assert_eq!(order_for_identifier("en"), DateOrder::MonthFirst);
    }

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    }

    fn order(pairs: &[(&str, &str)]) -> DateOrder {
        region_from_env(env(pairs)).map_or(DateOrder::MonthFirst, |id| order_for_identifier(&id))
    }

    #[test]
    fn posix_region_variables() {
        assert_eq!(order(&[("LANG", "en_US.UTF-8")]), DateOrder::MonthFirst);
        assert_eq!(order(&[("LANG", "en_GB.UTF-8")]), DateOrder::DayFirst);
        assert_eq!(order(&[("LANG", "de_DE.UTF-8@euro")]), DateOrder::DayFirst);
        assert_eq!(
            region_from_env(env(&[("LANG", "de_DE.UTF-8@euro")])).as_deref(),
            Some("de_DE")
        );
        for v in ["C", "POSIX", "C.UTF-8", ""] {
            assert_eq!(region_from_env(env(&[("LANG", v)])), None, "{v:?}");
            assert_eq!(order(&[("LANG", v)]), DateOrder::MonthFirst);
        }
        assert_eq!(region_from_env(env(&[])), None);
        assert_eq!(order(&[]), DateOrder::MonthFirst);
    }

    #[test]
    fn posix_region_precedence() {
        let lt = [("LANG", "en_US.UTF-8"), ("LC_TIME", "en_GB.UTF-8")];
        assert_eq!(order(&lt), DateOrder::DayFirst);
        let all = [
            ("LANG", "en_GB.UTF-8"),
            ("LC_TIME", "en_GB.UTF-8"),
            ("LC_ALL", "en_US.UTF-8"),
        ];
        assert_eq!(order(&all), DateOrder::MonthFirst);
        // An empty LC_ALL counts as unset.
        let empty = [("LC_ALL", ""), ("LANG", "en_GB.UTF-8")];
        assert_eq!(order(&empty), DateOrder::DayFirst);
    }

    #[test]
    fn cflocale_answers_on_this_mac() {
        // GUI apps have no LANG; the identifier must come from CFLocale.
        if cfg!(target_os = "macos") {
            let id = mac_locale_identifier().expect("CFLocale identifier");
            assert!(!id.is_empty());
        }
    }
}
