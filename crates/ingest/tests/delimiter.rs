//! Acceptance 3: Generic CSV delimiter rules match `[TFP GenericCsv.cs:19,41-67]` on 12+
//! table-driven cases (O-14), and #TYPE handling (O-15).

mod common;
use common::*;
use std::path::Path;
use timeline_reviewer_ingest::delimiter::generic_delimiter;

// (file name, file text, expected delimiter, why)
const CASES: &[(&str, &str, u8, &str)] = &[
    ("a.csv", "a,b,c\n1,2,3\n", b',', "commas"),
    ("a.csv", "a\tb\tc\n", b'\t', "tabs in a .csv"),
    ("a.csv", "a|b|c|d\n", b'|', "pipes"),
    ("a.csv", "a;b;c\n", b';', "semicolons"),
    (
        "a.tsv",
        "a,b,c,d\n",
        b'\t',
        ".tsv is tab whatever the header holds",
    ),
    (
        "a.TSV",
        "a;b\n",
        b'\t',
        ".TSV extension is case-insensitive",
    ),
    (
        ".tsv",
        "a,b,c\n",
        b'\t',
        "a file named exactly .tsv ends with .tsv: tab",
    ),
    (
        "dir/.TSV",
        "a;b\n",
        b'\t',
        "same rule with a folder and upper case",
    ),
    ("a.tsvx", "a,b\n", b',', "only a trailing .tsv counts"),
    ("a.txt", "a,b\tc\n", b',', "tie comma/tab goes to comma"),
    ("a.txt", "a\tb|c\n", b'\t', "tie tab/pipe goes to tab"),
    ("a.txt", "a|b;c\n", b'|', "tie pipe/semicolon goes to pipe"),
    ("a.txt", "abc\n", b',', "no delimiter at all: comma"),
    (
        "a.txt",
        "a;b;c,d\n",
        b';',
        "higher count beats earlier candidate",
    ),
    (
        "a.csv",
        "#TYPE System.Object\nName;Id;X\n1;2;3\n",
        b';',
        "#TYPE line is skipped for detection",
    ),
    (
        "a.csv",
        "#TYPE a,b,c,d\r\nx|y|z\r\n",
        b'|',
        "#TYPE with CRLF, header after it",
    ),
    (
        "a.csv",
        "#TYPE one\n#TYPE two\nq;r\n",
        b';',
        "every leading #TYPE line is skipped",
    ),
    (
        "a.csv",
        "a,b|c|d|e\n1,2\n",
        b'|',
        "only the header line is counted, not the rows",
    ),
    ("a.csv", "", b',', "empty input: comma"),
    (
        "a.csv",
        "\na;b;c\n",
        b',',
        "blank first line is the header line: comma",
    ),
];

#[test]
fn table_driven_cases() {
    assert!(CASES.len() >= 12);
    for (name, text, want, why) in CASES {
        let got = generic_delimiter(Path::new(name), text.as_bytes());
        assert_eq!(got, *want, "{name} {text:?}: {why}");
    }
}

#[test]
fn open_uses_the_rules_end_to_end() {
    let c = cache();
    for (name, body, want) in [
        ("semi.csv", "a;b;c\n1;2;3\n", b';'),
        ("pipe.txt", "a|b\n1|2\n", b'|'),
        ("t.tsv", "a,b\tc\n1,2\t3\n", b'\t'),
        ("ps.csv", "#TYPE X\nA\tB\n1\t2\n", b'\t'),
    ] {
        let p = write(c.path(), name, body.as_bytes());
        let o = open_in(&p, c.path()).unwrap();
        assert_eq!(o.delimiter, want, "{name}");
        assert!(o.header.len() >= 2, "{name}: {:?}", o.header);
        assert_eq!(o.index.len(), 1);
    }
}
