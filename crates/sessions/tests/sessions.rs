//! M5 acceptance 7 (SPEC §3.8, N-02): the manual's `.tle_sess` sample parses, and a session
//! write then read round-trips with only the `SessionFiles` key.

use std::path::PathBuf;
use timeline_reviewer_sessions::{
    Session, SessionFile, from_json, is_windows_path, read_session, title_suffix, to_json,
    write_session,
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn manual_sample_parses() {
    let s = read_session(&fixture("manual_sample.tle_sess")).unwrap();
    assert_eq!(s.files.len(), 2);
    assert_eq!(
        s.files[0].path,
        "C:\\temp\\20220913030423_RECmd_Batch_Kroll_Batch_Output.csv"
    );
    assert_eq!(
        s.files[1].path,
        "C:\\temp\\20220913030450_RECmd_Batch_Kroll_Batch_Output.csv"
    );
    assert!(s.files.iter().all(|f| f.tagged_lines.is_empty()));
    assert!(is_windows_path(&s.files[0].path));
    assert!(!is_windows_path("/Users/me/case/x.csv"));
}

#[test]
fn writer_is_compact_where_the_manual_sample_is_indented() {
    // The manual's sample is tab-indented; TLE saves with compact `ToJson`, so the writer
    // does not reproduce it. It reads the sample and writes the same session, compact.
    let text = std::fs::read_to_string(fixture("manual_sample.tle_sess")).unwrap();
    let s = from_json(&text).unwrap();
    let json = to_json(&s).unwrap();
    assert!(!json.contains(['\n', '\t', ' ']));
    assert!(
        json.starts_with(r#"{"SessionFiles":{"C:\\temp\\2022"#),
        "{json}"
    );
    assert_eq!(from_json(&json).unwrap(), s);
    assert_eq!(
        to_json(&Session {
            files: vec![SessionFile {
                path: "/a".into(),
                tagged_lines: vec![1]
            }]
        })
        .unwrap(),
        r#"{"SessionFiles":{"/a":[1]}}"#
    );
}

#[test]
fn write_then_read_round_trips_with_only_session_files() {
    let s = Session {
        files: vec![
            SessionFile {
                path: "/Users/me/case/z.csv".into(),
                tagged_lines: vec![57, 12],
            },
            SessionFile {
                path: "/Users/me/case/b \"q\".csv".into(),
                tagged_lines: vec![],
            },
            SessionFile {
                path: "C:\\temp\\old.csv".into(),
                tagged_lines: vec![1],
            },
        ],
    };
    let json = to_json(&s).unwrap();
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["SessionFiles"], "no other keys (TLE's exact shape)");
    assert_eq!(
        v["SessionFiles"]["/Users/me/case/z.csv"],
        serde_json::json!([57, 12])
    );
    assert_eq!(
        from_json(&json).unwrap(),
        s,
        "order and line order are kept"
    );
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("case.tle_sess");
    write_session(&p, &s).unwrap();
    assert_eq!(read_session(&p).unwrap(), s);
    assert!(!dir.path().join(".case.tle_sess.tmp").exists());
    // An empty session is still TLE-shaped.
    let empty = to_json(&Session::default()).unwrap();
    assert_eq!(empty, r#"{"SessionFiles":{}}"#);
    assert!(from_json(&empty).unwrap().files.is_empty());
}

#[test]
fn tolerant_reads() {
    let tle =
        r#"{"SessionFiles": {"/a/z.csv": [12, 57], "/a/b.csv": [], "/a/m.csv": null}, "Other": 1}"#;
    let s = from_json(tle).unwrap();
    let order: Vec<&str> = s.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(order, ["/a/z.csv", "/a/b.csv", "/a/m.csv"]);
    assert_eq!(s.files[0].tagged_lines, [12, 57]);
    // Not JSON at all still reads: the legacy path takes each word as a path.
    let words = from_json("not json").unwrap();
    assert_eq!(words.files.len(), 2);
    assert!(from_json("\u{feff}{\"SessionFiles\": {}}").is_ok());
}

#[test]
fn legacy_plain_array_format_opens_without_tags() {
    let s = from_json(r#"["/a/one.csv", "C:\\x\\two.csv", "/a/one.csv"]"#).unwrap();
    let paths: Vec<&str> = s.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["/a/one.csv", "C:\\x\\two.csv"]);
    assert!(s.files.iter().all(|f| f.tagged_lines.is_empty()));
    // Numbers in the array are read as text paths; a null in it throws.
    assert_eq!(from_json("[1, 2]").unwrap().files.len(), 2);
    assert!(from_json("[1, null]").is_err());
    // Saving always uses the SessionFiles shape.
    assert!(to_json(&s).unwrap().contains("SessionFiles"));
}

#[test]
fn title_shows_the_session_path() {
    assert_eq!(
        title_suffix(std::path::Path::new("/c/x.tle_sess")),
        " | Session: /c/x.tle_sess"
    );
}

// `SessionFiles` is `Dictionary<string, List<int>>` (members.json): tags are i32. ServiceStack
// swallows a property that fails to convert, so a bad tag leaves an EMPTY session (no error);
// duplicate tags stay as written. `servicestack.rs` has the full rules; the measured cases are
// in `servicestack.rs` (tests) and `fixtures/servicestack/`.
#[test]
fn tags_are_i32_and_a_bad_tag_empties_the_session() {
    // Negative tags parse.
    let neg = from_json(r#"{"SessionFiles":{"/a.csv":[1,-3,-2147483648,2147483647]}}"#).unwrap();
    assert_eq!(neg.files[0].tagged_lines, [1, -3, i32::MIN, i32::MAX]);
    assert!(to_json(&neg).unwrap().contains("-2147483648"));
    assert_eq!(from_json(&to_json(&neg).unwrap()).unwrap(), neg);
    // Past i32 range, fractional, and non-numeric tags empty the session, and take the good
    // files with them. `from_json` returns Ok: TLE logs nothing.
    for bad in [
        r#"{"SessionFiles":{"/a.csv":[1,2],"/b.csv":[2147483648]}}"#,
        r#"{"SessionFiles":{"/a.csv":[-2147483649]}}"#,
        r#"{"SessionFiles":{"/a.csv":[4294967296]}}"#,
        r#"{"SessionFiles":{"/a.csv":[1.5]}}"#,
        r#"{"SessionFiles":{"/a.csv":["x"]}}"#,
    ] {
        assert!(from_json(bad).unwrap().files.is_empty(), "{bad}");
    }
    // A numeric string is a number.
    assert_eq!(
        from_json(r#"{"SessionFiles":{"/a.csv":["5"]}}"#)
            .unwrap()
            .files[0]
            .tagged_lines,
        [5]
    );
    let dup = from_json(r#"{"SessionFiles":{"/a.csv":[5,5,2]}}"#).unwrap();
    assert_eq!(dup.files[0].tagged_lines, vec![5, 5, 2]);
}

// A repeated path in the JSON object: ServiceStack's `to[mapKey] = value`, so the last array
// replaces the first (no merge) and the path keeps its first position.
#[test]
fn a_repeated_path_keeps_the_last_array_in_the_first_position() {
    let s = from_json(r#"{"SessionFiles":{"/a.csv":[1,2],"/b.csv":[9],"/a.csv":[7],"/c.csv":[]}}"#)
        .unwrap();
    let got: Vec<(&str, &[i32])> = s
        .files
        .iter()
        .map(|f| (f.path.as_str(), f.tagged_lines.as_slice()))
        .collect();
    assert_eq!(
        got,
        [
            ("/a.csv", &[7][..]),
            ("/b.csv", &[9][..]),
            ("/c.csv", &[][..])
        ]
    );
    // A later null replaces too (an empty list here).
    let s = from_json(r#"{"SessionFiles":{"/a.csv":[1],"/a.csv":null}}"#).unwrap();
    assert_eq!(s.files.len(), 1);
    assert!(s.files[0].tagged_lines.is_empty());
}
