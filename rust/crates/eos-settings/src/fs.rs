//! The file-system checks of `pathlib` 3.13 (`Path.exists`, `Path.is_file`,
//! `Path.is_dir`) and the `OSError` a failed system call raises, for names as bytes.
//!
//! `pathlib._abc._ignore_error` takes four errnos as "not there": `ENOENT`, `ENOTDIR`,
//! `EBADF` and `ELOOP`. Every other error of `os.stat` is raised. A name with a NUL makes
//! `os.stat` raise `ValueError`, which the checks also take as "not there".

use std::borrow::Cow;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use eos_pydantic::ext::PathObject;

use crate::exceptions::{Error, PyError};

/// `pathlib._abc._IGNORED_ERRNOS` with the numbers of Linux: `ENOENT`, `EBADF`,
/// `ENOTDIR`, `ELOOP`.
const IGNORED_ERRNOS: [i32; 4] = [2, 9, 20, 40];

/// `os.stat(path)` as the checks of pathlib use it: `None` where pathlib returns `False`.
fn stat(path: &Path, shown: &OsStr) -> Result<Option<std::fs::Metadata>, Error> {
    if path.as_os_str().as_bytes().contains(&0) {
        return Ok(None);
    }
    match std::fs::metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error)
            if error
                .raw_os_error()
                .is_some_and(|errno| IGNORED_ERRNOS.contains(&errno)) =>
        {
            Ok(None)
        }
        Err(error) => Err(os_error(&error, shown)),
    }
}

/// `Path(shown).exists()` of the file at `path`.
///
/// # Errors
///
/// The `OSError` of `os.stat` other than those pathlib ignores, `shown` in its message.
pub fn exists(path: &Path, shown: &OsStr) -> Result<bool, Error> {
    Ok(stat(path, shown)?.is_some())
}

/// `Path(shown).is_file()` of the file at `path`: a regular file, also behind links.
///
/// # Errors
///
/// As [`exists`].
pub fn is_file(path: &Path, shown: &OsStr) -> Result<bool, Error> {
    Ok(stat(path, shown)?.is_some_and(|meta| meta.is_file()))
}

/// `Path(shown).is_dir()` of the folder at `path`, also behind links.
///
/// # Errors
///
/// As [`exists`].
pub fn is_dir(path: &Path, shown: &OsStr) -> Result<bool, Error> {
    Ok(stat(path, shown)?.is_some_and(|meta| meta.is_dir()))
}

/// `OSError(errno, os.strerror(errno), shown)` of a failed system call: the subclass of
/// the errno (CPython's table, `eos_time::pystr::os_error`) and `[Errno 13] Permission
/// denied: 'name'`, the name as [`repr`] shows it.
///
/// An error without an errno (none of the calls here gives one) is an `OSError` with the
/// text of `std::io::Error`.
#[must_use]
pub fn os_error(error: &std::io::Error, shown: &OsStr) -> Error {
    let name = repr(shown);
    match os_error_unnamed(error) {
        Error::Py(error) => Error::Py(PyError::new(
            error.class,
            format!("{}: {name}", error.message),
        )),
        other => other,
    }
}

/// `OSError(errno, os.strerror(errno))` of a failed call on an open file (`write`,
/// `close`), which names no file: `[Errno 27] File too large`.
#[must_use]
pub fn os_error_unnamed(error: &std::io::Error) -> Error {
    let Some(errno) = error.raw_os_error() else {
        return Error::Py(PyError::new("OSError", error.to_string()));
    };
    let class = eos_time::pystr::os_error(error, "").kind.name();
    let text = std::io::Error::from_raw_os_error(errno).to_string();
    let suffix = format!(" (os error {errno})");
    let text = text.strip_suffix(&suffix).unwrap_or(&text);
    Error::Py(PyError::new(class, format!("[Errno {errno}] {text}")))
}

/// The name the system gets for `name`, which the reference resolves against its working
/// directory `cwd`. Where `cwd` is the working directory of this process (the same folder
/// as `.`), a relative name is handed to the system as it is, as Python does, so that a
/// name below `PATH_MAX` by itself stays below it; otherwise it is joined to `cwd`, and a
/// relative name near `PATH_MAX` can then fail with `ENAMETOOLONG` where Python's does not.
#[must_use]
pub fn on_disk<'a>(cwd: &Path, name: &'a Path) -> Cow<'a, Path> {
    if name.is_absolute() || is_working_directory(cwd) {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(cwd.join(name))
    }
}

/// Whether `folder` is the working directory of this process: the device and inode of
/// `.`.
fn is_working_directory(folder: &Path) -> bool {
    match (std::fs::metadata(folder), std::fs::metadata(".")) {
        (Ok(folder), Ok(dot)) => folder.dev() == dot.dev() && folder.ino() == dot.ino(),
        _ => false,
    }
}

/// `Path(os.fsdecode(path))` as text, where Python's result holds the path.
///
/// # Errors
///
/// [`Error::NotUtf8Path`] for a name that is not UTF-8.
pub fn path_object(path: &Path) -> Result<PathObject, Error> {
    match path.to_str() {
        Some(text) => Ok(PathObject::new(text, true)),
        None => Err(Error::NotUtf8Path(path.to_path_buf())),
    }
}

/// `repr(os.fsdecode(name))`: a byte that is no part of UTF-8 shows as the escape of its
/// surrogate (`b'\xff'` as `'\udcff'`), the rest as `repr` of a `str`.
#[must_use]
pub fn repr(name: &OsStr) -> String {
    let bytes = name.as_bytes();
    let quote = if bytes.contains(&b'\'') && !bytes.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(bytes.len().saturating_add(2));
    out.push(quote);
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            let code = u32::from(c);
            match c {
                '\\' => out.push_str("\\\\"),
                '\t' => out.push_str("\\t"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                c if c == quote => {
                    out.push('\\');
                    out.push(c);
                }
                _ if code < 0x20 || code == 0x7f => out.push_str(&format!("\\x{code:02x}")),
                _ if code < 0x7f => out.push(c),
                _ if eos_time::pystr::is_printable(c) => out.push(c),
                _ if code <= 0xff => out.push_str(&format!("\\x{code:02x}")),
                _ if code <= 0xffff => out.push_str(&format!("\\u{code:04x}")),
                _ => out.push_str(&format!("\\U{code:08x}")),
            }
        }
        for byte in chunk.invalid() {
            out.push_str(&format!("\\udc{byte:02x}"));
        }
    }
    out.push(quote);
    out
}

/// Opens a regular file; another one gives `IsADirectoryError` or an error without an errno.
/// The path is checked first, so that a device is not even opened. The opened file is checked
/// again, as the path can name another one by then, and opening does not wait for the other
/// end of a pipe (`O_NONBLOCK` on Linux, without effect on a regular file).
///
/// `options` must not truncate: the file is only known after it was opened.
///
/// # Errors
///
/// The error of the system, `EISDIR` for a folder.
pub fn open_regular(
    options: &mut std::fs::OpenOptions,
    path: &Path,
) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let check = |metadata: &std::fs::Metadata| match metadata {
        found if found.is_file() => Ok(()),
        found if found.is_dir() => Err(std::io::Error::from_raw_os_error(21)),
        _ => Err(std::io::Error::other("expected a regular file")),
    };
    // Opening gives the error of a path that cannot be looked up.
    if let Ok(metadata) = std::fs::metadata(path) {
        check(&metadata)?;
    }
    let file = options.custom_flags(0o4_000).open(path)?;
    check(&file.metadata()?)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_like_python() {
        // repr(os.fsdecode(name)) of CPython 3.13.
        let cases: [(&[u8], &str); 5] = [
            (b"a/b", "'a/b'"),
            (b"target-\xff", "'target-\\udcff'"),
            (b"it's", "\"it's\""),
            (b"\"'\xc3\xa9\x80", "'\"\\'\u{e9}\\udc80'"),
            (b"\x00\t\x7f", "'\\x00\\t\\x7f'"),
        ];
        for (name, shown) in cases {
            assert_eq!(repr(OsStr::from_bytes(name)), shown);
        }
    }
}
