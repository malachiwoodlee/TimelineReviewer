// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! Per-cell `DateTime` kinds (`materialize_kinds`) and column-subset conversion
//! (`materialize_columns`), both recomputed from the record (TIMEZONES 5.4 as superseded by M9).

mod common;

use common::*;
use timeline_reviewer_core::{RecordIndex, RecordRef, RowValues, SourceFile, Ticks, Value};
use timeline_reviewer_filetypes::dotnet::DateOrder;
use timeline_reviewer_filetypes::loader::VecSink;
use timeline_reviewer_filetypes::tz::{self, Kind};

const EVTX_HEADER: &str = "RecordNumber,EventRecordId,TimeCreated,EventId,Level,Provider,Channel,ProcessId,ThreadId,Computer,ChunkNumber,UserId,MapDescription,UserName,RemoteHost,PayloadData1,PayloadData2,PayloadData3,PayloadData4,PayloadData5,PayloadData6,ExecutableInfo,HiddenRecord,SourceFile,Keywords,ExtraDataOffset,Payload";

/// Opens `rows` (after the EvtxECmd header) and returns each record's bytes with its Line.
fn open_rows(rows: &[&str]) -> (timeline_reviewer_filetypes::Opened, Vec<(u32, Vec<u8>)>) {
    let mut text = format!("{EVTX_HEADER}\n");
    for r in rows {
        text.push_str(r);
        text.push('\n');
    }
    let path = write_tmp("evtx.csv", text.as_bytes());
    let opened = timeline_reviewer_filetypes::open(&path).unwrap();
    assert_eq!(opened.def.id.0, "TLEFileEZTools.EvtxECmd");
    let mut index = RecordIndex::default();
    let mut sink = VecSink::default();
    let src = SourceFile {
        path,
        size: text.len() as u64,
        mtime: 0,
    };
    opened
        .loader
        .scan(&src, opened.def, &mut index, &mut sink)
        .unwrap();
    assert!(sink.0.is_empty(), "{:?}", sink.0);
    let recs = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (i as u32 + 1, r.as_bytes().to_vec()))
        .collect();
    (opened, recs)
}

fn kinds_of(rows: &[&str], zone: tz::ZoneSpec) -> Vec<Kind> {
    let _p = pin(zone, Some(DateOrder::MonthFirst));
    let (opened, recs) = open_rows(rows);
    let col = opened.def.column_index("TimeCreated").unwrap();
    recs.iter()
        .map(|(line, bytes)| {
            let mut row = RowValues::default();
            let mut kinds = vec![Kind::Utc]; // stale content must be replaced
            opened
                .loader
                .materialize_kinds(
                    RecordRef { line: *line, bytes },
                    opened.def,
                    &mut row,
                    &mut kinds,
                )
                .unwrap();
            assert_eq!(kinds.len(), opened.def.columns.len());
            // Only the timestamp column carries a kind.
            for (i, k) in kinds.iter().enumerate() {
                if i != col {
                    assert_eq!(*k, Kind::Unspecified, "column {i}");
                }
            }
            kinds[col]
        })
        .collect()
}

/// A mixed as-written column: text with no offset stays Unspecified, text with `Z` or an offset
/// converts to local time and is Local.
#[test]
fn a_mixed_as_written_column_has_a_kind_per_cell() {
    let est = tz::ZoneSpec::Windows("Eastern Standard Time");
    let got = kinds_of(
        &[
            "1,1,2024-01-02 03:04:05,1",
            "2,2,2024-01-02T03:04:05Z,1",
            "3,3,2024-01-02T03:04:05+02:00,1",
            "4,4,2024-07-02 03:04:05.1234567,1",
            "5,5,,1",
        ],
        est,
    );
    assert_eq!(
        got,
        [
            Kind::Unspecified,
            Kind::Local,
            Kind::Local,
            Kind::Unspecified,
            Kind::Unspecified
        ]
    );
}

/// TIMEZONES vectors: in the repeated hour of the fall-back night (2024-11-03 01:00-02:00 US
/// Eastern) text with an offset lands on the daylight copy when its UTC instant is the first
/// pass, and the cell's kind says so.
#[test]
fn a_cell_in_the_ambiguous_hour_is_flagged_daylight() {
    let est = tz::ZoneSpec::Windows("Eastern Standard Time");
    let got = kinds_of(
        &[
            "1,1,2024-11-03T05:30:00Z,1", // 01:30 EDT, first pass
            "2,2,2024-11-03T06:30:00Z,1", // 01:30 EST, second pass
            "3,3,2024-11-03T04:30:00Z,1", // 00:30 EDT, not in the repeated hour
            "4,4,2024-11-03 01:30:00,1",  // as written: Unspecified
        ],
        est,
    );
    assert_eq!(
        got,
        [
            Kind::LocalAmbiguousDst,
            Kind::Local,
            Kind::Local,
            Kind::Unspecified
        ]
    );
}

/// The wall time of both repeated-hour cells reads 01:30; only the kind tells them apart.
#[test]
fn ambiguous_and_standard_copies_share_the_wall_time() {
    let _p = pin(
        tz::ZoneSpec::Windows("Eastern Standard Time"),
        Some(DateOrder::MonthFirst),
    );
    let (opened, recs) = open_rows(&["1,1,2024-11-03T05:30:00Z,1", "2,2,2024-11-03T06:30:00Z,1"]);
    let col = opened.def.column_index("TimeCreated").unwrap();
    let ticks: Vec<Value> = recs
        .iter()
        .map(|(line, bytes)| {
            let mut row = RowValues::default();
            opened
                .loader
                .materialize(RecordRef { line: *line, bytes }, opened.def, &mut row)
                .unwrap();
            row.0[col].clone()
        })
        .collect();
    assert_eq!(ticks[0], ticks[1]);
    assert_eq!(ticks[0], t(2024, 11, 3, 1, 30, 0));
}

/// A loader with no per-cell kinds (Generic CSV, hand-parsed types) leaves `kinds` empty, which
/// tells the caller to use the column's kind.
#[test]
fn loaders_without_per_cell_kinds_leave_the_list_empty() {
    let path = write_tmp("g.csv", b"alpha,beta\n1,2\n");
    let opened = timeline_reviewer_filetypes::open(&path).unwrap();
    assert_eq!(opened.def.id.0, "TLEFileGenericCsv.GenericCsv");
    let mut row = RowValues::default();
    let mut kinds = vec![Kind::Utc, Kind::Local];
    opened
        .loader
        .materialize_kinds(
            RecordRef {
                line: 1,
                bytes: b"1,2",
            },
            opened.def,
            &mut row,
            &mut kinds,
        )
        .unwrap();
    assert!(kinds.is_empty());
    assert_eq!(row.0.len(), 2);
}

/// `materialize_columns` converts the requested columns and nothing else: the values equal the
/// full conversion, the rest are Null, and a cell that would not convert in an unrequested
/// column raises nothing.
#[test]
fn materialize_columns_converts_only_the_requested_columns() {
    let _p = pin(
        tz::ZoneSpec::Fixed { minutes: 0 },
        Some(DateOrder::MonthFirst),
    );
    let (opened, recs) = open_rows(&["7,8,2024-05-06 07:08:09,4624,Info,Prov,Chan"]);
    let d = opened.def;
    let (line, bytes) = &recs[0];
    let rec = RecordRef { line: *line, bytes };
    let mut full = RowValues::default();
    opened.loader.materialize(rec, d, &mut full).unwrap();
    let cols = [
        d.column_index("TimeCreated").unwrap(),
        d.column_index("EventId").unwrap(),
        d.column_index("Provider").unwrap(),
    ];
    let mut part = RowValues::default();
    opened
        .loader
        .materialize_columns(rec, d, &cols, &mut part)
        .unwrap();
    assert_eq!(part.0.len(), d.columns.len());
    for i in 0..d.columns.len() {
        if cols.contains(&i) {
            assert_eq!(part.0[i], full.0[i], "{}", d.columns[i].name);
        } else {
            assert_eq!(part.0[i], Value::Null, "{}", d.columns[i].name);
        }
    }
    assert_eq!(part.0[cols[1]], Value::Int64(4624));
    // EventId is a bad int here; asking only for TimeCreated never converts it.
    let bad = b"7,8,2024-05-06 07:08:09,not-a-number";
    let rec = RecordRef {
        line: 1,
        bytes: bad,
    };
    let mut r = RowValues::default();
    assert!(opened.loader.materialize(rec, d, &mut r).is_err());
    opened
        .loader
        .materialize_columns(rec, d, &cols[..1], &mut r)
        .unwrap();
    assert!(matches!(r.0[cols[0]], Value::Ticks(Ticks(n)) if n > 0));
}

/// A computed column reads other columns, so asking for one converts the whole record.
#[test]
fn materialize_columns_falls_back_to_the_whole_record_for_computed_columns() {
    let header = timeline_reviewer_filetypes::FILE_TYPES
        .iter()
        .find(|d| d.id.0 == "TLEFileEZTools.Boot")
        .unwrap()
        .exact_lines()
        .next()
        .unwrap()
        .to_string();
    let names: Vec<&str> = header.split(',').collect();
    let mut cells = vec![""; names.len()];
    for (i, n) in names.iter().enumerate() {
        match n.to_lowercase().as_str() {
            "bytespersector" => cells[i] = "512",
            "sectorspercluster" => cells[i] = "8",
            _ => {}
        }
    }
    let row = cells.join(",");
    let path = write_tmp("boot.csv", format!("{header}\n{row}\n").as_bytes());
    let opened = timeline_reviewer_filetypes::open(&path).unwrap();
    let ci = opened.def.column_index("ClusterSize").unwrap();
    let mut out = RowValues::default();
    opened
        .loader
        .materialize_columns(
            RecordRef {
                line: 1,
                bytes: row.as_bytes(),
            },
            opened.def,
            &[ci],
            &mut out,
        )
        .unwrap();
    assert_eq!(out.0[ci], Value::Int64(4096));
}
