//! Reading the evidence through the descriptor `open` holds, never by path (tle-ry9.32).
//!
//! `open` opens the source once. Anything the engine does with the file around `open` (the
//! encoding sniff before it, the first-line read, the loader's own scan after it) has to read
//! the same inode, or an atomic replace or a retargeted symlink makes the engine build an
//! index from one file and read rows from another. This module is that API:
//!
//! - `SourceHandle` is the one open of the source, before `open` runs. `open_handle` takes it.
//! - `Opened::first_line`, `Opened::working_metadata` and `Opened::working_reader` read the
//!   file `open` indexed, from a descriptor `Opened` holds. The filetypes loaders scan from
//!   that reader (`RecordLoader::scan_input`), so no loader opens anything by path. There is
//!   no path bridge to the held inode (tle-ry9.19 G1 removed it).

use crate::IngestError;
use crate::source::{Stamp, read_full_at};
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// The one open of the source file. It is opened `O_NONBLOCK | O_NOCTTY`, so a FIFO cannot
/// block the open and a terminal cannot become the controlling terminal, and its `fstat` has
/// confirmed a regular file before anything is read from it. Hand it to `open_handle` so
/// `open` uses this descriptor instead of opening the path again.
#[derive(Debug)]
pub struct SourceHandle {
    file: File,
    path: PathBuf,
    stamp: Stamp,
}

impl SourceHandle {
    /// Open `path` once. A path that is not a regular file (a directory, FIFO, socket, or
    /// device node) is rejected: `stat` runs first so a device is not opened at all, and
    /// `fstat` on the descriptor confirms what was actually opened.
    ///
    /// On failure the caller writes the `loading_message(path)` line itself; `open` only
    /// writes it for the handle it opens.
    pub fn open(path: &Path) -> Result<Self, IngestError> {
        let not_regular = || IngestError::io(path, io::Error::other("not a regular file"));
        let io_err = |e| IngestError::io(path, e);
        if !fs::metadata(path).map_err(io_err)?.is_file() {
            return Err(not_regular());
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
            .open(path)
            .map_err(io_err)?;
        if !file.metadata().map_err(io_err)?.is_file() {
            return Err(not_regular());
        }
        let stamp = Stamp::of(&file).map_err(io_err)?;
        Ok(Self {
            file,
            path: path.to_path_buf(),
            stamp,
        })
    }

    /// The path the caller asked for (the name the Messages log shows).
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// `fstat` taken when the descriptor was opened.
    pub fn stamp(&self) -> Stamp {
        self.stamp
    }

    /// `fstat` of the held descriptor now.
    pub fn metadata(&self) -> io::Result<Metadata> {
        self.file.metadata()
    }

    /// Up to `max` bytes from offset 0, read with `pread` (the file position does not move).
    pub fn read_head(&self, max: usize) -> io::Result<Vec<u8>> {
        read_head_vec(&self.file, max)
    }

    /// The first line's bytes: the head up to the first CR or LF, looking at most `max` bytes
    /// in. This is the encoding sniff's input (a Sigcheck header is ASCII, so the raw bytes
    /// are enough).
    pub fn first_line_bytes(&self, max: usize) -> io::Result<Vec<u8>> {
        let mut head = self.read_head(max)?;
        head.truncate(line_end(&head));
        Ok(head)
    }

    /// `volume::is_local_fd` on the held descriptor.
    pub fn is_local(&self) -> bool {
        crate::volume::is_local_fd(&self.file)
    }

    pub(crate) fn into_parts(self) -> (File, PathBuf, Stamp) {
        (self.file, self.path, self.stamp)
    }
}

/// Offset of the first CR or LF, or the length.
fn line_end(b: &[u8]) -> usize {
    b.iter()
        .position(|&c| c == b'\n' || c == b'\r')
        .unwrap_or(b.len())
}

fn read_head_vec(file: &File, max: usize) -> io::Result<Vec<u8>> {
    let mut v = vec![0u8; max];
    let n = read_full_at(file, &mut v, 0)?;
    v.truncate(n);
    Ok(v)
}

/// The first line of a UTF-8 file's head: a leading byte order mark dropped, the line cut at
/// the first CR or LF, invalid bytes shown as U+FFFD. What `matcher::read_first_line` returns
/// for the working file, which `open` has already made UTF-8.
pub(crate) fn first_line_of_utf8(head: &[u8]) -> String {
    let body = head.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(head);
    String::from_utf8_lossy(&body[..line_end(body)]).into_owned()
}

/// Bytes `Opened::first_line` looks at.
pub(crate) const FIRST_LINE_WINDOW: usize = 64 * 1024;

/// A `Read + Seek` over its own duplicate of a held descriptor. It reads at its own offset
/// with `pread`, so it shares nothing with the descriptor it came from (not even the file
/// position) and it reads the inode that was open, whatever the path names now.
///
/// It stops at `len`, the length the file had when `open` took it (the same cap
/// `Backing::Pread` applies). Bytes appended afterwards are not there: `read` returns 0 at
/// `len` and `SeekFrom::End` counts from it, so a loader scan cannot index rows the backing
/// would answer with `PastEnd` (tle-ry9.32 G2).
#[derive(Debug)]
pub struct HeldReader {
    file: File,
    pos: u64,
    len: u64,
}

impl HeldReader {
    pub(crate) fn new(file: File, len: u64) -> Self {
        Self { file, pos: 0, len }
    }
}

impl Read for HeldReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let room = self.len.saturating_sub(self.pos);
        if room == 0 {
            return Ok(0);
        }
        let take = usize::try_from(room).map_or(buf.len(), |r| r.min(buf.len()));
        let n = self.file.read_at(&mut buf[..take], self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for HeldReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let bad = || io::Error::new(io::ErrorKind::InvalidInput, "seek before the start");
        self.pos = match to {
            SeekFrom::Start(p) => p,
            SeekFrom::Current(d) => self.pos.checked_add_signed(d).ok_or_else(bad)?,
            SeekFrom::End(d) => self.len.checked_add_signed(d).ok_or_else(bad)?,
        };
        Ok(self.pos)
    }
}
