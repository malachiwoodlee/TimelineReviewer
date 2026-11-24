//! Shared test helpers. `write_xls` builds a minimal BIFF8 workbook in a CFB container, because
//! no crate in the registry writes `.xls` and fixtures are generated, never committed (§4.7).
#![allow(dead_code)]

use std::path::Path;
use std::path::PathBuf;
use timeline_reviewer_ingest::{OpenOptions, Opened, open};

pub fn cache() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

pub fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

/// Sets an extended attribute on `path`, which moves its ctime and nothing else (the macOS
/// open panel writes `com.apple.lastuseddate#PS` this way). `Ok(false)` when the filesystem
/// refuses xattrs (ENOTSUP), so the caller skips that case. Linux needs the `user.` prefix.
pub fn set_xattr(path: &Path) -> std::io::Result<bool> {
    #[cfg(target_os = "macos")]
    let name = c"com.apple.lastuseddate#PS";
    #[cfg(not(target_os = "macos"))]
    let name = c"user.tle.test";
    set_xattr_named(path, name)
}

/// `set_xattr` with an explicit attribute name (macOS drag-and-drop writes `com.apple.macl`).
pub fn set_xattr_named(path: &Path, name: &std::ffi::CStr) -> std::io::Result<bool> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    let val = b"1234";
    // SAFETY: both strings are NUL-terminated and `val` is valid for its length.
    #[cfg(target_os = "macos")]
    let rc = unsafe {
        libc::setxattr(
            c.as_ptr(),
            name.as_ptr(),
            val.as_ptr().cast(),
            val.len(),
            0,
            0,
        )
    };
    #[cfg(not(target_os = "macos"))]
    let rc =
        unsafe { libc::setxattr(c.as_ptr(), name.as_ptr(), val.as_ptr().cast(), val.len(), 0) };
    if rc == 0 {
        return Ok(true);
    }
    let e = std::io::Error::last_os_error();
    if e.raw_os_error() == Some(libc::ENOTSUP) {
        return Ok(false);
    }
    Err(e)
}

pub fn open_in(path: &Path, cache: &Path) -> Result<Opened, timeline_reviewer_ingest::IngestError> {
    open(path, &OpenOptions::new(cache))
}

/// Field `i` of `line` as a lossy string.
pub fn field(o: &Opened, line: u32, i: usize) -> String {
    let mut sc = timeline_reviewer_ingest::scan::Scratch::new(o.delimiter);
    sc.parse(&o.record(line).unwrap());
    String::from_utf8_lossy(sc.field(i)).into_owned()
}

fn rec(out: &mut Vec<u8>, typ: u16, data: &[u8]) {
    out.extend_from_slice(&typ.to_le_bytes());
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
}

#[derive(Clone)]
pub enum Cell<'a> {
    Text(&'a str),
    Num(f64),
}

/// One-sheet `.xls` (BIFF8, sheet name "Sheet1"). Strings are written as 8-bit "compressed"
/// BIFF8 strings, so keep them Latin-1.
pub fn write_xls(path: &Path, rows: &[Vec<Cell<'_>>]) {
    let bof = |dt: u16| {
        let mut d = Vec::new();
        d.extend_from_slice(&0x0600u16.to_le_bytes());
        d.extend_from_slice(&dt.to_le_bytes());
        d.extend_from_slice(&0x0DBBu16.to_le_bytes());
        d.extend_from_slice(&0x07CCu16.to_le_bytes());
        d.extend_from_slice(&[0; 8]);
        d
    };
    let sheet = {
        let mut s = Vec::new();
        rec(&mut s, 0x0809, &bof(0x0010));
        let ncols = rows.iter().map(Vec::len).max().unwrap_or(0) as u16;
        let mut d = Vec::new();
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        d.extend_from_slice(&0u16.to_le_bytes());
        d.extend_from_slice(&ncols.to_le_bytes());
        d.extend_from_slice(&0u16.to_le_bytes());
        rec(&mut s, 0x0200, &d);
        for (r, row) in rows.iter().enumerate() {
            for (c, cell) in row.iter().enumerate() {
                let mut d = Vec::new();
                d.extend_from_slice(&(r as u16).to_le_bytes());
                d.extend_from_slice(&(c as u16).to_le_bytes());
                d.extend_from_slice(&0u16.to_le_bytes());
                match cell {
                    Cell::Text(t) => {
                        d.extend_from_slice(&(t.len() as u16).to_le_bytes());
                        d.push(0);
                        d.extend_from_slice(t.as_bytes());
                        rec(&mut s, 0x0204, &d);
                    }
                    Cell::Num(n) => {
                        d.extend_from_slice(&n.to_le_bytes());
                        rec(&mut s, 0x0203, &d);
                    }
                }
            }
        }
        rec(&mut s, 0x000A, &[]);
        s
    };
    let globals = |sheet_pos: u32, pad: usize| {
        let mut g = Vec::new();
        rec(&mut g, 0x0809, &bof(0x0005));
        rec(&mut g, 0x0042, &1200u16.to_le_bytes());
        if pad > 0 {
            rec(&mut g, 0x0A0A, &vec![0u8; pad]);
        }
        let mut d = Vec::new();
        d.extend_from_slice(&sheet_pos.to_le_bytes());
        d.extend_from_slice(&[0, 0]);
        d.push(6);
        d.push(0);
        d.extend_from_slice(b"Sheet1");
        rec(&mut g, 0x0085, &d);
        rec(&mut g, 0x000A, &[]);
        g
    };
    // The workbook stream must be at least 4096 bytes so the CFB container keeps it out of the
    // mini stream; pad the globals with an unknown record (readers skip it).
    let base = globals(0, 0).len() + sheet.len();
    let pad = 4096usize.saturating_sub(base + 4);
    let glen = globals(0, pad).len();
    let mut stream = globals(glen as u32, pad);
    stream.extend_from_slice(&sheet);
    assert!(stream.len() >= 4096);
    std::fs::write(path, cfb(&stream)).unwrap();
}

/// Minimal CFB v3: sector 0 = FAT, sector 1 = directory, sectors 2.. = the "Workbook" stream.
fn cfb(stream: &[u8]) -> Vec<u8> {
    const END: u32 = 0xFFFF_FFFE;
    const FREE: u32 = 0xFFFF_FFFF;
    let nsec = stream.len().div_ceil(512);
    assert!(nsec <= 126);
    let mut h = vec![0u8; 512];
    h[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    h[24..26].copy_from_slice(&0x003Eu16.to_le_bytes());
    h[26..28].copy_from_slice(&3u16.to_le_bytes());
    h[28..30].copy_from_slice(&0xFFFEu16.to_le_bytes());
    h[30..32].copy_from_slice(&9u16.to_le_bytes());
    h[32..34].copy_from_slice(&6u16.to_le_bytes());
    h[44..48].copy_from_slice(&1u32.to_le_bytes()); // FAT sectors
    h[48..52].copy_from_slice(&1u32.to_le_bytes()); // first directory sector
    h[56..60].copy_from_slice(&4096u32.to_le_bytes()); // mini stream cutoff
    h[60..64].copy_from_slice(&END.to_le_bytes()); // first mini FAT
    h[68..72].copy_from_slice(&END.to_le_bytes()); // first DIFAT
    h[76..80].copy_from_slice(&0u32.to_le_bytes()); // DIFAT[0] = FAT at sector 0
    for i in 1..109 {
        h[76 + i * 4..80 + i * 4].copy_from_slice(&FREE.to_le_bytes());
    }
    let mut fat = vec![FREE; 128];
    fat[0] = 0xFFFF_FFFD;
    fat[1] = END;
    for i in 0..nsec {
        fat[2 + i] = if i + 1 == nsec { END } else { (3 + i) as u32 };
    }
    let mut out = h;
    for v in &fat {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let entry = |name: &str, typ: u8, child: u32, start: u32, size: u32| {
        let mut e = vec![0u8; 128];
        for (i, u) in name.encode_utf16().enumerate() {
            e[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
        }
        let nlen = if name.is_empty() {
            0
        } else {
            (name.encode_utf16().count() + 1) * 2
        };
        e[64..66].copy_from_slice(&(nlen as u16).to_le_bytes());
        e[66] = typ;
        e[67] = 1;
        e[68..72].copy_from_slice(&FREE.to_le_bytes());
        e[72..76].copy_from_slice(&FREE.to_le_bytes());
        e[76..80].copy_from_slice(&child.to_le_bytes());
        e[116..120].copy_from_slice(&start.to_le_bytes());
        e[120..124].copy_from_slice(&size.to_le_bytes());
        e
    };
    out.extend(entry("Root Entry", 5, 1, END, 0));
    out.extend(entry("Workbook", 2, FREE, 2, stream.len() as u32));
    out.extend(entry("", 0, FREE, 0, 0));
    out.extend(entry("", 0, FREE, 0, 0));
    out.extend_from_slice(stream);
    out.resize(512 + 512 * (2 + nsec), 0);
    out
}
