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

    /// `file.seek(offset)` from the start.
    ///
    /// # Errors
    ///
    /// `ValueError: I/O operation on closed file.`, the `OSError` of `lseek`; a text file
    /// takes only `0` here (Python's other cookies are not ported).
    pub fn seek(&self, offset: u64) -> PyResult<u64> {
        let is_text = self.is_text();
        let name = self.name.clone().unwrap_or_default();
        match &mut *self.lock() {
            Backend::Disk(None) => Err(closed_error()),
            Backend::Disk(Some(file)) => {
                if is_text && offset != 0 {
                    return Err(PyError::unported(
                        "seek of a text file to a position other than 0",
                    ));
                }
                file.flush().map_err(|e| os_error(&e, &name))?;
                file.file
                    .seek(SeekFrom::Start(offset))
                    .map_err(|e| os_error(&e, &name))
            }
            Backend::Bytes { pos, closed, .. } | Backend::Text { pos, closed, .. } => {
                if *closed {
                    return Err(closed_error());
                }
                *pos = usize::try_from(offset).unwrap_or(usize::MAX);
                Ok(offset)
            }
        }
    }

    /// `file.read()`: the rest of the file.
    ///
    /// # Errors
    ///
    /// `ValueError: I/O operation on closed file.`, `UnsupportedOperation` (`read` of a
    /// binary file that is not readable, `not readable` of a text one), the
    /// `UnicodeDecodeError` of a text file, the `OSError` of `read`.
    pub fn read(&self) -> PyResult<Data> {
        let readable = self.mode.as_ref().is_none_or(|m| m.readable);
        let is_text = self.is_text();
        let name = self.name.clone().unwrap_or_default();
        match &mut *self.lock() {
            Backend::Disk(None) => Err(closed_error()),
            Backend::Disk(Some(file)) => {
                if !readable {
                    return Err(unsupported(if is_text { "not readable" } else { "read" }));
                }
                file.flush().map_err(|e| os_error(&e, &name))?;
                let mut data = Vec::new();
                file.file
                    .read_to_end(&mut data)
                    .map_err(|e| os_error(&e, &name))?;
                if is_text {
                    let text = pystr::decode_utf8(&data).map_err(PyError::from)?;
                    Ok(Data::Text(translate_newlines(&text)))
                } else {
                    Ok(Data::Bytes(data))
                }
            }
            Backend::Bytes { data, pos, closed } => {
                if *closed {
                    return Err(closed_error());
                }
                let start = (*pos).min(data.len());
                *pos = data.len().max(*pos);
                Ok(Data::Bytes(data[start..].to_vec()))
            }
            Backend::Text { data, pos, closed } => {
                if *closed {
                    return Err(closed_error());
                }
                let start = (*pos).min(data.len());
                *pos = data.len().max(*pos);
                Ok(Data::Text(data[start..].iter().collect()))
            }
        }
    }

    /// `file.write(data)`: the number of bytes (binary) or characters (text) written.
    ///
    /// # Errors
    ///
    /// `ValueError: I/O operation on closed file.`, `UnsupportedOperation` (`write` of a
    /// binary file that is not writable, `not writable` of a text one), `TypeError` for
    /// `str` to a binary file or `bytes` to a text file, the `OSError` of `write`.
    pub fn write(&self, data: &Data) -> PyResult<usize> {
        let writable = self.mode.as_ref().is_none_or(|m| m.writable);
        let is_text = self.is_text();
        let name = self.name.clone().unwrap_or_default();
        match (&mut *self.lock(), data) {
            (Backend::Disk(None), _) => Err(closed_error()),
            (Backend::Disk(Some(file)), data) => {
                if !writable {
                    return Err(unsupported(if is_text { "not writable" } else { "write" }));
                }
                let (bytes, count) = match (is_text, data) {
                    (true, Data::Text(t)) => (t.as_bytes().to_vec(), t.chars().count()),
                    (false, Data::Bytes(b)) => (b.clone(), b.len()),
                    (true, Data::Bytes(_)) => {
                        return Err(PyError::type_error(
                            "write() argument must be str, not bytes",
                        ));
                    }
                    (false, Data::Text(_)) => {
                        return Err(PyError::type_error(
                            "a bytes-like object is required, not 'str'",
                        ));
                    }
                };
                let written = if is_text {
                    file.write_text(&bytes)
                } else {
                    file.write_buffered(&bytes)
                };
                written.map_err(|e| os_error(&e, &name))?;
                Ok(count)
            }
            (Backend::Bytes { closed: true, .. } | Backend::Text { closed: true, .. }, _) => {
                Err(closed_error())
            }
            (Backend::Bytes { data, pos, .. }, Data::Bytes(new)) => {
                if *pos > data.len() {
                    data.resize(*pos, 0);
                }
                let end = *pos + new.len();
                if end > data.len() {
                    data.resize(end, 0);
                }
                data[*pos..end].copy_from_slice(new);
                *pos = end;
                Ok(new.len())
            }
            (Backend::Text { data, pos, .. }, Data::Text(new)) => {
                let new: Vec<char> = new.chars().collect();
                if *pos > data.len() {
                    data.resize(*pos, '\0');
                }
                let end = *pos + new.len();
                if end > data.len() {
                    data.resize(end, '\0');
                }
                data[*pos..end].copy_from_slice(&new);
                *pos = end;
                Ok(new.len())
            }
            (Backend::Bytes { .. }, Data::Text(_)) => Err(PyError::type_error(
                "a bytes-like object is required, not 'str'",
            )),
            (Backend::Text { .. }, Data::Bytes(_)) => {
                Err(PyError::type_error("string argument expected, got 'bytes'"))
            }
        }
    }

    /// `file.truncate(0)`; the position stays.
    ///
    /// # Errors
    ///
    /// `ValueError: I/O operation on closed file.`, `UnsupportedOperation: File not open
    /// for writing` of a file that is not writable, the `OSError` of `ftruncate`.
    pub fn truncate_to_zero(&self) -> PyResult<u64> {
        let writable = self.mode.as_ref().is_none_or(|m| m.writable);
        let name = self.name.clone().unwrap_or_default();
        match &mut *self.lock() {
            Backend::Disk(None) => Err(closed_error()),
            Backend::Disk(Some(file)) => {
                if !writable {
                    return Err(unsupported("File not open for writing"));
                }
                file.flush().map_err(|e| os_error(&e, &name))?;
                file.file.set_len(0).map_err(|e| os_error(&e, &name))?;
                Ok(0)
            }
            Backend::Bytes { closed: true, .. } | Backend::Text { closed: true, .. } => {
                Err(closed_error())
            }
            Backend::Bytes { data, .. } => {
                data.clear();
                Ok(0)
            }
            Backend::Text { data, .. } => {
                data.clear();
                Ok(0)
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
