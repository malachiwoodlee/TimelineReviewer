//! Text encoding detection and transcoding to UTF-8 (O-18).
//!
//! .NET `StreamReader` rules (SPEC rev 2.3): a BOM picks UTF-8, UTF-16 LE/BE, or UTF-32 LE/BE,
//! and wins even over a type's own encoding. With no BOM the file is read as the type's default:
//! UTF-8 for every type but Sigcheck and SigcheckTroy, which read as Windows-1252
//! (`[TFP Microsoft.cs:82]`). Invalid UTF-8 bytes are not rejected here: the scanner indexes
//! bytes in place and the page builder decodes them as U+FFFD (the U+FFFD rule is an INFERENCE
//! from .NET defaults).

use encoding_rs::{UTF_16BE, UTF_16LE, WINDOWS_1252};
use std::io::{self, Read, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Utf32Le,
    Utf32Be,
    Windows1252,
}

impl Encoding {
    /// Bytes to skip at the start (the BOM).
    pub fn bom_len(self) -> usize {
        match self {
            Encoding::Utf8Bom => 3,
            Encoding::Utf16Le | Encoding::Utf16Be => 2,
            Encoding::Utf32Le | Encoding::Utf32Be => 4,
            _ => 0,
        }
    }

    /// True when the bytes can be indexed in place (no transcode).
    pub fn is_utf8(self) -> bool {
        matches!(self, Encoding::Utf8 | Encoding::Utf8Bom)
    }

    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 (BOM)",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Utf32Le => "UTF-32 LE",
            Encoding::Utf32Be => "UTF-32 BE",
            Encoding::Windows1252 => "Windows-1252",
        }
    }
}

/// Detect from the start of a file: a BOM, else `default` (UTF-8 or Windows-1252).
pub fn detect(data: &[u8], default: Encoding) -> Encoding {
    // UTF-32 LE starts like UTF-16 LE (FF FE), so test the longer BOM first.
    if data.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) {
        Encoding::Utf32Le
    } else if data.starts_with(&[0x00, 0x00, 0xFE, 0xFF]) {
        Encoding::Utf32Be
    } else if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        Encoding::Utf8Bom
    } else if data.starts_with(&[0xFF, 0xFE]) {
        Encoding::Utf16Le
    } else if data.starts_with(&[0xFE, 0xFF]) {
        Encoding::Utf16Be
    } else {
        default
    }
}

/// Transcode `src` (with its BOM still on) to UTF-8 into `dst`. Returns true when malformed
/// input was replaced with U+FFFD.
pub fn transcode_to_utf8<W: Write>(src: &[u8], enc: Encoding, dst: &mut W) -> io::Result<bool> {
    transcode_reader(src, enc, dst)
}

/// `transcode_to_utf8` over a stream, in 1 MiB steps: the source is never held whole.
pub fn transcode_reader<R: Read, W: Write>(
    mut src: R,
    enc: Encoding,
    dst: &mut W,
) -> io::Result<bool> {
    const STEP: usize = 1 << 20;
    let mut lossy = false;
    let mut chunk = vec![0u8; STEP];
    let mut out = vec![0u8; 4 * STEP + 16];
    let mut skip = enc.bom_len();
    let codec = match enc {
        Encoding::Utf16Le => Some(UTF_16LE),
        Encoding::Utf16Be => Some(UTF_16BE),
        Encoding::Windows1252 => Some(WINDOWS_1252),
        _ => None,
    };
    let mut dec = codec.map(|c| c.new_decoder_without_bom_handling());
    let mut carry: Vec<u8> = Vec::new();
    loop {
        let mut n = 0;
        while n < chunk.len() {
            match src.read(&mut chunk[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        let last = n < chunk.len();
        let drop = skip.min(n);
        skip -= drop;
        let body = &chunk[drop..n];
        match enc {
            Encoding::Utf8 | Encoding::Utf8Bom => dst.write_all(body)?,
            Encoding::Utf16Le | Encoding::Utf16Be | Encoding::Windows1252 => {
                let dec = dec.as_mut().expect("decoder for this encoding");
                let mut rest = body;
                loop {
                    let (res, read, written, had_errors) = dec.decode_to_utf8(rest, &mut out, last);
                    lossy |= had_errors;
                    dst.write_all(&out[..written])?;
                    rest = &rest[read..];
                    if matches!(res, encoding_rs::CoderResult::InputEmpty) {
                        break;
                    }
                }
            }
            Encoding::Utf32Le | Encoding::Utf32Be => {
                let mut data = std::mem::take(&mut carry);
                data.extend_from_slice(body);
                let (chunks, rem) = data.as_chunks::<4>();
                let mut buf = Vec::with_capacity(chunks.len() * 4);
                for c in chunks {
                    let v = if enc == Encoding::Utf32Le {
                        u32::from_le_bytes(*c)
                    } else {
                        u32::from_be_bytes(*c)
                    };
                    let ch = char::from_u32(v).unwrap_or_else(|| {
                        lossy = true;
                        '\u{FFFD}'
                    });
                    let mut tmp = [0u8; 4];
                    buf.extend_from_slice(ch.encode_utf8(&mut tmp).as_bytes());
                }
                dst.write_all(&buf)?;
                if last {
                    // A trailing partial code unit is one malformed character.
                    if !rem.is_empty() {
                        lossy = true;
                    }
                } else {
                    carry = rem.to_vec();
                }
            }
        }
        if last {
            break;
        }
    }
    Ok(lossy)
}
