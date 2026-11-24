//! The "No content" test from TLE's file open: `File.ReadLines(path).Take(2).Count < 2`.
//!
//! `File.ReadLines` is a `StreamReader` over UTF-8 that honours a BOM (UTF-8, UTF-16 LE/BE,
//! UTF-32 LE/BE). `ReadLine` splits at CR, LF, or CRLF and returns a final unterminated line
//! only when it holds at least one character. So `"a\n"` is one line, `"a\n\n"` is two,
//! `"\n\n"` is two, `"\n"` is one, and a BOM alone is none. Any byte decodes to at least one
//! character (an invalid sequence becomes U+FFFD), so a non-empty line is any line with a byte
//! in it; UTF-16 and UTF-32 count code units, and a trailing partial unit is one U+FFFD.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// How many of the first two `ReadLines` lines exist (0, 1, or 2).
pub fn take2_count<R: Read>(mut r: R) -> io::Result<usize> {
    let mut buf = vec![0u8; 1 << 16];
    let mut n = fill(&mut r, &mut buf)?;
    // .NET `StreamReader.DetectEncoding`: FF FE 00 00 is UTF-32 LE, before FF FE.
    let head = &buf[..n];
    let (unit, skip, big) = if head.starts_with(&[0xFF, 0xFE, 0, 0]) {
        (4, 4, false)
    } else if head.starts_with(&[0, 0, 0xFE, 0xFF]) {
        (4, 4, true)
    } else if head.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (1, 3, false)
    } else if head.starts_with(&[0xFF, 0xFE]) {
        (2, 2, false)
    } else if head.starts_with(&[0xFE, 0xFF]) {
        (2, 2, true)
    } else {
        (1, 0, false)
    };
    let mut st = State::default();
    let mut carry: Vec<u8> = Vec::new();
    let mut start = skip;
    loop {
        let mut data = std::mem::take(&mut carry);
        data.extend_from_slice(&buf[start..n]);
        let whole = data.len() - data.len() % unit;
        for u in data[..whole].chunks_exact(unit) {
            let v = match (unit, big) {
                (1, _) => u32::from(u[0]),
                (2, false) => u32::from(u16::from_le_bytes([u[0], u[1]])),
                (2, true) => u32::from(u16::from_be_bytes([u[0], u[1]])),
                (_, false) => u32::from_le_bytes([u[0], u[1], u[2], u[3]]),
                (_, true) => u32::from_be_bytes([u[0], u[1], u[2], u[3]]),
            };
            st.unit(v);
            if st.lines >= 2 {
                return Ok(2);
            }
        }
        carry.extend_from_slice(&data[whole..]);
        if n < buf.len() {
            break;
        }
        n = fill(&mut r, &mut buf)?;
        start = 0;
        if n == 0 {
            break;
        }
    }
    // A trailing partial code unit decodes to one replacement character.
    if !carry.is_empty() {
        st.pending = true;
    }
    Ok(st.finish())
}

/// `File.ReadLines(path).Take(2).Count >= 2`.
pub fn has_two_lines(path: &Path) -> io::Result<bool> {
    Ok(take2_count(File::open(path)?)? >= 2)
}

/// Same, over an open file, read from offset 0 with `pread` (the descriptor's position is not
/// used or moved).
pub fn has_two_lines_in(file: &File) -> io::Result<bool> {
    Ok(take2_count(crate::source::PreadReader::new(file))? >= 2)
}

/// Same, over bytes (tests and small callers).
pub fn take2_count_bytes(data: &[u8]) -> usize {
    take2_count(data).unwrap_or(0)
}

#[derive(Default)]
struct State {
    lines: usize,
    /// The current line has at least one character.
    pending: bool,
    after_cr: bool,
}

impl State {
    fn unit(&mut self, v: u32) {
        if self.after_cr {
            self.after_cr = false;
            if v == 0x0A {
                return; // the LF of a CRLF
            }
        }
        match v {
            0x0D => {
                self.lines += 1;
                self.pending = false;
                self.after_cr = true;
            }
            0x0A => {
                self.lines += 1;
                self.pending = false;
            }
            _ => self.pending = true,
        }
    }

    fn finish(&self) -> usize {
        (self.lines + usize::from(self.pending)).min(2)
    }
}

/// Read until `buf` is full or EOF; returns the byte count.
fn fill<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}
