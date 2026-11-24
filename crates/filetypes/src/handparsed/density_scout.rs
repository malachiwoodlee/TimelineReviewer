// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! DensityScout `[TFP Misc.cs:2660-2700]`: no header; each line is `(score) | path`; Line counts
//! from the first line.

use super::*;

fn build(def: &FileTypeDef, fields: &[String]) -> Result<RowValues, String> {
    let line = &fields[0];
    let segs: Vec<&str> = line.split('|').collect();
    // segs.First.Substring(1, len - 3): drops the "(" and the last two characters.
    let first: Vec<char> = segs[0].chars().collect();
    if first.len() < 3 {
        return Err("Length cannot be less than zero. (Parameter 'length')".to_string());
    }
    let raw: String = first[1..first.len() - 2].iter().collect();
    let mut row = blank_row(def);
    set(def, &mut row, "Score", Value::Double(parse_f32(&raw)?));
    set(def, &mut row, "Path", text_value(segs[segs.len() - 1]));
    Ok(row)
}

pub fn loader() -> Box<dyn RecordLoader> {
    Box::new(Positional {
        delimiter: b',',
        mode: CsvMode::Lines,
        skip: 0,
        needed: 0,
        accept: accept_all,
        build,
    })
}
