//! The file objects of the cache: `tempfile.NamedTemporaryFile`, `open(path, mode)`,
//! `io.BytesIO` and `io.StringIO` of CPython 3.13, as far as `core/cache.py` and its
//! callers use them (`seek`, `read`, `write`, `truncate`, `close`, `name`, `mode`), and
//! the folder rules around them (`tempfile.gettempdir`, `os.path.abspath`,
//! `pathlib.Path.mkdir(parents=True, exist_ok=True)`, `Path.exists`).
//!
//! A text file is UTF-8 (the locale encoding of the reference's process) with universal
//! newlines when read (`\r\n` and `\r` read as `\n`) and none when written (POSIX).
//! Writes are buffered as in CPython (see [`DiskFile`]): another reader of the path sees
//! them once a `seek`, `read`, `truncate` or `close` wrote them, or a buffer was full.
//!
//! File names are bytes ([`PathBuf`]); where Python shows a name as `str`, a byte that is
//! not UTF-8 is shown as its surrogate escape `\udcXX` (`os.fsdecode`).

use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use eos_coremodel::error::{PyError, PyResult};
use eos_pydantic::value::Value;
use eos_time::pystr;

/// `os.fsdecode(name)` as Rust text: bytes that are not UTF-8 as `\udcXX`.
#[must_use]
pub fn fsdecode(name: &OsStr) -> String {
    let bytes = name.as_bytes();
    let mut out = String::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                out.push_str(text);
                break;
            }
            Err(e) => {
                let (valid, after) = rest.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(valid).unwrap_or_default());
                let bad = e.error_len().unwrap_or(after.len()).max(1);
                for byte in &after[..bad] {
                    out.push_str(&format!("\\udc{byte:02x}"));
                }
                rest = &after[bad..];
            }
        }
    }
    out
}

/// The `OSError` of a file operation on `path` (`pystr::os_error` with the name as text).
#[must_use]
pub fn os_error(e: &io::Error, path: &Path) -> PyError {
    PyError::from(pystr::os_error(e, &fsdecode(path.as_os_str())))
}

/// `os.path.normpath` (`posixpath`) on bytes.
#[must_use]
pub fn normpath(path: &Path) -> PathBuf {
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty() {
        return PathBuf::from(".");
    }
    let initial = if bytes.starts_with(b"//") && !bytes.starts_with(b"///") {
        2
    } else {
        usize::from(bytes.starts_with(b"/"))
    };
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in bytes.split(|b| *b == b'/') {
        if part.is_empty() || part == b"." {
            continue;
        }
        if part == b".." {
            if initial == 0 && (parts.is_empty() || parts.last() == Some(&&b".."[..])) {
                parts.push(part);
            } else if !parts.is_empty() {
                parts.pop();
            }
            continue;
        }
        parts.push(part);
    }
    let mut out = b"/".repeat(initial);
    out.extend_from_slice(&parts.join(&b"/"[..]));
    if out.is_empty() {
        out.push(b'.');
    }
    PathBuf::from(OsString::from_vec(out))
}

/// `os.path.abspath`: `normpath(join(os.getcwd(), path))`.
///
/// # Errors
///
/// The `OSError` of `os.getcwd()` for a relative path.
pub fn abspath(path: &Path) -> PyResult<PathBuf> {
    if path.as_os_str().as_bytes().starts_with(b"/") {
        return Ok(normpath(path));
    }
    let cwd = std::env::current_dir().map_err(|e| os_error(&e, Path::new(".")))?;
    Ok(normpath(&cwd.join(path)))
}

/// `pathlib.PurePosixPath(path)`: repeated slashes and `.` parts dropped, `..` kept, two
/// leading slashes kept.
#[must_use]
pub fn pathlib_normalize(path: &Path) -> PathBuf {
    let bytes = path.as_os_str().as_bytes();
    let initial = if bytes.starts_with(b"//") && !bytes.starts_with(b"///") {
        2
    } else {
        usize::from(bytes.starts_with(b"/"))
    };
    let parts: Vec<&[u8]> = bytes
        .split(|b| *b == b'/')
        .filter(|part| !part.is_empty() && *part != b".")
        .collect();
    let mut out = b"/".repeat(initial);
    out.extend_from_slice(&parts.join(&b"/"[..]));
    if out.is_empty() {
        out.push(b'.');
    }
    PathBuf::from(OsString::from_vec(out))
}

/// `PurePosixPath.parent` of a normalized path: `.` for a single relative part, the
/// path itself for `/`, `//` and `.`.
#[must_use]
pub fn pathlib_parent(path: &Path) -> PathBuf {
    let bytes = path.as_os_str().as_bytes();
    match bytes.iter().rposition(|b| *b == b'/') {
        None => PathBuf::from("."),
        Some(index) => {
            let head = &bytes[..index];
            if head.iter().all(|b| *b == b'/') {
                PathBuf::from(OsString::from_vec(bytes[..=index].to_vec()))
            } else {
                PathBuf::from(OsString::from_vec(head.to_vec()))
            }
        }
    }
}

/// The errors `pathlib` 3.13 takes for "does not exist" (`_ignore_error`).
fn ignored_by_pathlib(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(2 | 20 | 9 | 40))
}

/// `Path.exists()` of Python 3.13.
///
/// # Errors
///
/// The `OSError` of `stat` other than `ENOENT`, `ENOTDIR`, `EBADF` and `ELOOP`.
pub fn path_exists(path: &Path) -> PyResult<bool> {
    match std::fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if ignored_by_pathlib(&e) => Ok(false),
        Err(e) => Err(os_error(&e, path)),
    }
}

/// `Path.is_dir()` of Python 3.13.
///
/// # Errors
///
/// As [`path_exists`].
pub fn path_is_dir(path: &Path) -> PyResult<bool> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(meta.is_dir()),
        Err(e) if ignored_by_pathlib(&e) => Ok(false),
        Err(e) => Err(os_error(&e, path)),
    }
}

/// `os.path.exists`: every error is "does not exist".
#[must_use]
pub fn os_path_exists(path: &Path) -> bool {
    std::fs::metadata(path).is_ok()
}

fn mkdir_one(path: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new().create(path)
}

/// `Path(path).mkdir(parents=True, exist_ok=True)` of Python 3.13, without recursion.
///
/// # Errors
///
/// The `OSError` of `mkdir` (with the folder it failed on), unless the folder is there.
pub fn mkdir_parents(path: &Path) -> PyResult<()> {
    let path = pathlib_normalize(path);
    let mut pending = Vec::new();
    let mut current = path;
    loop {
        match mkdir_one(&current) {
            Ok(()) => break,
            Err(e) if e.raw_os_error() == Some(2) => {
                let parent = pathlib_parent(&current);
                if parent == current {
                    return Err(os_error(&e, &current));
                }
                pending.push(current);
                current = parent;
            }
            Err(e) => {
                if !path_is_dir(&current)? {
                    return Err(os_error(&e, &current));
                }
                break;
            }
        }
    }
    while let Some(folder) = pending.pop() {
        match mkdir_one(&folder) {
            Ok(()) => {}
            Err(e) if e.raw_os_error() == Some(2) => return Err(os_error(&e, &folder)),
            Err(e) => {
                if !path_is_dir(&folder)? {
                    return Err(os_error(&e, &folder));
                }
            }
        }
    }
    Ok(())
}

/// The mode of `open()` (`_io_open_impl` and `FileIO.__init__`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenMode {
    /// The mode as given.
    pub text: String,
    /// `b` is not in it.
    pub is_text: bool,
    /// `r` or `+`.
    pub readable: bool,
    /// `w`, `x`, `a` or `+`.
    pub writable: bool,
    /// `a`.
    pub appending: bool,
    /// `x`.
    pub creating: bool,
    /// `+`.
    pub updating: bool,
}

impl OpenMode {
    /// Parses `mode` as `open()` does.
    ///
    /// # Errors
    ///
    /// `ValueError`: `invalid mode: '<mode>'` (an unknown or repeated letter), `can't have
    /// text and binary mode at once`, `must have exactly one of create/read/write/append
    /// mode`, and `FileIO`'s `Must have exactly one of create/read/write/append mode and
    /// at most one plus` for a mode without one of them.
    pub fn parse(mode: &str) -> PyResult<Self> {
        let chars: Vec<char> = mode.chars().collect();
        for (index, c) in chars.iter().enumerate() {
            if !"xrwa+tb".contains(*c) || chars[index + 1..].contains(c) {
                return Err(PyError::value(format!("invalid mode: '{mode}'")));
            }
        }
        let has = |c: char| chars.contains(&c);
        let (creating, reading, writing, appending) = (has('x'), has('r'), has('w'), has('a'));
        let (updating, text, binary) = (has('+'), has('t'), has('b'));
        if text && binary {
            return Err(PyError::value("can't have text and binary mode at once"));
        }
        let count = [creating, reading, writing, appending]
            .iter()
            .filter(|b| **b)
            .count();
        if count > 1 {
            return Err(PyError::value(
                "must have exactly one of create/read/write/append mode",
            ));
        }
        if count == 0 {
            return Err(PyError::value(
                "Must have exactly one of create/read/write/append mode and at most one plus",
            ));
        }
        Ok(Self {
            text: mode.to_owned(),
            is_text: !binary,
            readable: reading || updating,
            writable: writing || creating || appending || updating,
            appending,
            creating,
            updating,
        })
    }

    /// `file.mode`: the mode as given for a text file, `FileIO`'s for a binary one.
    #[must_use]
    pub fn shown(&self) -> String {
        if self.is_text {
            return self.text.clone();
        }
        let shown = if self.creating {
            if self.readable { "xb+" } else { "xb" }
        } else if self.appending {
            if self.readable { "ab+" } else { "ab" }
        } else if self.readable {
            if self.writable { "rb+" } else { "rb" }
        } else {
            "wb"
        };
        shown.to_owned()
    }
}

/// What `read()` returns and `write()` takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Data {
    /// `bytes` (a binary file, `BytesIO`).
    Bytes(Vec<u8>),
    /// `str` (a text file, `StringIO`).
    Text(String),
}

impl Data {
    /// The value of the data.
    #[must_use]
    pub fn value(&self) -> Value {
        match self {
            Self::Bytes(b) => Value::Bytes(b.clone()),
            Self::Text(t) => Value::Str(t.clone()),
        }
    }

    /// `data[:n]`.
    #[must_use]
    pub fn head(&self, n: usize) -> Self {
        match self {
            Self::Bytes(b) => Self::Bytes(b[..n.min(b.len())].to_vec()),
            Self::Text(t) => Self::Text(t.chars().take(n).collect()),
        }
    }

    /// `repr(data)`.
    ///
    /// # Errors
    ///
    /// None for bytes and str.
    pub fn repr(&self) -> PyResult<String> {
        self.value().try_repr().map_err(|e| PyError::from(&e))
    }
}

/// `TextIOWrapper._CHUNK_SIZE`.
const CHUNK_SIZE: usize = 8192;

/// An open file on disk with the two write buffers of CPython: the pending bytes of a
/// `TextIOWrapper` (flushed when they reach 8192 bytes) and the buffer of the
/// `BufferedWriter` or `BufferedRandom` below it (`st_blksize` bytes). Both are written
/// at `seek`, `read`, `truncate` and `close`, and when the file object is dropped.
#[derive(Debug)]
struct DiskFile {
    file: File,
    pending: Vec<u8>,
    buffer: Vec<u8>,
    size: usize,
}

impl DiskFile {
    fn new(file: File) -> Self {
        use std::os::unix::fs::MetadataExt;
        let size = file
            .metadata()
            .map(|m| m.blksize())
            .ok()
            .filter(|b| *b > 1)
            .and_then(|b| usize::try_from(b).ok())
            .unwrap_or(CHUNK_SIZE);
        Self {
            file,
            pending: Vec::new(),
            buffer: Vec::new(),
            size,
        }
    }

    /// `BufferedWriter.write` (`_io__Buffered_write_impl`).
    fn write_buffered(&mut self, data: &[u8]) -> io::Result<()> {
        let avail = self.size - self.buffer.len().min(self.size);
        if data.len() <= avail && data.len() < self.size {
            self.buffer.extend_from_slice(data);
            return Ok(());
        }
        self.flush_buffer()?;
        // Python 3.13 writes a block or more past the buffer (`>=`: a write of exactly
        // `st_blksize` bytes reaches the disk at once).
        if data.len() >= self.size {
            self.file.write_all(data)
        } else {
            self.buffer.extend_from_slice(data);
            Ok(())
        }
    }

    fn flush_buffer(&mut self) -> io::Result<()> {
        if !self.buffer.is_empty() {
            let buffer = std::mem::take(&mut self.buffer);
            self.file.write_all(&buffer)?;
        }
        Ok(())
    }

    /// `TextIOWrapper.write` of encoded text (`_io_TextIOWrapper_write_impl`): the bytes
    /// join the pending ones, which go to the buffer below once they reach 8192 (5000 and
    /// then 4000 bytes reach the disk together, `write buffers: ...`).
    fn write_text(&mut self, data: &[u8]) -> io::Result<()> {
        self.pending.extend_from_slice(data);
        if self.pending.len() >= CHUNK_SIZE {
            self.flush_pending()?;
        }
        Ok(())
    }

    fn flush_pending(&mut self) -> io::Result<()> {
        if !self.pending.is_empty() {
            let pending = std::mem::take(&mut self.pending);
            self.write_buffered(&pending)?;
        }
        Ok(())
    }

    /// `flush()` of both layers.
    fn flush(&mut self) -> io::Result<()> {
        self.flush_pending()?;
        self.flush_buffer()
    }
}

#[derive(Debug)]
enum Backend {
    Disk(Option<DiskFile>),
    Bytes {
        data: Vec<u8>,
        pos: usize,
        closed: bool,
        /// The buffer is the immortal `b""` of a new empty `BytesIO` (its first write
        /// copies it, see [`bytes_io_write`]).
        shared: bool,
    },
    Text {
        data: Vec<char>,
        pos: usize,
        closed: bool,
    },
}

/// A Python file object. It is shared (`Arc<PyFile>`) like the object of the reference:
/// the store holds the one its callers write to.
#[derive(Debug)]
pub struct PyFile {
    name: Option<PathBuf>,
    mode: Option<OpenMode>,
    type_name: &'static str,
    delete_on_close: bool,
    state: Mutex<Backend>,
}

fn closed_error() -> PyError {
    PyError::value("I/O operation on closed file.")
}

/// The operations whose closed message differs by class.
#[derive(Clone, Copy)]
enum Op {
    Seek,
    Tell,
    Read,
    Write,
    Truncate,
    Flush,
}

/// `PY_SSIZE_T_MAX`, the largest `Py_ssize_t` and `off_t`.
const SSIZE_MAX: i128 = 0x7fff_ffff_ffff_ffff;

/// `PyBytesObject_SIZE` of CPython 3.13: what `PyBytes_FromStringAndSize` adds to a size
/// (`byte string is too large` beyond `PY_SSIZE_T_MAX` minus it).
const BYTES_HEADER: i128 = 33;

/// The last end of a `StringIO` write that CPython 3.13 grows its buffer to; one at
/// `2**62 - 2` raises `new buffer size too large` (measured, at any start size).
const STRING_IO_LAST_END: i128 = (1 << 62) - 3;

/// The `OSError` of a call on the descriptor: `PyErr_SetFromErrno`, without a file name.
fn errno_error(e: &io::Error) -> PyError {
    let mut error = os_error(e, Path::new(""));
    if let Some(shown) = error.message.strip_suffix(": ''") {
        error.message = shown.to_owned();
    }
    error
}

/// `EINVAL`, of `lseek` and `ftruncate` to a negative offset.
fn einval() -> io::Error {
    io::Error::from_raw_os_error(22)
}

/// `lseek(fd, offset, SEEK_SET)`.
fn raw_seek(file: &mut DiskFile, offset: i64) -> PyResult<u64> {
    let to = u64::try_from(offset).map_err(|_| errno_error(&einval()))?;
    file.file
        .seek(SeekFrom::Start(to))
        .map_err(|e| errno_error(&e))
}

/// `int` to `size_t` of a length or position.
fn wide(n: usize) -> i128 {
    i128::try_from(n).unwrap_or(i128::MAX)
}

/// `_io.BytesIO.write` (`write_bytes`, `resize_buffer`, `unshare_buffer` of CPython 3.13).
///
/// A write past the end pads with zeros. The buffer grows to the end plus one byte; a
/// buffer another object shares (the empty `b""` of a new `BytesIO`, until its first
/// write) is copied with `PyBytes_FromStringAndSize`, one it owns is resized and freed
/// when that fails, which closes the file.
fn bytes_io_write(
    data: &mut Vec<u8>,
    pos: &mut usize,
    closed: &mut bool,
    shared: &mut bool,
    new: &[u8],
) -> PyResult<usize> {
    if new.is_empty() {
        return Ok(0);
    }
    let end = wide(*pos) + wide(new.len());
    if end > SSIZE_MAX {
        return Err(PyError::new("OverflowError", "new buffer size too large"));
    }
    if end > wide(data.len()) {
        let alloc = end + 1;
        // A failed resize frees the buffer it owns: the file is closed.
        let owned = !*shared;
        let mut fail = |data: &mut Vec<u8>, class: &'static str, message: &str| {
            if owned {
                *closed = true;
                *data = Vec::new();
            }
            PyError::new(class, message)
        };
        if *shared && alloc > SSIZE_MAX {
            return Err(fail(
                data,
                "SystemError",
                "Negative size passed to PyBytes_FromStringAndSize",
            ));
        }
        if *shared && alloc > SSIZE_MAX - BYTES_HEADER {
            return Err(fail(data, "OverflowError", "byte string is too large"));
        }
        if alloc > SSIZE_MAX {
            return Err(fail(
                data,
                "SystemError",
                "Objects/bytesobject.c:3170: bad argument to internal function",
            ));
        }
        let end = usize::try_from(end).unwrap_or(usize::MAX);
        if data.try_reserve_exact(end - data.len()).is_err() {
            return Err(fail(data, "MemoryError", ""));
        }
        data.resize(end, 0);
    }
    let end = *pos + new.len();
    data[*pos..end].copy_from_slice(new);
    *pos = end;
    *shared = false;
    Ok(new.len())
}

/// `_io.StringIO.write` (`write_str`, `resize_buffer` of CPython 3.13): a write past the
/// end pads with `\0`; a buffer that cannot grow stays as it is.
fn string_io_write(data: &mut Vec<char>, pos: &mut usize, new: &str) -> PyResult<usize> {
    let new: Vec<char> = new.chars().collect();
    if new.is_empty() {
        return Ok(0);
    }
    let end = wide(*pos) + wide(new.len());
    if end > SSIZE_MAX {
        return Err(PyError::new("OverflowError", "new position too large"));
    }
    if end > wide(data.len()) {
        if end > STRING_IO_LAST_END {
            return Err(PyError::new("OverflowError", "new buffer size too large"));
        }
        let end = usize::try_from(end).unwrap_or(usize::MAX);
        if data.try_reserve_exact(end - data.len()).is_err() {
            return Err(PyError::new("MemoryError", ""));
        }
        data.resize(end, '\0');
    }
    let end = *pos + new.len();
    data[*pos..end].copy_from_slice(&new);
    *pos = end;
    Ok(new.len())
}

/// `truncate` of a `BytesIO` or `StringIO`: the new size, and whether it shrank.
fn truncate_memory<T>(
    data: &mut Vec<T>,
    pos: usize,
    is_closed: bool,
    size: Option<i128>,
    closed: PyError,
    text: bool,
) -> PyResult<(u64, bool)> {
    let size = size.map(i64::try_from).transpose().map_err(|_| {
        PyError::new(
            "OverflowError",
            "cannot fit 'int' into an index-sized integer",
        )
    })?;
    if is_closed {
        return Err(closed);
    }
    let size = size.unwrap_or_else(|| i64::try_from(pos).unwrap_or(i64::MAX));
    let Ok(to) = u64::try_from(size) else {
        return Err(PyError::value(if text {
            format!("Negative size value {size}")
        } else {
            format!("negative size value {size}")
        }));
    };
    let keep = usize::try_from(to).unwrap_or(usize::MAX);
    let shrunk = keep < data.len();
    if shrunk {
        data.truncate(keep);
    }
    Ok((to, shrunk))
}

fn unsupported(message: &str) -> PyError {
    PyError::new("UnsupportedOperation", message)
}

/// `universal newlines`: `\r\n` and `\r` read as `\n`.
fn translate_newlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

static NAME_COUNTER: AtomicU64 = AtomicU64::new(0);

/// `tempfile._RandomNameSequence`: eight of `abcdefghijklmnopqrstuvwxyz0123456789_`.
fn random_name() -> String {
    const CHARACTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(NAME_COUNTER.fetch_add(1, Ordering::Relaxed));
    let mut bits = hasher.finish();
    (0..8)
        .map(|_| {
            let index = usize::try_from(bits % 37).unwrap_or(0);
            bits /= 37;
            char::from(CHARACTERS[index])
        })
        .collect()
}

/// `_bin_openflags` with `0o600`: `O_RDWR | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC`.
fn create_new(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc_o_nofollow())
        .open(path)
}

/// `O_NOFOLLOW` of Linux.
const fn libc_o_nofollow() -> i32 {
    0o400_000
}

/// `tempfile._get_default_tempdir`: the first candidate folder where a file can be
/// created (`TMPDIR`, `TEMP`, `TMP`, `/tmp`, `/var/tmp`, `/usr/tmp`, the current folder).
///
/// # Errors
///
/// `FileNotFoundError: [Errno 2] No usable temporary directory found in [...]`.
pub fn default_tempdir() -> PyResult<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for name in ["TMPDIR", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(name).filter(|v| !v.is_empty()) {
            candidates.push(PathBuf::from(value));
        }
    }
    candidates.extend(["/tmp", "/var/tmp", "/usr/tmp"].map(PathBuf::from));
    candidates.push(std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    for candidate in &candidates {
        let folder = if candidate.as_os_str() == "." {
            candidate.clone()
        } else {
            abspath(candidate)?
        };
        for _ in 0..100 {
            let file = folder.join(random_name());
            match create_new(&file) {
                Ok(mut handle) => {
                    let written = handle.write_all(b"blat");
                    drop(handle);
                    let _ = std::fs::remove_file(&file);
                    if written.is_ok() {
                        return Ok(folder);
                    }
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => break,
            }
        }
    }
    let shown: Vec<String> = candidates
        .iter()
        .map(|c| pystr::repr(&fsdecode(c.as_os_str())))
        .collect();
    Err(PyError::new(
        "FileNotFoundError",
        format!(
            "[Errno 2] No usable temporary directory found in [{}]",
            shown.join(", ")
        ),
    ))
}

impl PyFile {
    fn lock(&self) -> MutexGuard<'_, Backend> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `tempfile.NamedTemporaryFile(mode=mode, delete=delete, suffix=suffix, dir=dir)`:
    /// `dir/tmpXXXXXXXX<suffix>` (`dir` made absolute), created with `O_EXCL` and `0o600`.
    ///
    /// # Errors
    ///
    /// The `ValueError` of the mode (before any file is created), the `OSError` of the
    /// creation (`PermissionError`, `FileNotFoundError`, with the file name),
    /// `FileExistsError: [Errno 17] No usable temporary file name found` after 10000
    /// names that exist.
    pub fn named_temporary_file(
        mode: &str,
        delete: bool,
        suffix: Option<&str>,
        dir: &Path,
    ) -> PyResult<Self> {
        let mode = OpenMode::parse(mode)?;
        let dir = abspath(dir)?;
        let suffix = suffix.unwrap_or("");
        for _ in 0..10_000 {
            let path = dir.join(format!("tmp{}{suffix}", random_name()));
            match create_new(&path) {
                Ok(mut file) => {
                    if mode.appending {
                        file.seek(SeekFrom::End(0))
                            .map_err(|e| os_error(&e, &path))?;
                    }
                    return Ok(Self {
                        name: Some(path),
                        mode: Some(mode),
                        type_name: "_io.BufferedRandom",
                        delete_on_close: delete,
                        state: Mutex::new(Backend::Disk(Some(DiskFile::new(file)))),
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(os_error(&e, &path)),
            }
        }
        Err(PyError::new(
            "FileExistsError",
            "[Errno 17] No usable temporary file name found",
        ))
    }

    /// `open(path, mode)` for `r+` and `rb+`: an existing file, read and written.
    ///
    /// # Errors
    ///
    /// The `OSError` of `open` (`IsADirectoryError` for a folder), `ValueError:
    /// embedded null byte`.
    pub fn open_existing(path: &Path, binary: bool) -> PyResult<Self> {
        if path.as_os_str().as_bytes().contains(&0) {
            return Err(PyError::value("embedded null byte"));
        }
        let mode = OpenMode::parse(if binary { "rb+" } else { "r+" })?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| os_error(&e, path))?;
        Ok(Self {
            name: Some(path.to_path_buf()),
            mode: Some(mode),
            type_name: "_io.BufferedRandom",
            delete_on_close: false,
            state: Mutex::new(Backend::Disk(Some(DiskFile::new(file)))),
        })
    }

    /// `io.BytesIO(data)`: no name, no mode.
    #[must_use]
    pub fn bytes_io(data: Vec<u8>) -> Self {
        Self {
            name: None,
            mode: None,
            type_name: "_io.BytesIO",
            delete_on_close: false,
            state: Mutex::new(Backend::Bytes {
                shared: data.is_empty(),
                data,
                pos: 0,
                closed: false,
            }),
        }
    }

    /// `io.StringIO(text)`: no name, no mode.
    #[must_use]
    pub fn string_io(text: &str) -> Self {
        Self {
            name: None,
            mode: None,
            type_name: "_io.StringIO",
            delete_on_close: false,
            state: Mutex::new(Backend::Text {
                data: text.chars().collect(),
                pos: 0,
                closed: false,
            }),
        }
    }

    /// `file.name`: `None` for an in-memory file.
    #[must_use]
    pub fn name(&self) -> Option<&Path> {
        self.name.as_deref()
    }

    /// `file.name` as Python's `str`.
    #[must_use]
    pub fn name_text(&self) -> Option<String> {
        self.name.as_deref().map(|n| fsdecode(n.as_os_str()))
    }

    /// `file.mode`.
    ///
    /// # Errors
    ///
    /// `AttributeError: '_io.BytesIO' object has no attribute 'mode'` (and `StringIO`).
    pub fn mode(&self) -> PyResult<String> {
        match &self.mode {
            Some(mode) => Ok(mode.shown()),
            None => Err(PyError::new(
                "AttributeError",
                format!("'{}' object has no attribute 'mode'", self.type_name),
            )),
        }
    }

    fn is_text(&self) -> bool {
        self.mode.as_ref().is_some_and(|m| m.is_text)
    }

    /// `file.closed`.
    #[must_use]
    pub fn closed(&self) -> bool {
        match &*self.lock() {
            Backend::Disk(file) => file.is_none(),
            Backend::Bytes { closed, .. } | Backend::Text { closed, .. } => *closed,
        }
    }

    /// What the closed file raises for `op`: each class checks with its own message, a
    /// `StringIO` without the full stop.
    fn closed_error_for(&self, backend: &Backend, op: Op) -> PyError {
        let writable = self.mode.as_ref().is_none_or(|m| m.writable);
        match backend {
            Backend::Bytes { .. } => closed_error(),
            Backend::Text { .. } => PyError::value("I/O operation on closed file"),
            Backend::Disk(_) if self.is_text() => closed_error(),
            Backend::Disk(_) => PyError::value(match op {
                Op::Seek => "seek of closed file",
                Op::Tell => "I/O operation on closed file",
                Op::Read => "read of closed file",
                Op::Write => "write to closed file",
                Op::Truncate => "truncate of closed file",
                Op::Flush if writable => "flush of closed file",
                Op::Flush => "I/O operation on closed file.",
            }),
        }
    }

    /// `file.seek(offset)` from the start: the new position.
    ///
    /// `offset` is Python's `int`; 128 bits hold every value whose result differs (the
    /// errors start at 2**63).
    ///
    /// # Errors
    ///
    /// - `BytesIO` and `StringIO`: `OverflowError: Python int too large to convert to C
    ///   ssize_t` beyond 64 bits (before the closed check), the closed `ValueError`,
    ///   `ValueError: negative seek value -1` (`Negative seek position -1`).
    /// - A binary file: `ValueError: seek of closed file`, `ValueError: cannot fit 'int'
    ///   into an offset-sized integer` beyond 64 bits, the `OSError` of `lseek`
    ///   (`[Errno 22] Invalid argument` for a negative offset), without a file name.
    /// - A text file: the closed `ValueError`, `ValueError: negative seek position -1`,
    ///   `OSError: [Errno 22] Invalid argument` for a cookie from 2**63 (a negative
    ///   `off_t`); a cookie from 2**64 carries decoder state and is not ported.
    pub fn seek(&self, offset: i128) -> PyResult<u64> {
        let is_text = self.is_text();
        let mut state = self.lock();
        let closed = self.closed_error_for(&state, Op::Seek);
        let memory_text = matches!(*state, Backend::Text { .. });
        match &mut *state {
            Backend::Bytes { pos, closed: c, .. } | Backend::Text { pos, closed: c, .. } => {
                let offset = i64::try_from(offset).map_err(|_| {
                    PyError::new(
                        "OverflowError",
                        "Python int too large to convert to C ssize_t",
                    )
                })?;
                if *c {
                    return Err(closed);
                }
                let Ok(to) = u64::try_from(offset) else {
                    return Err(PyError::value(if memory_text {
                        format!("Negative seek position {offset}")
                    } else {
                        format!("negative seek value {offset}")
                    }));
                };
                *pos = usize::try_from(to).unwrap_or(usize::MAX);
                Ok(to)
            }
            Backend::Disk(None) => Err(closed),
            Backend::Disk(Some(file)) if is_text => {
                if offset < 0 {
                    return Err(PyError::value(format!("negative seek position {offset}")));
                }
                file.flush().map_err(|e| errno_error(&e))?;
                if offset >> 64 != 0 {
                    return Err(PyError::unported(
                        "seek of a text file to a cookie from 2**64 (decoder state)",
                    ));
                }
                // The start position of the cookie, as an `off_t`.
                raw_seek(file, i64::try_from(offset).unwrap_or(-1))
            }
            Backend::Disk(Some(file)) => {
                let offset = i64::try_from(offset)
                    .map_err(|_| PyError::value("cannot fit 'int' into an offset-sized integer"))?;
                file.flush().map_err(|e| errno_error(&e))?;
                raw_seek(file, offset)
            }
        }
    }

    /// `file.tell()`: the position. A text file writes its buffers first, a binary one
    /// counts what it has buffered.
    ///
    /// # Errors
    ///
    /// The closed `ValueError`, the `OSError` of `lseek` or `write`, without a file name.
    pub fn tell(&self) -> PyResult<u64> {
        let is_text = self.is_text();
        let mut state = self.lock();
        let closed = self.closed_error_for(&state, Op::Tell);
        match &mut *state {
            Backend::Bytes { pos, closed: c, .. } | Backend::Text { pos, closed: c, .. } => {
                if *c {
                    return Err(closed);
                }
                Ok(u64::try_from(*pos).unwrap_or(u64::MAX))
            }
            Backend::Disk(None) => Err(closed),
            Backend::Disk(Some(file)) => {
                if is_text {
                    file.flush().map_err(|e| errno_error(&e))?;
                }
                let raw = file.file.stream_position().map_err(|e| errno_error(&e))?;
                Ok(raw.saturating_add(u64::try_from(file.buffer.len()).unwrap_or(u64::MAX)))
            }
        }
    }

    /// `file.flush()`: what is buffered goes to the disk.
    ///
    /// # Errors
    ///
    /// The closed `ValueError` (not of a `StringIO`), the `OSError` of `write`, without a
    /// file name.
    pub fn flush(&self) -> PyResult<()> {
        let mut state = self.lock();
        let closed = self.closed_error_for(&state, Op::Flush);
        match &mut *state {
            Backend::Bytes { closed: true, .. } | Backend::Disk(None) => Err(closed),
            Backend::Bytes { .. } | Backend::Text { .. } => Ok(()),
            Backend::Disk(Some(file)) => file.flush().map_err(|e| errno_error(&e)),
        }
    }

    /// `file.read()`: the rest of the file.
    ///
    /// # Errors
    ///
    /// The closed `ValueError`, `UnsupportedOperation` (`read` of a binary file that is
    /// not readable, also when closed; `not readable` of a text one), the
    /// `UnicodeDecodeError` of a text file, the `OSError` of `read`.
    pub fn read(&self) -> PyResult<Data> {
        let readable = self.mode.as_ref().is_none_or(|m| m.readable);
        let is_text = self.is_text();
        let mut state = self.lock();
        let closed = self.closed_error_for(&state, Op::Read);
        match &mut *state {
            Backend::Disk(_) if !is_text && !readable => Err(unsupported("read")),
            Backend::Disk(None) => Err(closed),
            Backend::Disk(Some(file)) => {
                if !readable {
                    return Err(unsupported("not readable"));
                }
                file.flush().map_err(|e| errno_error(&e))?;
                let mut data = Vec::new();
                file.file
                    .read_to_end(&mut data)
                    .map_err(|e| errno_error(&e))?;
                if is_text {
                    let text = pystr::decode_utf8(&data).map_err(PyError::from)?;
                    Ok(Data::Text(translate_newlines(&text)))
                } else {
                    Ok(Data::Bytes(data))
                }
            }
            Backend::Bytes { closed: true, .. } | Backend::Text { closed: true, .. } => Err(closed),
            Backend::Bytes { data, pos, .. } => {
                let start = (*pos).min(data.len());
                *pos = data.len().max(*pos);
                Ok(Data::Bytes(data[start..].to_vec()))
            }
            Backend::Text { data, pos, .. } => {
                let start = (*pos).min(data.len());
                *pos = data.len().max(*pos);
                Ok(Data::Text(data[start..].iter().collect()))
            }
        }
    }

    /// `file.write(data)`: the number of bytes (binary) or characters (text) written.
    /// An empty write changes nothing, also past the end.
    ///
    /// # Errors
    ///
    /// In the order Python checks: `UnsupportedOperation: write` of a binary file that
    /// is not writable (also when closed), the `TypeError` of `str` to a binary file or
    /// `bytes` to a text file (a `BytesIO` checks that it is open first), the closed
    /// `ValueError`, `UnsupportedOperation: not writable` of a text file, the `OSError`
    /// of `write`. An in-memory file that would end beyond its largest buffer raises
    /// Python's `OverflowError`, `SystemError` or `MemoryError` (see [`bytes_io_write`]
    /// and [`string_io_write`]).
    pub fn write(&self, data: &Data) -> PyResult<usize> {
        let writable = self.mode.as_ref().is_none_or(|m| m.writable);
        let is_text = self.is_text();
        let mut state = self.lock();
        let closed = self.closed_error_for(&state, Op::Write);
        match (&mut *state, data) {
            (Backend::Disk(_), _) if !is_text && !writable => Err(unsupported("write")),
            (Backend::Disk(_), Data::Text(_)) if !is_text => Err(PyError::type_error(
                "a bytes-like object is required, not 'str'",
            )),
            (Backend::Disk(_), Data::Bytes(_)) if is_text => Err(PyError::type_error(
                "write() argument must be str, not bytes",
            )),
            (Backend::Disk(None), _) => Err(closed),
            (Backend::Disk(Some(_)), _) if !writable => Err(unsupported("not writable")),
            (Backend::Disk(Some(file)), data) => {
                let (bytes, count) = match data {
                    Data::Text(t) => (t.as_bytes(), t.chars().count()),
                    Data::Bytes(b) => (b.as_slice(), b.len()),
                };
                let written = if is_text {
                    file.write_text(bytes)
                } else {
                    file.write_buffered(bytes)
                };
                written.map_err(|e| errno_error(&e))?;
                Ok(count)
            }
            (Backend::Text { .. }, Data::Bytes(_)) => {
                Err(PyError::type_error("string argument expected, got 'bytes'"))
            }
            (Backend::Bytes { closed: true, .. } | Backend::Text { closed: true, .. }, _) => {
                Err(closed)
            }
            (Backend::Bytes { .. }, Data::Text(_)) => Err(PyError::type_error(
                "a bytes-like object is required, not 'str'",
            )),
            (
                Backend::Bytes {
                    data,
                    pos,
                    closed,
                    shared,
                },
                Data::Bytes(new),
            ) => bytes_io_write(data, pos, closed, shared, new),
            (Backend::Text { data, pos, .. }, Data::Text(new)) => string_io_write(data, pos, new),
        }
    }

    /// `file.truncate(size)`: the new size (`None`: the position); the position stays.
    /// An in-memory file does not grow, a file on disk does.
    ///
    /// # Errors
    ///
    /// - `BytesIO` and `StringIO`: `OverflowError: cannot fit 'int' into an index-sized
    ///   integer` beyond 64 bits (before the closed check), the closed `ValueError`,
    ///   `ValueError: negative size value -1` (`Negative size value -1`).
    /// - A file on disk: the closed `ValueError` (`truncate of closed file` of a binary
    ///   one), `UnsupportedOperation: truncate` of a file that is not writable, then
    ///   (after its buffers are written) `OverflowError: Python int too large to convert
    ///   to C long` beyond 64 bits, the `OSError` of `ftruncate` (`[Errno 22] Invalid
    ///   argument` for a negative size), without a file name.
    pub fn truncate(&self, size: Option<i128>) -> PyResult<u64> {
        let writable = self.mode.as_ref().is_none_or(|m| m.writable);
        let is_text = self.is_text();
        let mut state = self.lock();
        let closed = self.closed_error_for(&state, Op::Truncate);
        let memory_text = matches!(*state, Backend::Text { .. });
        match &mut *state {
            Backend::Bytes {
                data,
                pos,
                closed: c,
                shared,
            } => {
                let (to, shrunk) = truncate_memory(data, *pos, *c, size, closed, memory_text)?;
                *shared &= !shrunk;
                Ok(to)
            }
            Backend::Text {
                data,
                pos,
                closed: c,
            } => truncate_memory(data, *pos, *c, size, closed, memory_text).map(|(to, _)| to),
            Backend::Disk(None) => Err(closed),
            Backend::Disk(Some(file)) => {
                if is_text {
                    file.flush().map_err(|e| errno_error(&e))?;
                }
                if !writable {
                    return Err(unsupported("truncate"));
                }
                file.flush().map_err(|e| errno_error(&e))?;
                let size = match size {
                    Some(size) => size,
                    None => i128::from(file.file.stream_position().map_err(|e| errno_error(&e))?),
                };
                let size = i64::try_from(size).map_err(|_| {
                    PyError::new("OverflowError", "Python int too large to convert to C long")
                })?;
                let to = u64::try_from(size).map_err(|_| errno_error(&einval()))?;
                file.file.set_len(to).map_err(|e| errno_error(&e))?;
                Ok(to)
            }
        }
    }

    /// `file.close()`; a second call does nothing. A file of
    /// `NamedTemporaryFile(delete=True)` is removed (a file that is gone already is fine).
    ///
    /// # Errors
    ///
    /// The `OSError` of removing the file.
    pub fn close(&self) -> PyResult<()> {
        let mut flushed = Ok(());
        let was_open = match &mut *self.lock() {
            Backend::Disk(file) => match file.take() {
                Some(mut open) => {
                    flushed = open.flush();
                    true
                }
                None => false,
            },
            Backend::Bytes { closed, .. } | Backend::Text { closed, .. } => {
                let was_open = !*closed;
                *closed = true;
                was_open
            }
        };
        let name = self.name.clone().unwrap_or_default();
        if was_open && self.delete_on_close {
            match std::fs::remove_file(&name) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    flushed.map_err(|e| os_error(&e, &name))?;
                    return Err(os_error(&e, &name));
                }
            }
        }
        flushed.map_err(|e| os_error(&e, &name))
    }
}

impl Drop for PyFile {
    /// The finalizer of the last reference to a file object: `close()` once, its errors
    /// ignored, so what is still buffered is written and a file of
    /// `NamedTemporaryFile(delete=True)` is removed (`_TemporaryFileCloser.cleanup`).
    fn drop(&mut self) {
        let _ = self.close();
    }
}
