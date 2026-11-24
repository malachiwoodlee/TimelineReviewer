// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! Wisp `[TFP TZWorks.cs:279, 349-460]`: positional fields; date and `time-UTC` columns join;
//! a `wisp - ` preamble is skipped like PeScan's; Flags come from the `FileFlag` enum.

use super::*;

const FILE_FLAG: &[(&str, u64)] = &[
    ("ReadOnly", 0x01),
    ("Hidden", 0x02),
    ("System", 0x04),
    ("VolumeLabel", 0x08),
    ("Directory", 0x10),
    ("Archive", 0x20),
    ("Device", 0x40),
    ("Normal", 0x80),
    ("Temporary", 0x100),
    ("SparseFile", 0x200),
    ("ReparsePoint", 0x400),
    ("Compressed", 0x800),
    ("Offline", 0x1000),
    ("NotContentIndexed", 0x2000),
    ("Encrypted", 0x4000),
    ("IntegrityStream", 0x8000),
    ("Virtual", 0x1_0000),
    ("NoScrubData", 0x2_0000),
    ("HasEa", 0x4_0000),
    ("IsDirectory", 0x1000_0000),
    ("IsIndexView", 0x2000_0000),
];

fn build(def: &FileTypeDef, f: &[String]) -> Result<RowValues, String> {
    let g = |i: usize| f.get(i).map_or("", String::as_str);
    let mut row = blank_row(def);
    let joined = |a: usize, b: usize| format!("{} {}", g(a), g(b));
    if !g(11).is_empty() {
        set(
            def,
            &mut row,
            "CreatedTime",
            ticks(parse_utc(&joined(11, 12))?),
        );
    }
    if !g(9).is_empty() {
        set(
            def,
            &mut row,
            "RecordChangedTime",
            ticks(parse_utc(&joined(9, 10))?),
        );
    }
    if !g(7).is_empty() {
        set(
            def,
            &mut row,
            "AccessedTime",
            ticks(parse_utc(&joined(7, 8))?),
        );
    }
    if !g(5).is_empty() {
        set(
            def,
            &mut row,
            "ModifiedTime",
            ticks(parse_utc_current(&joined(5, 6))?),
        );
    }
    if !g(0).is_empty() {
        set(def, &mut row, "MftEntry", Value::UInt64(parse_u64(g(0))?));
    }
    if !g(1).is_empty() {
        set(
            def,
            &mut row,
            "MftSequence",
            Value::UInt64(parse_u64(g(1))?),
        );
    }
    if !g(2).is_empty() {
        set(
            def,
            &mut row,
            "ParentEntry",
            Value::UInt64(parse_u64(g(2))?),
        );
    }
    if !g(3).is_empty() {
        set(
            def,
            &mut row,
            "ParentSequence",
            Value::UInt64(parse_u64(g(3))?),
        );
    }
    set(def, &mut row, "EntryType", text_value(g(4)));
    set(
        def,
        &mut row,
        "FileType",
        text_value(if g(13) == "dir" { "Directory" } else { "File" }),
    );
    if !g(15).is_empty() {
        set(def, &mut row, "SizeUsed", Value::UInt64(parse_u64(g(15))?));
    }
    if !g(14).is_empty() {
        set(
            def,
            &mut row,
            "SizeReserved",
            Value::UInt64(parse_u64(g(14))?),
        );
    }
    if !g(16).is_empty() {
        // int.TryParse(HexNumber): a bad value leaves Flags unset.
        if let Ok(raw) = u32::from_str_radix(&g(16).replace("0x", ""), 16) {
            let text = dotnet::flags_to_string(FILE_FLAG, u64::from(raw)).replace(", ", " | ");
            set(def, &mut row, "Flags", Value::Text(text));
        }
    }
    set(def, &mut row, "Name", text_value(g(17)));
    set(def, &mut row, "Comment", text_value(g(18)));
    Ok(row)
}

pub fn loader(first_line: &str) -> Box<dyn RecordLoader> {
    let skip = if first_line.starts_with("wisp - ") {
        5
    } else {
        1
    };
    Box::new(Positional {
        delimiter: b',',
        mode: CsvMode::Standard,
        skip,
        needed: 19,
        accept: accept_all,
        build,
    })
}
