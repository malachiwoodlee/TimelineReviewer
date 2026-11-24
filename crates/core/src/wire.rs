//! Wire encodings for 64-bit integers (SPEC §3.4.3 and §3.14).
//!
//! JavaScript numbers are IEEE doubles, so an `i64` or `u64` above 2^53 loses digits when it
//! crosses IPC as a JSON number. Tick values reach 6.4e17, so a timestamp could come back wrong
//! by hundreds of nanoseconds. Every value that can exceed 2^53 (cell values, ticks, durations)
//! travels as a decimal string. The TypeScript mirror keeps the string and converts to
//! `bigint` on demand.
//!
//! `f64` cells encode finite numbers as JSON numbers and non-finite ones as the strings `"NaN"`,
//! `"Infinity"` and `"-Infinity"`, because JSON has no literal for them (`f64_wire`).
//!
//! Counters bounded far below 2^53 (row counts, view generations, byte totals, line numbers)
//! stay JSON numbers: a file has at most 2^32 lines and a generation increments once per view
//! change.

/// `#[serde(with = "wire::i64_str")]` encodes an `i64` as a decimal string.
pub mod i64_str {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(v: &i64, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        let text = String::deserialize(d)?;
        text.parse()
            .map_err(|_| D::Error::custom(format!("not an i64: {text:?}")))
    }
}

/// `#[serde(with = "wire::f64_wire")]` encodes a finite `f64` as a JSON number and NaN and the
/// infinities as the strings `"NaN"`, `"Infinity"` and `"-Infinity"`.
pub mod f64_wire {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
        if v.is_nan() {
            s.serialize_str("NaN")
        } else if *v == f64::INFINITY {
            s.serialize_str("Infinity")
        } else if *v == f64::NEG_INFINITY {
            s.serialize_str("-Infinity")
        } else {
            s.serialize_f64(*v)
        }
    }

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Number(f64),
        Text(String),
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        match Wire::deserialize(d)? {
            Wire::Number(n) => Ok(n),
            Wire::Text(t) => match t.as_str() {
                "NaN" => Ok(f64::NAN),
                "Infinity" => Ok(f64::INFINITY),
                "-Infinity" => Ok(f64::NEG_INFINITY),
                _ => Err(D::Error::custom(format!("not a double: {t:?}"))),
            },
        }
    }
}

/// `#[serde(with = "wire::u64_str")]` encodes a `u64` as a decimal string.
pub mod u64_str {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(v: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        let text = String::deserialize(d)?;
        text.parse()
            .map_err(|_| D::Error::custom(format!("not a u64: {text:?}")))
    }
}
