//! The file operations of Python that the profile store uses, with the exceptions and
//! messages Python gives (CPython 3.13 on Linux).
//!
//! - `OSError` and its subclasses by `errno`, `str()` `[Errno N] strerror: 'path'` (two
//!   paths `'src' -> 'dst'`).
//! - `Path.read_text(encoding="utf-8")`: strict UTF-8 with the `UnicodeDecodeError` of
//!   CPython's decoder, a byte order mark kept as U+FEFF, universal newlines.
//! - `Path.mkdir(parents=True, exist_ok=True)`, `tempfile.mkstemp`, `os.replace`,
//!   `os.unlink`, `Path.exists`, `Path.is_file`, `Path.is_dir` (which raise every error
//!   but those `pathlib` ignores).

use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use eos_pydantic::value::Value;

use crate::Error;

/// The subclass of `OSError` Python raises for an `errno`.
fn os_error_class(errno: i32) -> &'static str {
    match errno {
        libc_errno::EAGAIN | libc_errno::EALREADY | libc_errno::EINPROGRESS => "BlockingIOError",
        libc_errno::ECHILD => "ChildProcessError",
        libc_errno::EPIPE | libc_errno::ESHUTDOWN => "BrokenPipeError",
        libc_errno::ECONNABORTED => "ConnectionAbortedError",
        libc_errno::ECONNREFUSED => "ConnectionRefusedError",
        libc_errno::ECONNRESET => "ConnectionResetError",
        libc_errno::EEXIST => "FileExistsError",
        libc_errno::ENOENT => "FileNotFoundError",
        libc_errno::EISDIR => "IsADirectoryError",
        libc_errno::ENOTDIR => "NotADirectoryError",
        libc_errno::EINTR => "InterruptedError",
        libc_errno::EACCES | libc_errno::EPERM => "PermissionError",
        libc_errno::ESRCH => "ProcessLookupError",
        libc_errno::ETIMEDOUT => "TimeoutError",
        _ => "OSError",
    }
}

/// The `errno` values of Linux that select a subclass of `OSError`.
mod libc_errno {
    pub const EPERM: i32 = 1;
    pub const ENOENT: i32 = 2;
    pub const ESRCH: i32 = 3;
    pub const EINTR: i32 = 4;
    pub const ECHILD: i32 = 10;
    pub const EAGAIN: i32 = 11;
    pub const EACCES: i32 = 13;
    pub const EEXIST: i32 = 17;
    pub const ENOTDIR: i32 = 20;
    pub const EISDIR: i32 = 21;
    pub const EBADF: i32 = 9;
    pub const ELOOP: i32 = 40;
    pub const EPIPE: i32 = 32;
    pub const ECONNABORTED: i32 = 103;
    pub const ECONNRESET: i32 = 104;
    pub const ESHUTDOWN: i32 = 108;
    pub const ETIMEDOUT: i32 = 110;
    pub const ECONNREFUSED: i32 = 111;
    pub const EALREADY: i32 = 114;
    pub const EINPROGRESS: i32 = 115;
}

/// `repr()` of a path as Python shows a file name: `repr(os.fsdecode(path))`.
///
/// `os.fsdecode` decodes with `surrogateescape`: a byte that is no UTF-8 becomes the
/// lone surrogate `U+DC80 + byte`, which `repr` writes as `\udcXX`.
pub fn path_repr(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    match std::str::from_utf8(bytes) {
        Ok(text) => Value::Str(text.to_owned()).repr(),
        Err(_) => surrogateescape_repr(bytes),
    }
}

/// `repr()` of `bytes.decode("utf-8", "surrogateescape")` for bytes that are no UTF-8.
fn surrogateescape_repr(bytes: &[u8]) -> String {
    let chunks: Vec<std::str::Utf8Chunk<'_>> = bytes.utf8_chunks().collect();
    let has = |quote: char| chunks.iter().any(|chunk| chunk.valid().contains(quote));
    // `unicode_repr`: single quotes unless the text has one and no double quote.
    let quote = if has('\'') && !has('"') { '"' } else { '\'' };
    let mut out = String::from(quote);
    for chunk in &chunks {
        if !chunk.valid().is_empty() {
            // The repr of the run with the other quote appended chooses `quote` too, so
            // it escapes the same characters; the quotes and the appended one are cut.
            let other = if quote == '\'' { '"' } else { '\'' };
            let run = Value::Str(format!("{}{other}", chunk.valid())).repr();
            let inner = run.get(1..run.len().saturating_sub(2)).unwrap_or_default();
            out.push_str(inner);
        }
        for byte in chunk.invalid() {
            out.push_str(&format!("\\udc{byte:02x}"));
        }
    }
    out.push(quote);
    out
}

/// `str(PurePosixPath(path))` (Python 3.13): drops empty and `.` parts (repeated, trailing
/// slashes), keeps `..` and exactly two leading slashes, `.` for an empty path. No
/// symlink is resolved.
#[must_use]
pub fn pure_path(path: &Path) -> PathBuf {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    let root: &[u8] = if bytes.starts_with(b"//") && !bytes.starts_with(b"///") {
        b"//"
    } else if bytes.starts_with(b"/") {
        b"/"
    } else {
        b""
    };
    let parts: Vec<&[u8]> = bytes
        .split(|&byte| byte == b'/')
        .filter(|part| !part.is_empty() && *part != b".")
        .collect();
    let mut out = root.to_vec();
    out.extend_from_slice(&parts.join(&b'/'));
    if out.is_empty() {
        out.push(b'.');
    }
    PathBuf::from(OsStr::from_bytes(&out))
}

/// Whether a path holds a NUL byte, which no system call takes.
fn has_nul(path: &Path) -> bool {
    path.as_os_str().as_encoded_bytes().contains(&0)
}

/// The `ValueError` of a function of `os` for a path with a NUL byte:
/// `{function}: embedded null character in {argument}`.
fn refuse_nul(path: &Path, function: &str, argument: &str) -> Result<(), Error> {
    if has_nul(path) {
        return Err(Error::value(format!(
            "{function}: embedded null character in {argument}"
        )));
    }
    Ok(())
}

/// The `OSError` of a failed operation on `path` (and `path2`).
///
/// The `strerror` is the C library's, as Rust's error shows it without ` (os error N)`.
pub fn os_error(error: &io::Error, path: &Path, path2: Option<&Path>) -> Error {
    let Some(errno) = error.raw_os_error() else {
        return Error::Undefined(format!("{error}: {}", path_repr(path)));
    };
    let text = error.to_string();
    let suffix = format!(" (os error {errno})");
    let strerror = text.strip_suffix(&suffix).unwrap_or(&text);
    let mut message = format!("[Errno {errno}] {strerror}: {}", path_repr(path));
    if let Some(path2) = path2 {
        message.push_str(" -> ");
        message.push_str(&path_repr(path2));
    }
    Error::py(os_error_class(errno), message)
}

/// Whether an operation failed with `errno`.
pub(crate) fn is_errno(error: &Error, class: &str) -> bool {
    matches!(error, Error::Py { class: found, .. } if *found == class)
}

/// The `errno` values `pathlib` (3.13, `_IGNORED_ERRNOS`) takes for "not there":
/// `ENOENT`, `ENOTDIR`, `EBADF`, `ELOOP`.
const IGNORED_ERRNOS: [i32; 4] = [
    libc_errno::ENOENT,
    libc_errno::ENOTDIR,
    libc_errno::EBADF,
    libc_errno::ELOOP,
];

/// `Path.stat()` as `Path.exists`, `is_file` and `is_dir` of Python 3.13 see it
/// (`pathlib._abc.PathBase`): `None` for the errors pathlib ignores and for a path with a
/// NUL byte (the `ValueError` of `os.stat`, which they catch), every other error raised.
///
/// The path is taken as `Path(path)` takes it ([`pure_path`]): `a.json/` and `a.json/.`
/// are `a.json`, the empty path is `.`. So are the paths of the other functions of
/// `pathlib` here: [`stat`], [`read_text`], [`mkdir_parents`] and [`unlink`].
fn stat_or_none(path: &Path) -> Result<Option<fs::Metadata>, Error> {
    let path = &pure_path(path);
    match fs::metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) => match error.raw_os_error() {
            Some(errno) if IGNORED_ERRNOS.contains(&errno) => Ok(None),
            Some(_) => Err(os_error(&error, path, None)),
            None if has_nul(path) => Ok(None),
            None => Err(os_error(&error, path, None)),
        },
    }
}

/// `Path(path).exists()`.
///
/// # Errors
///
/// The `OSError` of `stat`, unless its `errno` is one pathlib ignores.
pub fn exists(path: &Path) -> Result<bool, Error> {
    Ok(stat_or_none(path)?.is_some())
}

/// `Path(path).is_file()`.
///
/// # Errors
///
/// As [`exists`].
pub fn is_file(path: &Path) -> Result<bool, Error> {
    Ok(stat_or_none(path)?.is_some_and(|meta| meta.is_file()))
}

/// `Path(path).is_dir()`.
///
/// # Errors
///
/// As [`exists`].
pub fn is_dir(path: &Path) -> Result<bool, Error> {
    Ok(stat_or_none(path)?.is_some_and(|meta| meta.is_dir()))
}

/// `Path(path).stat()`: `(st_mtime_ns, st_size)`.
///
/// # Errors
///
/// The `ValueError` of a NUL byte, the `OSError` of `stat`.
pub fn stat(path: &Path) -> Result<(i128, u64), Error> {
    let path = &pure_path(path);
    refuse_nul(path, "stat", "path")?;
    let meta = fs::metadata(path).map_err(|error| os_error(&error, path, None))?;
    let mtime_ns = i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec());
    Ok((mtime_ns, meta.size()))
}

/// The `UnicodeDecodeError` of CPython's strict UTF-8 decoder, or `None` for valid UTF-8.
///
/// The error spans the bytes the decoder rejects: one for an invalid start byte, the
/// valid bytes before an invalid continuation byte, and the rest of the data at a
/// sequence the data ends in.
#[must_use]
pub fn utf8_error(bytes: &[u8]) -> Option<String> {
    let continuation = |byte: u8| (0x80..=0xBF).contains(&byte);
    let mut position = 0;
    while position < bytes.len() {
        let lead = bytes[position];
        let rest = &bytes[position..];
        // (sequence length, accepted range of the second byte)
        let (length, second) = match lead {
            0x00..=0x7F => {
                position += 1;
                continue;
            }
            0xC2..=0xDF => (2, 0x80..=0xBF),
            0xE0 => (3, 0xA0..=0xBF),
            0xED => (3, 0x80..=0x9F),
            0xE1..=0xEC | 0xEE..=0xEF => (3, 0x80..=0xBF),
            0xF0 => (4, 0x90..=0xBF),
            0xF4 => (4, 0x80..=0x8F),
            0xF1..=0xF3 => (4, 0x80..=0xBF),
            _ => {
                return Some(decode_message(
                    bytes[position],
                    position,
                    1,
                    "invalid start byte",
                ));
            }
        };
        let mut valid = 1;
        let mut failed = false;
        for (offset, &byte) in rest.iter().enumerate().take(length).skip(1) {
            let accepted = if offset == 1 {
                second.contains(&byte)
            } else {
                continuation(byte)
            };
            if !accepted {
                failed = true;
                break;
            }
            valid += 1;
        }
        if failed {
            return Some(decode_message(
                lead,
                position,
                valid,
                "invalid continuation byte",
            ));
        }
        if valid < length {
            let span = bytes.len() - position;
            return Some(decode_message(
                lead,
                position,
                span,
                "unexpected end of data",
            ));
        }
        position += length;
    }
    None
}

/// `str()` of a `UnicodeDecodeError` of the codec `utf-8`.
fn decode_message(byte: u8, start: usize, span: usize, reason: &str) -> String {
    if span == 1 {
        format!("'utf-8' codec can't decode byte 0x{byte:02x} in position {start}: {reason}")
    } else {
        format!(
            "'utf-8' codec can't decode bytes in position {start}-{}: {reason}",
            start + span - 1
        )
    }
}

/// `Path(path).read_text(encoding="utf-8")`.
///
/// # Errors
///
/// `ValueError` `embedded null byte` of a NUL byte, the `OSError` of opening or reading
/// the file, `UnicodeDecodeError` of bytes that are no UTF-8.
pub fn read_text(path: &Path) -> Result<String, Error> {
    let path = &pure_path(path);
    if has_nul(path) {
        // `open()`, not a function of `os`.
        return Err(Error::value("embedded null byte"));
    }
    let bytes = fs::read(path).map_err(|error| os_error(&error, path, None))?;
    if let Some(message) = utf8_error(&bytes) {
        return Err(Error::py("UnicodeDecodeError", message));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| Error::Undefined("UTF-8 that the decoder accepted".into()))?;
    if !text.contains('\r') {
        return Ok(text);
    }
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// `Path(path).mkdir(parents=True, exist_ok=True)`.
///
/// ```python
/// try:
///     os.mkdir(self, mode)
/// except FileNotFoundError:
///     if not parents or self.parent == self:
///         raise
///     self.parent.mkdir(parents=True, exist_ok=True)
///     self.mkdir(mode, parents=False, exist_ok=exist_ok)
/// except OSError:
///     if not exist_ok or not self.is_dir():
///         raise
/// ```
///
/// # Errors
///
/// The `ValueError` of a NUL byte; the `OSError` of `mkdir`, unless the path is a
/// directory afterwards; the error of `is_dir` where that check fails.
pub fn mkdir_parents(path: &Path) -> Result<(), Error> {
    let path = &pure_path(path);
    // A ValueError is no OSError: no `except` clause takes it.
    refuse_nul(path, "mkdir", "path")?;
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // `self.parent`: `.` for a single relative part, itself for `.` and `/`.
            match path.parent().map(pure_path) {
                Some(parent) if parent != *path => mkdir_parents(&parent)?,
                _ => return Err(os_error(&error, path, None)),
            }
            // `self.mkdir(parents=False, exist_ok=True)`: a FileNotFoundError is raised.
            match fs::create_dir(path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    Err(os_error(&error, path, None))
                }
                Err(error) => exists_as_dir(path, &error),
            }
        }
        Err(error) => exists_as_dir(path, &error),
    }
}

/// `except OSError: if not self.is_dir(): raise` of `Path.mkdir(exist_ok=True)`.
fn exists_as_dir(path: &Path, error: &io::Error) -> Result<(), Error> {
    if is_dir(path)? {
        Ok(())
    } else {
        Err(os_error(error, path, None))
    }
}

/// The characters of the random part of a temporary file name (`tempfile._RandomNameSequence`).
const NAME_CHARACTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";

/// Eight random characters of [`NAME_CHARACTERS`].
fn random_name() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    let mut bits = hasher.finish();
    (0..8)
        .map(|_| {
            let count = NAME_CHARACTERS.len() as u64;
            let index = usize::try_from(bits % count).unwrap_or(0);
            bits /= count;
            char::from(NAME_CHARACTERS[index])
        })
        .collect()
}

/// `tempfile.TMP_MAX` of the reference: the number of names `mkstemp` tries.
/// `TMP_MAX = 20` is line 64 of `lib/python3.13/tempfile.py` of the reference
/// interpreter (CPython 3.13.13); `os.TMP_MAX` (238328 on glibc) is not used.
pub const TMP_MAX: usize = 20;

/// The `OSError` of a call that names no file (`os.getcwd`, `os.write`, `os.fsync`):
/// `[Errno N] strerror`.
pub fn os_error_without_path(error: &io::Error) -> Error {
    let Some(errno) = error.raw_os_error() else {
        return Error::Undefined(error.to_string());
    };
    let text = error.to_string();
    let suffix = format!(" (os error {errno})");
    let strerror = text.strip_suffix(&suffix).unwrap_or(&text);
    Error::py(os_error_class(errno), format!("[Errno {errno}] {strerror}"))
}

/// `os.path.normpath` of POSIX: drops empty and `.` parts, resolves `..` lexically
/// (dropped at the root), keeps exactly two leading slashes, `.` for an empty result.
#[must_use]
pub fn normpath(path: &Path) -> PathBuf {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty() {
        return PathBuf::from(".");
    }
    let initial_slashes = if bytes.starts_with(b"//") && !bytes.starts_with(b"///") {
        2
    } else {
        usize::from(bytes.starts_with(b"/"))
    };
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in bytes.split(|&byte| byte == b'/') {
        if part.is_empty() || part == b"." {
            continue;
        }
        if part != b".."
            || (initial_slashes == 0 && parts.is_empty())
            || parts.last() == Some(&b"..".as_slice())
        {
            parts.push(part);
        } else if !parts.is_empty() {
            parts.pop();
        }
    }
    let mut out = b"/".repeat(initial_slashes);
    out.extend_from_slice(&parts.join(&b'/'));
    if out.is_empty() {
        out.push(b'.');
    }
    PathBuf::from(OsStr::from_bytes(&out))
}

/// `os.path.abspath(path)`: `normpath(join(os.getcwd(), path))`, lexical, no symlinks
/// resolved.
///
/// # Errors
///
/// The `OSError` of `os.getcwd` (no file name) for a relative path.
pub fn abspath(path: &Path) -> Result<PathBuf, Error> {
    if path.is_absolute() {
        return Ok(normpath(path));
    }
    let cwd = std::env::current_dir().map_err(|error| os_error_without_path(&error))?;
    Ok(normpath(&cwd.join(path)))
}

/// `tempfile.mkstemp(dir=dir, prefix=prefix, suffix=suffix)`: a new file of mode 0o600.
///
/// `_mkstemp_inner` makes `dir` absolute ([`abspath`]) and tries [`TMP_MAX`] names
/// `os.path.join(dir, prefix + name + suffix)`; the returned name is absolute.
///
/// # Errors
///
/// The `OSError` of `os.getcwd` and of `open`, with the name of the file it tried; after
/// [`TMP_MAX`] names that exist, `FileExistsError` `[Errno 17] No usable temporary file
/// name found`.
pub fn mkstemp(dir: &Path, prefix: &str, suffix: &str) -> Result<(File, PathBuf), Error> {
    mkstemp_names(dir, prefix, suffix, random_name)
}

/// [`mkstemp`] with the names of `name`.
fn mkstemp_names(
    dir: &Path,
    prefix: &str,
    suffix: &str,
    mut name: impl FnMut() -> String,
) -> Result<(File, PathBuf), Error> {
    let dir = abspath(dir)?;
    for _ in 0..TMP_MAX {
        let path = dir.join(format!("{prefix}{}{suffix}", name()));
        refuse_nul(&path, "open", "path")?;
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(0o400_000) // O_NOFOLLOW
            .open(&path)
        {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(os_error(&error, &path, None)),
        }
    }
    Err(Error::py(
        "FileExistsError",
        "[Errno 17] No usable temporary file name found",
    ))
}

/// `os.fsync(file.fileno())`: [`fsync`] unless a test replaces it.
pub type SyncFile = std::sync::Arc<dyn Fn(&File) -> io::Result<()> + Send + Sync>;

/// `os.fsync(fd)`: [`File::sync_all`], which is `fsync` on Linux.
///
/// # Errors
///
/// The `io::Error` of `fsync`.
pub fn fsync(file: &File) -> io::Result<()> {
    file.sync_all()
}

/// Writes `content` to a file of [`mkstemp`], flushes it and syncs it with `sync`
/// (`tmp.write`, `tmp.flush`, `os.fsync`).
///
/// # Errors
///
/// The `OSError` of `write`, `flush` or `sync`, without a file name: they work on a file
/// descriptor ([`os_error_without_path`]).
pub fn write_synced(
    mut file: File,
    content: &str,
    sync: &dyn Fn(&File) -> io::Result<()>,
) -> Result<(), Error> {
    file.write_all(content.as_bytes())
        .and_then(|()| file.flush())
        .and_then(|()| sync(&file))
        .map_err(|error| os_error_without_path(&error))
}

/// `os.replace(source, target)`.
///
/// # Errors
///
/// The `ValueError` of a NUL byte, the `OSError` of `rename`, with both names.
pub fn replace(source: &Path, target: &Path) -> Result<(), Error> {
    refuse_nul(source, "replace", "src")?;
    refuse_nul(target, "replace", "dst")?;
    fs::rename(source, target).map_err(|error| os_error(&error, source, Some(target)))
}

/// `Path(path).unlink()`.
///
/// # Errors
///
/// The `ValueError` of a NUL byte, the `OSError` of `unlink`.
pub fn unlink(path: &Path) -> Result<(), Error> {
    let path = &pure_path(path);
    refuse_nul(path, "unlink", "path")?;
    fs::remove_file(path).map_err(|error| os_error(&error, path, None))
}

/// The names of the entries of a directory as the system gives them (no UTF-8 needed),
/// `None` where `os.scandir` fails.
pub(crate) fn entry_names(directory: &Path) -> Option<Vec<std::ffi::OsString>> {
    let entries = fs::read_dir(directory).ok()?;
    Some(
        entries
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mkstemp_tries_tmp_max_names() {
        // Every name is the existing folder `/tmp`: `O_CREAT | O_EXCL` fails with
        // `EEXIST`, and nothing is created.
        let mut tried = 0;
        let outcome = mkstemp_names(Path::new("/"), "", "", || {
            tried += 1;
            "tmp".to_owned()
        });
        let error = outcome.expect_err("no name is free");
        assert_eq!(
            error.to_string(),
            "[Errno 17] No usable temporary file name found"
        );
        assert_eq!(tried, 20);
    }

    #[test]
    fn pure_path_keeps_dot_dot() {
        for (path, pure) in [
            ("", "."),
            (".", "."),
            ("./x//missing/", "x/missing"),
            ("//a/./b/", "//a/b"),
            ("///a", "/a"),
            ("a/../b", "a/../b"),
            ("a.json/", "a.json"),
        ] {
            // `PathBuf` equality ignores repeated slashes: compare the text.
            assert_eq!(
                pure_path(Path::new(path)).as_os_str(),
                std::ffi::OsStr::new(pure),
                "{path:?}"
            );
        }
    }

    #[test]
    fn normpath_is_lexical() {
        for (path, normal) in [
            ("", "."),
            (".", "."),
            ("/", "/"),
            ("//", "//"),
            ("///", "/"),
            ("//a//b/", "//a/b"),
            ("/../a/./b/../c", "/a/c"),
            ("a/../..", ".."),
            ("../../a", "../../a"),
            ("a/./", "a"),
        ] {
            assert_eq!(
                normpath(Path::new(path)).as_os_str(),
                std::ffi::OsStr::new(normal),
                "{path:?}"
            );
        }
    }
}
