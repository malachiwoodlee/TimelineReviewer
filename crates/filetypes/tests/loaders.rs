// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! Loader behavior: the synthesized-file gate for every shared-loader header line, the
//! hand-parsed fixtures, the D-1 rules, the partial-tab rule (X1), and Generic CSV.

mod common;

use common::*;
use timeline_reviewer_core::{RecordIndex, RecordRef, RowValues, SourceFile, Ticks, Value};
use timeline_reviewer_filetypes::csv::split_fields;
use timeline_reviewer_filetypes::dotnet::{DateOrder, ticks_of};
use timeline_reviewer_filetypes::loader::{MessageLevel, VecSink};
use timeline_reviewer_filetypes::model::{ColumnType, LoaderKind};
use timeline_reviewer_filetypes::{FILE_TYPES, tostring, tz};

fn synth_value(
    def_col: Option<&timeline_reviewer_filetypes::model::ColumnDef>,
    row: usize,
) -> String {
    let Some(c) = def_col else {
        return String::new();
    };
    match c.ty {
        ColumnType::Text => format!("v{row}"),
        ColumnType::Bool => if row.is_multiple_of(2) {
            "True"
        } else {
            "False"
        }
        .to_string(),
        ColumnType::Ticks => format!("2024-01-0{} 03:04:05", row + 1),
        ColumnType::Double => format!("{row}.5"),
        _ => format!("{}", row + 1),
    }
}

/// The upstream `Synthesize`: the header, then three rows of typed values (empty for a header
/// column the row class doesn't have by that name).
fn synthesize(
    def: &timeline_reviewer_filetypes::model::FileTypeDef,
    header: &str,
    delim: u8,
) -> String {
    let cols = split_fields(
        header.as_bytes(),
        delim,
        timeline_reviewer_filetypes::csv::CsvMode::Standard,
        timeline_reviewer_filetypes::csv::decode_utf8,
    );
    let d = (delim as char).to_string();
    let mut out = format!("{header}\r\n");
    for row in 0..3 {
        let vals: Vec<String> = cols
            .iter()
            .map(|h| {
                synth_value(
                    def.columns
                        .iter()
                        .find(|c| c.name.eq_ignore_ascii_case(h.trim())),
                    row,
                )
            })
            .collect();
        out.push_str(&vals.join(&d));
        out.push_str("\r\n");
    }
    out
}

#[test]
fn every_shared_header_line_loads_three_rows() {
    let mut lines = 0;
    for def in FILE_TYPES {
        let LoaderKind::Shared(opts) = def.loader else {
            continue;
        };
        for header in def.exact_lines() {
            lines += 1;
            let text = synthesize(def, header, opts.delimiter);
            let mut bytes = vec![0xEF, 0xBB, 0xBF];
            bytes.extend_from_slice(text.as_bytes());
            let path = write_tmp("synth.csv", &bytes);
            let l = load(&path);
            assert_eq!(l.def.id, def.id, "header {header:?} went to {}", l.def.id.0);
            assert!(l.msgs.is_empty(), "{}: {:?}", def.id.0, l.msgs);
            assert_eq!(l.rows.len(), 3, "{} header {header:?}", def.id.0);
            assert_eq!(l.index.len(), 3);
            assert_eq!(l.rows[0].0.len(), def.columns.len());
        }
    }
    // 222 header lines in all; the hand-parsed types hold 15 of them (DensityScout's "(" is one).
    let hand: usize = FILE_TYPES
        .iter()
        .filter(|d| matches!(d.loader, LoaderKind::HandParsed(_)))
        .map(|d| d.exact_lines().count())
        .sum();
    assert_eq!(lines + hand, 222);
}

/// A CSV for `id` holding `rows`; each row names (column, value) pairs, every other column empty.
fn csv_for(id: &str, rows: &[&[(&str, &str)]]) -> String {
    let d = def(id);
    let delim = if let LoaderKind::Shared(s) = d.loader {
        s.delimiter
    } else {
        b','
    };
    // The first header line that holds every named column.
    let keys: Vec<&str> = rows
        .iter()
        .flat_map(|r| r.iter().map(|(k, _)| *k))
        .collect();
    let header = d
        .exact_lines()
        .find(|h| {
            let lower = h.to_lowercase();
            let cols: Vec<&str> = lower.split(delim as char).collect();
            keys.iter()
                .all(|k| cols.contains(&k.to_lowercase().as_str()))
        })
        .unwrap_or_else(|| header_of(id));
    let names = split_fields(
        header.as_bytes(),
        delim,
        timeline_reviewer_filetypes::csv::CsvMode::Standard,
        timeline_reviewer_filetypes::csv::decode_utf8,
    );
    let mut out = format!("{header}\n");
    for r in rows {
        let cells: Vec<String> = names
            .iter()
            .map(|n| {
                r.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(n))
                    .map_or(String::new(), |(_, v)| (*v).to_string())
            })
            .collect();
        out.push_str(&cells.join(&(delim as char).to_string()));
        out.push('\n');
    }
    out
}

#[test]
fn shared_loader_types_computed_columns_and_d1_defaults() {
    let csv = csv_for(
        "TLEFileEZTools.Boot",
        &[
            &[
                ("EntryPoint", "eb"),
                ("BytesPerSector", "512"),
                ("SectorsPerCluster", "8"),
                ("SourceFile", "f"),
            ],
            &[
                ("EntryPoint", "ec"),
                ("BytesPerSector", ""),
                ("SectorsPerCluster", "8"),
            ],
        ],
    );
    let l = load(&write_tmp("boot.csv", csv.as_bytes()));
    assert_eq!(l.rows.len(), 2);
    assert_eq!(l.get(0, "BytesPerSector"), &Value::Int64(512));
    assert_eq!(l.get(0, "ClusterSize"), &Value::Int64(4096));
    // Empty value in a non-nullable int: the type default, not NULL.
    assert_eq!(l.get(1, "BytesPerSector"), &Value::Int64(0));
    assert_eq!(l.get(1, "ClusterSize"), &Value::Int64(0));
    assert_eq!(l.get(1, "ReservedSectors"), &Value::Int64(0));
    assert_eq!(l.text(0, "EntryPoint"), "eb");
}

#[test]
fn nullable_empty_is_null_and_offset_dates_convert_to_local_time() {
    let csv = csv_for(
        "TLEFileEZTools.Sds",
        &[
            &[
                ("Hash", "h"),
                ("Id", "7"),
                ("FromMirror", ""),
                ("SaclAceCount", "2"),
            ],
            &[("Hash", "i"), ("FromMirror", "True")],
        ],
    );
    let l = load(&write_tmp("sds.csv", csv.as_bytes()));
    assert_eq!(l.get(0, "FromMirror"), &Value::Null);
    assert_eq!(l.get(1, "FromMirror"), &Value::Bool(true));
    assert_eq!(l.get(0, "Id"), &Value::UInt64(7));

    let csv = csv_for(
        "TLEFileEZTools.J",
        &[
            &[
                ("Name", "a.b.txt"),
                ("UpdateTimestamp", "2024-01-02T03:04:05Z"),
                ("FileAttributes", "x"),
            ],
            &[("Name", "noext")],
        ],
    );
    let _p = pin(
        tz::ZoneSpec::Windows("Eastern Standard Time"),
        Some(DateOrder::MonthFirst),
    );
    let l = load(&write_tmp("j.csv", csv.as_bytes()));
    assert_eq!(l.text(0, "Extension"), ".txt");
    assert_eq!(l.text(1, "Extension"), "");
    // DateTime.Parse with style None: text with `Z` converts to local time (US Eastern, EST).
    assert_eq!(l.get(0, "UpdateTimestamp"), &t(2024, 1, 1, 22, 4, 5));
    // A DateTime (non-nullable) that is empty is DateTime.MinValue.
    assert_eq!(l.get(1, "UpdateTimestamp"), &Value::Ticks(Ticks(0)));
}

#[test]
fn jlecmdauto_fixup_empties_a_zero_file_attributes() {
    let csv = csv_for(
        "TLEFileEZTools.JLECmdAuto",
        &[&[("FileAttributes", "0")], &[("FileAttributes", "Archive")]],
    );
    let l = load(&write_tmp("jle.csv", csv.as_bytes()));
    assert_eq!(l.text(0, "FileAttributes"), "");
    assert_eq!(l.text(1, "FileAttributes"), "Archive");
}

#[test]
fn msftmft_is_tab_separated_and_strips_z() {
    let csv = csv_for(
        "TLEFileMicrosoft.MsftMft",
        &[&[
            ("FileName", "a"),
            ("CreationTime0x10", "2024-01-02T03:04:05.1234567Z"),
            ("SegmentNumber", "5"),
        ]],
    );
    assert!(csv.lines().next().unwrap().contains('\t'));
    let l = load(&write_tmp("mft.tsv", csv.as_bytes()));
    assert_eq!(l.def.id.0, "TLEFileMicrosoft.MsftMft");
    assert_eq!(l.rows.len(), 1);
    assert_eq!(l.get(0, "SegmentNumber"), &Value::Int64(5));
    assert_eq!(
        l.get(0, "CreationTime0x10"),
        &Value::Ticks(Ticks(ticks_of(2024, 1, 2, 3, 4, 5, 1_234_567).unwrap()))
    );
}

#[test]
fn iis_geolocate_w3c_numbers_and_timestamp() {
    let id = "TLEFileEZTools.IisGeolocate";
    let d = def(id);
    // Any header line whose columns include Date, Time, ServerPort and a W3C number.
    let header = d
        .exact_lines()
        .find(|h| {
            h.to_lowercase().contains("date")
                && h.to_lowercase().contains("time")
                && h.to_lowercase().contains("port")
        })
        .unwrap();
    let names = split_fields(
        header.as_bytes(),
        b',',
        timeline_reviewer_filetypes::csv::CsvMode::Standard,
        timeline_reviewer_filetypes::csv::decode_utf8,
    );
    let row = |date: &str, time: &str, port: &str| -> String {
        names
            .iter()
            .map(|n| match n.to_lowercase().as_str() {
                "date" => date.to_string(),
                "time" => time.to_string(),
                "serverport" | "server port" | "s-port" => port.to_string(),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    let text = format!(
        "{header}\n{}\n{}\n",
        row("2024-01-02", "03:04:05", "80"),
        row("2024-01-02", "03:04:05", "-")
    );
    let l = load(&write_tmp("iis.csv", text.as_bytes()));
    assert_eq!(l.rows.len(), 2);
    assert_eq!(l.get(0, "Timestamp"), &t(2024, 1, 2, 3, 4, 5));
    assert_eq!(l.get(0, "ServerPort"), &Value::Int64(80));
    assert_eq!(l.get(1, "ServerPort"), &Value::Null);
}

/// Scans a file with its claimed loader; returns the indexed record count and the messages.
fn scan_messages(path: &str) -> (usize, Vec<(MessageLevel, String)>) {
    let opened = timeline_reviewer_filetypes::open(path).unwrap();
    let src = SourceFile {
        path: path.to_string(),
        size: std::fs::metadata(path).unwrap().len(),
        mtime: 0,
    };
    let mut index = RecordIndex::default();
    let mut sink = VecSink::default();
    opened
        .loader
        .scan(&src, opened.def, &mut index, &mut sink)
        .unwrap();
    (index.len(), sink.0)
}

/// tle-ry9.19: a scan from a reader gives what a scan by path gives (rows, the failure's
/// Messages lines and parser state), and it never opens the name it is given: the file is
/// deleted before the scan runs.
#[test]
fn scanning_a_reader_equals_scanning_the_path_and_never_opens_the_name() {
    let csv = csv_for(
        "TLEFileEZTools.Boot",
        &[
            &[("BytesPerSector", "512")],
            &[("BytesPerSector", "abc")],
            &[("BytesPerSector", "2048")],
        ],
    );
    let path = write_tmp("readerboot.csv", csv.as_bytes());
    let by_path = scan_messages(&path);
    assert_eq!(by_path.0, 1);
    assert_eq!(by_path.1.len(), 2, "the failure and its hint");
    let opened = timeline_reviewer_filetypes::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let mut input = std::io::Cursor::new(csv.clone().into_bytes());
    let mut index = RecordIndex::default();
    let mut sink = VecSink::default();
    opened
        .loader
        .scan_input(&path, &mut input, opened.def, &mut index, &mut sink)
        .unwrap();
    assert_eq!((index.len(), sink.0), by_path);
    // A reader that was left mid-file is rewound by the scan.
    let mut input = std::io::Cursor::new(csv.into_bytes());
    input.set_position(40);
    let mut index = RecordIndex::default();
    opened
        .loader
        .scan_input(
            &path,
            &mut input,
            opened.def,
            &mut index,
            &mut VecSink::default(),
        )
        .unwrap();
    assert_eq!(index.len(), by_path.0);
}

/// Generic CSV reads its header and delimiter from the reader, and the name only decides the
/// `.tsv` rule: the same bytes under a `.tsv` name split on tabs.
#[test]
fn generic_csv_header_comes_from_the_reader_not_the_name() {
    use timeline_reviewer_filetypes::generic::GenericLoader;
    let mut csv = std::io::Cursor::new(b"#TYPE x\r\nA|B|C\r\n1|2|3\r\n".to_vec());
    let g = GenericLoader::open_input("does-not-exist.csv", &mut csv).unwrap();
    assert_eq!(g.delimiter(), b'|');
    assert_eq!(g.columns(), ["A", "B", "C"]);
    let mut tsv = std::io::Cursor::new(b"A\tB\n1\t2\n".to_vec());
    let g = GenericLoader::open_input("does-not-exist.TSV", &mut tsv).unwrap();
    assert_eq!((g.delimiter(), g.columns().len()), (b'\t', 2));
    // `loader_for_input` is the same for the Generic type.
    let def = timeline_reviewer_filetypes::matcher::builtin().generic();
    let mut again = std::io::Cursor::new(b"A,B\n1,2\n".to_vec());
    let l = timeline_reviewer_filetypes::loader_for_input(def, "gone.csv", &mut again, "A,B");
    assert!(l.is_ok());
}

/// The "Found plugin" line renders the template through Serilog: the description is a string,
/// so it is quoted.
#[test]
fn found_plugin_line_is_the_quoted_serilog_text() {
    let d = def("TLEFileEZTools.Boot");
    assert_eq!(
        timeline_reviewer_filetypes::loader::found_plugin_message(d),
        format!("Found plugin with description \"{}\"", d.description)
    );
}

const HINT: &str = "For more information, enable debug messages via View | Show Debug messages. Each successfully processed row is shown in the debug output (plugin dependent), so the bad data is generally the row following the last row shown in debug output";

/// TLE's "Error processing" Messages line for a CsvHelper exception: the converter message,
/// CsvHelper's AddDetails block, then a blank line and the raw record (CsvHelper 33.1.0,
/// TLE's plugin-failure handling). The template is `Error processing {Filename}: {Msg}` with two string
/// arguments, so Serilog quotes both (a `"` inside becomes `\"`), and the sink drops every
/// `\r\n` (TLE's message sink).
#[allow(clippy::too_many_arguments)]
fn csvhelper_text(
    path: &str,
    message: &str,
    header: &[&str],
    index: usize,
    count: usize,
    char_count: usize,
    row: usize,
    raw_record: &str,
) -> String {
    let msg = format!(
        "{message}\r\nIReader state:\r\n   ColumnCount: {count}\r\n   CurrentIndex: {index}\r\n   HeaderRecord:\r\n[\"{}\"]\r\nIParser state:\r\n   ByteCount: 0\r\n   CharCount: {char_count}\r\n   Row: {row}\r\n   RawRow: {row}\r\n   Count: {count}\r\n   RawRecord:\r\n{raw_record}\r\n\r\n\r\n{raw_record}",
        header.join("\",\"")
    );
    format!(
        "Error processing \"{}\": \"{}\"",
        path.replace('"', "\\\""),
        msg.replace('"', "\\\"")
    )
    .replace("\r\n", "")
}

#[test]
fn a_value_that_wont_convert_keeps_the_rows_before_it() {
    // X1: the plugin throws mid-file; the tab holds every row read before the failure.
    let csv = csv_for(
        "TLEFileEZTools.Boot",
        &[
            &[("BytesPerSector", "512")],
            &[("BytesPerSector", "1024")],
            &[("BytesPerSector", "abc")],
            &[("BytesPerSector", "2048")],
        ],
    );
    let path = write_tmp("badboot.csv", csv.as_bytes());
    let (n, msgs) = scan_messages(&path);
    assert_eq!(n, 2);
    assert_eq!(msgs.len(), 2);
    let lines: Vec<&str> = csv.split_inclusive('\n').collect();
    let header: Vec<&str> = lines[0].trim_end().split(',').collect();
    let expected = csvhelper_text(
        &path,
        "The conversion cannot be performed.\r\n    Text: 'abc'\r\n    MemberName: BytesPerSector\r\n    MemberType: System.Int32\r\n    TypeConverter: 'CsvHelper.TypeConversion.Int32Converter'",
        &header,
        2,
        17,
        lines[..4].iter().map(|l| l.len()).sum(),
        4,
        lines[3],
    );
    assert_eq!(msgs[0], (MessageLevel::Error, expected));
    assert_eq!(msgs[1], (MessageLevel::Information, HINT.to_string()));
    // A record scan did not accept can't be materialized.
    let opened = timeline_reviewer_filetypes::open(&path).unwrap();
    let mut row = RowValues::default();
    let bad = opened.loader.materialize(
        RecordRef {
            line: 3,
            bytes: b"x,x,abc",
        },
        opened.def,
        &mut row,
    );
    assert!(bad.is_err());
}

#[test]
fn a_nullable_column_reports_the_nullable_converter_and_member_type() {
    let csv = csv_for(
        "TLEFileEZTools.Sds",
        &[
            &[("Hash", "h"), ("FromMirror", "True")],
            &[("Hash", "i"), ("FromMirror", "maybe")],
        ],
    );
    let path = write_tmp("badsds.csv", csv.as_bytes());
    let (n, msgs) = scan_messages(&path);
    assert_eq!(n, 1);
    let lines: Vec<&str> = csv.split_inclusive('\n').collect();
    let header: Vec<&str> = lines[0].trim_end().split(',').collect();
    let index = header.iter().position(|h| *h == "FromMirror").unwrap();
    let expected = csvhelper_text(
        &path,
        "The conversion cannot be performed.\r\n    Text: 'maybe'\r\n    MemberName: FromMirror\r\n    MemberType: System.Nullable`1[[System.Boolean, System.Private.CoreLib, Version=10.0.0.0, Culture=neutral, PublicKeyToken=7cec85d7bea7798e]]\r\n    TypeConverter: 'CsvHelper.TypeConversion.NullableConverter'",
        &header,
        index,
        header.len(),
        lines.iter().map(|l| l.len()).sum(),
        3,
        lines[2],
    );
    assert_eq!(msgs[0], (MessageLevel::Error, expected));
}

#[test]
fn a_whitespace_only_number_throws_in_every_numeric_column_shape() {
    // CsvHelper defaults a value only when it is exactly empty, and no plugin sets a TrimOptions.
    for (id, col, value) in [
        ("TLEFileEZTools.Boot", "BytesPerSector", "  "),
        ("TLEFileEZTools.Boot", "BytesPerSector", "\t"),
        ("TLEFileEZTools.Sds", "Id", " "),
    ] {
        let csv = csv_for(id, &[&[(col, "7")], &[(col, value)], &[(col, "9")]]);
        let path = write_tmp("ws.csv", csv.as_bytes());
        let (n, msgs) = scan_messages(&path);
        assert_eq!(n, 1, "{id} {col} {value:?}");
        assert!(
            msgs[0].1.contains(&format!("Text: '{value}'")),
            "{}",
            msgs[0].1
        );
    }
    // Text around a number is fine: NumberStyles.Integer allows surrounding white space.
    let csv = csv_for("TLEFileEZTools.Boot", &[&[("BytesPerSector", " 512 ")]]);
    let l = load(&write_tmp("pad.csv", csv.as_bytes()));
    assert_eq!(l.get(0, "BytesPerSector"), &Value::Int64(512));
}

#[test]
fn csvhelper_date_converter_reads_month_first_whatever_the_region() {
    // CsvHelper's DateTimeConverter uses the CsvConfiguration culture, InvariantCulture, so
    // 03/04/2024 is March 4 and 01/13/2024 loads, even where the Mac's region is day first.
    let csv = csv_for(
        "TLEFileEZTools.J",
        &[
            &[("Name", "a"), ("UpdateTimestamp", "03/04/2024 10:00:00")],
            &[("Name", "b"), ("UpdateTimestamp", "01/13/2024")],
        ],
    );
    let path = write_tmp("jculture.csv", csv.as_bytes());
    for order in [DateOrder::MonthFirst, DateOrder::DayFirst] {
        let _p = pin(tz::ZoneSpec::Fixed { minutes: 0 }, Some(order));
        let l = load(&path);
        assert_eq!(l.rows.len(), 2, "{order:?}");
        assert_eq!(l.get(0, "UpdateTimestamp"), &t(2024, 3, 4, 10, 0, 0));
        assert_eq!(l.get(1, "UpdateTimestamp"), &t(2024, 1, 13, 0, 0, 0));
    }
    // With the culture left to the environment (`LANG=en_GB.UTF-8` in CI) the result is the same.
    let _p = pin(tz::ZoneSpec::Fixed { minutes: 0 }, None);
    let l = load(&path);
    assert_eq!(l.get(0, "UpdateTimestamp"), &t(2024, 3, 4, 10, 0, 0));
    assert_eq!(l.get(1, "UpdateTimestamp"), &t(2024, 1, 13, 0, 0, 0));
}

#[test]
fn current_culture_paths_follow_the_region() {
    // CsvLoader.ParseTime is DateTime.TryParse(text) with the current culture: day first in
    // en-GB, so 01/13/2024 is unreadable there (MinValue) and 03/04/2024 is 3 April.
    let csv = csv_for(
        "TLEFileMisc.HayabusaMinimal",
        &[
            &[("Timestamp", "03/04/2024 10:00:00")],
            &[("Timestamp", "01/13/2024")],
        ],
    );
    let path = write_tmp("hayculture.csv", csv.as_bytes());
    let _p = pin(
        tz::ZoneSpec::Fixed { minutes: 0 },
        Some(DateOrder::DayFirst),
    );
    let l = load(&path);
    assert_eq!(l.get(0, "Timestamp"), &t(2024, 4, 3, 10, 0, 0));
    assert_eq!(l.get(1, "Timestamp"), &Value::Ticks(Ticks(0)));
    drop(_p);
    let _p = pin(
        tz::ZoneSpec::Fixed { minutes: 0 },
        Some(DateOrder::MonthFirst),
    );
    let l = load(&path);
    assert_eq!(l.get(0, "Timestamp"), &t(2024, 3, 4, 10, 0, 0));
    assert_eq!(l.get(1, "Timestamp"), &t(2024, 1, 13, 0, 0, 0));
}

#[test]
fn a_hand_built_reader_has_no_default_so_an_empty_date_stops_the_load() {
    // Sigcheck builds its own CsvReader: nothing maps an empty Date to default(DateTime), so
    // the load stops at that record and the tab keeps the rows before it (X1).
    let header = "path,verified,date,publisher,company,description,product,product version,file version,machine type,md5,sha1,pesha1,pesha256,sha256,imp,vt detection,vt link";
    let good = "C:\\x.exe,Signed,10:00 AM 1/2/2020,P,C,d,p,1,2,64,a,b,c,d,e,f,0|70,u";
    let bad = "C:\\y.exe,Unsigned,,P,C,d,p,1,2,32,a,b,c,d,e,f,,";
    let after = "C:\\z.exe,Signed,10:00 AM 1/2/2020,P,C,d,p,1,2,64,a,b,c,d,e,f,0|70,u";
    let text = format!("{header}\r\n{good}\r\n{bad}\r\n{after}\r\n");
    let path = write_tmp("sigempty.csv", text.as_bytes());
    let (n, msgs) = scan_messages(&path);
    assert_eq!(n, 1);
    let cols: Vec<&str> = header.split(',').collect();
    let expected = csvhelper_text(
        &path,
        "The conversion cannot be performed.\r\n    Text: ''\r\n    MemberName: Timestamp\r\n    MemberType: System.DateTime\r\n    TypeConverter: 'CsvHelper.TypeConversion.DateTimeConverter'",
        &cols,
        2,
        18,
        header.len() + good.len() + bad.len() + 6,
        3,
        &format!("{bad}\r\n"),
    );
    assert_eq!(msgs[0], (MessageLevel::Error, expected));
}

#[test]
fn a_short_row_in_a_hand_built_reader_throws_missing_field() {
    let header = "path,verified,date,publisher,company,description,product,product version,file version,machine type,md5,sha1,pesha1,pesha256,sha256,imp,vt detection,vt link";
    let short = "C:\\y.exe,Unsigned,1/2/2020,P";
    let text = format!("{header}\r\n{short}\r\n");
    let path = write_tmp("sigshort.csv", text.as_bytes());
    let (n, msgs) = scan_messages(&path);
    assert_eq!(n, 0);
    let cols: Vec<&str> = header.split(',').collect();
    let expected = csvhelper_text(
        &path,
        "Field at index '4' does not exist. You can ignore missing fields by setting MissingFieldFound to null.",
        &cols,
        4,
        4,
        header.len() + short.len() + 4,
        2,
        &format!("{short}\r\n"),
    );
    assert_eq!(msgs[0], (MessageLevel::Error, expected));
}

#[test]
fn a_short_positional_row_throws_missing_field_for_the_first_missing_index() {
    // PeScan reads csv.GetField(0..29); AnalyzeMft and Wisp read by position too.
    let header = header_of("TLEFileMisc.AnalyzeMft");
    let short = "7,Good,Active";
    let text = format!("{header}\n{short}\n");
    let path = write_tmp("amftshort.csv", text.as_bytes());
    let (n, msgs) = scan_messages(&path);
    assert_eq!(n, 0);
    // The header is quoted in the file; the reader's HeaderRecord holds the unquoted fields.
    let cols: Vec<&str> = header.split(',').map(|c| c.trim_matches('"')).collect();
    let expected = csvhelper_text(
        &path,
        "Field at index '3' does not exist. You can ignore missing fields by setting MissingFieldFound to null.",
        &cols,
        3,
        3,
        header.len() + short.len() + 2,
        2,
        &format!("{short}\n"),
    );
    assert_eq!(msgs[0], (MessageLevel::Error, expected));
}

#[test]
fn to_string_template_feeds_find_across_files() {
    let csv = csv_for(
        "TLEFileEZTools.J",
        &[&[
            ("Name", "a.txt"),
            ("EntryNumber", "5"),
            ("UpdateTimestamp", "2024-01-02 15:04:05"),
        ]],
    );
    let l = load(&write_tmp("jfind.csv", csv.as_bytes()));
    let p = pin(
        tz::ZoneSpec::Fixed { minutes: 0 },
        Some(DateOrder::MonthFirst),
    );
    let s = tostring::to_string_text(l.def, &l.rows[0]);
    // $"{Name} {Extension} {EntryNumber} ..." with .NET default formatting.
    assert!(
        s.starts_with("a.txt .txt 5 0 0 0  0 1/2/2024 3:04:05 PM "),
        "{s}"
    );
    drop(p);
    let _p = pin(
        tz::ZoneSpec::Fixed { minutes: 0 },
        Some(DateOrder::DayFirst),
    );
    assert!(tostring::to_string_text(l.def, &l.rows[0]).contains("02/01/2024 15:04:05"));
}

#[test]
fn generic_csv_duplicates_blank_names_and_delimiters() {
    let path = write_tmp("g.csv", b"a,b,a,,c\n1,2,3,4,5\n6,7,8,9,10\n");
    let l = load(&path);
    assert_eq!(l.def.id.0, "TLEFileGenericCsv.GenericCsv");
    assert!(l.def.default_layout.is_none());
    assert_eq!(l.rows.len(), 2);
    // Columns a, b, c; the last value of a duplicate wins, in the first one's place.
    assert_eq!(
        l.rows[0].0,
        vec![
            Value::Text("3".into()),
            Value::Text("2".into()),
            Value::Text("5".into())
        ]
    );

    let semi = load(&write_tmp("s.csv", b"x;y;z\n1;2;3\n"));
    assert_eq!(semi.rows[0].0.len(), 3);
    let tsv = load(&write_tmp("t.TSV", b"x,y\tz\n1,2\t3\n"));
    assert_eq!(
        tsv.rows[0].0,
        vec![Value::Text("1,2".into()), Value::Text("3".into())]
    );
    let typed = load(&write_tmp(
        "ps.csv",
        b"#TYPE Selected.Foo\n\"A\",\"B\"\n\"1\",\"2\"\n",
    ));
    assert_eq!(typed.rows.len(), 1);
    assert_eq!(typed.rows[0].0[1], Value::Text("2".into()));
    assert_eq!(tostring::generic_find_text(&typed.rows[0]), "1 2 ");
}

#[test]
fn no_ported_loader_needs_stored_display() {
    let mut n = 0;
    for def in FILE_TYPES {
        let path = write_tmp("g.csv", b"a,b\n1,2\n");
        let first = def.exact_lines().next().unwrap_or("a,b");
        let loader = timeline_reviewer_filetypes::loader_for(def, &path, first).unwrap();
        assert!(!loader.needs_stored_display(), "{}", def.id.0);
        n += 1;
    }
    assert_eq!(n, 194);
}

#[test]
fn default_layouts_exist_for_190_types() {
    let with: Vec<_> = FILE_TYPES
        .iter()
        .filter(|d| timeline_reviewer_filetypes::default_layout(d).is_some())
        .collect();
    assert_eq!(with.len(), 190);
    for d in FILE_TYPES.iter().filter(|d| d.default_layout.is_none()) {
        assert!(
            matches!(
                d.id.0,
                "TLEFileGenericCsv.GenericCsv"
                    | "TLEFileMisc.VanillaWindowsReference"
                    | "TLEFileMisc.EVTXETWResources"
                    | "TLEFileMisc.ConvertPSHistoryToCSV"
            ),
            "{}",
            d.id.0
        );
    }
}
