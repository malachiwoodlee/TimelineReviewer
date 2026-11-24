//! Reading the bytes of an opened file without ever faulting on a file we do not control.
//!
//! A mapped file that another process truncates raises SIGBUS in the reader. So the evidence
//! is never mapped in place: `open` snapshots a local file into the cache (a clone, else a
//! copy) and maps the snapshot (nobody else can truncate it), or, when neither is possible,
//! reads the original with `pread` under a change stamp. `Window` is the scanner's view of
//! either; `Backing` is what a record read goes through afterwards. `open` holds one
//! descriptor on the source (SPEC amendment 12.7 R-B), so every function here that touches
//! the source takes a `&File`, never a path.

use memmap2::Mmap;
use std::cell::RefCell;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// What `fstat` said about the source when `open` took it (amendment 12.7 R-B, R-C). A later
/// `fstat` of the same descriptor that differs in `content_differs` terms (dev, ino, size,
/// mtime) means the file changed on disk. `ctime_ns` is recorded for diagnostics only: a
/// ctime-only change is metadata (ruling 2026-11-22, tle-ry9.42). No `PartialEq` on purpose,
/// so nobody compares the whole struct and brings ctime back.
#[derive(Clone, Copy, Debug)]
pub struct Stamp {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
}

impl Stamp {
    /// `fstat` of the held descriptor.
    pub fn of(file: &File) -> io::Result<Self> {
        let m = file.metadata()?;
        Ok(Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.size(),
            mtime_ns: i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec()),
            ctime_ns: i128::from(m.ctime()) * 1_000_000_000 + i128::from(m.ctime_nsec()),
        })
    }

    /// A fresh `fstat` of `file`, and whether it differs from `self` in content (R-C). Device
    /// and inode come from the same descriptor, so they cannot differ.
    pub fn changed(&self, file: &File) -> io::Result<bool> {
        Ok(self.content_differs(&Self::of(file)?))
    }

    /// The one comparison every change guard uses: device, inode, size, or mtime moved.
    /// ctime is kept in the stamp but left out here (ruling 2026-11-22, tle-ry9.42). A ctime
    /// bump with the other four equal is metadata: the macOS open panel's xattr writes, and on
    /// Linux xattrs, chmod, chown, and link-count changes. Calling it a content change
    /// rejected every file picked through File > Open.
    pub fn content_differs(&self, other: &Self) -> bool {
        self.dev != other.dev
            || self.ino != other.ino
            || self.size != other.size
            || self.mtime_ns != other.mtime_ns
    }
}

/// A `Read` over a shared descriptor that reads at its own offset with `pread`, so it never
/// moves the descriptor's file position. `open` uses it for every sequential read of the
/// held source.
pub struct PreadReader<'a> {
    file: &'a File,
    off: u64,
}

impl<'a> PreadReader<'a> {
    pub fn new(file: &'a File) -> Self {
        Self { file, off: 0 }
    }
}

impl Read for PreadReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read_at(buf, self.off)?;
        self.off += n as u64;
        Ok(n)
    }
}

/// A fresh handle on the same open file, rewound to the start, for readers that need `Read`
/// and `Seek` (the Excel readers). It shares the file position with `file`, so use it only
/// while nothing else reads that descriptor through `read`.
pub fn rewound(file: &File) -> io::Result<File> {
    let mut f = file.try_clone()?;
    f.seek(SeekFrom::Start(0))?;
    Ok(f)
}

/// Bytes read per refill. Larger than `scan::MAX_RECORD_BYTES`, so one capped record fits.
pub const WINDOW_BYTES: usize = 8 << 20;

/// A forward-reading view of a file's bytes.
pub trait Window {
    /// Total bytes.
    fn len(&self) -> u64;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Bytes starting at `off`: at least one unless `off` is at or past the end. A short read
    /// at the end of a file that shrank underneath us counts as the end.
    fn window(&mut self, off: u64) -> io::Result<&[u8]>;
}

/// A window over bytes already in memory (the whole remainder, no copy).
pub struct SliceWindow<'a>(pub &'a [u8]);

impl Window for SliceWindow<'_> {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn window(&mut self, off: u64) -> io::Result<&[u8]> {
        Ok(self.0.get(off as usize..).unwrap_or(&[]))
    }
}

/// A window that `pread`s into one reusable buffer.
pub struct FileWindow {
    file: File,
    len: u64,
    buf: Vec<u8>,
    buf_off: u64,
    buf_len: usize,
}

impl FileWindow {
    pub fn new(file: File, len: u64) -> Self {
        Self {
            file,
            len,
            buf: vec![0; WINDOW_BYTES],
            buf_off: 0,
            buf_len: 0,
        }
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self::new(file, len))
    }
}

/// A read that did not return the bytes asked for (amendment 12.7 R-D). `PastEnd` is the
/// ordinary "nothing there" (an empty or out-of-range request); the other two are failures
/// that must reach the examiner, never a blank row.
#[derive(Debug)]
pub enum ReadError {
    /// The request starts at or past the open-time length (or is empty).
    PastEnd,
    /// `pread` returned fewer bytes than the open-time length promised: the file shrank or
    /// the medium stopped answering.
    Short { wanted: u64, got: u64 },
    /// `pread` failed (EIO from a pulled drive, for one).
    Io(io::Error),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::PastEnd => f.write_str("read past the end of the file"),
            ReadError::Short { wanted, got } => {
                write!(f, "short read: wanted {wanted} bytes, got {got}")
            }
            ReadError::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ReadError {}

impl From<ReadError> for io::Error {
    fn from(e: ReadError) -> Self {
        match e {
            ReadError::Io(e) => e,
            ReadError::Short { .. } => io::Error::new(io::ErrorKind::UnexpectedEof, e.to_string()),
            ReadError::PastEnd => io::Error::new(io::ErrorKind::UnexpectedEof, e.to_string()),
        }
    }
}

impl Window for FileWindow {
    fn len(&self) -> u64 {
        self.len
    }

    fn window(&mut self, off: u64) -> io::Result<&[u8]> {
        let in_buf = off >= self.buf_off && off < self.buf_off + self.buf_len as u64;
        if !in_buf {
            if off >= self.len {
                return Ok(&[]);
            }
            self.buf_off = off;
            // Never read past the open-time length: bytes appended later are not ours.
            let want = (self.len - off).min(self.buf.len() as u64) as usize;
            self.buf_len = read_full_at(&self.file, &mut self.buf[..want], off)?;
            if self.buf_len == 0 {
                return Ok(&[]);
            }
        }
        Ok(&self.buf[(off - self.buf_off) as usize..self.buf_len])
    }
}

/// `pread` until `buf` is full or EOF.
pub(crate) fn read_full_at(file: &File, buf: &mut [u8], mut off: u64) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match file.read_at(&mut buf[n..], off) {
            Ok(0) => break,
            Ok(k) => {
                n += k;
                off += k as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// How record bytes are reached after the scan.
pub enum Backing {
    /// A cache file we own (a clone, a copy, a transcode, a TSV conversion), mapped read-only.
    Mapped(Mmap),
    /// A file read with `pread` over a held descriptor: the original (no snapshot was
    /// possible) or a cache file on a volume the engine does not map. `len` is the length
    /// when `open` took it; reads never go past it.
    Pread {
        file: File,
        len: u64,
        cache: PreadCache,
    },
}

/// Record bytes from a `Backing`: borrowed from the map, a slice of a cached block (no copy),
/// or owned (a record that spans two blocks, or one longer than a block). Derefs to `[u8]`.
pub enum Bytes<'a> {
    Borrowed(&'a [u8]),
    Block {
        block: Arc<[u8]>,
        lo: usize,
        hi: usize,
    },
    Owned(Vec<u8>),
}

impl Bytes<'_> {
    /// Keep the first `len` bytes (no-op when `len` is not shorter).
    pub fn truncate(&mut self, len: usize) {
        match self {
            Bytes::Borrowed(b) => *b = &b[..len.min(b.len())],
            Bytes::Block { lo, hi, .. } => *hi = (*lo + len).min(*hi),
            Bytes::Owned(v) => v.truncate(len),
        }
    }
}

impl std::fmt::Debug for Bytes<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl std::ops::Deref for Bytes<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Bytes::Borrowed(b) => b,
            Bytes::Block { block, lo, hi } => &block[*lo..*hi],
            Bytes::Owned(v) => v,
        }
    }
}

/// The shared block cache of one `pread` backing, plus what the per-thread fast path needs to
/// tell this backing's blocks from another's (`id`) and from blocks dropped by `clear` (`epoch`).
pub struct PreadCache {
    id: u64,
    epoch: AtomicU64,
    shared: Mutex<BlockCache>,
}

/// Source of `PreadCache::id`: unique per backing for the life of the process.
static NEXT_CACHE_ID: AtomicU64 = AtomicU64::new(1);

/// One thread's most recently used block: the last-hit fast path that takes no lock and does
/// not touch the shared LRU. Valid only while `id` and `epoch` match the cache asked.
struct Hot {
    id: u64,
    epoch: u64,
    idx: u64,
    block: Arc<[u8]>,
}

thread_local! {
    static HOT: RefCell<Option<Hot>> = const { RefCell::new(None) };
}

// Test hook: runs once on this thread after a block is read and before it is inserted, so a
// test can land `clear_cache` in that window deterministically.
#[cfg(test)]
thread_local! {
    static BEFORE_INSERT: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

/// Bytes per cached block on a `pread` backing. Record reads are a few hundred bytes, so one
/// read per record (the 2M-row search measured 2.9 s against 0.9 s mapped) becomes one read
/// per MiB. A request longer than one block skips the cache.
const BLOCK: u64 = 1 << 20;

/// Blocks kept (16 MiB at most per open file).
const BLOCK_SLOTS: usize = 16;

/// A small LRU of aligned blocks of the open file. Index 0 is the most recently used. Only
/// full-length blocks are stored; a short read is an error and caches nothing. The cache holds
/// bytes read before a change, so it does not replace the change guard: callers still re-stamp
/// the descriptor (`pread_file`) around a batch of reads.
#[derive(Default)]
pub struct BlockCache {
    slots: Vec<(u64, Arc<[u8]>)>,
}

impl BlockCache {
    fn get(&mut self, idx: u64) -> Option<Arc<[u8]>> {
        let at = self.slots.iter().position(|(i, _)| *i == idx)?;
        let hit = self.slots.remove(at);
        let block = hit.1.clone();
        self.slots.insert(0, hit);
        Some(block)
    }

    fn put(&mut self, idx: u64, block: Arc<[u8]>) {
        if let Some(at) = self.slots.iter().position(|(i, _)| *i == idx) {
            self.slots.remove(at);
        }
        self.slots.insert(0, (idx, block));
        self.slots.truncate(BLOCK_SLOTS);
    }
}

impl Backing {
    pub fn mapped(path: &Path) -> io::Result<Self> {
        Self::mapped_from(&File::open(path)?)
    }

    /// Map an open cache file.
    pub fn mapped_from(f: &File) -> io::Result<Self> {
        // SAFETY: the file is a cache file this process created (clone, copy, transcode, or
        // TSV conversion) in a 0700 directory, so no other process truncates it. The map is
        // read-only.
        Ok(Backing::Mapped(unsafe { Mmap::map(f)? }))
    }

    pub fn pread(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Self::pread_from(file, len))
    }

    /// `pread` over a descriptor already held; `len` is the length to serve.
    pub fn pread_from(file: File, len: u64) -> Self {
        Backing::Pread {
            file,
            len,
            cache: PreadCache {
                id: NEXT_CACHE_ID.fetch_add(1, Ordering::Relaxed),
                epoch: AtomicU64::new(0),
                shared: Mutex::new(BlockCache::default()),
            },
        }
    }

    /// Drop every cached block, on every thread's fast path too (the generation moves, so a
    /// thread's remembered block no longer matches). Nothing in the engine needs this today;
    /// it is the one place a cached block can be invalidated.
    pub fn clear_cache(&self) {
        if let Backing::Pread { cache, .. } = self {
            // The epoch moves under the shared lock: `block` checks it under the same lock.
            let mut shared = cache.shared.lock().unwrap_or_else(|e| e.into_inner());
            cache.epoch.fetch_add(1, Ordering::AcqRel);
            shared.slots.clear();
        }
    }

    /// The descriptor behind a `pread` backing (the engine's change guard re-stamps it).
    pub fn pread_file(&self) -> Option<&File> {
        match self {
            Backing::Pread { file, .. } => Some(file),
            Backing::Mapped(_) => None,
        }
    }

    pub fn len(&self) -> u64 {
        match self {
            Backing::Mapped(m) => m.len() as u64,
            Backing::Pread { len, .. } => *len,
        }
    }

    /// Block `idx` of a `pread` backing, from the cache or one aligned read. The read happens
    /// outside the lock so a slow disk does not stall other readers. `Short` here is reported
    /// against the caller's request `[start, end)`: `got` counts the bytes from `start` that
    /// the file did return.
    fn block(
        file: &File,
        len: u64,
        cache: &PreadCache,
        idx: u64,
        start: u64,
        end: u64,
    ) -> Result<Arc<[u8]>, ReadError> {
        // Fast path: this thread's last block. No lock, no LRU touch.
        let epoch = cache.epoch.load(Ordering::Acquire);
        let hot = HOT.with(|h| {
            h.borrow()
                .as_ref()
                .filter(|x| x.id == cache.id && x.epoch == epoch && x.idx == idx)
                .map(|x| x.block.clone())
        });
        if let Some(b) = hot {
            return Ok(b);
        }
        let remember = |b: &Arc<[u8]>| {
            HOT.with(|h| {
                *h.borrow_mut() = Some(Hot {
                    id: cache.id,
                    epoch,
                    idx,
                    block: b.clone(),
                });
            });
        };
        let shared = cache
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(idx);
        if let Some(b) = shared {
            remember(&b);
            return Ok(b);
        }
        let off = idx * BLOCK;
        // Never past the open-time length: bytes appended later are not ours.
        let want = (len - off).min(BLOCK) as usize;
        let mut v = vec![0u8; want];
        let n = read_full_at(file, &mut v, off).map_err(ReadError::Io)?;
        if n < want {
            return Err(ReadError::Short {
                wanted: end - start,
                got: (off + n as u64).saturating_sub(start).min(end - start),
            });
        }
        let b: Arc<[u8]> = Arc::from(v);
        #[cfg(test)]
        if let Some(hook) = BEFORE_INSERT.with(|h| h.borrow_mut().take()) {
            hook();
        }
        // A `clear_cache` that ran during the read keeps this block out of the cache. The
        // epoch check and the insert happen under the shared lock, and `clear_cache` bumps the
        // epoch under the same lock, so no clear can land between the two.
        let mut shared = cache.shared.lock().unwrap_or_else(|e| e.into_inner());
        if cache.epoch.load(Ordering::Acquire) == epoch {
            shared.put(idx, b.clone());
            drop(shared);
            remember(&b);
        }
        Ok(b)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_mapped(&self) -> bool {
        matches!(self, Backing::Mapped(_))
    }

    /// Bytes of `range`, clamped to the open-time length. `PastEnd` when the clamped range is
    /// empty. On a `pread` backing, a failed read is `Io` and a read that returns fewer bytes
    /// than the length promised is `Short`: neither is ever an empty result (R-D).
    pub fn read(&self, range: Range<u64>) -> Result<Bytes<'_>, ReadError> {
        let end = range.end.min(self.len());
        if range.start >= end {
            return Err(ReadError::PastEnd);
        }
        match self {
            Backing::Mapped(m) => Ok(Bytes::Borrowed(&m[range.start as usize..end as usize])),
            Backing::Pread { file, len, cache } if end - range.start <= BLOCK => {
                let (start, wanted) = (range.start, end - range.start);
                let (first, last) = (start / BLOCK, (end - 1) / BLOCK);
                let b0 = Self::block(file, *len, cache, first, start, end)?;
                let lo = (start - first * BLOCK) as usize;
                if first == last {
                    return Ok(Bytes::Block {
                        block: b0,
                        lo,
                        hi: lo + wanted as usize,
                    });
                }
                let b1 = Self::block(file, *len, cache, last, start, end)?;
                let mut v = Vec::with_capacity(wanted as usize);
                v.extend_from_slice(&b0[lo..]);
                v.extend_from_slice(&b1[..(end - last * BLOCK) as usize]);
                Ok(Bytes::Owned(v))
            }
            Backing::Pread { file, .. } => {
                let wanted = end - range.start;
                let mut v = vec![0u8; wanted as usize];
                let n = read_full_at(file, &mut v, range.start).map_err(ReadError::Io)?;
                if (n as u64) < wanted {
                    return Err(ReadError::Short {
                        wanted,
                        got: n as u64,
                    });
                }
                Ok(Bytes::Owned(v))
            }
        }
    }
}

/// A copy-on-write copy of the open file `src` at `dst`, which must not exist. macOS:
/// `fclonefileat(2)` from the descriptor (APFS only; `EXDEV` across volumes, `ENOTSUP` off
/// APFS). The clone is of the inode `src` names, whatever the path does afterwards.
#[cfg(target_os = "macos")]
pub fn clone_file(src: &File, dst: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::AsRawFd;
    let d = CString::new(dst.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in path"))?;
    // SAFETY: `src` is open for the call and `d` is a valid NUL-terminated path (absolute, or
    // relative to the working directory through AT_FDCWD).
    if unsafe { libc::fclonefileat(src.as_raw_fd(), libc::AT_FDCWD, d.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // The clone takes the source's mode (and xattrs): evidence copies are owner-only (F7).
    if let Err(e) = restrict(dst) {
        if let Err(rm) = std::fs::remove_file(dst) {
            eprintln!("could not remove the clone '{}': {rm}", dst.display());
        }
        return Err(e);
    }
    Ok(())
}

/// Owner-only (0600), whatever mode the file was created with.
#[cfg(target_os = "macos")]
fn restrict(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

/// Linux: `ioctl(FICLONE)` (kernel 4.5+) from the held descriptor, on btrfs, XFS with reflink,
/// or bcachefs. Any failure (ext4, another volume, no reflink) leaves nothing behind and the
/// caller falls back to a copy or an in-place read.
#[cfg(target_os = "linux")]
pub fn clone_file(src: &File, dst: &Path) -> io::Result<()> {
    clone_with(src, dst, ficlone)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn clone_file(_src: &File, _dst: &Path) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// Why a copy into the cache failed, split by which side failed (tle-ry9.32 F3). A failure on
/// the cache side says nothing about the evidence, so `open` may read the original in place
/// instead. A failure on the source side, or a source that shrank, means the bytes the tab
/// would show are not trustworthy, so the open fails.
#[derive(Debug)]
pub enum CopyError {
    /// Reading the source failed (EIO from a pulled drive, for one).
    Source(io::Error),
    /// The source ended before `wanted` bytes: it was truncated while it was copied.
    Shrank { copied: u64, wanted: u64 },
    /// Creating or writing the destination failed (ENOSPC, EIO on the cache, EACCES).
    Dest(io::Error),
}

impl CopyError {
    /// True when only the cache side failed.
    pub fn is_cache_side(&self) -> bool {
        matches!(self, CopyError::Dest(_))
    }
}

impl std::fmt::Display for CopyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CopyError::Source(e) | CopyError::Dest(e) => e.fmt(f),
            CopyError::Shrank { copied, wanted } => write!(
                f,
                "the file shrank while it was copied: {copied} of {wanted} bytes"
            ),
        }
    }
}

impl std::error::Error for CopyError {}

impl From<CopyError> for io::Error {
    fn from(e: CopyError) -> Self {
        match e {
            CopyError::Source(e) | CopyError::Dest(e) => e,
            CopyError::Shrank { .. } => io::Error::new(io::ErrorKind::UnexpectedEof, e.to_string()),
        }
    }
}

/// Bytes moved per read and write in a copy.
const COPY_CHUNK: usize = 1 << 20;

/// Copy `len` bytes into `dst`, reading with `read_at(buf, offset)` from offset 0. The two
/// sides report separately: an error from `read_at` is `Source`, one from `dst` is `Dest`, and
/// a read that returns 0 before `len` bytes is `Shrank`.
pub fn copy_stream(
    mut read_at: impl FnMut(&mut [u8], u64) -> io::Result<usize>,
    dst: &mut impl io::Write,
    len: u64,
) -> Result<(), CopyError> {
    let mut buf = vec![0u8; COPY_CHUNK.min(usize::try_from(len).unwrap_or(COPY_CHUNK))];
    let mut off = 0u64;
    while off < len {
        let want = (len - off).min(buf.len() as u64) as usize;
        match read_at(&mut buf[..want], off) {
            Ok(0) => {
                return Err(CopyError::Shrank {
                    copied: off,
                    wanted: len,
                });
            }
            Ok(n) => {
                dst.write_all(&buf[..n]).map_err(CopyError::Dest)?;
                off += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(CopyError::Source(e)),
        }
    }
    Ok(())
}

/// Copy the first `len` bytes of the open file `src` into a new file at `dst` (which must not
/// exist; created 0600). Reads from offset 0 with `pread`, so `src`'s file position is not
/// moved. A failure to create or write `dst` is `CopyError::Dest`; a failed read of `src` is
/// `Source`; a source holding fewer than `len` bytes is `Shrank`. On any error after `dst`
/// was created, the partial `dst` is deleted.
pub fn copy_from(src: &File, dst: &Path, len: u64) -> Result<(), CopyError> {
    let mut d = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dst)
        .map_err(CopyError::Dest)?;
    let r = copy_stream(|b, o| src.read_at(b, o), &mut d, len);
    if r.is_err() {
        drop(d);
        if let Err(rm) = std::fs::remove_file(dst) {
            eprintln!(
                "could not remove the partial copy '{}': {rm}",
                dst.display()
            );
        }
    }
    r
}

/// Bytes free to an unprivileged writer on the file system holding `dir` (`statvfs`).
pub fn free_bytes(dir: &Path) -> io::Result<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c = CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in path"))?;
    // SAFETY: `c` is a valid NUL-terminated path and `st` is a plain out-struct that statvfs
    // fills on success.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    #[allow(clippy::useless_conversion, clippy::unnecessary_cast)]
    Ok((st.f_bavail as u64).saturating_mul(st.f_frsize as u64))
}

#[cfg(target_os = "linux")]
fn ficlone(src: &File, dst: &File) -> io::Result<()> {
    use std::os::unix::io::AsRawFd;
    // SAFETY: both descriptors are open for the duration of the call; FICLONE takes the
    // source descriptor as its argument.
    if unsafe { libc::ioctl(dst.as_raw_fd(), libc::FICLONE, src.as_raw_fd()) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Creates `dst` (which must not exist) and fills it by calling `clone` with the open source
/// and destination. On any error the partial `dst` is deleted, so a failed clone has no side
/// effects. No cfg: tests inject a failing `clone`.
pub fn clone_with(
    src: &File,
    dst: &Path,
    clone: impl FnOnce(&File, &File) -> io::Result<()>,
) -> io::Result<()> {
    let d = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dst)?;
    // 0600 again after the clone, whatever the umask or the clone itself did (F7).
    let cloned = clone(src, &d).and_then(|()| {
        use std::os::unix::fs::PermissionsExt;
        d.set_permissions(std::fs::Permissions::from_mode(0o600))
    });
    match cloned {
        Ok(()) => Ok(()),
        Err(e) => {
            drop(d);
            if let Err(rm) = std::fs::remove_file(dst) {
                // The clone error is what the caller acts on; the leftover is only reported.
                eprintln!(
                    "could not remove the partial clone '{}': {rm}",
                    dst.display()
                );
            }
            Err(e)
        }
    }
}

#[cfg(test)]
mod clone_tests {
    use super::*;

    #[test]
    fn failed_clone_leaves_no_destination_and_source_intact() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("a.csv"), dir.path().join("clone.csv"));
        std::fs::write(&src, b"x,y\n1,2\n").unwrap();
        let err = clone_with(&File::open(&src).unwrap(), &dst, |_, _| {
            Err(io::Error::from_raw_os_error(libc::EOPNOTSUPP))
        })
        .unwrap_err();
        assert_eq!(err.raw_os_error(), Some(libc::EOPNOTSUPP));
        assert!(!dst.exists());
        assert_eq!(std::fs::read(&src).unwrap(), b"x,y\n1,2\n");
    }

    #[test]
    fn existing_destination_is_not_touched() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&src, b"s").unwrap();
        std::fs::write(&dst, b"keep").unwrap();
        assert!(clone_with(&File::open(&src).unwrap(), &dst, |_, _| Ok(())).is_err());
        assert_eq!(std::fs::read(&dst).unwrap(), b"keep");
    }

    #[test]
    fn successful_clone_keeps_destination() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&src, b"s").unwrap();
        clone_with(&File::open(&src).unwrap(), &dst, |_, _| Ok(())).unwrap();
        assert!(dst.exists());
    }

    #[test]
    fn copy_from_copies_exactly_len_bytes_and_cleans_up_on_a_short_source() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&src, b"0123456789").unwrap();
        let f = File::open(&src).unwrap();
        copy_from(&f, &dst, 6).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"012345");
        // A destination that exists is not touched.
        assert!(copy_from(&f, &dst, 6).is_err());
        assert_eq!(std::fs::read(&dst).unwrap(), b"012345");
        // The source holds fewer bytes than promised: error, nothing left behind.
        let dst2 = dir.path().join("c");
        let e = copy_from(&f, &dst2, 11).unwrap_err();
        assert!(
            matches!(
                e,
                CopyError::Shrank {
                    copied: 10,
                    wanted: 11
                }
            ),
            "{e:?}"
        );
        assert_eq!(io::Error::from(e).kind(), io::ErrorKind::UnexpectedEof);
        assert!(!dst2.exists());
    }

    /// A writer that takes `room` bytes and then fails like a full disk.
    struct Full {
        room: usize,
        err: i32,
    }

    impl io::Write for Full {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            if self.room == 0 {
                return Err(io::Error::from_raw_os_error(self.err));
            }
            let n = b.len().min(self.room);
            self.room -= n;
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_copy_error_says_which_side_failed() {
        let data = vec![7u8; 3 << 20];
        let from_data = |b: &mut [u8], o: u64| {
            let o = o as usize;
            let n = b.len().min(data.len().saturating_sub(o));
            b[..n].copy_from_slice(&data[o..o + n]);
            Ok(n)
        };
        // ENOSPC and EIO on the destination are the cache side.
        for err in [libc::ENOSPC, libc::EIO] {
            let e = copy_stream(
                from_data,
                &mut Full { room: 1 << 20, err },
                data.len() as u64,
            )
            .unwrap_err();
            assert!(e.is_cache_side(), "{e:?}");
            assert!(matches!(&e, CopyError::Dest(x) if x.raw_os_error() == Some(err)));
        }
        // EIO from the source is not.
        let e = copy_stream(
            |_, _| Err(io::Error::from_raw_os_error(libc::EIO)),
            &mut io::sink(),
            10,
        )
        .unwrap_err();
        assert!(!e.is_cache_side());
        assert!(matches!(&e, CopyError::Source(x) if x.raw_os_error() == Some(libc::EIO)));
        // A source that ends early is a shrink, not a cache problem.
        let e = copy_stream(from_data, &mut io::sink(), data.len() as u64 + 1).unwrap_err();
        assert!(!e.is_cache_side());
        assert!(matches!(
            e,
            CopyError::Shrank { copied, wanted } if copied == data.len() as u64 && wanted == copied + 1
        ));
        // A whole copy lands every byte.
        let mut out = Vec::new();
        copy_stream(from_data, &mut out, data.len() as u64).unwrap();
        assert_eq!(out, data);
    }

    #[test]
    fn a_destination_that_cannot_be_created_is_a_cache_side_error() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a");
        std::fs::write(&src, b"abc").unwrap();
        let e = copy_from(
            &File::open(&src).unwrap(),
            &dir.path().join("no-such-dir/b"),
            3,
        )
        .unwrap_err();
        assert!(e.is_cache_side(), "{e:?}");
    }

    #[test]
    fn a_clone_is_owner_only_whatever_the_source_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&src, b"s").unwrap();
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o644)).unwrap();
        // The injected clone copies the source's mode, as fclonefileat does.
        clone_with(&File::open(&src).unwrap(), &dst, |_, d| {
            d.set_permissions(std::fs::Permissions::from_mode(0o644))
        })
        .unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode(&dst), 0o600);
        assert_eq!(mode(&src), 0o644, "the source is untouched");
        // The real clone, where this file system has one.
        let real = dir.path().join("c");
        match clone_file(&File::open(&src).unwrap(), &real) {
            Ok(()) => assert_eq!(mode(&real), 0o600),
            Err(e) => assert!(!real.exists(), "a failed clone leaves nothing: {e}"),
        }
    }

    #[test]
    fn a_copy_reads_from_the_start_whatever_the_descriptor_position_is() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&src, b"0123456789").unwrap();
        let mut f = File::open(&src).unwrap();
        f.seek(SeekFrom::Start(7)).unwrap();
        copy_from(&f, &dst, 10).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"0123456789");
    }

    #[test]
    fn backing_read_tells_past_end_from_short_and_io() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a");
        std::fs::write(&p, b"0123456789").unwrap();
        let b = Backing::pread_from(File::open(&p).unwrap(), 10);
        assert_eq!(&*b.read(2..5).unwrap(), b"234");
        assert_eq!(
            &*b.read(8..99).unwrap(),
            b"89",
            "clamped to the open-time length"
        );
        assert!(matches!(b.read(10..12), Err(ReadError::PastEnd)));
        assert!(matches!(b.read(3..3), Err(ReadError::PastEnd)));
        // The file shrinks under the reader: a read inside the open-time length is Short. A
        // backing that has not cached the block yet (`b` has, see the cache tests) shows it.
        let s = Backing::pread_from(File::open(&p).unwrap(), 10);
        std::fs::write(&p, b"0123").unwrap();
        match s.read(2..8) {
            Err(ReadError::Short { wanted: 6, got: 2 }) => {}
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            s.read(6..9),
            Err(ReadError::Short { wanted: 3, got: 0 })
        ));
        // A descriptor that cannot be read at all is Io.
        let w = Backing::pread_from(std::fs::OpenOptions::new().write(true).open(&p).unwrap(), 4);
        assert!(matches!(w.read(0..4), Err(ReadError::Io(_))));
    }

    /// A file of `n` bytes where byte `i` is `i % 251`, and a pread backing over it.
    fn patterned(n: usize) -> (tempfile::TempDir, std::path::PathBuf, Backing) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a");
        let data: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
        std::fs::write(&p, &data).unwrap();
        let b = Backing::pread_from(File::open(&p).unwrap(), n as u64);
        (dir, p, b)
    }

    fn cached(b: &Backing) -> usize {
        match b {
            Backing::Pread { cache, .. } => cache.shared.lock().unwrap().slots.len(),
            Backing::Mapped(_) => panic!("mapped"),
        }
    }

    #[test]
    fn a_pread_block_is_read_once_and_served_from_the_cache_after_that() {
        let (_d, p, b) = patterned(3 * BLOCK as usize);
        assert_eq!(&*b.read(10..14).unwrap(), &[10, 11, 12, 13]);
        assert_eq!(cached(&b), 1);
        // Overwrite the file in place (same size, same descriptor): a hit does not re-read.
        std::fs::write(&p, vec![0xEEu8; 3 * BLOCK as usize]).unwrap();
        assert_eq!(
            &*b.read(20..23).unwrap(),
            &[20, 21, 22],
            "served from the block"
        );
        assert_eq!(cached(&b), 1, "one block, no second read");
        // A different block is read fresh and now sees the new bytes.
        assert_eq!(&*b.read(BLOCK + 5..BLOCK + 7).unwrap(), &[0xEE, 0xEE]);
        assert_eq!(cached(&b), 2);
    }

    fn hot_idx(b: &Backing) -> Option<u64> {
        let Backing::Pread { cache, .. } = b else {
            panic!("mapped")
        };
        HOT.with(|h| {
            h.borrow()
                .as_ref()
                .filter(|x| x.id == cache.id)
                .map(|x| x.idx)
        })
    }

    #[test]
    fn a_hit_on_the_threads_last_block_skips_the_shared_cache_lock() {
        let (_d, _p, b) = patterned(3 * BLOCK as usize);
        assert_eq!(hot_idx(&b), None);
        assert_eq!(&*b.read(7..9).unwrap(), &[7, 8]);
        assert_eq!(hot_idx(&b), Some(0), "a miss fills the thread's fast path");
        let Backing::Pread { cache, .. } = &b else {
            panic!()
        };
        // Hold the shared lock: a fast-path hit must not need it.
        let held = cache.shared.lock().unwrap();
        assert_eq!(&*b.read(100..103).unwrap(), &[100, 101, 102]);
        drop(held);
        // The record is a slice of the cached block, not a copy.
        assert!(matches!(b.read(5..8).unwrap(), Bytes::Block { .. }));
        // A read in another block misses the fast path, then replaces it.
        let want = [((BLOCK + 1) % 251) as u8, ((BLOCK + 2) % 251) as u8];
        assert_eq!(&*b.read(BLOCK + 1..BLOCK + 3).unwrap(), &want);
        assert_eq!(hot_idx(&b), Some(1));
        // Back to block 0: now a shared-cache hit (still cached), and the fast path follows.
        assert_eq!(&*b.read(0..2).unwrap(), &[0, 1]);
        assert_eq!(hot_idx(&b), Some(0));
        assert_eq!(cached(&b), 2);
    }

    #[test]
    fn a_boundary_spanning_read_through_the_fast_path_joins_both_blocks() {
        let (_d, _p, b) = patterned(2 * BLOCK as usize);
        let _ = b.read(0..4).unwrap();
        assert_eq!(hot_idx(&b), Some(0));
        let r = BLOCK - 2..BLOCK + 2;
        let want: Vec<u8> = r.clone().map(|i| (i % 251) as u8).collect();
        let got = b.read(r).unwrap();
        assert!(matches!(got, Bytes::Owned(_)));
        assert_eq!(&*got, &want[..]);
        let mut t = b.read(10..20).unwrap();
        t.truncate(3);
        assert_eq!(
            &*t,
            &[10, 11, 12],
            "truncate keeps the head of a block slice"
        );
    }

    #[test]
    fn another_thread_has_its_own_fast_path_and_fills_it_from_the_shared_cache() {
        let (_d, _p, b) = patterned(2 * BLOCK as usize);
        let b = std::sync::Arc::new(b);
        assert_eq!(&*b.read(1..3).unwrap(), &[1, 2]);
        assert_eq!(hot_idx(&b), Some(0));
        let b2 = b.clone();
        std::thread::spawn(move || {
            assert_eq!(hot_idx(&b2), None, "a new thread starts cold");
            assert_eq!(&*b2.read(2..4).unwrap(), &[2, 3]);
            assert_eq!(hot_idx(&b2), Some(0), "filled from the shared cache");
            let want = [((BLOCK + 1) % 251) as u8];
            assert_eq!(&*b2.read(BLOCK + 1..BLOCK + 2).unwrap(), &want);
            assert_eq!(hot_idx(&b2), Some(1));
        })
        .join()
        .unwrap();
        // This thread's fast path is untouched by the other thread's reads.
        assert_eq!(hot_idx(&b), Some(0));
        assert_eq!(cached(&b), 2, "one shared cache");
    }

    #[test]
    fn clearing_the_cache_drops_every_threads_fast_path() {
        let (_d, p, b) = patterned(BLOCK as usize);
        assert_eq!(&*b.read(0..3).unwrap(), &[0, 1, 2]);
        std::fs::write(&p, vec![0x55u8; BLOCK as usize]).unwrap();
        assert_eq!(
            &*b.read(0..3).unwrap(),
            &[0, 1, 2],
            "cached bytes, before the clear"
        );
        b.clear_cache();
        assert_eq!(cached(&b), 0);
        assert_eq!(
            &*b.read(0..3).unwrap(),
            &[0x55, 0x55, 0x55],
            "the fast path no longer matches the new generation"
        );
        // Another backing's fast path entry is never taken for this one's block.
        let (_d2, _p2, other) = patterned(BLOCK as usize);
        assert_eq!(&*other.read(0..3).unwrap(), &[0, 1, 2]);
        assert_eq!(&*b.read(0..3).unwrap(), &[0x55, 0x55, 0x55]);
    }

    #[test]
    fn a_clear_that_lands_between_the_read_and_the_insert_keeps_the_old_block_out() {
        let (_d, p, b) = patterned(BLOCK as usize);
        let b = std::sync::Arc::new(b);
        let clearer = b.clone();
        // After the block is read from disk and before it is inserted, another reader clears.
        BEFORE_INSERT.with(|h| *h.borrow_mut() = Some(Box::new(move || clearer.clear_cache())));
        assert_eq!(
            &*b.read(0..3).unwrap(),
            &[0, 1, 2],
            "this read still gets its bytes"
        );
        assert_eq!(cached(&b), 0, "the pre-clear block was not inserted");
        assert_eq!(hot_idx(&b), None, "and not remembered by the thread");
        // The file changes; a reader at the new epoch must see the new bytes, not a stale block.
        std::fs::write(&p, vec![0x77u8; BLOCK as usize]).unwrap();
        assert_eq!(&*b.read(0..3).unwrap(), &[0x77, 0x77, 0x77]);
        assert_eq!(cached(&b), 1);
    }

    #[test]
    fn two_backings_at_the_same_epoch_never_share_a_threads_fast_path_block() {
        let dir = tempfile::tempdir().unwrap();
        let (pa, pb) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&pa, b"AAAAAAAAAA").unwrap();
        std::fs::write(&pb, b"BBBBBBBBBB").unwrap();
        let a = Backing::pread_from(File::open(&pa).unwrap(), 10);
        let b = Backing::pread_from(File::open(&pb).unwrap(), 10);
        // Both at epoch 0, block 0, one thread: only the backing id tells them apart.
        assert_eq!(&*a.read(0..4).unwrap(), b"AAAA");
        assert_eq!(&*b.read(0..4).unwrap(), b"BBBB");
        assert_eq!(&*a.read(2..6).unwrap(), b"AAAA");
    }

    #[test]
    fn a_pread_read_spanning_a_block_boundary_joins_both_blocks() {
        let (_d, _p, b) = patterned(2 * BLOCK as usize + 100);
        let r = BLOCK - 3..BLOCK + 4;
        let want: Vec<u8> = r.clone().map(|i| (i % 251) as u8).collect();
        assert_eq!(&*b.read(r).unwrap(), &want[..]);
        assert_eq!(cached(&b), 2);
        // The short final block is cached whole and a read at its edge works.
        let end = 2 * BLOCK + 100;
        let want: Vec<u8> = (end - 5..end).map(|i| (i % 251) as u8).collect();
        assert_eq!(&*b.read(end - 5..end).unwrap(), &want[..]);
        // A request longer than one block skips the cache and still returns every byte.
        let big = b.read(0..BLOCK + 10).unwrap();
        assert_eq!(big.len(), BLOCK as usize + 10);
        assert_eq!(big[BLOCK as usize + 9], ((BLOCK + 9) % 251) as u8);
    }

    #[test]
    fn a_pread_read_never_goes_past_the_open_time_length_through_the_cache() {
        let (_d, p, b) = patterned(BLOCK as usize + 50);
        let open_len = b.len();
        // The file grows after open: the appended bytes are not served.
        let mut grown = std::fs::read(&p).unwrap();
        grown.extend_from_slice(&[0xAA; 500]);
        std::fs::write(&p, &grown).unwrap();
        let tail = b.read(open_len - 10..open_len + 400).unwrap();
        assert_eq!(tail.len(), 10, "clamped to the open-time length");
        assert!(matches!(
            b.read(open_len..open_len + 5),
            Err(ReadError::PastEnd)
        ));
        assert!(matches!(
            b.read(open_len + 100..open_len + 200),
            Err(ReadError::PastEnd)
        ));
    }

    #[test]
    fn a_short_block_is_an_error_and_is_not_cached_and_the_stamp_guard_still_sees_the_change() {
        let (_d, p, b) = patterned(2 * BLOCK as usize);
        let f = File::open(&p).unwrap();
        let stamp = Stamp::of(&f).unwrap();
        assert_eq!(&*b.read(0..4).unwrap(), &[0, 1, 2, 3]);
        // Truncate under the reader. Block 0 is cached; block 1 is not.
        std::fs::write(&p, b"short").unwrap();
        assert!(
            stamp.changed(b.pread_file().unwrap()).unwrap(),
            "the guard re-stamps the descriptor, not the cache"
        );
        match b.read(BLOCK + 10..BLOCK + 20) {
            Err(ReadError::Short { wanted: 10, got: 0 }) => {}
            other => panic!("{other:?}"),
        }
        assert_eq!(cached(&b), 1, "a short block is not cached");
        assert!(matches!(
            b.read(BLOCK + 10..BLOCK + 20),
            Err(ReadError::Short { .. })
        ));
    }

    #[test]
    fn a_stamp_changes_with_size_or_mtime_and_not_with_a_read_or_a_ctime_bump() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a");
        std::fs::write(&p, b"abcdef").unwrap();
        let f = File::open(&p).unwrap();
        let s = Stamp::of(&f).unwrap();
        assert_eq!(s.size, 6);
        let mut buf = [0u8; 3];
        f.read_at(&mut buf, 0).unwrap();
        assert!(!s.changed(&f).unwrap());
        // chmod moves ctime only: metadata, not content (tle-ry9.42).
        std::thread::sleep(std::time::Duration::from_millis(20));
        let perm = std::os::unix::fs::PermissionsExt::from_mode(0o600);
        std::fs::set_permissions(&p, perm).unwrap();
        let after = Stamp::of(&f).unwrap();
        assert_ne!(after.ctime_ns, s.ctime_ns, "chmod moved ctime");
        assert!(!s.changed(&f).unwrap());
        let s = after;
        std::fs::write(&p, b"abcdefg").unwrap();
        assert!(s.changed(&f).unwrap());
    }

    #[test]
    fn free_bytes_reports_something_for_a_real_directory_and_errors_for_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        assert!(free_bytes(dir.path()).unwrap() > 0);
        assert!(free_bytes(&dir.path().join("nope")).is_err());
    }
}
