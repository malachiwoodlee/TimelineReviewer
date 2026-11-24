//! Acceptance 6 (.xls first sheet) and the small-file side of 5 (the 1,048,576-row run is in
//! `perf.rs`). Excel opens as a temporary UTF-8 TSV, first sheet only (O-02, O-03).

mod common;
use common::*;
use rust_xlsxwriter::{ExcelDateTime, Format, Workbook};
use timeline_reviewer_ingest::excel::excel_to_tsv;
use timeline_reviewer_ingest::{IngestError, Origin};

#[test]
fn xls_fixture_loads_its_first_sheet() {
    let c = cache();
    let p = c.path().join("book.xls");
    write_xls(
        &p,
        &[
            vec![Cell::Text("Name"), Cell::Text("Size"), Cell::Text("Note")],
            vec![Cell::Text("alpha"), Cell::Num(10.0), Cell::Text("a\tb")],
            vec![Cell::Text("beta"), Cell::Num(2.5), Cell::Text("say \"hi\"")],
            vec![Cell::Text("gamma"), Cell::Num(-3.0), Cell::Text("x\ny")],
        ],
    );
    let o = open_in(&p, c.path()).unwrap();
    assert_eq!(o.origin, Origin::ExcelTsv);
    assert!(o.is_excel, "Excel tabs have no Line or Tag columns (D-4)");
    assert!(!o.header.iter().any(|h| h == "Line" || h == "Tag"));
    assert_eq!(o.delimiter, b'\t');
    assert_eq!(o.header, ["Name", "Size", "Note"]);
    assert_eq!(o.index.len(), 3);
    assert_eq!(field(&o, 1, 0), "alpha");
    assert_eq!(field(&o, 1, 1), "10");
    assert_eq!(field(&o, 1, 2), "a\tb"); // a tab inside a cell survives quoting
    assert_eq!(field(&o, 2, 1), "2.5");
    assert_eq!(field(&o, 2, 2), "say \"hi\"");
    assert_eq!(field(&o, 3, 2), "x\ny"); // a newline inside a cell stays one record
    let tsv = o.working.clone();
    assert!(tsv.starts_with(c.path()) && tsv.extension().unwrap() == "tsv");
    drop(o);
    assert!(!tsv.exists());
}

#[test]
fn xlsx_reads_only_the_first_sheet() {
    let c = cache();
    let p = c.path().join("book.xlsx");
    let mut wb = Workbook::new();
    let date = Format::new().set_num_format("yyyy-mm-dd hh:mm:ss");
    {
        let ws = wb.add_worksheet();
        ws.write_string(0, 0, "Id").unwrap();
        ws.write_string(0, 1, "When").unwrap();
        ws.write_string(0, 2, "Flag").unwrap();
        ws.write_string(0, 3, "Text").unwrap();
        ws.write_number(1, 0, 7).unwrap();
        let dt = ExcelDateTime::from_ymd(2024, 3, 5)
            .unwrap()
            .and_hms(12, 34, 56)
            .unwrap();
        ws.write_datetime_with_format(1, 1, &dt, &date).unwrap();
        ws.write_boolean(1, 2, true).unwrap();
        ws.write_string(1, 3, "tab\there, \"quoted\"\nnewline")
            .unwrap();
        // Row 3 leaves column B and C empty.
        ws.write_number(2, 0, 1.5).unwrap();
        ws.write_string(2, 3, "end").unwrap();
    }
    {
        let ws2 = wb.add_worksheet();
        ws2.write_string(0, 0, "Other").unwrap();
        ws2.write_string(1, 0, "ignored").unwrap();
    }
    wb.save(&p).unwrap();
    let o = open_in(&p, c.path()).unwrap();
    assert_eq!(o.header, ["Id", "When", "Flag", "Text"]);
    assert_eq!(o.index.len(), 2);
    assert_eq!(field(&o, 1, 0), "7");
    assert_eq!(field(&o, 1, 1), "2024-03-05 12:34:56");
    assert_eq!(field(&o, 1, 2), "TRUE");
    assert_eq!(field(&o, 1, 3), "tab\there, \"quoted\"\nnewline");
    assert_eq!(field(&o, 2, 0), "1.5");
    assert_eq!(field(&o, 2, 1), "");
    assert_eq!(field(&o, 2, 3), "end");
    assert!(o.is_excel);
}

#[test]
fn xlsx_with_only_a_header_row_opens_with_no_rows() {
    // TLE's file open has no content check on the Excel branch.
    let c = cache();
    let p = c.path().join("h.xlsx");
    let mut wb = Workbook::new();
    wb.add_worksheet().write_string(0, 0, "Only").unwrap();
    wb.save(&p).unwrap();
    let o = open_in(&p, c.path()).unwrap();
    assert_eq!(o.header, ["Only"]);
    assert!(o.index.is_empty() && o.is_excel);
}

#[test]
fn excel_routing_is_a_case_insensitive_suffix_with_no_dot() {
    use std::path::Path;
    use timeline_reviewer_ingest::excel::{is_excel, is_xls};
    // `arg1.EndsWith("xlsx", OrdinalIgnoreCase) || arg1.EndsWith("xls", OrdinalIgnoreCase)`.
    for p in [
        "a.xlsx",
        "a.XLSX",
        "a.Xls",
        "a.xls",
        "fooxls",
        "fooxlsx",
        "/d/x.y.xls",
    ] {
        assert!(is_excel(Path::new(p)), "{p}");
    }
    for p in [
        "a.xlsm",
        "a.xlsb",
        "a.xls.csv",
        "a.csv",
        "xl",
        "a.xlsx.bak",
        "a.XLSM",
    ] {
        assert!(!is_excel(Path::new(p)), "{p}");
    }
    assert!(is_xls(Path::new("fooxls")) && !is_xls(Path::new("a.xlsx")));
}

#[test]
fn a_dotless_xls_name_is_read_as_excel_and_an_xlsm_as_text() {
    let c = cache();
    let rows = [
        vec![Cell::Text("Name"), Cell::Text("N")],
        vec![Cell::Text("a"), Cell::Num(1.0)],
    ];
    let p = c.path().join("fooxls");
    write_xls(&p, &rows);
    let o = open_in(&p, c.path()).unwrap();
    assert!(o.is_excel);
    assert_eq!(o.header, ["Name", "N"]);
    assert_eq!(field(&o, 1, 0), "a");
    // The same bytes under an .xlsm name are Generic CSV text, not a workbook.
    let q = c.path().join("book.xlsm");
    std::fs::copy(&p, &q).unwrap();
    assert!(!open_in(&q, c.path()).is_ok_and(|o| o.is_excel));
}

#[test]
fn a_corrupt_workbook_is_an_excel_error() {
    let c = cache();
    let p = write(c.path(), "bad.xlsx", b"this is not a zip");
    let tsv = c.path().join("out.tsv");
    assert!(matches!(
        excel_to_tsv(&p, &tsv, None),
        Err(IngestError::Excel(_))
    ));
    assert!(matches!(open_in(&p, c.path()), Err(IngestError::Excel(_))));
}

#[test]
fn text_files_are_not_excel() {
    let c = cache();
    let p = write(c.path(), "a.csv", b"a,b\n1,2\n");
    assert!(!open_in(&p, c.path()).unwrap().is_excel);
}
