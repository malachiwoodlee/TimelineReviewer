// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! PeScan `[TFP TZWorks.cs:74, 179-191]`: positional fields; each date and its `time-UTC` column
//! join; a `pescan - ` preamble is skipped (4 more records, the last one is the header).

use super::*;

fn build(def: &FileTypeDef, f: &[String]) -> Result<RowValues, String> {
    let g = |i: usize| f.get(i).map_or("", String::as_str);
    let mut row = blank_row(def);
    if !g(0).is_empty() {
        set(
            def,
            &mut row,
            "CompiledTime",
            ticks(parse_utc(&format!("{} {}", g(0), g(1)))?),
        );
    }
    set(
        def,
        &mut row,
        "CreatedTime",
        ticks(parse_utc(&format!("{} {}", g(2), g(3)))?),
    );
    set(
        def,
        &mut row,
        "AccessedTime",
        ticks(parse_utc(&format!("{} {}", g(4), g(5)))?),
    );
    // Modified is parsed with a null culture (the current one).
    set(
        def,
        &mut row,
        "ModifiedTime",
        ticks(parse_utc_current(&format!("{} {}", g(6), g(7)))?),
    );
    set(def, &mut row, "Size", Value::Int64(parse_i32(g(8))?));
    set(def, &mut row, "FileType", text_value(g(9)));
    set(def, &mut row, "CPU", text_value(g(10)));
    if !g(11).is_empty() {
        set(def, &mut row, "Linker", Value::Double(parse_f32(g(11))?));
    }
    set(def, &mut row, "CodeSize", text_value(g(12)));
    set(def, &mut row, "InitData", text_value(g(13)));
    set(def, &mut row, "UInitData", text_value(g(14)));
    set(def, &mut row, "ImageVer", text_value(g(15)));
    set(def, &mut row, "SubsysVer", text_value(g(16)));
    set(def, &mut row, "MinimumOS", text_value(g(17)));
    if !g(18).is_empty() {
        set(def, &mut row, "EntryOva", Value::Int64(parse_i32(g(18))?));
    }
    if !g(19).is_empty() {
        set(
            def,
            &mut row,
            "EntryFAddress",
            Value::Int64(parse_i32(g(19))?),
        );
    }
    if !g(20).is_empty() {
        set(def, &mut row, "ImageBase", Value::UInt64(parse_u64(g(20))?));
    }
    set(def, &mut row, "Signed", Value::Bool(g(21) == "yes"));
    set(def, &mut row, "CheckSum", Value::Bool(g(22) == "yes"));
    set(def, &mut row, "MD5", text_value(g(23)));
    set(def, &mut row, "Company", text_value(g(24)));
    set(def, &mut row, "FilePath", text_value(g(25)));
    set(def, &mut row, "Rating", Value::Int64(parse_i32(g(26))?));
    set(def, &mut row, "Notes", text_value(g(27)));
    set(def, &mut row, "PeId", text_value(g(28)));
    set(def, &mut row, "SymbolFile", text_value(g(29)));
    Ok(row)
}

pub fn loader(first_line: &str) -> Box<dyn RecordLoader> {
    let skip = if first_line.starts_with("pescan - ") {
        5
    } else {
        1
    };
    Box::new(Positional {
        delimiter: b',',
        mode: CsvMode::Standard,
        skip,
        needed: 30,
        accept: accept_all,
        build,
    })
}
