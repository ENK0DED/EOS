//! The parts of `pathlib.PosixPath` and `posixpath.realpath` of CPython 3.13 that the
//! reference uses, on file names as bytes.
//!
//! - [`PyPath`] is a `PurePosixPath`: its text normalized as Python normalizes it
//!   (`_parse_path`: repeated slashes and `.` parts dropped, `..` kept, a leading `//`
//!   kept), compared as Python compares paths (the parts of `str(path).split("/")`, each
//!   as code points of [`crate::pytext::fsdecode`]; `a/z` sorts before `a-b/y` because
//!   `"a" < "a-b"`, where the texts sort the other way).
//! - [`Fs`] runs the file operations as the reference does: a relative path goes to the
//!   system as it is (relative to the working folder of the process), never joined to
//!   the working folder, which would make a legal relative path too long.
//!   `exists`, `is_file` and `is_dir` ignore exactly the errors `pathlib._abc._ignore_error`
//!   ignores (`ENOENT`, `ENOTDIR`, `EBADF`, `ELOOP`) and raise every other one as
//!   `OSError` of its errno with the file name, as `os.stat` raises it.

use std::cmp::Ordering;
use std::ffi::OsStr;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use eos_time::error::{Kind, PyError, PyResult};
use eos_time::pystr;

use crate::pytext;

/// A `pathlib.PurePosixPath`, held as the bytes of `os.fsencode(str(path))`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PyPath {
    raw: Vec<u8>,
}

/// `posixpath.splitroot` of the text of a path: the root (`""`, `"/"` or `"//"`) and the
/// rest.
fn split_root(raw: &[u8]) -> (&[u8], &[u8]) {
    if raw.first() != Some(&b'/') {
        (b"", raw)
    } else if raw.get(1) != Some(&b'/') || raw.get(2) == Some(&b'/') {
        (b"/", &raw[1..])
    } else {
        (b"//", &raw[2..])
    }
}

impl PyPath {
    /// `PurePosixPath(os.fsdecode(raw))`.
    pub fn new(raw: impl AsRef<[u8]>) -> Self {
        let (root, rest) = split_root(raw.as_ref());
        let parts: Vec<&[u8]> = rest
            .split(|&b| b == b'/')
            .filter(|p| !p.is_empty() && *p != b".")
            .collect();
        Self::from_parts(root, &parts)
    }

    fn from_parts(root: &[u8], parts: &[&[u8]]) -> Self {
        let mut raw = root.to_vec();
        raw.extend_from_slice(&parts.join(&b'/'));
        if raw.is_empty() {
            raw.push(b'.');
        }
        Self { raw }
    }

    /// The bytes of `str(path)`.
    pub fn as_bytes(&self) -> &[u8] {
        &self.raw
    }

    /// The path for a system call.
    pub fn as_os_str(&self) -> &OsStr {
        OsStr::from_bytes(&self.raw)
    }

    /// `str(path)`, a lone surrogate written as `\udcXX` ([`crate::pytext`]).
    pub fn text(&self) -> String {
        pytext::fs_text(&self.raw)
    }

    /// `repr(str(path))`, as `OSError` texts show a file name.
    pub fn repr(&self) -> String {
        pytext::repr(&pytext::fsdecode(&self.raw))
    }

    fn root_and_parts(&self) -> (&[u8], Vec<&[u8]>) {
        if self.raw == b"." {
            return (b"", Vec::new());
        }
        let (root, rest) = split_root(&self.raw);
        let parts = if rest.is_empty() {
            Vec::new()
        } else {
            rest.split(|&b| b == b'/').collect()
        };
        (root, parts)
    }

    /// Whether the path has a root.
    pub fn is_absolute(&self) -> bool {
        self.raw.first() == Some(&b'/')
    }

    /// `path.name`: the last part, empty for `.` and `/`.
    pub fn name(&self) -> &[u8] {
        let (_, parts) = self.root_and_parts();
        parts.last().copied().unwrap_or(b"")
    }

    /// `path.parts`: the root (if any) and the parts.
    pub fn parts(&self) -> Vec<&[u8]> {
        let (root, mut parts) = self.root_and_parts();
        if !root.is_empty() {
            parts.insert(0, root);
        }
        parts
    }

    /// `path.parent`.
    pub fn parent(&self) -> PyPath {
        let (root, parts) = self.root_and_parts();
        match parts.split_last() {
            Some((_, rest)) => Self::from_parts(root, rest),
            None => self.clone(),
        }
    }

    /// `path.parents`, nearest first.
    pub fn parents(&self) -> Vec<PyPath> {
        let (root, parts) = self.root_and_parts();
        (0..parts.len())
            .rev()
            .map(|n| Self::from_parts(root, &parts[..n]))
            .collect()
    }

    /// `path / other` for the text of `other`; an absolute `other` replaces the path. A
    /// bare root (`/`, `//`), the only path whose text ends with `/`, takes no second
    /// slash: `/` and `a` give `/a`, `//` and `a` give `//a`.
    pub fn join(&self, other: impl AsRef<[u8]>) -> PyPath {
        let other = other.as_ref();
        if other.first() == Some(&b'/') {
            return Self::new(other);
        }
        let mut raw = self.raw.clone();
        if raw.last() != Some(&b'/') {
            raw.push(b'/');
        }
        raw.extend_from_slice(other);
        Self::new(raw)
    }

    /// `path.suffix` as code points: from the last `.` of the name if it is neither its
    /// first nor its last character, else empty.
    pub fn suffix(&self) -> Vec<u32> {
        let name = pytext::fsdecode(self.name());
        match name.iter().rposition(|&c| c == u32::from('.')) {
            Some(i) if 0 < i && i < name.len() - 1 => name[i..].to_vec(),
            _ => Vec::new(),
        }
    }

    /// `path < other` and friends: the parts of `str(path).split("/")` in order, each
    /// compared by code points.
    pub fn py_cmp(&self, other: &PyPath) -> Ordering {
        let parts = |p: &PyPath| -> Vec<Vec<u32>> {
            p.raw.split(|&b| b == b'/').map(pytext::fsdecode).collect()
        };
        parts(self).cmp(&parts(other))
    }
}

/// `sorted(paths)`: a stable sort by [`PyPath::py_cmp`].
pub fn sorted(mut paths: Vec<PyPath>) -> Vec<PyPath> {
    paths.sort_by(PyPath::py_cmp);
    paths
}

/// The `OSError` Python raises for a failed operation on a file name, with the errno,
/// its subclass and the name in the text (`[Errno 13] Permission denied: 'a/b'`).
pub fn os_error(error: &io::Error, path: &[u8]) -> PyError {
    let mut e = pystr::os_error(error, "");
    if let Some(stem) = e.message.strip_suffix("''") {
        e.message = format!("{stem}{}", pytext::repr(&pytext::fsdecode(path)));
    }
    e
}

/// `_ignore_error` of `pathlib._abc`: errno `ENOENT`, `ENOTDIR`, `EBADF` or `ELOOP`.
fn ignored(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(2 | 20 | 9 | 40))
}

/// The `ValueError` of `os.stat` and friends for a name with a NUL byte.
fn embedded_null(function: &str) -> PyError {
    PyError::value(format!("{function}: embedded null character in path"))
}

/// The file operations of the reference, and its working folder.
#[derive(Clone, Debug)]
pub struct Fs {
    cwd: PathBuf,
}

impl Fs {
    /// File operations in the working folder of the process, which `cwd` names
    /// (`os.getcwd()`: absolute and without symbolic links; [`Fs::realpath`] resolves a
    /// relative path against it). A relative path goes to the system as it is, so `cwd`
    /// must be the working folder of the process.
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self { cwd: cwd.into() }
    }

    /// The working folder of the process.
    ///
    /// # Errors
    ///
    /// The error of `std::env::current_dir`.
    pub fn current() -> io::Result<Self> {
        Ok(Self::new(std::env::current_dir()?))
    }

    /// `os.getcwd()`.
    pub fn cwd(&self) -> PyPath {
        PyPath::new(self.cwd.as_os_str().as_bytes())
    }

    /// The path a system call gets for a path of the reference: the path as it is.
    pub fn os_path(&self, path: &PyPath) -> PathBuf {
        PathBuf::from(path.as_os_str())
    }

    fn has_null(path: &PyPath) -> bool {
        path.raw.contains(&0)
    }

    /// `os.stat(path)` (following links), the raw result.
    fn stat_raw(&self, path: &PyPath) -> io::Result<Metadata> {
        fs::metadata(self.os_path(path))
    }

    /// `Path.stat()`: `os.stat` of the path, its error as `OSError` with the file name.
    ///
    /// # Errors
    ///
    /// The `OSError` of the call; `ValueError` for a name with a NUL byte.
    pub fn stat(&self, path: &PyPath) -> PyResult<Metadata> {
        if Self::has_null(path) {
            return Err(embedded_null("stat"));
        }
        self.stat_raw(path).map_err(|e| os_error(&e, &path.raw))
    }

    fn stat_test(&self, path: &PyPath, test: fn(&Metadata) -> bool) -> PyResult<bool> {
        if Self::has_null(path) {
            return Ok(false);
        }
        match self.stat_raw(path) {
            Ok(meta) => Ok(test(&meta)),
            Err(e) if ignored(&e) => Ok(false),
            Err(e) => Err(os_error(&e, &path.raw)),
        }
    }

    /// `Path.exists()`.
    ///
    /// # Errors
    ///
    /// Every `OSError` of `os.stat` but the four `pathlib` ignores.
    pub fn exists(&self, path: &PyPath) -> PyResult<bool> {
        self.stat_test(path, |_| true)
    }

    /// `Path.is_dir()`.
    ///
    /// # Errors
    ///
    /// As [`Fs::exists`].
    pub fn is_dir(&self, path: &PyPath) -> PyResult<bool> {
        self.stat_test(path, Metadata::is_dir)
    }

    /// `Path.is_file()`: a regular file, also through links.
    ///
    /// # Errors
    ///
    /// As [`Fs::exists`].
    pub fn is_file(&self, path: &PyPath) -> PyResult<bool> {
        self.stat_test(path, |m| m.file_type().is_file())
    }

    /// `os.scandir(path)`: the names of the entries in the order of the folder and
    /// whether each is a folder without following links (`entry.is_dir(follow_symlinks=
    /// False)`; an error there is "no folder").
    ///
    /// # Errors
    ///
    /// The error of opening or reading the folder; callers of the reference ignore it.
    pub fn scandir(&self, path: &PyPath) -> io::Result<Vec<(Vec<u8>, bool)>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(self.os_path(path))? {
            let entry = entry?;
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            out.push((entry.file_name().as_bytes().to_vec(), is_dir));
        }
        Ok(out)
    }

    /// `Path.read_bytes()`.
    ///
    /// # Errors
    ///
    /// The `OSError` of opening or reading, with the file name (`IsADirectoryError` for a
    /// folder, as `open` raises it).
    pub fn read_bytes(&self, path: &PyPath) -> PyResult<Vec<u8>> {
        self.read_file(&path.raw)
    }

    /// `open(name, "rb").read()` of a file name as it is (`os.fsencode` of a str, which
    /// `open` does not normalize: `"a/"` is a folder, `"./a//b"` keeps its slashes).
    ///
    /// # Errors
    ///
    /// The `OSError` of opening or reading, with the name as given; `ValueError: embedded
    /// null byte` for a name with a NUL byte.
    pub fn read_file(&self, name: &[u8]) -> PyResult<Vec<u8>> {
        if name.contains(&0) {
            return Err(PyError::value("embedded null byte"));
        }
        fs::read(OsStr::from_bytes(name)).map_err(|e| os_error(&e, name))
    }

    /// `Path.read_text(encoding="utf-8")`: the bytes decoded as one block (strict) and
    /// the line ends `\r\n` and `\r` turned into `\n` (universal newlines).
    ///
    /// # Errors
    ///
    /// The errors of [`Fs::read_bytes`] and `UnicodeDecodeError`.
    pub fn read_text(&self, path: &PyPath) -> PyResult<String> {
        let bytes = self.read_bytes(path)?;
        Ok(universal_newlines(&pystr::decode_utf8(&bytes)?))
    }

    /// `os.path.realpath(path, strict=False)` (`Path.resolve()`).
    ///
    /// # Errors
    ///
    /// `ValueError` for a name with a NUL byte, as `os.lstat` raises it (no `OSError`, so
    /// the function does not ignore it).
    pub fn realpath(&self, path: &PyPath) -> PyResult<PyPath> {
        let filename = path.as_bytes();
        // The stack of parts; `None` marks a resolved link whose path follows.
        let mut rest: Vec<Option<Vec<u8>>> = filename
            .split(|&b| b == b'/')
            .rev()
            .map(|p| Some(p.to_vec()))
            .collect();
        let mut part_count = rest.len();
        let mut resolved: Vec<u8> = if filename.first() == Some(&b'/') {
            b"/".to_vec()
        } else {
            self.cwd.as_os_str().as_bytes().to_vec()
        };
        let mut seen: std::collections::HashMap<Vec<u8>, Option<Vec<u8>>> =
            std::collections::HashMap::new();
        while part_count > 0 {
            let Some(name) = rest.pop() else { break };
            let Some(name) = name else {
                if let Some(Some(link)) = rest.pop() {
                    seen.insert(link, Some(resolved.clone()));
                }
                continue;
            };
            part_count -= 1;
            if name.is_empty() || name == b"." {
                continue;
            }
            if name == b".." {
                let cut = resolved.iter().rposition(|&b| b == b'/').unwrap_or(0);
                resolved.truncate(cut);
                if resolved.is_empty() {
                    resolved.push(b'/');
                }
                continue;
            }
            let mut newpath = resolved.clone();
            if resolved != b"/" {
                newpath.push(b'/');
            }
            newpath.extend_from_slice(&name);
            if newpath.contains(&0) {
                return Err(embedded_null("lstat"));
            }
            let os = OsStr::from_bytes(&newpath);
            let meta = match fs::symlink_metadata(os) {
                Ok(meta) => meta,
                Err(_) => {
                    resolved = newpath;
                    continue;
                }
            };
            if !meta.file_type().is_symlink() {
                resolved = newpath;
                continue;
            }
            if let Some(known) = seen.get(&newpath) {
                match known {
                    Some(target) => resolved = target.clone(),
                    None => resolved = newpath,
                }
                continue;
            }
            let target = match fs::read_link(os) {
                Ok(target) => target.as_os_str().as_bytes().to_vec(),
                Err(_) => {
                    resolved = newpath;
                    continue;
                }
            };
            if target.first() == Some(&b'/') {
                resolved = b"/".to_vec();
            }
            seen.insert(newpath.clone(), None);
            rest.push(Some(newpath));
            rest.push(None);
            let parts: Vec<Option<Vec<u8>>> = target
                .split(|&b| b == b'/')
                .rev()
                .map(|p| Some(p.to_vec()))
                .collect();
            part_count += parts.len();
            rest.extend(parts);
        }
        Ok(PyPath::new(resolved))
    }
}

/// The translation of a text file read with `newline=None`: `\r\n` and `\r` become `\n`.
pub fn universal_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// The `IndexError` of `path.parents[index]` beyond the last parent.
pub fn parents_index_error(index: usize) -> PyError {
    PyError::new(Kind::IndexError, index.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_paths_like_python() {
        // str(PurePosixPath(x)) for x in the left column.
        for (raw, text) in [
            ("", "."),
            (".", "."),
            ("./a//b/./", "a/b"),
            ("/", "/"),
            ("//a", "//a"),
            ("///a", "/a"),
            ("a/../b", "a/../b"),
        ] {
            assert_eq!(PyPath::new(raw).as_bytes(), text.as_bytes(), "{raw}");
        }
        let p = PyPath::new("/a/b/c");
        let parents: Vec<_> = p.parents().iter().map(PyPath::text).collect();
        assert_eq!(parents, ["/a/b", "/a", "/"]);
        assert_eq!(PyPath::new("a").parents()[0].text(), ".");
        assert_eq!(PyPath::new("x/.py").suffix(), Vec::<u32>::new());
        assert_eq!(PyPath::new("x/a.").suffix(), Vec::<u32>::new());
        assert_eq!(PyPath::new("x/a.b.PY").suffix(), pytext::points(".PY"));
        assert_eq!(
            PyPath::new("a/z").py_cmp(&PyPath::new("a-b/y")),
            Ordering::Less
        );
    }

    #[test]
    fn joins_like_python() {
        // str(PurePosixPath(a) / b) of CPython 3.13.
        for (a, b, text) in [
            ("/", "a", "/a"),
            ("//", "a", "//a"),
            ("//", "a/b", "//a/b"),
            ("/", "//a", "//a"),
            ("//", "/a", "/a"),
            (".", "a", "a"),
            ("/a", "", "/a"),
            ("//", "", "//"),
            ("/", "", "/"),
            ("a", "b//c", "a/b/c"),
            ("///", "a", "/a"),
        ] {
            assert_eq!(PyPath::new(a).join(b).text(), text, "{a:?} / {b:?}");
        }
    }
}
