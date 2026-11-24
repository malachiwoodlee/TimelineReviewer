//! Acceptance 1: every scanner case in the SPEC §4.5 Rust unit row: RFC 4180, quoted
//! newlines, CR/LF/CRLF, ragged rows, NUL bytes, BOMs, invalid UTF-8. Plus 7: header-only.

mod common;
use common::*;
use timeline_reviewer_ingest::IngestError;
use timeline_reviewer_ingest::scan::{ScanOptions, Scratch, record_range, scan};

fn fields(data: &[u8], line: u32) -> Vec<String> {
    let s = scan(data, &ScanOptions::new(b',')).unwrap();
    let r = record_range(&s.index, data.len(), line).unwrap();
    let mut sc = Scratch::new(b',');
    sc.parse(&data[r]);
    (0..sc.nfields())
        .map(|i| String::from_utf8_lossy(sc.field(i)).into_owned())
        .collect()
}

#[test]
fn rfc4180_quotes_and_escaped_quotes() {
    let d = b"a,b,c\n\"x,1\",\"he said \"\"hi\"\"\",plain\n";
    assert_eq!(fields(d, 1), ["x,1", "he said \"hi\"", "plain"]);
    // A quote in the middle of an unquoted field is literal.
    assert_eq!(fields(b"a,b\nab\"c,d\n", 1), ["ab\"c", "d"]);
    // Empty quoted and empty unquoted fields.
    assert_eq!(fields(b"a,b,c\n\"\",,x\n", 1), ["", "", "x"]);
}

#[test]
fn quoted_newlines_stay_one_record() {
    let d = b"a,b\n\"line1\nline2\",x\n\"cr\r\nlf\",y\nz,w\n";
    let s = scan(d, &ScanOptions::new(b',')).unwrap();
    assert_eq!(s.index.len(), 3);
    assert_eq!(fields(d, 1), ["line1\nline2", "x"]);
    assert_eq!(fields(d, 2), ["cr\r\nlf", "y"]);
    assert_eq!(fields(d, 3), ["z", "w"]);
}

#[test]
fn lf_crlf_and_cr_terminators_index_alike() {
    let lf = b"h1,h2\n1,2\n3,4\n5,6\n".to_vec();
    let crlf = String::from_utf8(lf.clone())
        .unwrap()
        .replace('\n', "\r\n")
        .into_bytes();
    let cr = String::from_utf8(lf.clone())
        .unwrap()
        .replace('\n', "\r")
        .into_bytes();
    for (name, d) in [("lf", lf), ("crlf", crlf), ("cr", cr)] {
        let s = scan(&d, &ScanOptions::new(b',')).unwrap();
        assert_eq!(s.index.len(), 3, "{name}");
        assert_eq!(s.header, ["h1", "h2"], "{name}");
        assert_eq!(fields(&d, 3), ["5", "6"], "{name}");
    }
    // Mixed terminators in one file.
    assert_eq!(
        scan(b"a\n1\r\n2\r3\n", &ScanOptions::new(b','))
            .unwrap()
            .index
            .len(),
        3
    );
}

#[test]
fn blank_lines_are_skipped_and_offsets_point_at_records() {
    let d = b"a,b\n\n1,2\r\n\r\n\n3,4";
    let s = scan(d, &ScanOptions::new(b',')).unwrap();
    assert_eq!(s.index.offsets(), [5, 13]);
    assert_eq!(fields(d, 2), ["3", "4"]); // unterminated last record
}

#[test]
fn unterminated_quoted_last_record() {
    let d = b"a,b\n1,2\n3,\"x\ny\"";
    let s = scan(d, &ScanOptions::new(b',')).unwrap();
    assert_eq!(s.index.offsets(), [4, 8]);
    assert_eq!(fields(d, 2), ["3", "x\ny"]);
}

#[test]
fn ragged_rows_are_accepted_and_counted() {
    let d = b"a,b,c\n1,2,3\n4,5\n6,7,8,9\n10\n";
    let s = scan(d, &ScanOptions::new(b',')).unwrap();
    assert_eq!(s.index.len(), 4);
    assert_eq!(s.ragged_rows, 3);
    assert_eq!(s.max_fields, 4);
    assert_eq!(fields(d, 2), ["4", "5"]);
    assert_eq!(fields(d, 3), ["6", "7", "8", "9"]);
}

#[test]
fn nul_bytes_stay_inside_fields() {
    let d = b"a,b\n1\x00x,\x002\nq,r\n";
    let s = scan(d, &ScanOptions::new(b',')).unwrap();
    assert_eq!(s.index.len(), 2);
    assert_eq!(fields(d, 1), ["1\0x", "\x002"]);
}

#[test]
fn invalid_utf8_bytes_index_and_parse() {
    // The scanner is byte-based: bad UTF-8 never breaks a record boundary.
    let d = b"a,b\n\xff\xfe,\xc3\n\x80,ok\n";
    let s = scan(d, &ScanOptions::new(b',')).unwrap();
    assert_eq!(s.index.len(), 2);
    let r = record_range(&s.index, d.len(), 1).unwrap();
    let mut sc = Scratch::new(b',');
    sc.parse(&d[r]);
    assert_eq!(sc.field(0), b"\xff\xfe");
    assert_eq!(sc.field(1), b"\xc3");
}

#[test]
fn utf8_bom_is_skipped_by_open() {
    let c = cache();
    let p = write(c.path(), "bom.csv", b"\xEF\xBB\xBFName,Id\nx,1\ny,2\n");
    let o = open_in(&p, c.path()).unwrap();
    assert_eq!(o.header, ["Name", "Id"]);
    assert_eq!(o.index.len(), 2);
    assert_eq!(o.index.offset_of(1), Some(11)); // 3 BOM bytes + "Name,Id\n" (8), absolute
    assert_eq!(field(&o, 2, 0), "y");
}

#[test]
fn custom_delimiter_scans() {
    let d = b"a;b\n\"x;1\";2\n";
    let mut o = ScanOptions::new(b';');
    o.start = 0;
    let s = scan(d, &o).unwrap();
    assert_eq!(s.header, ["a", "b"]);
    assert_eq!(s.index.len(), 1);
}

#[test]
fn header_only_files_open_as_an_empty_tab_when_readlines_sees_two_lines() {
    // `File.ReadLines(p).Take(2).Count < 2` is the only no-content test (TLE's file open).
    // Two or more lines open a tab, header or not, rows or not.
    let c = cache();
    for (n, body, header) in [
        ("h1.csv", &b"a,b,c\n\n"[..], &["a", "b", "c"][..]),
        ("h2.csv", b"a,b,c\r\n\r\n\n", &["a", "b", "c"]),
        ("h3.csv", b"#TYPE System.Object\nName,Id\n", &["Name", "Id"]),
        ("h4.csv", b"\n\n", &[]),
        ("h5.csv", b"\n\r\n\n", &[]),
        ("h6.csv", b"#TYPE x\n\n", &[]),
    ] {
        let p = write(c.path(), n, body);
        let o = open_in(&p, c.path()).unwrap_or_else(|e| panic!("{n}: {e:?}"));
        assert!(o.index.is_empty(), "{n}");
        assert_eq!(o.header, header, "{n}");
    }
    let s = scan(b"a,b\n", &ScanOptions::new(b',')).unwrap();
    assert!(s.index.is_empty());
}

#[test]
fn fewer_than_two_lines_is_no_content() {
    let c = cache();
    for (n, body) in [
        ("a.csv", &b"a,b,c\n"[..]),
        ("b.csv", b"a,b,c"),
        ("c.csv", b"\n"),
        ("d.csv", b"\r\n"),
        ("e.csv", b"\xEF\xBB\xBF"),
        ("f.csv", b"\xEF\xBB\xBFa,b\n"),
    ] {
        let p = write(c.path(), n, body);
        assert!(
            matches!(open_in(&p, c.path()), Err(IngestError::NoContent)),
            "{n}"
        );
    }
    let p = write(c.path(), "e.csv", b"");
    assert!(matches!(open_in(&p, c.path()), Err(IngestError::Empty)));
}

#[test]
fn type_line_is_skipped_only_when_first() {
    let c = cache();
    let p = write(
        c.path(),
        "ps.csv",
        b"#TYPE System.Diagnostics.Process\n\"Name\",\"Id\"\n\"a\",\"1\"\n#TYPE kept,2\n",
    );
    let o = open_in(&p, c.path()).unwrap();
    assert_eq!(o.header, ["Name", "Id"]);
    assert_eq!(o.index.len(), 2); // the later #TYPE row is a data record (O-15)
    assert_eq!(field(&o, 2, 0), "#TYPE kept");
}

#[test]
fn line_numbers_start_at_one_after_header() {
    let c = cache();
    let p = write(c.path(), "l.csv", b"h\nr1\nr2\nr3\n");
    let o = open_in(&p, c.path()).unwrap();
    assert_eq!(field(&o, 1, 0), "r1");
    assert_eq!(field(&o, 3, 0), "r3");
    assert!(o.record(4).is_none() && o.record(0).is_none());
}

#[test]
fn progress_is_reported_and_monotonic() {
    use std::sync::Mutex;
    let mut d = b"a,b\n".to_vec();
    for i in 0..200_000 {
        d.extend_from_slice(format!("{i},x\n").as_bytes());
    }
    let seen = Mutex::new(Vec::new());
    let cb = |done: u64, total: u64| seen.lock().unwrap().push((done, total));
    let mut o = ScanOptions::new(b',');
    o.progress = Some(&cb);
    let s = scan(&d, &o).unwrap();
    assert_eq!(s.index.len(), 200_000);
    let v = seen.into_inner().unwrap();
    assert!(v.len() >= 2, "{v:?}");
    assert!(v.windows(2).all(|w| w[0].0 < w[1].0));
    assert!(v.iter().all(|&(d2, t)| d2 <= t && t == d.len() as u64));
}
