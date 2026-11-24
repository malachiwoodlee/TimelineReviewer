//! Replays `fixtures/servicestack/expected.json`, `expected_r5.json` and `expected_r6.json`: what ServiceStack.Text
//! 10.4.0 (da90504), TLE's bundled build, returned for each session text read the way TLE reads a session file. A mismatch lists every input
//! that differs. `writer_expected.json` holds the bundled `ToJson` output for 50 sessions.

use serde_json::Value;
use std::path::PathBuf;
use timeline_reviewer_sessions::{Session, SessionError, SessionFile, from_json, to_json};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/servicestack")
        .join(name)
}

fn load(name: &str) -> Vec<Value> {
    serde_json::from_str(&std::fs::read_to_string(fixture(name)).unwrap()).unwrap()
}

fn expected() -> Vec<Value> {
    // `SST_EXPECTED=<file>` replays another harness output (a fresh fuzz seed, say).
    match std::env::var_os("SST_EXPECTED") {
        Some(p) => {
            serde_json::from_str(&std::fs::read_to_string(PathBuf::from(p)).unwrap()).unwrap()
        }
        None => {
            let mut all = load("expected.json");
            all.extend(load("expected_r5.json"));
            all.extend(load("expected_r6.json"));
            all
        }
    }
}

/// What the library produced, in the harness's shape: `files` (null tag lists as empty, since
/// TLE opens the file without tags either way), `nre`, or `error`.
fn render(input: &str) -> String {
    match from_json(input) {
        Ok(s) => format!(
            "files {:?}",
            s.files
                .iter()
                .map(|f| (f.path.clone(), f.tagged_lines.clone()))
                .collect::<Vec<_>>()
        ),
        Err(SessionError::UncaughtNullReference) => "nre".into(),
        Err(SessionError::Caught { exception, message }) => {
            format!("error {exception}: {message}")
        }
        Err(e) => panic!("unexpected {e}"),
    }
}

fn render_expected(e: &Value) -> String {
    match e["result"].as_str().unwrap() {
        "files" => format!(
            "files {:?}",
            e["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    let tags: Vec<i32> = f["tags"]
                        .as_array()
                        .map(|a| a.iter().map(|n| n.as_i64().unwrap() as i32).collect())
                        .unwrap_or_default();
                    (f["path"].as_str().unwrap().to_string(), tags)
                })
                .collect::<Vec<_>>()
        ),
        "nre" => "nre".into(),
        "error" => format!(
            "error {}: {}",
            e["exception"].as_str().unwrap(),
            e["message"].as_str().unwrap()
        ),
        other => panic!("unknown result {other}"),
    }
}

fn known_divergent() -> Vec<String> {
    serde_json::from_str(&std::fs::read_to_string(fixture("known_divergent.json")).unwrap())
        .unwrap()
}

/// Every well-formed input matches. The only differences are the inputs in
/// `known_divergent.json`: malformed JSON (unquoted keys, stray brackets, cut-off text) where the
/// emulation reads the junk differently from the library. TLE never writes such files; the
/// list is exact, so a fix that closes one of them fails here until the list is trimmed.
#[test]
fn every_measured_input_reads_as_the_servicestack_build_read_it() {
    let cases = expected();
    assert!(cases.len() >= 300, "{} cases", cases.len());
    let mut bad: Vec<String> = Vec::new();
    for c in &cases {
        let input = c["input"].as_str().unwrap();
        let (got, want) = (render(input), render_expected(c));
        if got != want {
            bad.push(input.to_string());
        }
    }
    // `SST_WRITE_BAD=<file>` rewrites the known list (after a deliberate change).
    if let Some(p) = std::env::var_os("SST_WRITE_BAD") {
        std::fs::write(p, serde_json::to_string_pretty(&bad).unwrap()).unwrap();
        return;
    }
    if std::env::var_os("SST_EXPECTED").is_some() {
        assert!(bad.is_empty(), "{} differ: {bad:?}", bad.len());
        return;
    }
    let mut known = known_divergent();
    bad.sort();
    known.sort();
    assert_eq!(
        bad,
        known,
        "{} of {} inputs differ from the library",
        bad.len(),
        cases.len()
    );
}

#[test]
fn the_review_probes_by_name() {
    let tags = |t: &str| -> Vec<(String, Vec<i32>)> {
        from_json(t)
            .unwrap()
            .files
            .into_iter()
            .map(|f| (f.path, f.tagged_lines))
            .collect()
    };
    // A bad tag leaves an empty session, with no error.
    assert!(tags(r#"{"SessionFiles":{"/a":[1],"/b":[1.5]}}"#).is_empty());
    assert!(tags(r#"{"SessionFiles":{"/a":[2147483648]}}"#).is_empty());
    assert!(tags(r#"{"SessionFiles":{"/a":[true]}}"#).is_empty());
    assert_eq!(
        tags(r#"{"SessionFiles":{"/a":["5"]}}"#),
        [("/a".into(), vec![5])]
    );
    // The empty key shifts the reader by one token.
    assert_eq!(
        tags(r#"{"SessionFiles":{"":[1],"/b":[2]}}"#),
        [(":[2]}".to_string(), vec![])]
    );
    // Repeated path: last wins in the first position. Legacy array: first wins.
    assert_eq!(
        tags(r#"{"SessionFiles":{"/a":[1],"/b":[2],"/a":[3]}}"#),
        [("/a".into(), vec![3]), ("/b".into(), vec![2])]
    );
    assert_eq!(tags(r#"["/x","/y","/x"]"#).len(), 2);
    // `"/a": null` is a null list: the file opens with no tags.
    assert_eq!(
        tags(r#"{"SessionFiles":{"/a":null}}"#),
        [("/a".into(), vec![])]
    );
    // An empty file and `SessionFiles: null` hit TLE's NullReferenceException.
    assert!(matches!(
        from_json(""),
        Err(SessionError::UncaughtNullReference)
    ));
    assert!(matches!(
        from_json(r#"{"SessionFiles":null}"#),
        Err(SessionError::UncaughtNullReference)
    ));
    // A BOM alone is an empty file.
    assert!(matches!(
        from_json("\u{feff}"),
        Err(SessionError::UncaughtNullReference)
    ));
    let null_key = caught("[1, null]");
    assert_eq!(null_key.0, "System.ArgumentNullException");
    assert_eq!(null_key.1, "Value cannot be null. (Parameter 'key')");
}

/// TLE's outer `catch` takes it: `Caught`, never the uncaught NRE.
fn caught(t: &str) -> (String, String) {
    match from_json(t) {
        Err(e @ SessionError::Caught { .. }) => {
            assert!(!e.is_uncaught(), "{t:?}");
            let SessionError::Caught { exception, message } = e else {
                unreachable!()
            };
            (exception, message)
        }
        other => panic!("{t:?}: {other:?}"),
    }
}

/// Only a `SerializationException` (first non-blank character is not `{`) falls back to the
/// legacy read. Every other throw from the object read is caught with no legacy read, even
/// where the legacy read would have succeeded.
#[test]
fn only_a_serialization_exception_reaches_the_legacy_read() {
    // Not `{`: legacy read.
    assert_eq!(from_json(r#"["a","b"]"#).unwrap().files.len(), 2);
    assert_eq!(from_json("not json").unwrap().files.len(), 2);
    // Object-read throws: Caught, whatever the legacy read would have made of the text.
    let index = (
        "System.IndexOutOfRangeException",
        "Index was outside the bounds of the array.",
    );
    for t in [
        r#"{"SessionFiles":""#,
        r#"{{"Sessio"#,
        r#"{"SessionFiles":{"/a":[1]},"x":"\x4"#,
        " ",
    ] {
        assert_eq!(caught(t), (index.0.into(), index.1.into()), "{t:?}");
    }
    assert_eq!(
        caught(r#"{"\u12"}"#),
        (
            "System.FormatException".into(),
            "The input string '12\"}' was not in a correct format.".into()
        )
    );
    // A blind skip counts UTF-16 units: an emoji where the dictionary's `{` belongs leaves
    // its other half, which reads out as U+FFFD.
    let key = from_json("{\"SessionFiles\":\u{1F600}{\"/a\":[1]}")
        .unwrap()
        .files
        .remove(0)
        .path;
    assert_eq!(key, "\u{FFFD}{/a:[1]");
}

/// Every class of exception the legacy read can throw, with the exact .NET type and message
/// from the bundled DLL (`expected_r5.json` holds the same inputs).
#[test]
fn parse_carries_the_dotnet_exception() {
    let parse = caught;
    let index = (
        "System.IndexOutOfRangeException",
        "Index was outside the bounds of the array.",
    );
    let range = (
        "System.ArgumentOutOfRangeException",
        "Specified argument was out of the range of valid values.",
    );
    for (text, want) in [
        (" ", index),
        ("\t\n", index),
        (r#"["a"#, index),
        (r#"["a","b""#, index),
        (r#""a"#, index),
        (r#"["a\u12"]"#, index),
        ("[", range),
        ("  [", range),
    ] {
        assert_eq!(parse(text), (want.0.into(), want.1.into()), "{text:?}");
    }
    assert_eq!(
        parse(r#"["\u00zz"]"#),
        (
            "System.FormatException".into(),
            "The input string '00zz' was not in a correct format.".into()
        )
    );
    assert_eq!(
        parse(r#"["\x4z"]"#).1,
        "The input string '4z' was not in a correct format."
    );
    // FromJson returned a list holding a null; TLE's own ContainsKey(null) throws.
    for t in ["null", "[null]", r#"["a",]"#, "[,]", "}"] {
        assert_eq!(
            caught(t),
            (
                "System.ArgumentNullException".into(),
                "Value cannot be null. (Parameter 'key')".into()
            ),
            "{t}"
        );
    }
    // FromJson returns an object for these: Ok, even when empty.
    for t in ["{", r#"{"a"#, "[]", "[ ]", "]", "{]"] {
        assert!(from_json(t).is_ok(), "{t}");
    }
}

/// Surrogate escapes join into one code point; a half with no partner is U+FFFD.
#[test]
fn surrogate_escapes_join() {
    let key = |t: &str| from_json(t).unwrap().files.remove(0).path;
    assert_eq!(
        key(r#"{"SessionFiles":{"/e/\ud83d\ude00.csv":[1]}}"#),
        "/e/\u{1f600}.csv"
    );
    assert_eq!(key(r#"{"SessionFiles":{"\uD83D\uDE00":[1]}}"#), "\u{1f600}");
    assert_eq!(key(r#"{"SessionFiles":{"a\ud83dz":[1]}}"#), "a\u{fffd}z");
    assert_eq!(
        key(r#"{"SessionFiles":{"\ude00\ud83d":[1]}}"#),
        "\u{fffd}\u{fffd}"
    );
    assert_eq!(
        key(r#"{"SessionFiles":{"\ud83d\ud83d\ude00":[1]}}"#),
        "\u{fffd}\u{1f600}"
    );
}

/// The writer is ServiceStack's compact `ToJson`, byte for byte, for 50 sessions measured from
/// the bundled DLL; each also reads back to the session that was written.
#[test]
fn writer_matches_the_bundled_tojson() {
    let cases = load("writer_expected.json");
    assert_eq!(cases.len(), 50);
    for c in &cases {
        let session = Session {
            files: c["session"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| SessionFile {
                    path: f["path"].as_str().unwrap().to_string(),
                    tagged_lines: f["tags"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|n| n.as_i64().unwrap() as i32)
                        .collect(),
                })
                .collect(),
        };
        let want = c["json"].as_str().unwrap();
        let got = to_json(&session).unwrap();
        assert_eq!(got, want, "{session:?}");
        assert_eq!(from_json(&got).unwrap(), session, "{got}");
    }
}
