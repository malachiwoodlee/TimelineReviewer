// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! AnalyzeMft `[TFP Misc.cs:1902-1945]` and the rest of its `ProcessFile`: positional fields;
//! `BAAD MFT Record` rows are skipped without using a Line number; `NoParent` becomes -1;
//! `=` and `"` around times are trimmed. The index quirks of the C# are kept (the third
//! FN record reads field 29 twice and never field 28).

use super::*;

fn trim_eq_quote(s: &str) -> &str {
    s.trim_matches('=').trim_matches('"')
}

fn accept(_: &[String], raw: &[u8]) -> Verdict {
    if String::from_utf8_lossy(raw).contains("BAAD MFT Record") {
        Verdict::Skip
    } else {
        Verdict::Accept
    }
}

fn build(def: &FileTypeDef, f: &[String]) -> Result<RowValues, String> {
    let g = |i: usize| f.get(i).map_or("", String::as_str);
    let t = |i: usize| trim_eq_quote(g(i));
    let mut row = blank_row(def);

    set(
        def,
        &mut row,
        "RecordNumber",
        Value::Int64(parse_i32(g(0))?),
    );
    set(def, &mut row, "Good", Value::Bool(g(1) == "Good"));
    set(def, &mut row, "Active", Value::Bool(g(2) == "Active"));
    set(def, &mut row, "RecordType", text_value(g(3)));
    let seq = g(4);
    let mut parent_entry = g(5);
    let mut parent_seq = g(6);
    if parent_seq == "NoParent" {
        parent_seq = "-1";
    }
    if parent_entry == "NoParent" {
        parent_entry = "-1";
    }
    set(def, &mut row, "FileName1", text_value(g(7)));

    let si1 = t(8);
    if si1 != "NoSIRecord" && !si1.is_empty() {
        set(def, &mut row, "StdInfoCreated", ticks(parse_utc(si1)?));
        set(def, &mut row, "StdInfoModified", ticks(parse_utc(t(9))?));
        set(def, &mut row, "StdInfoAccessed", ticks(parse_utc(t(10))?));
        set(def, &mut row, "StdInfoEntryDate", ticks(parse_utc(t(11))?));
    }
    let fn1 = t(12);
    if fn1 != "NoFNRecord" && !fn1.is_empty() {
        set(def, &mut row, "FileNameCreated", ticks(parse_utc(fn1)?));
        set(def, &mut row, "FileNameModified", ticks(parse_utc(t(13))?));
        set(def, &mut row, "FileNameAccessed", ticks(parse_utc(t(14))?));
        set(def, &mut row, "FileNameEntryDate", ticks(parse_utc(t(15))?));
    }
    set(def, &mut row, "ObjectId", text_value(g(16)));
    set(def, &mut row, "BirthVolumeId", text_value(g(17)));
    set(def, &mut row, "BirthObjectId", text_value(g(18)));
    set(def, &mut row, "BirthDomainId", text_value(g(19)));

    set(def, &mut row, "FileName2", text_value(g(20)));
    let fn2 = t(21);
    if fn2 != "NoFNRecord" && !fn2.is_empty() {
        set(def, &mut row, "FileNameCreated2", ticks(parse_utc(fn2)?));
        set(def, &mut row, "FileNameModified2", ticks(parse_utc(t(22))?));
        set(def, &mut row, "FileNameAccessed2", ticks(parse_utc(t(23))?));
        set(
            def,
            &mut row,
            "FileNameEntryDate2",
            ticks(parse_utc(t(24))?),
        );
    }
    set(def, &mut row, "FileName3", text_value(g(25)));
    let fn3 = t(26);
    if fn3 != "NoFNRecord" && !fn3.is_empty() {
        set(def, &mut row, "FileNameCreated3", ticks(parse_utc(fn3)?));
        set(def, &mut row, "FileNameModified3", ticks(parse_utc(t(27))?));
        // Upstream reads field 29 for both Accessed and EntryDate; field 28 is never read.
        set(def, &mut row, "FileNameAccessed3", ticks(parse_utc(t(29))?));
        set(
            def,
            &mut row,
            "FileNameEntryDate3",
            ticks(parse_utc(t(29))?),
        );
    }
    set(def, &mut row, "FileName4", text_value(g(30)));
    let fn4 = t(31);
    if fn4 != "NoFNRecord" && !fn4.is_empty() {
        set(def, &mut row, "FileNameCreated4", ticks(parse_utc(fn4)?));
        set(def, &mut row, "FileNameModified4", ticks(parse_utc(t(32))?));
        set(def, &mut row, "FileNameAccessed4", ticks(parse_utc(t(33))?));
        set(
            def,
            &mut row,
            "FileNameEntryDate4",
            ticks(parse_utc(t(34))?),
        );
    }

    const TRUE_FLAGS: [(usize, &str); 15] = [
        (35, "StandardInformation"),
        (36, "AttributeList"),
        (37, "Filename"),
        (38, "ObjectId2"),
        (39, "VolumeName"),
        (40, "VolumeInfo"),
        (41, "Data"),
        (42, "IndexRoot"),
        (43, "IndexAllocation"),
        (44, "Bitmap"),
        (45, "ReparsePoint"),
        (46, "EaInformation"),
        (47, "Ea"),
        (48, "PropertySet"),
        (49, "LoggedUtilityStream"),
    ];
    for (i, name) in TRUE_FLAGS {
        set(def, &mut row, name, Value::Bool(g(i) == "True"));
    }
    set(def, &mut row, "LogNotes", text_value(g(50)));
    set(def, &mut row, "StfFnShift", Value::Bool(g(51) == "Y"));
    set(def, &mut row, "uSecZero", Value::Bool(g(52) == "Y"));
    set(def, &mut row, "Ads", Value::Bool(g(53) == "Y"));

    set(
        def,
        &mut row,
        "SequenceNumber",
        Value::Int64(parse_i32(seq)?),
    );
    set(
        def,
        &mut row,
        "ParentFileRecordNumber",
        Value::Int64(parse_i64(parent_entry)?),
    );
    set(
        def,
        &mut row,
        "ParentFileRecordSequence",
        Value::Int64(parse_i32(parent_seq)?),
    );
    Ok(row)
}

pub fn loader() -> Box<dyn RecordLoader> {
    Box::new(Positional {
        delimiter: b',',
        mode: CsvMode::Standard,
        skip: 1,
        needed: 54,
        accept,
        build,
    })
}
