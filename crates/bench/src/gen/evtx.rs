//! Seeded EvtxECmd CSV generator (27 columns with EvtxECmd's exact header, event-log-shaped
//! rows with a JSON `Payload`), so the file loads typed as `TLEFileEZTools.EvtxECmd`.
//!
//! Like the MFT generator, every row is a pure function of `(seed, row number)`, so chunks
//! generate in parallel and write in order. `TimeCreated` is a uniform day in
//! 2005-01-01 ..= 2026-12-31 plus a random time of day, in EvtxECmd's `fffffff` format.
use super::mft::{Rng, field};
use super::ticks::{TICKS_PER_DAY, TICKS_PER_SEC, days_since_year_1, fmt_ts};
use rayon::prelude::*;
use std::io::Write;

/// The first header the file-type table claims for EvtxECmd (the one without `RenderingInfo`).
pub const COLUMNS: [&str; 27] = [
    "RecordNumber",
    "EventRecordId",
    "TimeCreated",
    "EventId",
    "Level",
    "Provider",
    "Channel",
    "ProcessId",
    "ThreadId",
    "Computer",
    "ChunkNumber",
    "UserId",
    "MapDescription",
    "UserName",
    "RemoteHost",
    "PayloadData1",
    "PayloadData2",
    "PayloadData3",
    "PayloadData4",
    "PayloadData5",
    "PayloadData6",
    "ExecutableInfo",
    "HiddenRecord",
    "SourceFile",
    "Keywords",
    "ExtraDataOffset",
    "Payload",
];

type Event = (
    u32,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// (event id, provider, channel, level, map description, keywords)
const EVENTS: [Event; 14] = [
    (
        4624,
        "Microsoft-Windows-Security-Auditing",
        "Security",
        "LogAlways",
        "Successful logon",
        "Audit Success",
    ),
    (
        4625,
        "Microsoft-Windows-Security-Auditing",
        "Security",
        "LogAlways",
        "Failed logon",
        "Audit Failure",
    ),
    (
        4688,
        "Microsoft-Windows-Security-Auditing",
        "Security",
        "LogAlways",
        "Process created",
        "Audit Success",
    ),
    (
        4672,
        "Microsoft-Windows-Security-Auditing",
        "Security",
        "LogAlways",
        "Admin logon",
        "Audit Success",
    ),
    (
        7045,
        "Service Control Manager",
        "System",
        "Info",
        "Service installed",
        "Classic",
    ),
    (
        7036,
        "Service Control Manager",
        "System",
        "Info",
        "Service state change",
        "Classic",
    ),
    (
        1,
        "Microsoft-Windows-Sysmon",
        "Microsoft-Windows-Sysmon/Operational",
        "Info",
        "Process creation",
        "None",
    ),
    (
        3,
        "Microsoft-Windows-Sysmon",
        "Microsoft-Windows-Sysmon/Operational",
        "Info",
        "Network connection",
        "None",
    ),
    (
        4104,
        "Microsoft-Windows-PowerShell",
        "Microsoft-Windows-PowerShell/Operational",
        "Warn",
        "Script block logging",
        "None",
    ),
    (
        1102,
        "Microsoft-Windows-Eventlog",
        "Security",
        "Info",
        "Audit log cleared",
        "Audit Success",
    ),
    (
        4776,
        "Microsoft-Windows-Security-Auditing",
        "Security",
        "LogAlways",
        "NTLM credential validation",
        "Audit Success",
    ),
    (
        10016,
        "Microsoft-Windows-DistributedCOM",
        "System",
        "Error",
        "DCOM permission error",
        "Classic",
    ),
    (
        1074,
        "User32",
        "System",
        "Info",
        "System shutdown",
        "Classic",
    ),
    (
        4698,
        "Microsoft-Windows-Security-Auditing",
        "Security",
        "LogAlways",
        "Scheduled task created",
        "Audit Success",
    ),
];
const COMPUTERS: [&str; 8] = [
    "WKS-0142.corp.example.com",
    "WKS-0377.corp.example.com",
    "SRV-DC01.corp.example.com",
    "SRV-FS02.corp.example.com",
    "SRV-APP07.corp.example.com",
    "LAPTOP-9QF3K2.corp.example.com",
    "SRV-SQL03.corp.example.com",
    "WKS-0911.corp.example.com",
];
const USERS: [&str; 10] = [
    "SYSTEM",
    "LOCAL SERVICE",
    "NETWORK SERVICE",
    "jsmith",
    "adavis",
    "mlopez",
    "svc_backup",
    "Administrator",
    "bchen",
    "svc_sql",
];
const IMAGES: [&str; 10] = [
    "C:\\Windows\\System32\\svchost.exe",
    "C:\\Windows\\System32\\cmd.exe",
    "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
    "C:\\Windows\\explorer.exe",
    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
    "C:\\Windows\\System32\\services.exe",
    "C:\\Windows\\System32\\wbem\\WmiPrvSE.exe",
    "C:\\Windows\\System32\\rundll32.exe",
    "C:\\Users\\Public\\Downloads\\update.exe",
    "C:\\Windows\\Temp\\setup.tmp",
];
const LOGON_TYPES: [&str; 6] = ["2", "3", "4", "5", "10", "11"];
const COMMANDS: [&str; 5] = [
    "whoami",
    "net user",
    "ipconfig /all",
    "tasklist",
    "query user",
];
const SWITCHES: [&str; 4] = ["enc", "nop", "w hidden", "exec bypass"];

fn start_day() -> i64 {
    days_since_year_1(2005, 1, 1)
}

/// Last day of the window (exclusive bound for `below`).
fn end_day() -> i64 {
    days_since_year_1(2026, 12, 31) + 1
}

pub fn header() -> String {
    COLUMNS.join(",") + "\n"
}

fn sid(r: &mut Rng) -> String {
    format!(
        "S-1-5-21-{}-{}-{}-{}",
        r.next() as u32,
        r.next() as u32,
        r.next() as u32,
        1000 + r.below(9000)
    )
}

/// Appends one row (with its newline) for row number `i` (1-based).
pub fn gen_row(seed: u64, i: u64, out: &mut Vec<u8>) {
    use std::fmt::Write as _;
    let mut r = Rng(seed ^ i.wrapping_mul(0xD6E8_FEB8_6659_FD93));
    let (eid, provider, channel, level, desc, kw) = EVENTS[r.below(EVENTS.len() as u64) as usize];
    let computer = r.pick(&COMPUTERS);
    let host = computer.split('.').next().unwrap_or("");
    let user = r.pick(&USERS);
    let image = r.pick(&IMAGES);
    let put = |out: &mut Vec<u8>, s: &str| {
        field(out, s);
        out.push(b',');
    };

    put(out, &i.to_string()); // RecordNumber
    put(out, &(i + r.below(50)).to_string()); // EventRecordId
    let day = start_day() + r.below((end_day() - start_day()) as u64) as i64;
    let t = day * TICKS_PER_DAY
        + (r.below(86_400) as i64) * TICKS_PER_SEC
        + r.below(TICKS_PER_SEC as u64) as i64;
    let mut s = String::with_capacity(512);
    fmt_ts(t, &mut s);
    put(out, &s);
    put(out, &eid.to_string());
    put(out, level);
    put(out, provider);
    put(out, channel);
    put(out, &r.below(20_000).to_string()); // ProcessId
    put(out, &r.below(20_000).to_string()); // ThreadId
    put(out, computer);
    put(out, &r.below(400).to_string()); // ChunkNumber
    let usersid = sid(&mut r);
    put(out, &usersid);
    put(out, desc);
    put(out, &format!("{host}\\{user}"));
    let remote = if r.below(4) == 0 {
        format!(
            "10.{}.{}.{} ({computer})",
            r.below(256),
            r.below(256),
            1 + r.below(254)
        )
    } else {
        String::new()
    };
    put(out, &remote);
    // PayloadData1..6: event-specific summaries, the rest empty (the way EvtxECmd maps them).
    let logon = r.pick(&LOGON_TYPES);
    let pd = [
        format!("Target: {host}\\{user}"),
        format!("LogonType {logon}"),
        format!("Process: {image}"),
        format!("PID: {}", r.below(20_000)),
        String::new(),
        String::new(),
    ];
    for v in &pd {
        put(out, v);
    }
    put(out, if eid == 4688 || eid == 1 { image } else { "" }); // ExecutableInfo
    put(out, "False"); // HiddenRecord
    put(
        out,
        &format!(
            "C:\\Windows\\System32\\winevt\\Logs\\{}.evtx",
            channel.replace('/', "%4")
        ),
    );
    put(out, kw);
    put(out, &r.below(1 << 24).to_string()); // ExtraDataOffset
    // Payload: EvtxECmd's JSON event data; the CSV rules quote it.
    s.clear();
    let esc = image.replace('\\', "\\\\");
    let _ = write!(
        s,
        "{{\"EventData\":{{\"Data\":[{{\"@Name\":\"SubjectUserSid\",\"#text\":\"{usersid}\"}},\
         {{\"@Name\":\"SubjectUserName\",\"#text\":\"{user}\"}},\
         {{\"@Name\":\"SubjectDomainName\",\"#text\":\"CORP\"}},\
         {{\"@Name\":\"SubjectLogonId\",\"#text\":\"0x{:x}\"}},\
         {{\"@Name\":\"LogonType\",\"#text\":\"{logon}\"}},\
         {{\"@Name\":\"NewProcessName\",\"#text\":\"{esc}\"}},\
         {{\"@Name\":\"CommandLine\",\"#text\":\"{esc} /c {} -{}\"}},\
         {{\"@Name\":\"IpAddress\",\"#text\":\"10.{}.{}.{}\"}},\
         {{\"@Name\":\"WorkstationName\",\"#text\":\"{host}\"}}]}}}}",
        r.next() >> 40,
        r.pick(&COMMANDS),
        r.pick(&SWITCHES),
        r.below(256),
        r.below(256),
        1 + r.below(254),
    );
    field(out, &s);
    out.push(b'\n');
}

/// Write `rows` data rows (plus the header) to `w`. Returns bytes written.
pub fn generate<W: Write>(w: &mut W, rows: u64, seed: u64) -> std::io::Result<u64> {
    let h = header();
    w.write_all(h.as_bytes())?;
    let mut total = h.len() as u64;
    const CH: u64 = 20_000;
    let nchunks = rows.div_ceil(CH);
    // 32 chunks in parallel at a time bound memory.
    let mut c = 0;
    while c < nchunks {
        let end = (c + 32).min(nchunks);
        let bufs: Vec<Vec<u8>> = (c..end)
            .into_par_iter()
            .map(|k| {
                let mut b = Vec::with_capacity(CH as usize * 900);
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
