// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! One fixture per hand-parsed type: the rows load, and the values are the C# results.

mod common;

use common::*;
use timeline_reviewer_core::{Ticks, Value};
use timeline_reviewer_filetypes::dotnet::{DateOrder, ticks_of};
use timeline_reviewer_filetypes::tz::ZoneSpec;

fn ticks(y: i64, mo: i64, d: i64, h: i64, mi: i64, s: i64) -> i64 {
    ticks_of(y, mo, d, h, mi, s, 0).unwrap()
}

#[test]
fn density_scout() {
    let l = load(&write_tmp(
        "d.txt",
        b"(0.51234) | C:\\a\\b.exe\r\n(0.99001) | C:\\c.dll\r\n",
    ));
    assert_eq!(l.def.id.0, "TLEFileMisc.DensityScout");
    assert_eq!(l.rows.len(), 2);
    assert_eq!(l.get(0, "Score"), &Value::Double(0.51234));
    // Path is the last '|' segment, leading space and all.
    assert_eq!(l.text(0, "Path"), " C:\\a\\b.exe");
    assert_eq!(l.get(1, "Score"), &Value::Double(0.99001));
}

#[test]
fn pe_scan() {
    let header = header_of("TLEFileTzWorks.PeScan");
    let row = "2012-04-02,12:00:00,2012-04-03,01:02:03,2012-04-04,04:05:06,2012-04-05,07:08:09,1024,PE32,x86,9.5,0x10,0x20,0x30,1.0,2.0,5.1,4096,4096,4194304,yes,no,abc123,Acme,C:\\x.exe,1,note,peid,sym";
    let l = load(&write_tmp(
        "pe.csv",
        format!("{header}\n{row}\n").as_bytes(),
    ));
    assert_eq!(l.def.id.0, "TLEFileTzWorks.PeScan");
    assert_eq!(l.rows.len(), 1);
    assert_eq!(l.get(0, "CompiledTime"), &t(2012, 4, 2, 12, 0, 0));
    assert_eq!(l.get(0, "ModifiedTime"), &t(2012, 4, 5, 7, 8, 9));
    assert_eq!(l.get(0, "Size"), &Value::Int64(1024));
    assert_eq!(l.get(0, "Linker"), &Value::Double(9.5));
    assert_eq!(l.get(0, "Signed"), &Value::Bool(true));
    assert_eq!(l.get(0, "CheckSum"), &Value::Bool(false));
    assert_eq!(l.get(0, "ImageBase"), &Value::UInt64(4_194_304));
    assert_eq!(l.get(0, "Rating"), &Value::Int64(1));
    assert_eq!(l.text(0, "FilePath"), "C:\\x.exe");
}

#[test]
fn pe_scan_preamble_is_skipped_and_claimed_by_prefix() {
    let header = header_of("TLEFileTzWorks.PeScan");
    let row = "2012-04-02,12:00:00,2012-04-03,01:02:03,2012-04-04,04:05:06,2012-04-05,07:08:09,1,PE32,x86,,0x10,0x20,0x30,1.0,2.0,5.1,,,,no,no,m,c,f,0,n,p,s";
    let text = format!("pescan - v1.0\nline2\nline3\nline4\n{header}\n{row}\n");
    let l = load(&write_tmp("pe2.csv", text.as_bytes()));
    assert_eq!(l.def.id.0, "TLEFileTzWorks.PeScan");
    assert_eq!(l.rows.len(), 1);
    assert_eq!(l.get(0, "Linker"), &Value::Double(0.0));
}

#[test]
fn wisp() {
    let header = header_of("TLEFileTzWorks.Wisp");
    let row = "5,1,2,1,fn,2012-01-01,01:00:00,2012-01-02,02:00:00,2012-01-03,03:00:00,2012-01-04,04:00:00,dir,100,50,0x12,foo,cmt";
    let l = load(&write_tmp(
        "w.csv",
        format!("{header}\n{row}\n,,,,fn,,,,,,,,,file,,,,bar,\n").as_bytes(),
    ));
    assert_eq!(l.def.id.0, "TLEFileTzWorks.Wisp");
    assert_eq!(l.rows.len(), 2);
    assert_eq!(l.get(0, "MftEntry"), &Value::UInt64(5));
    assert_eq!(l.get(0, "CreatedTime"), &t(2012, 1, 4, 4, 0, 0));
    assert_eq!(l.get(0, "ModifiedTime"), &t(2012, 1, 1, 1, 0, 0));
    assert_eq!(l.get(0, "RecordChangedTime"), &t(2012, 1, 3, 3, 0, 0));
    assert_eq!(l.text(0, "FileType"), "Directory");
    assert_eq!(l.text(0, "Flags"), "Hidden | Directory");
    assert_eq!(l.get(0, "SizeUsed"), &Value::UInt64(50));
    assert_eq!(l.get(0, "SizeReserved"), &Value::UInt64(100));
    assert_eq!(l.get(1, "MftEntry"), &Value::Null);
    assert_eq!(l.get(1, "CreatedTime"), &Value::Null);
    assert_eq!(l.text(1, "FileType"), "File");
}

#[test]
fn psort_timeline() {
    let header = header_of("TLEFileTimelines.PsortTimeline");
    let rows = [
        "2012-04-02T10:00:00+00:00,Creation Time,WEBHIST,Visited: http://x,msg\\, with comma,p,d,-",
        "2012-04-02 11:00:00,Last Written,EVT,Event Level: 4,m,p,d,-",
        "garbage,t,FILE,plain,m,p,d,-",
    ];
    let l = load(&write_tmp(
        "psort.csv",
        format!("{header}\n{}\n", rows.join("\n")).as_bytes(),
    ));
    assert_eq!(l.def.id.0, "TLEFileTimelines.PsortTimeline");
    assert_eq!(l.rows.len(), 3);
    assert_eq!(l.get(0, "Timestamp"), &t(2012, 4, 2, 10, 0, 0));
    assert_eq!(l.text(0, "Message"), "msg, with comma");
    assert_eq!(l.text(0, "Color"), "WebHistory");
    assert_eq!(l.text(1, "Color"), "LogFile");
    assert_eq!(l.get(2, "Color"), &Value::Null);
    // DateTime.MinValue for an unreadable time.
    assert_eq!(l.get(2, "Timestamp"), &Value::Ticks(Ticks(0)));
}

#[test]
fn super_timeline_fixture_files_and_trailer() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../third_party/TLEFilePlugins/TLEFile.Test/TestFiles");
    for name in ["SuperTimelineLowerCase.csv", "SuperTimelinePlaso.csv"] {
        let l = load(root.join(name).to_str().unwrap());
        assert_eq!(l.def.id.0, "TLEFileTimelines.SuperTimeline");
        assert_eq!(l.rows.len(), 3, "{name}");
        assert_eq!(l.get(0, "Timestamp"), &t(2020, 1, 2, 3, 4, 5));
        assert_eq!(l.text(0, "Macb"), "m...");
        assert_eq!(l.text(0, "SourceName"), "FILE");
        assert_eq!(l.text(0, "LongDescription"), "C:/Users/a/x.lnk");
        assert_eq!(l.get(0, "Inode"), &Value::Int64(123));
        assert_eq!(l.text(0, "Color"), "FileOpening");
        assert_eq!(l.text(1, "Color"), "WebHistory");
        assert_eq!(l.text(2, "Color"), "LogFile");
    }
    // Reading stops at a row whose date starts with "Processing"; a bad inode is 0.
    let header = header_of("TLEFileTimelines.SuperTimeline");
    let text = format!(
        "{header}\n01/02/2020,03:04:05,UTC,M...,FILE,x,t,u,h,s,d,2,f,notanumber,n,fmt,e\nProcessing time: 1s,,,,,,,,,,,,,,,,\n01/02/2020,03:04:05,UTC,M...,FILE,x,t,u,h,s,d,2,f,1,n,fmt,e\n"
    );
    let l = load(&write_tmp("super.csv", text.as_bytes()));
    assert_eq!(l.rows.len(), 1);
    assert_eq!(l.get(0, "Inode"), &Value::Int64(0));
}

#[test]
fn mac_time() {
    let header = header_of("TLEFileTimelines.MacTime");
    let text = format!(
        "{header}\nMon Apr 02 2012 00:46:02,1938,m...,r/rrwxrwxrwx,0,0,51206-128-4,C:/x.pf\nMon Jan 01 0001 00:00:00,5,.a..,r/r,0,0,9-1,C:/$Recycle.Bin/a.lnk\nMon Apr 02 2012 00:46:02,1,m...,r/r,0,0,1-1,\"\"\"C:/q.pf\"\"\"\n"
    );
    let l = load(&write_tmp("mac.csv", text.as_bytes()));
    assert_eq!(l.def.id.0, "TLEFileTimelines.MacTime");
    assert_eq!(l.rows.len(), 3);
    assert_eq!(l.get(0, "Timestamp"), &t(2012, 4, 2, 0, 46, 2));
    assert_eq!(l.get(0, "FileSize"), &Value::Int64(1938));
    assert_eq!(l.text(0, "Meta"), "51206-128-4");
    assert_eq!(l.text(0, "FileName"), "C:/x.pf");
    assert_eq!(l.text(0, "Color"), "Execution");
    // Year 1 gives null; .lnk comes after Recycle.Bin, so FileOpening wins.
    assert_eq!(l.get(1, "Timestamp"), &Value::Null);
    assert_eq!(l.text(1, "Color"), "FileOpening");
    // CsvHelper uses the parameterless constructor, so the quotes the CSV escapes stay in the
    // file name (the trimming constructor is never called), and `.pf"` is not `.pf`.
    assert_eq!(l.text(2, "FileName"), "\"C:/q.pf\"");
    assert_eq!(l.get(2, "Color"), &Value::Null);
}

#[test]
fn forensic_timeline() {
    let header = header_of("TLEFileTimelines.ForensicTimeline");
    let n = header.split(',').count();
    let mk = |dt: &str, artifact: &str, size: &str| -> String {
        let names: Vec<&str> = header.split(',').collect();
        names
            .iter()
            .map(|c| match *c {
                "DateTime" => dt,
                "ArtifactName" => artifact,
                "FileSize" => size,
                _ => "",
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    assert_eq!(n, 19);
    let text = format!(
        "{header}\n{}\n{}\n",
        mk("2024-01-02 03:04:05", "LNK files", ""),
        mk("2024-01-03 03:04:05", "Registry", "42")
    );
    let l = load(&write_tmp("ft.csv", text.as_bytes()));
    assert_eq!(l.def.id.0, "TLEFileTimelines.ForensicTimeline");
    assert_eq!(l.get(0, "DateTime"), &t(2024, 1, 2, 3, 4, 5));
    assert_eq!(l.get(0, "FileSize"), &Value::Null);
    assert_eq!(l.get(1, "FileSize"), &Value::Int64(42));
    assert_eq!(l.text(0, "Color"), "FileFolderOpening");
    assert_eq!(l.text(1, "Color"), "Execution");
}

#[test]
fn kape_mini_timeline_skips_non_date_rows_and_shifts_to_local() {
    let _p = pin(
        ZoneSpec::Windows("Eastern Standard Time"),
        Some(DateOrder::MonthFirst),
    );
    let text = "Time,Type,ComputerName,User/Source,Message\n2012-04-02 10:00:00,Prefetch,PC,u,m1\nnot a date,x,y,z,w\n2012-04-03 10:00:00,Reg,PC,u,m2\n";
    let l = load(&write_tmp("kape.csv", text.as_bytes()));
    assert_eq!(l.def.id.0, "TLEFileTimelines.KapeMiniTimeline");
    // The skipped row takes no Line number.
    assert_eq!(l.rows.len(), 2);
    assert_eq!(l.text(1, "Message"), "m2");
    // AssumeUniversal without AdjustToUniversal: .NET returns local time (D-5). 10:00 UTC on
    // 2 April 2012 is 06:00 in US Eastern (EDT, UTC-4).
    assert_eq!(
        l.get(0, "Timestamp"),
        &Value::Ticks(Ticks(ticks(2012, 4, 2, 6, 0, 0)))
    );
    assert_eq!(l.text(0, "UserSource"), "u");
}

#[test]
fn hayabusa_to_universal_time_uses_the_mac_zone_without_an_offset() {
    let _p = pin(
        ZoneSpec::Fixed { minutes: 120 },
        Some(DateOrder::MonthFirst),
    );
    let id = "TLEFileMisc.HayabusaMinimal";
    let d = def(id);
    let header = header_of(id);
    let names: Vec<&str> = header.split(',').collect();
    assert!(d.column_index("Timestamp").is_some());
    let mk = |ts: &str| -> String {
        names
            .iter()
            .map(|c| {
                if c.trim_matches('"').eq_ignore_ascii_case("timestamp") {
                    ts
                } else {
                    ""
                }
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    let text = format!(
        "{header}\n{}\n{}\n{}\n",
        mk("2024-01-02 10:00:00"),
        mk("2024-01-02T10:00:00Z"),
        mk("garbage")
    );
    let l = load(&write_tmp("hay.csv", text.as_bytes()));
    assert_eq!(l.def.id.0, id);
    // No offset: local time (UTC+2) converted to UTC. An offset: correct UTC. Junk: MinValue.
    assert_eq!(
        l.get(0, "Timestamp"),
        &Value::Ticks(Ticks(ticks(2024, 1, 2, 8, 0, 0)))
    );
    assert_eq!(
        l.get(1, "Timestamp"),
        &Value::Ticks(Ticks(ticks(2024, 1, 2, 10, 0, 0)))
    );
    // East of UTC, MinValue.ToUniversalTime clamps at MinValue.
    assert_eq!(l.get(2, "Timestamp"), &Value::Ticks(Ticks(0)));
}

fn hayabusa_rows(texts: &[&str]) -> Loaded {
    let id = "TLEFileMisc.HayabusaMinimal";
    let header = header_of(id);
    let names: Vec<&str> = header.split(',').collect();
    let mk = |ts: &str| -> String {
        names
            .iter()
            .map(|c| {
                if c.trim_matches('"').eq_ignore_ascii_case("timestamp") {
                    ts
                } else {
                    ""
                }
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut text = format!("{header}\n");
    for t in texts {
        text.push_str(&mk(t));
        text.push('\n');
    }
    load(&write_tmp("hay2.csv", text.as_bytes()))
}

#[test]
fn unreadable_hayabusa_time_is_min_value_to_universal_time_in_us_eastern() {
    let _p = pin(
        ZoneSpec::Windows("Eastern Standard Time"),
        Some(DateOrder::MonthFirst),
    );
    let l = hayabusa_rows(&[
        "garbage",
        "2024-07-01 10:00:00",
        "2024-07-01T10:00:00+02:00",
    ]);
    // DateTime.MinValue.ToUniversalTime: 0001-01-01 05:00:00.
    assert_eq!(l.get(0, "Timestamp"), &t(1, 1, 1, 5, 0, 0));
    // No offset: local (EDT) to UTC. With an offset: that instant in UTC.
    assert_eq!(l.get(1, "Timestamp"), &t(2024, 7, 1, 14, 0, 0));
    assert_eq!(l.get(2, "Timestamp"), &t(2024, 7, 1, 8, 0, 0));
}

#[test]
fn unreadable_hayabusa_time_is_min_value_in_europe_london() {
    let _p = pin(
        ZoneSpec::Windows("GMT Standard Time"),
        Some(DateOrder::MonthFirst),
    );
    let l = hayabusa_rows(&["garbage", "2024-07-01 10:00:00", "2024-01-01 10:00:00"]);
    assert_eq!(l.get(0, "Timestamp"), &Value::Ticks(Ticks(0)));
    // BST in July (UTC+1), GMT in January.
    assert_eq!(l.get(1, "Timestamp"), &t(2024, 7, 1, 9, 0, 0));
    assert_eq!(l.get(2, "Timestamp"), &t(2024, 1, 1, 10, 0, 0));
}

/// The review's fall-back-hour bug: a UTC text came
/// out an hour early, and the spring gap and repeated hour took daylight time.
#[test]
fn hayabusa_fall_back_hour_and_spring_gap_follow_dotnet_on_windows() {
    let _p = pin(
        ZoneSpec::Windows("Eastern Standard Time"),
        Some(DateOrder::MonthFirst),
    );
    let l = hayabusa_rows(&[
        "2024-11-03T06:30:00Z",
        "2024-11-03T05:30:00Z",
        "2024-11-03 01:30:00",
        "2024-03-10 02:30:00",
        "2024-03-10 03:00:00",
    ]);
    // UTC text: unchanged. Both copies of the repeated hour, written as UTC, round-trip.
    assert_eq!(l.get(0, "Timestamp"), &t(2024, 11, 3, 6, 30, 0));
    assert_eq!(l.get(1, "Timestamp"), &t(2024, 11, 3, 5, 30, 0));
    // An unspecified wall time in the repeated hour or the gap takes standard time (UTC-5).
    assert_eq!(l.get(2, "Timestamp"), &t(2024, 11, 3, 6, 30, 0));
    assert_eq!(l.get(3, "Timestamp"), &t(2024, 3, 10, 7, 30, 0));
    assert_eq!(l.get(4, "Timestamp"), &t(2024, 3, 10, 7, 0, 0));
}

#[test]
fn hayabusa_time_far_from_today_uses_the_windows_rule_not_iana_history() {
    let _p = pin(
        ZoneSpec::Windows("Eastern Standard Time"),
        Some(DateOrder::MonthFirst),
    );
    let l = hayabusa_rows(&[
        "1980-04-10 12:00:00",
        "1974-01-15 12:00:00",
        "1601-01-01 00:00:00",
    ]);
    // The first rule stretches back to MinValue: DST from the first Sunday in April, no LMT.
    assert_eq!(l.get(0, "Timestamp"), &t(1980, 4, 10, 16, 0, 0));
    assert_eq!(l.get(1, "Timestamp"), &t(1974, 1, 15, 17, 0, 0));
    assert_eq!(l.get(2, "Timestamp"), &t(1601, 1, 1, 5, 0, 0));
}

#[test]
fn analyze_mft() {
    let header = header_of("TLEFileMisc.AnalyzeMft");
    let mut f: Vec<String> = vec![String::new(); 54];
    let set = |f: &mut Vec<String>, i: usize, v: &str| f[i] = v.to_string();
    set(&mut f, 0, "7");
    set(&mut f, 1, "Good");
    set(&mut f, 2, "Active");
    set(&mut f, 3, "File");
    set(&mut f, 4, "3");
    set(&mut f, 5, "NoParent");
    set(&mut f, 6, "NoParent");
    set(&mut f, 7, "a.exe");
    set(&mut f, 8, "=\"\"2012-01-01 01:00:00\"\"");
    for (i, d) in [(9, "02:00:00"), (10, "03:00:00"), (11, "04:00:00")] {
        set(&mut f, i, &format!("2012-01-01 {d}"));
    }
    set(&mut f, 12, "NoFNRecord");
    set(&mut f, 21, "NoFNRecord");
    set(&mut f, 26, "2012-02-01 01:00:00");
    set(&mut f, 27, "2012-02-01 02:00:00");
    set(&mut f, 28, "2012-02-01 03:00:00");
    set(&mut f, 29, "2012-02-01 04:00:00");
    set(&mut f, 31, "NoFNRecord");
    set(&mut f, 35, "True");
    set(&mut f, 37, "True");
    set(&mut f, 51, "Y");
    set(&mut f, 53, "Y");
    let line = |f: &[String]| -> String {
        f.iter()
            .map(|x| {
                if x.contains(',') || x.contains('"') || x.starts_with('=') {
                    format!("\"{}\"", x.replace('"', "\"\""))
                } else {
                    x.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    // "=" + quotes: the CSV cell is ="2012-01-01 01:00:00" and the plugin trims '=' then '"'.
    f[8] = "=\"2012-01-01 01:00:00\"".to_string();
    let good = line(&f);
    let baad = "8,BAAD MFT Record,x";
    let text = format!("{header}\n{good}\n{baad}\n{good}\n");
    let l = load(&write_tmp("amft.csv", text.as_bytes()));
    assert_eq!(l.def.id.0, "TLEFileMisc.AnalyzeMft");
    // The BAAD row is skipped without using a Line number.
    assert_eq!(l.rows.len(), 2);
    assert_eq!(l.get(0, "RecordNumber"), &Value::Int64(7));
    assert_eq!(l.get(0, "Good"), &Value::Bool(true));
    assert_eq!(l.get(0, "ParentFileRecordNumber"), &Value::Int64(-1));
    assert_eq!(l.get(0, "ParentFileRecordSequence"), &Value::Int64(-1));
    assert_eq!(l.get(0, "StdInfoCreated"), &t(2012, 1, 1, 1, 0, 0));
    assert_eq!(l.get(0, "StdInfoEntryDate"), &t(2012, 1, 1, 4, 0, 0));
    assert_eq!(l.get(0, "FileNameCreated"), &Value::Null);
    // Upstream reads field 29 twice for the third FN record and never field 28.
    assert_eq!(l.get(0, "FileNameAccessed3"), &t(2012, 2, 1, 4, 0, 0));
    assert_eq!(l.get(0, "FileNameEntryDate3"), &t(2012, 2, 1, 4, 0, 0));
    assert_eq!(l.get(0, "StandardInformation"), &Value::Bool(true));
    assert_eq!(l.get(0, "AttributeList"), &Value::Bool(false));
    assert_eq!(l.get(0, "StfFnShift"), &Value::Bool(true));
    assert_eq!(l.get(0, "uSecZero"), &Value::Bool(false));
    assert_eq!(l.get(0, "Ads"), &Value::Bool(true));
}

#[test]
fn shimcache_parser_and_volatility() {
    let p = "last modified,last update,path,file size,exec flag\n2020-01-02 03:04:05,N/A,C:\\x.exe,12,True\n2020-01-03 03:04:05,2020-01-04 00:00:00,C:\\y.exe,N/A,False\n";
    let l = load(&write_tmp("shim.csv", p.as_bytes()));
    assert_eq!(l.def.id.0, "TLEFileMisc.ShimcacheParser");
    assert_eq!(l.get(0, "LastModified"), &t(2020, 1, 2, 3, 4, 5));
    assert_eq!(l.get(0, "LastUpdate"), &Value::Null);
    assert_eq!(l.get(0, "Executed"), &Value::Bool(true));
    assert_eq!(l.get(0, "FileSize"), &Value::Int64(12));
    assert_eq!(l.text(0, "FilePath"), "C:\\x.exe");
    assert_eq!(l.get(1, "LastUpdate"), &t(2020, 1, 4, 0, 0, 0));
    assert_eq!(l.get(1, "FileSize"), &Value::Int64(0));
    assert_eq!(l.get(1, "Executed"), &Value::Bool(false));

    let v = "order,last modified,last update,exec flag,file size,file path\n1,2012-01-01 00:00:00,,True,,C:\\a\n";
    let l = load(&write_tmp("shimv.csv", v.as_bytes()));
    assert_eq!(l.def.id.0, "TLEFileMisc.ShimcacheVolatility");
    assert_eq!(l.get(0, "Order"), &Value::Int64(1));
    assert_eq!(l.get(0, "LastUpdate"), &Value::Null);
    assert_eq!(l.get(0, "Executed"), &Value::Bool(true));
    assert_eq!(l.get(0, "FileSize"), &Value::Int64(0));
}

#[test]
fn convert_ps_history() {
    let header = header_of("TLEFileMisc.ConvertPSHistoryToCSV");
    let text = format!(
        "{header}\n\"u\",\"1\",\"ls\",\"2024-01-02T03:04:05Z\",\"f\"\n\"u\",\"2\",\"cd\",\"yesterday\",\"f\"\n\"u\",\"3\",\"x\",\"\",\"f\"\n"
    );
    let l = load(&write_tmp("ps.csv", text.as_bytes()));
    assert_eq!(l.def.id.0, "TLEFileMisc.ConvertPSHistoryToCSV");
    assert_eq!(l.rows.len(), 3);
    assert_eq!(l.get(0, "ExecutionTimestamp"), &t(2024, 1, 2, 3, 4, 5));
    // Unreadable or empty: default(DateTime).
    assert_eq!(l.get(1, "ExecutionTimestamp"), &Value::Ticks(Ticks(0)));
    assert_eq!(l.get(2, "ExecutionTimestamp"), &Value::Ticks(Ticks(0)));
    assert_eq!(l.get(0, "CommandIndex"), &Value::Int64(1));
    assert_eq!(l.text(0, "Command"), "ls");
}

#[test]
fn sigcheck_is_windows_1252_with_a_verified_flag() {
    let header = "path,verified,date,publisher,company,description,product,product version,file version,machine type,md5,sha1,pesha1,pesha256,sha256,imp,vt detection,vt link";
    let mut bytes = format!("{header}\r\nC:\\x.exe,Signed,10:00 AM 1/2/2020,Micr").into_bytes();
    bytes.push(0xE9);
    bytes.extend_from_slice(b"soft,MS,d,p,1.0,2.0,64-bit,a,b,c,d,e,f,0|70,http://x\r\nC:\\y.exe,Unsigned,2021-03-04 05:06:07,P,C,d,p,1,2,32,a,b,c,d,e,f,,\r\n");
    let l = load(&write_tmp("sig.csv", &bytes));
    assert_eq!(l.def.id.0, "TLEFileMicrosoft.Sigcheck");
    assert_eq!(l.get(0, "Verified"), &Value::Bool(true));
    assert_eq!(l.get(1, "Verified"), &Value::Bool(false));
    assert_eq!(l.text(0, "Publisher"), "Micr\u{e9}soft");
    assert_eq!(l.get(0, "Timestamp"), &t(2020, 1, 2, 10, 0, 0));
    assert_eq!(l.text(0, "FileVersion"), "2.0");
    assert_eq!(l.text(0, "VTDetection"), "0|70");
}

#[test]
fn sigcheck_troy() {
    let header = header_of("TLEFileMicrosoft.SigcheckTroy");
    let n = header.split(',').count();
    let row: Vec<String> = (0..n)
        .map(|i| match i {
            0 => "C:\\x.exe".to_string(),
            1 => "Signed".to_string(),
            2 => "2020-01-02 03:04:05".to_string(),
            3 => "Pub\u{e9}".to_string(),
            _ => String::new(),
        })
        .collect();
    let mut bytes = format!("{header}\r\n").into_bytes();
    for ch in row.join(",").chars() {
        bytes.push(if ch == '\u{e9}' { 0xE9 } else { ch as u8 });
    }
    bytes.extend_from_slice(b"\r\n");
    let l = load(&write_tmp("troy.csv", &bytes));
    assert_eq!(l.def.id.0, "TLEFileMicrosoft.SigcheckTroy");
    assert_eq!(l.get(0, "Verified"), &Value::Bool(true));
    assert_eq!(l.text(0, "Publisher"), "Pub\u{e9}");
}

#[test]
fn autoruns() {
    let header = header_of("TLEFileMicrosoft.Autoruns");
    let q = |v: &[&str]| {
        v.iter()
            .map(|x| format!("\"{x}\""))
            .collect::<Vec<_>>()
            .join(",")
    };
    let a = q(&[
        "2012-01-01 00:00:00",
        "HKLM\\x",
        "entry",
        "enabled",
        "Logon",
        "",
        "desc",
        "signer",
        "co",
        "c:\\i.exe",
        "1.0",
        "cmd",
        "md5",
        "sha1",
        "pesha1",
        "pesha256",
        "sha256",
        "imp",
        "pc",
        "rid",
        "show",
    ]);
    let b = q(&[
        "",
        "HKLM\\y",
        "entry2",
        "disabled",
        "Logon",
        "",
        "desc",
        "signer",
        "co",
        "c:\\j.exe",
        "1.0",
        "cmd",
        "md5",
        "sha1",
        "pesha1",
        "pesha256",
        "sha256",
        "imp",
        "pc",
        "rid",
        "show",
    ]);
    let l = load(&write_tmp(
        "auto.csv",
        format!("{header}\n{a}\n{b}\n").as_bytes(),
    ));
    assert_eq!(l.def.id.0, "TLEFileMicrosoft.Autoruns");
    assert_eq!(l.get(0, "Enabled"), &Value::Bool(true));
    assert_eq!(l.get(1, "Enabled"), &Value::Bool(false));
    assert_eq!(l.get(0, "Time"), &t(2012, 1, 1, 0, 0, 0));
    assert_eq!(l.get(1, "Time"), &Value::Null);
    assert_eq!(l.text(0, "EntryLocation"), "HKLM\\x");
    assert_eq!(l.text(0, "ImagePath"), "c:\\i.exe");
    assert_eq!(l.text(0, "SHA1"), "sha1");
}
