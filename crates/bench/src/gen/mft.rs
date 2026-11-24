//! Seeded MFTECmd `$MFT` CSV generator (33 columns with MFTECmd's exact header, ~380 B/row), so the
//! file loads typed as `TLEFileEZTools.MFT`, not as generic CSV. Rows are independent of each
//! other (splitmix64 keyed by row number), so chunks generate in parallel and in order.
//!
//! Timestamps: version 2 (this file) draws a base day from [2005-01-01, 2026-12-31 minus the
//! largest later offset) with `days_since_year_1`, so every one of the 8 timestamps of a row
//! lands in 2005-01-01 ..= 2026-12-31. M0's version multiplied years by 365 and added the FILETIME
//! offset on top, which produced years near 3600.
use super::schema::COLS;
use super::ticks::{TICKS_PER_DAY, TICKS_PER_SEC, days_since_year_1, fmt_ts};
use rayon::prelude::*;
use std::io::Write;

pub(crate) struct Rng(pub(crate) u64);
impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub(crate) fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    pub(crate) fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[self.below(xs.len() as u64) as usize]
    }
}

const DIRS: [&str; 24] = [
    "Windows",
    "System32",
    "Program Files",
    "Program Files (x86)",
    "Users",
    "AppData",
    "Local",
    "Roaming",
    "Temp",
    "Microsoft",
    "Common Files",
    "WinSxS",
    "Drivers",
    "ProgramData",
    "Packages",
    "Cache",
    "Logs",
    "Documents",
    "Downloads",
    "inetpub",
    "Google",
    "Mozilla Firefox",
    "Adobe",
    "Windows, Defender",
];
const WORDS: [&str; 20] = [
    "kernel",
    "update",
    "setup",
    "report",
    "config",
    "driver",
    "service",
    "cache",
    "index",
    "store",
    "backup",
    "module",
    "policy",
    "client",
    "helper",
    "installer",
    "debug",
    "trace",
    "session",
    "audit",
];
const EXTS: [&str; 10] = [
    ".dll", ".exe", ".txt", ".log", ".dat", ".tmp", ".sys", ".xml", ".json", "",
];
const FLAGS: [&str; 6] = [
    "Archive",
    "Archive|Hidden",
    "Archive|System|Hidden",
    "Directory",
    "Archive|Compressed",
    "ReadOnly|Archive",
];
const NAMETYPES: [&str; 4] = ["DosWindows", "Windows", "Dos", "Posix"];

pub(crate) fn field(out: &mut Vec<u8>, s: &str) {
    if s.bytes().any(|b| b == b',' || b == b'"' || b == b'\n') {
        out.push(b'"');
        for b in s.bytes() {
            if b == b'"' {
                out.push(b'"');
            }
            out.push(b);
        }
        out.push(b'"');
    } else {
        out.extend_from_slice(s.as_bytes());
    }
}

/// First day of the generated window.
fn start_day() -> i64 {
    days_since_year_1(2005, 1, 1)
}

/// Last day of the window (inclusive).
fn end_day() -> i64 {
    days_since_year_1(2026, 12, 31)
}

/// The largest forward offset a row adds to its base: `(k / 2) * below(400)` days for k up to 7,
/// so 3 * 399 days, rounded up with a little slack for the time of day.
const MAX_OFFSET_DAYS: i64 = 3 * 399 + 3;

/// Base timestamp for a row: a uniform day in the window that leaves room for the later offsets,
/// plus a random time of day. Consumes the same random draws on every call.
fn row_base_ticks_from(r: &mut Rng) -> i64 {
    let span = (end_day() - start_day() - MAX_OFFSET_DAYS) as u64;
    let day = start_day() + r.below(span) as i64;
    day * TICKS_PER_DAY
        + (r.below(86_400) as i64) * TICKS_PER_SEC
        + r.below(TICKS_PER_SEC as u64) as i64
}

pub fn header() -> String {
    COLS.iter().map(|c| c.0).collect::<Vec<_>>().join(",") + "\n"
}

pub fn gen_row(seed: u64, i: u64, out: &mut Vec<u8>) {
    gen_row_base(seed, i, out);
}

/// `gen_row`, returning the base timestamp (ticks) the row's 8 timestamps start from.
pub fn gen_row_base(seed: u64, i: u64, out: &mut Vec<u8>) -> i64 {
    let mut r = Rng(seed ^ i.wrapping_mul(0xD6E8_FEB8_6659_FD93));
    let mut s = String::with_capacity(128);
    let put = |out: &mut Vec<u8>, s: &str, last: bool| {
        field(out, s);
        out.push(if last { b'\n' } else { b',' });
    };
    let bit = |r: &mut Rng, pct: u64| if r.below(100) < pct { "True" } else { "False" };

    put(out, &i.to_string(), false); // EntryNumber
    put(out, &(1 + r.below(30)).to_string(), false);
    put(out, bit(&mut r, 90), false);
    put(out, &r.below(500_000).to_string(), false);
    put(out, &(1 + r.below(20)).to_string(), false);
    // ParentPath
    s.clear();
    s.push_str(".\\");
    for k in 0..(2 + r.below(5)) {
        if k > 0 {
            s.push('\\');
        }
        s.push_str(r.pick(&DIRS));
    }
    put(out, &s, false);
    // FileName + Extension
    let ext = r.pick(&EXTS);
    s.clear();
    s.push_str(r.pick(&WORDS));
    s.push('_');
    s.push_str(&r.below(100_000).to_string());
    s.push_str(ext);
    put(out, &s, false);
    put(out, ext, false);
    put(out, &(r.next() >> (20 + r.below(40))).to_string(), false); // FileSize
    put(out, &(1 + r.below(3)).to_string(), false);
    if r.below(50) == 0 {
        put(out, "C:\\Windows\\Target\\link.lnk", false);
    } else {
        put(out, "", false);
    }
    for pct in [10, 3, 1, 5, 40, 2] {
        put(out, bit(&mut r, pct), false); // IsDirectory..Copied
    }
    put(out, r.pick(&FLAGS), false);
    put(out, r.pick(&NAMETYPES), false);
    // 8 timestamps: a base in the window, later ones offset forward (at most 3 * 399 days).
    let base = row_base_ticks_from(&mut r);
    for k in 0..8 {
        let t = base
            + (k as i64 / 2) * r.below(400) as i64 * TICKS_PER_DAY
            + (k as i64 % 2) * r.below(5 * TICKS_PER_SEC as u64) as i64;
        s.clear();
        if !(k % 2 == 1 && r.below(20) == 0) {
            fmt_ts(t, &mut s);
        }
        put(out, &s, false);
    }
    put(out, &(r.next() >> 28).to_string(), false); // USN
    put(out, &(r.next() >> 24).to_string(), false); // LSN
    put(out, &r.below(2000).to_string(), false);
    if r.below(10) == 0 {
        s.clear();
        s.push_str(&format!(
            "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
            r.next() as u32,
            r.next() as u16,
            r.next() as u16,
            r.next() as u16,
            r.next() >> 16
        ));
        put(out, &s, false);
    } else {
        put(out, "", false);
    }
    put(out, "", false); // LoggedUtilStream
    if r.below(3000) == 0 {
        put(
            out,
            "[ZoneTransfer]\nZoneId=3\nHostUrl=\"about:internet\"",
            true,
        ); // quoted newline + quotes
    } else {
        put(out, "", true);
    }
    base
}

/// Write `rows` data rows (plus the header) to `w`. Returns bytes written.
pub fn generate<W: Write>(w: &mut W, rows: u64, seed: u64) -> std::io::Result<u64> {
    let h = header();
    w.write_all(h.as_bytes())?;
    let mut total = h.len() as u64;
    const CH: u64 = 20_000;
    let nchunks = rows.div_ceil(CH);
    // Generate 32 chunks in parallel at a time to bound memory (~320 MB worst case).
    let mut c = 0;
    while c < nchunks {
        let end = (c + 32).min(nchunks);
        let bufs: Vec<Vec<u8>> = (c..end)
            .into_par_iter()
            .map(|k| {
                let mut b = Vec::with_capacity(CH as usize * 520);
                for i in (k * CH)..((k + 1) * CH).min(rows) {
                    gen_row(seed, i + 1, &mut b);
                }
                b
            })
            .collect();
        for b in bufs {
            total += b.len() as u64;
            w.write_all(&b)?;
        }
        c = end;
    }
    Ok(total)
}
