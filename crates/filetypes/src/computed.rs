// Ported from EricZimmerman/TLEFilePlugins @7199c81 (MIT). See LICENSE-TLEFilePlugins.txt.
//! Getter-only properties ported as Rust functions, keyed by type and column (P-06):
//! `Boot.ClusterSize` `[TFP EZTools.cs:21]`, `J.Extension` `[:147]`, `IisGeolocate.Timestamp` `[:8215]`.

use crate::dotnet;
use crate::model::{ComputedId, FileTypeDef};
use timeline_reviewer_core::{RowValues, Ticks, Value};

fn text_of<'a>(def: &FileTypeDef, row: &'a RowValues, name: &str) -> Option<&'a str> {
    match def.column_index(name).and_then(|i| row.0.get(i)) {
        Some(Value::Text(s)) => Some(s),
        _ => None,
    }
}

fn int_of(def: &FileTypeDef, row: &RowValues, name: &str) -> i64 {
    match def.column_index(name).and_then(|i| row.0.get(i)) {
        Some(Value::Int64(n)) => *n,
        _ => 0,
    }
}

/// Fills every computed column of `row` (the other columns are already set).
pub fn apply(def: &FileTypeDef, row: &mut RowValues) {
    for (i, col) in def.columns.iter().enumerate() {
        let Some(id) = col.computed else { continue };
        let v = match id {
            // int * int, unchecked: the product wraps in 32 bits.
            ComputedId::BootClusterSize => {
                let a = int_of(def, row, "BytesPerSector") as i32;
                let b = int_of(def, row, "SectorsPerCluster") as i32;
                Value::Int64(i64::from(a.wrapping_mul(b)))
            }
            // $"{Path.GetExtension(Name)}{string.Empty}": always a string.
            ComputedId::JExtension => Value::Text(dotnet::path_get_extension(
                text_of(def, row, "Name").unwrap_or(""),
            )),
            // DateTime.TryParseExact($"{Date} {Time}", "yyyy-MM-dd HH:mm:ss"): null when it fails.
            ComputedId::IisGeolocateTimestamp => {
                let joined = format!(
                    "{} {}",
                    text_of(def, row, "Date").unwrap_or(""),
                    text_of(def, row, "Time").unwrap_or("")
                );
                match dotnet::parse_exact(&joined, "yyyy-MM-dd HH:mm:ss") {
                    Some(p) => Value::Ticks(Ticks(p.as_written())),
                    None => Value::Null,
                }
            }
        };
        row.0[i] = v;
    }
}
