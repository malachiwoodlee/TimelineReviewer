//! Seeded log2timeline (Plaso L2TCsv) CSV generator for P4 and the P9 file: the 17-column
//! `date,time,timezone,macb,...,extra` header the file-type table claims for
//! `TLEFileTimelines.SuperTimeline`, `MM/dd/yyyy` dates and `HH:mm:ss` times in
//! 2005-01-01 ..= 2026-12-31, plaso-shaped sources, long descriptions and `key: value` extras.
//!
//! Like the other generators, every row is a pure function of `(seed, row number)`, so chunks
//! generate in parallel and write in order.
use super::mft::{Rng, field};
use super::ticks::{TICKS_PER_DAY, TICKS_PER_SEC, days_since_year_1, fmt_ts};
use rayon::prelude::*;
use std::io::Write;

/// The header the file-type table's `SuperTimeline` signature matches (an exact line).
pub const HEADER: &str = "date,time,timezone,macb,source,sourcetype,type,user,host,short,desc,version,filename,inode,notes,format,extra";

/// (source, sourcetype, type, format, macb choices)
const SOURCES: [(&str, &str, &str, &str, &[&str]); 8] = [
    (
        "FILE",
        "NTFS $MFT",
        "Content Modification Time",
        "filestat",
        &["M...", ".A..", "..C.", "...B"],
    ),
    (
        "REG",
        "Registry Key",
        "Last Written Time",
        "winreg",
        &["M..."],
    ),
    (
        "WEBHIST",
        "Chrome History",
        "Page Visited",
        "chrome_history",
        &["...B", "M..."],
    ),
    (
        "EVT",
        "WinEVTX",
        "Content Modification Time",
        "winevtx",
        &["M..."],
    ),
    (
        "LOG",
        "Syslog",
        "Content Modification Time",
        "syslog",
        &["M..."],
    ),
    (
        "PE",
        "PE Compilation time",
        "Creation Time",
        "pe",
        &["...B"],
    ),
    (
        "LNK",
        "Windows Shortcut",
        "Last Access Time",
        "lnk",
        &[".A..", "M...", "...B"],
    ),
    (
        "OLECF",
        "OLECF Summary Info",
        "Last Saved Time",
        "olecf",
        &["M..."],
    ),
];
const HOSTS: [&str; 6] = [
    "WKS-0142",
    "WKS-0377",
    "SRV-DC01",
    "SRV-FS02",
    "LAPTOP-9QF3K2",
    "-",
];
const USERS: [&str; 6] = ["-", "jsmith", "adavis", "mlopez", "SYSTEM", "Administrator"];
const DIRS: [&str; 10] = [
    "C:/Windows/System32",
    "C:/Windows/Prefetch",
    "C:/Users/jsmith/AppData/Local/Temp",
    "C:/Users/adavis/Documents",
    "C:/Program Files/Google/Chrome/Application",
    "C:/ProgramData/Microsoft/Windows/Start Menu",
    "C:/Windows/SoftwareDistribution/Download",
    "C:/$Recycle.Bin",
    "C:/Users/Public/Downloads",
    "C:/Windows/Temp",
];
const NAMES: [&str; 12] = [
    "svchost.exe",
    "update.exe",
    "NTUSER.DAT",
    "powershell.exe",
    "report.docx",
    "chrome.exe",
    "setup.tmp",
    "explorer.exe",
    "services.exe",
    "cache_0001.dat",
    "history.db",
    "winlogon.exe",
];

pub fn header() -> String {
    format!("{HEADER}\n")
}

/// Appends one row (with its newline) for row number `i` (1-based).
pub fn gen_row(seed: u64, i: u64, out: &mut Vec<u8>) {
    let mut r = Rng(seed ^ i.wrapping_mul(0xA24B_AED4_963E_E407));
    let (source, stype, ttype, format, macbs) = SOURCES[r.below(SOURCES.len() as u64) as usize];
    let macb = r.pick(macbs);
    let start = days_since_year_1(2005, 1, 1);
    let end = days_since_year_1(2026, 12, 31) + 1;
    let t = (start + r.below((end - start) as u64) as i64) * TICKS_PER_DAY
        + (r.below(86_400) as i64) * TICKS_PER_SEC;
    let mut ts = String::with_capacity(32);
    fmt_ts(t, &mut ts);
    // fmt_ts writes `yyyy-MM-dd HH:mm:ss.fffffff`; L2TCsv wants `MM/dd/yyyy` and `HH:mm:ss`.
    let date = format!("{}/{}/{}", &ts[5..7], &ts[8..10], &ts[0..4]);
    let time = &ts[11..19];
    let dir = r.pick(&DIRS);
    let name = r.pick(&NAMES);
    let path = format!("{dir}/{name}");
    let host = r.pick(&HOSTS);
    let inode = r.below(5_000_000);
    let short = format!("{path} {ttype}");
    let desc = format!(
        "{source}: {path} Type: file Size: {} Attributes: {:#x}",
        r.below(50_000_000),
        r.below(0x2000)
    );
    let extra = format!(
        "offset: {} record_number: {} md5_hash: {:016x}{:016x} sha256_hash: {:016x}{:016x}{:016x}{:016x}",
        r.below(1 << 30),
        r.below(1 << 24),
        r.next(),
        r.next(),
        r.next(),
        r.next(),
        r.next(),
        r.next()
    );
    let put = |out: &mut Vec<u8>, s: &str| {
        field(out, s);
        out.push(b',');
    };
    put(out, &date);
    put(out, time);
    put(out, "UTC");
    put(out, macb);
    put(out, source);
    put(out, stype);
    put(out, ttype);
    put(out, r.pick(&USERS));
    put(out, host);
    put(out, &short);
    put(out, &desc);
    put(out, "2");
    put(out, &path);
    put(out, &inode.to_string());
    put(out, "-");
    put(out, format);
    field(out, &extra);
    out.push(b'\n');
}

/// Write `rows` data rows (plus the header) to `w`. Returns bytes written.
pub fn generate<W: Write>(w: &mut W, rows: u64, seed: u64) -> std::io::Result<u64> {
    let h = header();
    w.write_all(h.as_bytes())?;
    let mut total = h.len() as u64;
    const CH: u64 = 20_000;
    let nchunks = rows.div_ceil(CH);
    let mut c = 0;
    while c < nchunks {
        let end = (c + 32).min(nchunks);
        let bufs: Vec<Vec<u8>> = (c..end)
            .into_par_iter()
            .map(|k| {
                let mut b = Vec::with_capacity(CH as usize * 700);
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
