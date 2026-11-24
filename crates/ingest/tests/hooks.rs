//! Ingest-side hooks for the fidelity findings (X1, X11 to X14, TLE's file open).

mod common;
use common::*;
use std::path::PathBuf;
use timeline_reviewer_core::MessageLevel;
use timeline_reviewer_ingest::paths::{
    OpenTarget, from_command_line, from_open_event, from_window_drop, resolve_path,
};
use timeline_reviewer_ingest::queue::LoadQueue;
use timeline_reviewer_ingest::{IngestError, LoadFailure, SIZE_WARNING_BYTES};

#[test]
fn x1_a_failed_row_keeps_the_rows_before_it() {
    let c = cache();
    let p = write(c.path(), "tl.csv", b"a,b\n1,x\n2,y\n3,BAD\n4,z\n");
    let mut o = open_in(&p, c.path()).unwrap();
    assert_eq!(o.index.len(), 4);
    let kept = o.apply_load_failure(&LoadFailure {
        line: 3,
        message: "The conversion cannot be performed.".into(),
    });
    assert_eq!(kept, 2);
    assert_eq!(
        o.index.len(),
        2,
        "tab keeps every row read before the failure"
    );
    assert_eq!(field(&o, 2, 1), "y");
    assert!(o.record(3).is_none());
    let hint = "For more information, enable debug messages via View | Show Debug messages. Each successfully processed row is shown in the debug output (plugin dependent), so the bad data is generally the row following the last row shown in debug output";
    let tail: Vec<(MessageLevel, &str)> = o
        .messages
        .iter()
        .skip(1) // `Loading "{path}"...`
        .map(|m| (m.level, m.text.as_str()))
        .collect();
    // `Error processing {Filename}: {Msg}` with the full path (the path as opened) and Msg = message,
    // CRLF CRLF, raw record (Log.Error). Serilog quotes both strings and the sink drops the
    // CRLF pair; the record's bare LF stays. Then the hint at Information (no arguments).
    let full = format!(
        "Error processing \"{}\": \"The conversion cannot be performed.3,BAD\n\"",
        p.display()
    );
    assert_eq!(
        tail,
        [
            (MessageLevel::Error, full.as_str()),
            (MessageLevel::Info, hint)
        ]
    );
}

#[test]
fn x1_failure_on_line_one_leaves_an_empty_tab() {
    let c = cache();
    let p = write(c.path(), "tl.csv", b"a\nBAD\nok\n");
    let mut o = open_in(&p, c.path()).unwrap();
    assert_eq!(
        o.apply_load_failure(&LoadFailure {
            line: 1,
            message: "m".into()
        }),
        0
    );
    assert!(o.index.is_empty());
}

#[test]
fn read_file_messages_use_tle_wording_and_full_paths() {
    let c = cache();
    let p = write(c.path(), "z.csv", b"");
    let e = open_in(&p, c.path()).err().unwrap();
    assert!(matches!(e, IngestError::Empty));
    let full = p.display().to_string();
    assert_eq!(e.tle_message(&full), "0 byte file detected. Skipping...");
    assert_eq!(e.level(), MessageLevel::Warning);
    for (n, body) in [("h.csv", &b"a,b\n"[..]), ("blank.csv", b"\n")] {
        let p = write(c.path(), n, body);
        let full = p.display().to_string();
        let e = open_in(&p, c.path()).err().unwrap();
        assert_eq!(
            e.tle_message(&full),
            format!("No content found in \"{full}\"! Aborting...")
        );
        assert_eq!(e.level(), MessageLevel::Warning);
    }
    let p = write(c.path(), "bad.xlsx", b"nope");
    let e = open_in(&p, c.path()).err().unwrap();
    let ex = "Error loading Excel spreadsheet. Try using EZViewer instead as it has better Excel support. Error: \"";
    let m = e.tle_message(&p.display().to_string());
    assert!(m.starts_with(ex), "{m}");
    assert_eq!(e.level(), MessageLevel::Error);
    let miss = c.path().join("missing.csv");
    let e = open_in(&miss, c.path()).err().unwrap();
    let m = e.tle_message(&miss.display().to_string());
    assert_eq!(
        m,
        format!(
            "Error loading file \"{}\": \"No such file or directory (os error 2)\"",
            miss.display()
        )
    );
    assert_eq!(e.level(), MessageLevel::Error);
}

#[test]
fn open_starts_the_messages_with_the_loading_line_at_information() {
    let c = cache();
    let p = write(c.path(), "l.csv", b"a,b\n1,2\n");
    let o = open_in(&p, c.path()).unwrap();
    assert_eq!(o.messages.len(), 1, "{:?}", o.messages);
    assert_eq!(o.messages[0].level, MessageLevel::Info);
    assert_eq!(
        o.messages[0].text,
        format!("Loading \"{}\"...", p.display())
    );
    assert_eq!(
        timeline_reviewer_ingest::loading_message(&p),
        o.messages[0],
        "the same line an Err caller writes first"
    );
}

#[test]
fn bad_data_in_a_generic_csv_logs_tles_warning_but_a_tsv_is_silent() {
    let c = cache();
    // A quote inside an unquoted field, and text after a closing quote.
    let body = b"a,b\n1,x\"y\n2,\"p\"q\n3,ok\n";
    let p = write(c.path(), "bad.csv", body);
    let o = open_in(&p, c.path()).unwrap();
    let w: Vec<&str> = o
        .messages
        .iter()
        .filter(|m| m.level == MessageLevel::Warning)
        .map(|m| m.text.as_str())
        .collect();
    assert_eq!(
        w,
        [
            "Bad data found in \"x\\\"y\"! Skipping. Raw data: \"1,x\\\"y\n\"",
            "Bad data found in \"\\\"p\\\"q\"! Skipping. Raw data: \"2,\\\"p\\\"q\n\"",
        ]
    );
    assert_eq!(o.index.len(), 3);
    // `BadDataFound = tsv ? null : ...`: a .tsv gets no handler. So does a clean quoted file.
    let p = write(c.path(), "bad.tsv", b"a\tb\n1\tx\"y\n2\tz\n");
    let o = open_in(&p, c.path()).unwrap();
    assert!(o.messages.iter().all(|m| m.level != MessageLevel::Warning));
    let p = write(
        c.path(),
        "ok.csv",
        b"a,b\n\"1,5\",\"he said \"\"hi\"\"\"\n\"\",x\n",
    );
    let o = open_in(&p, c.path()).unwrap();
    assert!(o.messages.iter().all(|m| m.level != MessageLevel::Warning));
    // A file named exactly `.tsv` is a TSV too.
    let p = write(c.path(), ".tsv", b"a\tb\n1\tx\"y\n");
    let o = open_in(&p, c.path()).unwrap();
    assert_eq!(o.delimiter, b'\t');
    assert!(o.messages.iter().all(|m| m.level != MessageLevel::Warning));
}

#[test]
fn malformed_utf16_is_silent_like_tle() {
    let c = cache();
    // BOM, "a,b\n1,2\n", then a lone high surrogate.
    let mut b = vec![0xFF, 0xFE];
    for u in "a,b\n1,2\n".encode_utf16() {
        b.extend_from_slice(&u.to_le_bytes());
    }
    b.extend_from_slice(&0xD800u16.to_le_bytes());
    let p = write(c.path(), "m.csv", &b);
    let o = open_in(&p, c.path()).unwrap();
    assert!(o.messages.iter().all(|m| m.level != MessageLevel::Warning));
}

#[test]
fn size_warning_threshold_and_text() {
    assert_eq!(SIZE_WARNING_BYTES, 1_048_576_000);
    // Files over the threshold warn; a sparse file avoids writing a gigabyte.
    let c = cache();
    let p = c.path().join("big.csv");
    let f = std::fs::File::create(&p).unwrap();
    f.set_len(SIZE_WARNING_BYTES + 1).unwrap();
    {
        use std::io::{Seek, SeekFrom, Write};
        let mut f = f;
        f.seek(SeekFrom::Start(0)).unwrap();
        f.write_all(b"a,b\n1,2\n").unwrap();
    }
    let o = open_in(&p, c.path()).unwrap();
    let w: Vec<_> = o
        .messages
        .iter()
        .filter(|m| m.level == MessageLevel::Warning)
        .collect();
    assert_eq!(w.len(), 1);
    assert_eq!(
        w[0].text,
        "The selected file is 1,048,576,001 in size and will take time to load. TLE can handle files at least 14 GB in size, but be patient..."
    );
    // At exactly the threshold there is no warning.
    let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
    f.set_len(SIZE_WARNING_BYTES).unwrap();
    let o = open_in(&p, c.path()).unwrap();
    assert!(o.messages.iter().all(|m| m.level != MessageLevel::Warning));
}

fn tree() -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("dir");
    std::fs::create_dir_all(d.join("sub")).unwrap();
    std::fs::write(d.join("b.csv"), "x").unwrap();
    std::fs::write(d.join("a.txt"), "x").unwrap();
    std::fs::write(d.join("noext"), "x").unwrap();
    std::fs::write(d.join("sub").join("deep.csv"), "x").unwrap();
    (t, d)
}

#[test]
fn x13_dropped_folders_are_ignored() {
    let (t, d) = tree();
    let f = t.path().join("one.csv");
    std::fs::write(&f, "x").unwrap();
    let got = from_window_drop([d.clone(), f.clone(), t.path().join("missing.csv")]);
    assert_eq!(got, vec![f]);
}

#[test]
fn x14_command_line_folder_lists_every_file_one_level() {
    let (t, d) = tree();
    match from_command_line([d.clone()]) {
        OpenTarget::Files(v) => {
            let names: Vec<_> = v
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect();
            assert_eq!(
                names,
                ["a.txt", "b.csv", "noext"],
                "no extension filter, no recursion"
            );
        }
        o => panic!("{o:?}"),
    }
    // Only the first argument is read.
    let other = t.path().join("other.csv");
    std::fs::write(&other, "x").unwrap();
    assert_eq!(
        from_command_line([other.clone(), d.join("b.csv")]),
        OpenTarget::Files(vec![other])
    );
    // .tle_sess in any case loads as a session.
    let s = t.path().join("Case.TLE_SESS");
    std::fs::write(&s, "{}").unwrap();
    assert_eq!(from_command_line([s.clone()]), OpenTarget::Session(s));
    assert_eq!(
        from_command_line(Vec::<PathBuf>::new()),
        OpenTarget::Nothing
    );
    assert_eq!(resolve_path(&t.path().join("nope")), OpenTarget::Nothing);
}

#[test]
fn open_events_expand_folders_and_split_sessions() {
    let (t, d) = tree();
    let s = t.path().join("a.tle_sess");
    std::fs::write(&s, "{}").unwrap();
    let (files, sessions) = from_open_event([d, s.clone()]);
    assert_eq!(files.len(), 3);
    assert_eq!(sessions, vec![s]);
}

#[test]
fn x11_x12_queue_text_one_at_a_time_no_cancel() {
    let mut q = LoadQueue::new();
    q.enqueue(["/x/a.csv", "/x/b.csv", "/x/c.csv"]);
    let (p, t1, text) = q.pop().unwrap();
    assert_eq!(p, PathBuf::from("/x/a.csv"));
    assert_eq!(text, "Loading file a.csv... (2 more waiting)");
    assert_eq!(q.waiting(), 2);
    let (_, _, text) = q.pop().unwrap();
    assert_eq!(text, "Loading file b.csv... (1 more waiting)");
    let (_, t3, text) = q.pop().unwrap();
    assert_eq!(text, "Loading file c.csv...");
    assert!(q.pop().is_none());
    assert!(q.is_current(t1) && q.is_current(t3));
    // A session open empties the queue and invalidates loads in flight.
    q.enqueue(["/x/d.csv"]);
    q.clear_for_session_open();
    assert_eq!(q.waiting(), 0);
    assert!(!q.is_current(t1));
    assert_eq!(
        LoadQueue::stale_message("/x/a.csv"),
        "\"/x/a.csv\" was read for the previous session: not opened"
    );
}

#[test]
fn the_wait_count_is_n0_formatted() {
    assert_eq!(
        LoadQueue::wait_text("a.csv", 1_234),
        "Loading file a.csv... (1,234 more waiting)"
    );
    assert_eq!(
        LoadQueue::wait_text("a.csv", 1_234_567),
        "Loading file a.csv... (1,234,567 more waiting)"
    );
    assert_eq!(
        LoadQueue::wait_text("a.csv", 999),
        "Loading file a.csv... (999 more waiting)"
    );
    assert_eq!(LoadQueue::wait_text("a.csv", 0), "Loading file a.csv...");
}

#[test]
fn d25_folder_order_is_case_insensitive_and_mac_litter_is_skipped_on_macos_only() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("dir");
    std::fs::create_dir_all(&d).unwrap();
    for n in [
        "b.csv",
        "A.csv",
        "C.txt",
        "a2.csv",
        "_x",
        ".DS_Store",
        "._b.csv",
        ".hidden",
    ] {
        std::fs::write(d.join(n), "x").unwrap();
    }
    std::fs::create_dir_all(d.join("sub")).unwrap();
    let names = |v: Vec<PathBuf>| -> Vec<String> {
        v.iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    match from_command_line([d.clone()]) {
        OpenTarget::Files(v) => assert_eq!(
            names(v),
            // Upper-cased ordinal: '.' (2E) < 'A'.. < '_' (5F).
            if cfg!(target_os = "macos") {
                vec![".hidden", "A.csv", "a2.csv", "b.csv", "C.txt", "_x"]
            } else {
                // G3: Linux loads the litter like any other file.
                vec![
                    ".DS_Store",
                    ".hidden",
                    "._b.csv",
                    "A.csv",
                    "a2.csv",
                    "b.csv",
                    "C.txt",
                    "_x",
                ]
            }
        ),
        o => panic!("{o:?}"),
    }
}

#[test]
fn bad_data_follows_csvhelper_33_1_0_field_access_and_raw_record() {
    let c = cache();
    let warn = |name: &str, body: &[u8]| -> Vec<String> {
        let p = write(c.path(), name, body);
        open_in(&p, c.path())
            .unwrap()
            .messages
            .iter()
            .filter(|m| m.level == MessageLevel::Warning)
            .map(|m| m.text.clone())
            .collect()
    };
    // RawRecord includes the terminator (CRLF here) but not the blank lines after it; the
    // sink then drops the CRLF pair, so the rendered text ends at the closing quote.
    assert_eq!(
        warn("crlf.csv", b"a,b\r\n1,x\"y\r\n\r\n2,z\r\n"),
        ["Bad data found in \"x\\\"y\"! Skipping. Raw data: \"1,x\\\"y\""]
    );
    // Only fields the plugin reads: a blank header name is skipped, and fields past the
    // header's width are never read.
    assert_eq!(
        warn("skip.csv", b"a,,c\n1,x\"y,3\n1,2,3,x\"y\n"),
        Vec::<String>::new()
    );
    // The header's own fields are all read (`ReadHeader`), and the #TYPE row's are not.
    assert_eq!(
        warn("hdr.csv", b"#TYPE a\"b\nh\"1,h2\n1,2\n"),
        ["Bad data found in \"h\\\"1\"! Skipping. Raw data: \"h\\\"1,h2\n\""]
    );
    // A quote left open to the end of the file: the last field and the unterminated record.
    assert_eq!(
        warn("eof.csv", b"a,b\n1,\"never closed\nmore"),
        [
            "Bad data found in \"\\\"never closed\nmore\"! Skipping. Raw data: \"1,\\\"never closed\nmore\""
        ]
    );
    // Doubled quotes and quoted delimiters/newlines are fine.
    assert!(warn("fine.csv", b"a,b\n\"x\"\"y\",\"p,q\nr\"\n").is_empty());
}

#[test]
fn a_message_sink_takes_every_message_in_order_and_opened_keeps_none() {
    use std::sync::Mutex;
    let c = cache();
    let mut body = b"a,b\n".to_vec();
    for i in 0..1005 {
        body.extend_from_slice(format!("{i},x\"y\n").as_bytes());
    }
    let p = write(c.path(), "many.csv", &body);
    let got = Mutex::new(Vec::new());
    let sink = |m: timeline_reviewer_core::Message| got.lock().unwrap().push(m);
    let mut opts = timeline_reviewer_ingest::OpenOptions::new(c.path());
    opts.message_sink = Some(&sink);
    let o = timeline_reviewer_ingest::open(&p, &opts).unwrap();
    assert!(o.messages.is_empty());
    let got = got.into_inner().unwrap();
    assert_eq!(got.len(), 1 + 1005, "Loading plus every bad field, no cap");
    assert_eq!(got[0].text, format!("Loading \"{}\"...", p.display()));
    assert_eq!(
        got[1].text,
        "Bad data found in \"x\\\"y\"! Skipping. Raw data: \"0,x\\\"y\n\""
    );
    assert_eq!(
        got[1005].text,
        "Bad data found in \"x\\\"y\"! Skipping. Raw data: \"1004,x\\\"y\n\""
    );
}

/// Runs `open` on `p` with a sink and returns the result and what the sink received.
fn open_with_sink(
    p: &std::path::Path,
    cache: &std::path::Path,
) -> (
    Result<timeline_reviewer_ingest::Opened, IngestError>,
    Vec<timeline_reviewer_core::Message>,
) {
    use std::sync::Mutex;
    let got = Mutex::new(Vec::new());
    let sink = |m: timeline_reviewer_core::Message| got.lock().unwrap().push(m);
    let mut opts = timeline_reviewer_ingest::OpenOptions::new(cache);
    opts.message_sink = Some(&sink);
    let r = timeline_reviewer_ingest::open(p, &opts);
    (r, got.into_inner().unwrap())
}

#[test]
fn a_sink_gets_the_loading_line_before_the_zero_byte_and_metadata_early_returns() {
    // TLE logs "Loading ..." before it reads the file size.
    let c = cache();
    let empty = write(c.path(), "zero.csv", b"");
    let (r, got) = open_with_sink(&empty, c.path());
    assert!(matches!(r, Err(IngestError::Empty)));
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0], timeline_reviewer_ingest::loading_message(&empty));
    assert_eq!(got[0].text, format!("Loading \"{}\"...", empty.display()));

    let missing = c.path().join("missing.csv");
    let (r, got) = open_with_sink(&missing, c.path());
    assert!(matches!(r, Err(IngestError::Io { .. })));
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0], timeline_reviewer_ingest::loading_message(&missing));

    // A good file still gets exactly one Loading line, first.
    let ok = write(c.path(), "ok.csv", b"a,b\n1,2\n");
    let (r, got) = open_with_sink(&ok, c.path());
    assert!(r.is_ok());
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0], timeline_reviewer_ingest::loading_message(&ok));
}

#[test]
fn without_a_sink_an_early_error_still_returns_the_error() {
    let c = cache();
    let empty = write(c.path(), "zero2.csv", b"");
    assert!(matches!(open_in(&empty, c.path()), Err(IngestError::Empty)));
}
