//! `src/akkudoktoreos/core/version.py`: the hash of the package files, the version date
//! and the version string.
//!
//! The module reads the file tree, the environment, package metadata and the output of
//! `git` when it is imported. Here these are inputs: the file operations go through
//! [`Fs`] (with the working folder of the process as an input), the constants the module
//! computes from its own path and the environment are a [`VersionEnv`], `git` is a
//! [`Git`] ([`SystemGit`] runs the program as the reference does: `subprocess.run` with
//! the same arguments, the package folder as working folder, the output captured and
//! decoded as UTF-8), and the clock is a function.
//!
//! What the reference depends on outside its inputs, and so does the port: the order in
//! which the folder of the package lists its entries decides which of several wheel
//! metadata folders counts (`next(glob(...))`, the first in `readdir` order; Rust's
//! `read_dir` reads the same order). Everything else is sorted.

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, Stdio};

use eos_time::datetime::{DateTime, DtClass, Naive, utc_from_timestamp};
use eos_time::error::{Kind, PyError, PyResult};
use eos_time::isoformat::datetime_fromisoformat;
use eos_time::pyre;
use eos_time::pystr;
use eos_time::timedelta::Num;
use eos_time::tz::std_utc;
use sha2::{Digest, Sha256};

use crate::fnmatch::fnmatch;
use crate::pathlib::{Fs, PyPath, os_error, parents_index_error, sorted};
use crate::pytext;

/// `VERSION_BASE`.
pub const VERSION_BASE: &str = "0.4.0rc7.dev";

/// `VERSION_DEV_HASH_PRECISION`.
pub const VERSION_DEV_HASH_PRECISION: usize = 8;

/// `VERSION_DATE_FORMAT` (UTC).
pub const VERSION_DATE_FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";

/// `VERSION_DATE_DEV_FORMAT`.
pub const VERSION_DATE_DEV_FORMAT: &str = "%y%m%d%H";

/// `ALLOWED_SUFFIXES`.
pub const ALLOWED_SUFFIXES: [&str; 3] = [".py", ".md", ".json"];

/// `EXCLUDED_DIR_PATTERNS`.
pub const EXCLUDED_DIR_PATTERNS: [&str; 3] = ["*_autosum", "*__pycache__", "*_generated"];

// ------------------------------------------------------------------ file tree and hash

/// `HashConfig`, after `__post_init__`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HashConfig {
    /// `paths`.
    pub paths: Vec<PyPath>,
    /// `allowed_suffixes` (a set: the order does not count).
    pub allowed_suffixes: Vec<String>,
    /// `excluded_dir_patterns` (a set).
    pub excluded_dir_patterns: Vec<String>,
    /// `excluded_files`, resolved (a set without repeats).
    pub excluded_files: Vec<PyPath>,
}

impl HashConfig {
    /// `HashConfig(paths, allowed_suffixes, excluded_dir_patterns, excluded_files)`.
    ///
    /// # Errors
    ///
    /// `ValueError: Path does not exist: <path>` for the first path that does not exist,
    /// the `OSError` of `exists()`, and the errors of [`Fs::realpath`].
    pub fn new(
        fs: &Fs,
        paths: Vec<PyPath>,
        allowed_suffixes: Vec<String>,
        excluded_dir_patterns: Vec<String>,
        excluded_files: Vec<PyPath>,
    ) -> PyResult<Self> {
        for path in &paths {
            if !fs.exists(path)? {
                return Err(PyError::value(format!(
                    "Path does not exist: {}",
                    path.text()
                )));
            }
        }
        let mut resolved: Vec<PyPath> = Vec::new();
        for file in &excluded_files {
            let file = fs.realpath(file)?;
            if !resolved.contains(&file) {
                resolved.push(file);
            }
        }
        Ok(Self {
            paths,
            allowed_suffixes,
            excluded_dir_patterns,
            excluded_files: resolved,
        })
    }
}

/// `is_excluded_dir(path, patterns)`: whether the name of the path matches a pattern.
pub fn is_excluded_dir(path: &PyPath, patterns: &[String]) -> bool {
    let name = pytext::fsdecode(path.name());
    patterns
        .iter()
        .any(|pattern| fnmatch(&name, &pytext::points(pattern)))
}

/// `root.rglob("*")`: every entry below the root (hidden ones too), folders entered
/// without following links, folders that cannot be listed left out, in no order.
fn rglob_all(fs: &Fs, root: &PyPath) -> Vec<PyPath> {
    let mut out = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = fs.scandir(&folder) else {
            continue;
        };
        for (name, is_dir) in entries {
            let path = folder.join(&name);
            if is_dir {
                stack.push(path.clone());
            }
            out.push(path);
        }
    }
    out
}

/// `collect_files(config)`.
///
/// # Errors
///
/// The `OSError` of `is_dir()` and `is_file()` (a file in a folder that can be listed
/// but not entered), and the errors of [`Fs::realpath`].
pub fn collect_files(fs: &Fs, config: &HashConfig) -> PyResult<Vec<PyPath>> {
    let patterns = &config.excluded_dir_patterns;
    let mut collected = Vec::new();
    for root in &config.paths {
        for p in sorted(rglob_all(fs, root)) {
            if fs.is_dir(&p)? && is_excluded_dir(&p, patterns) {
                continue;
            }
            if p.parents()
                .iter()
                .any(|parent| is_excluded_dir(parent, patterns))
            {
                continue;
            }
            if !fs.is_file(&p)? {
                continue;
            }
            let suffix = pytext::lower(&p.suffix());
            if !config
                .allowed_suffixes
                .iter()
                .any(|allowed| pytext::points(allowed) == suffix)
            {
                continue;
            }
            let resolved = fs.realpath(&p)?;
            if config.excluded_files.contains(&resolved) {
                continue;
            }
            collected.push(resolved);
        }
    }
    Ok(sorted(collected))
}

/// `hash_files(files)`: the SHA-256 hex digest of the bytes of the files in their order;
/// a file that does not exist is left out.
///
/// # Errors
///
/// The `OSError` of `exists()` and of reading a file.
pub fn hash_files(fs: &Fs, files: &[PyPath]) -> PyResult<String> {
    let mut hasher = Sha256::new();
    for file in files {
        if !fs.exists(file)? {
            continue;
        }
        hasher.update(fs.read_bytes(file)?);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// `hash_tree(paths, allowed_suffixes, excluded_dir_patterns, excluded_files)`.
///
/// # Errors
///
/// The errors of [`HashConfig::new`], [`collect_files`] and [`hash_files`].
pub fn hash_tree(
    fs: &Fs,
    paths: Vec<PyPath>,
    allowed_suffixes: Vec<String>,
    excluded_dir_patterns: Vec<String>,
    excluded_files: Option<Vec<PyPath>>,
) -> PyResult<(String, Vec<PyPath>)> {
    let config = HashConfig::new(
        fs,
        paths,
        allowed_suffixes,
        excluded_dir_patterns,
        excluded_files.unwrap_or_default(),
    )?;
    let files = collect_files(fs, &config)?;
    let digest = hash_files(fs, &files)?;
    Ok((digest, files))
}

// ------------------------------------------------------------------ version date

fn utc_datetime(n: Naive) -> DateTime {
    DateTime::new(n, 0, Some(std_utc()), DtClass::Stdlib)
}

/// `version_date_utc(version_date)`: a naive date taken as UTC, an aware one converted.
///
/// # Errors
///
/// `OverflowError: date value out of range` where the date leaves the years 1 to 9999
/// in UTC.
pub fn version_date_utc(version_date: &DateTime) -> PyResult<DateTime> {
    let mut date = version_date.clone();
    if date.tz.is_none() {
        date.tz = Some(std_utc());
    }
    date.std_astimezone(&std_utc())
}

/// `version_date_digits(version_date)`: the UTC date as `%y%m%d%H`.
///
/// # Errors
///
/// The errors of [`version_date_utc`].
pub fn version_date_digits(version_date: &DateTime) -> PyResult<String> {
    version_date_utc(version_date)?.strftime(VERSION_DATE_DEV_FORMAT)
}

/// `format_version_date_file(version_date)`: one line `VERSION_DATE = "..."`.
///
/// # Errors
///
/// The errors of [`version_date_utc`].
pub fn format_version_date_file(version_date: &DateTime) -> PyResult<String> {
    let date = version_date_utc(version_date)?.strftime(VERSION_DATE_FORMAT)?;
    Ok(format!("VERSION_DATE = \"{date}\"\n"))
}

/// `parse_version_date_file(content)`: the date of the first line that starts with
/// `VERSION_DATE = "..."` (Python's `\s` around `=`), in UTC, or `None`.
///
/// # Errors
///
/// The `OverflowError` of [`version_date_utc`]: the reference catches only the
/// `ValueError` of `fromisoformat`.
pub fn parse_version_date_file(content: &str) -> PyResult<Option<DateTime>> {
    let pattern = pyre::compile(r#"(?m)^VERSION_DATE\s*=\s*"(?P<date>[^"]+)""#, false, false)?;
    let Some(caps) = pattern.captures(content) else {
        return Ok(None);
    };
    let text = caps.name("date").map_or("", |m| m.as_str());
    match datetime_fromisoformat(text) {
        Ok(date) => Ok(Some(version_date_utc(&date)?)),
        Err(e) if e.is_value_error() => Ok(None),
        Err(e) => Err(e),
    }
}

// ------------------------------------------------------------------ git

/// What `subprocess.run(..., capture_output=True)` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitOutput {
    /// `returncode`: the exit code, or minus the signal that ended the process.
    pub returncode: i32,
    /// The bytes written to the standard output.
    pub stdout: Vec<u8>,
    /// The bytes written to the standard error.
    pub stderr: Vec<u8>,
}

/// Why a process did not start, at the stage `subprocess` names in its error.
#[derive(Debug)]
pub enum StartError {
    /// Changing into the working folder failed. The child of `subprocess` does this
    /// before it runs the program, and the error names the folder.
    Cwd(io::Error),
    /// Running the program failed; the error names the program.
    Program(io::Error),
}

/// Runs `git` with an argument list whose first item is `"git"`.
pub trait Git {
    /// Runs the command in the folder `cwd` with captured output.
    ///
    /// # Errors
    ///
    /// The error of starting the process and its stage.
    fn run(&self, args: &[OsString], cwd: &Path) -> Result<GitOutput, StartError>;
}

/// `git` started as `subprocess.run` starts it: the program, the arguments after
/// `"git"`, the working folder, the environment and standard input of this process.
#[derive(Clone, Debug)]
pub struct SystemGit {
    /// The program; `"git"` is looked up on `PATH`, like `subprocess` does.
    pub program: OsString,
}

impl Default for SystemGit {
    fn default() -> Self {
        Self {
            program: OsString::from("git"),
        }
    }
}

impl Git for SystemGit {
    fn run(&self, args: &[OsString], cwd: &Path) -> Result<GitOutput, StartError> {
        let output = Command::new(&self.program)
            .args(args.iter().skip(1))
            .current_dir(cwd)
            .stdin(Stdio::inherit())
            .output()
            .map_err(|e| start_stage(e, cwd))?;
        let returncode = match output.status.code() {
            Some(code) => code,
            None => -output.status.signal().unwrap_or(0),
        };
        Ok(GitOutput {
            returncode,
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

/// The stage of an error of [`Command::output`], which reports a failed `chdir` and a
/// failed `exec` alike. It is the working folder only when [`chdir_error`] of the
/// unchanged folder fails with the same error number; else it is the program. The two
/// stages are then two system calls instead of the one the child of `subprocess` makes,
/// so a folder changed between them can mislead this.
fn start_stage(error: io::Error, cwd: &Path) -> StartError {
    match error.raw_os_error() {
        Some(errno) if chdir_error(cwd) == Some(errno) => StartError::Cwd(error),
        _ => StartError::Program(error),
    }
}

/// The error number of `chdir(cwd)` (a folder that can be searched), `None` when it
/// succeeds or fails with `ENOENT`. It starts a child in `cwd` with the empty program
/// name, which `execve` refuses with `ENOENT` after the change of folder succeeded.
fn chdir_error(cwd: &Path) -> Option<i32> {
    let probe = Command::new("")
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match probe {
        Ok(mut child) => {
            // Not reached: no program has the empty name.
            let _ = child.wait();
            None
        }
        Err(e) => e.raw_os_error().filter(|&errno| errno != 2),
    }
}

/// How a call of `subprocess.run(..., text=True, check=True)` ends for the caller.
enum Run {
    /// The decoded standard output (universal newlines).
    Ok(String),
    /// An exception the reference catches: `CalledProcessError`, `FileNotFoundError` or
    /// a `ValueError` (`embedded null byte` of an argument or the folder,
    /// `UnicodeDecodeError` of the output).
    Caught,
}

/// `subprocess.run(args, cwd=folder, ...)` with `cwd` the system path of `folder`.
fn run_text(git: &dyn Git, args: &[OsString], folder: &PyPath, cwd: &Path) -> PyResult<Run> {
    let has_nul = |bytes: &[u8]| bytes.contains(&0);
    if args.iter().any(|a| has_nul(a.as_bytes())) || has_nul(cwd.as_os_str().as_bytes()) {
        // `ValueError: embedded null byte`, raised before the process starts.
        return Ok(Run::Caught);
    }
    let output = match git.run(args, cwd) {
        Ok(output) => output,
        Err(StartError::Cwd(e) | StartError::Program(e)) if e.raw_os_error() == Some(2) => {
            return Ok(Run::Caught);
        }
        Err(StartError::Cwd(e)) => {
            // `cwd` is a path object: the message shows its repr.
            let mut error = os_error(&e, b"");
            if let Some(stem) = error.message.strip_suffix("''") {
                error.message = format!("{stem}PosixPath({})", folder.repr());
            }
            return Err(error);
        }
        Err(StartError::Program(e)) => {
            let name = args.first().map_or(&[][..], |a| a.as_bytes());
            return Err(os_error(&e, name));
        }
    };
    let (Ok(stdout), Ok(_)) = (
        std::str::from_utf8(&output.stdout),
        std::str::from_utf8(&output.stderr),
    ) else {
        return Ok(Run::Caught);
    };
    if output.returncode != 0 {
        return Ok(Run::Caught);
    }
    Ok(Run::Ok(crate::pathlib::universal_newlines(stdout)))
}

// ------------------------------------------------------------------ the environment

/// The module constants of `version.py` and the inputs its functions read.
pub struct VersionEnv<'a> {
    /// The file operations and `os.getcwd()`.
    pub fs: Fs,
    /// `DIR_PACKAGE_ROOT`: `Path(__file__).resolve().parent.parent`.
    pub package_root: PyPath,
    /// `VERSION_DATE_FILE`: `Path(__file__).parent / "_version_date.py"`.
    pub version_date_file: PyPath,
    /// `EXCLUDED_FILES`: `{VERSION_DATE_FILE}`.
    pub excluded_files: Vec<PyPath>,
    /// `IS_GITHUB_ACTIONS`: the variable `GITHUB_ACTIONS` is `"true"`.
    pub is_github_actions: bool,
    /// `VERSION_BASE` ([`VERSION_BASE`] in the reference).
    pub version_base: String,
    /// `git`.
    pub git: &'a dyn Git,
    /// `datetime.now(tz=timezone.utc)`: the wall time in UTC.
    pub now: &'a dyn Fn() -> Naive,
}

impl<'a> VersionEnv<'a> {
    /// The constants as the module computes them from the path of `version.py` and the
    /// variable `GITHUB_ACTIONS`.
    ///
    /// # Errors
    ///
    /// The errors of [`Fs::realpath`].
    pub fn of_module(
        fs: Fs,
        version_py: &PyPath,
        github_actions: Option<&str>,
        git: &'a dyn Git,
        now: &'a dyn Fn() -> Naive,
    ) -> PyResult<Self> {
        let package_root = fs.realpath(version_py)?.parent().parent();
        let version_date_file = version_py.parent().join("_version_date.py");
        Ok(Self {
            fs,
            package_root,
            excluded_files: vec![version_date_file.clone()],
            version_date_file,
            is_github_actions: github_actions == Some("true"),
            version_base: VERSION_BASE.to_owned(),
            git,
            now,
        })
    }
}

/// `datetime.fromtimestamp(int(ts), tz=timezone.utc)`.
fn from_timestamp(ts: &str) -> PyResult<DateTime> {
    let value = pystr::int(ts)?;
    let Some(seconds) = value.to_i64() else {
        return Err(PyError::overflow(
            "timestamp out of range for platform time_t",
        ));
    };
    Ok(utc_datetime(utc_from_timestamp(Num::Int(seconds))?))
}

/// `newest_commit_or_dirty_datetime(files)`.
///
/// Off GitHub: the clock if `git status --porcelain -- <files>` prints anything but
/// white space, else the time of `git log -1 --format=%ct -- <files>`. Then, or when git
/// fails, the date of the version date file.
///
/// # Errors
///
/// `RuntimeError` when no date is found; what the reference does not catch: the
/// `OSError` of starting git other than "not found" (naming the package folder when
/// changing into it fails, else `git`), the `OverflowError` and `OSError`
/// of a timestamp out of range, the `OSError` of `exists()`, the `UnicodeDecodeError` of
/// the version date file and the `OverflowError` of its date.
pub fn newest_commit_or_dirty_datetime(
    env: &VersionEnv<'_>,
    files: &[PyPath],
) -> PyResult<DateTime> {
    if !env.is_github_actions {
        let cwd = env.fs.os_path(&env.package_root);
        let with_files = |head: &[&str]| -> Vec<OsString> {
            let mut args: Vec<OsString> = head.iter().map(OsString::from).collect();
            args.extend(files.iter().map(|f| f.as_os_str().to_os_string()));
            args
        };
        let status = run_text(
            env.git,
            &with_files(&["git", "status", "--porcelain", "--"]),
            &env.package_root,
            &cwd,
        )?;
        if let Run::Ok(stdout) = status {
            if !pystr::strip(&stdout).is_empty() {
                return Ok(utc_datetime((env.now)()));
            }
            let log = run_text(
                env.git,
                &with_files(&["git", "log", "-1", "--format=%ct", "--"]),
                &env.package_root,
                &cwd,
            )?;
            if let Run::Ok(stdout) = log {
                let ts = pystr::strip(&stdout);
                if !ts.is_empty() {
                    match from_timestamp(ts) {
                        Ok(date) => return Ok(date),
                        Err(e) if e.is_value_error() => {}
                        Err(e) => return Err(e),
                    }
                }
            }
        }
    }
    if env.fs.exists(&env.version_date_file)? {
        let stored = match env.fs.read_text(&env.version_date_file) {
            Ok(content) => parse_version_date_file(&content)?,
            Err(e) if is_os_error(&e) => None,
            Err(e) => return Err(e),
        };
        if let Some(date) = stored {
            return Ok(date);
        }
    }
    Err(PyError::new(
        Kind::RuntimeError,
        "This should not happen - No version date info available",
    ))
}

/// `except OSError` catches it.
fn is_os_error(e: &PyError) -> bool {
    matches!(
        e.kind,
        Kind::OsError
            | Kind::FileNotFoundError
            | Kind::PermissionError
            | Kind::IsADirectoryError
            | Kind::NotADirectoryError
            | Kind::FileExistsError
            | Kind::BlockingIOError
            | Kind::ChildProcessError
            | Kind::BrokenPipeError
            | Kind::ConnectionAbortedError
            | Kind::ConnectionRefusedError
            | Kind::ConnectionResetError
            | Kind::InterruptedError
            | Kind::ProcessLookupError
            | Kind::TimeoutError
    )
}

/// `_version_date_hash()`: the version date and the hash of the package files.
///
/// # Errors
///
/// `ValueError` if the package root does not end with `src/akkudoktoreos`, and the
/// errors of [`hash_tree`] and [`newest_commit_or_dirty_datetime`].
pub fn version_date_hash(env: &VersionEnv<'_>) -> PyResult<(DateTime, String)> {
    let parts = env.package_root.parts();
    let last: Vec<&[u8]> = parts.iter().rev().take(2).rev().copied().collect();
    if last != [&b"src"[..], &b"akkudoktoreos"[..]] {
        return Err(PyError::value(format!(
            "DIR_PACKAGE_ROOT does not end with src/akkudoktoreos: {}",
            env.package_root.text()
        )));
    }
    let (digest, files) = hash_tree(
        &env.fs,
        vec![env.package_root.clone()],
        ALLOWED_SUFFIXES.iter().map(|s| (*s).to_owned()).collect(),
        EXCLUDED_DIR_PATTERNS
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        Some(env.excluded_files.clone()),
    )?;
    let date = newest_commit_or_dirty_datetime(env, &files)?;
    Ok((date, digest))
}

// ------------------------------------------------------------------ package metadata

/// `PathDistribution.read_text(filename)`: the text, or `None` for the errors
/// `FileNotFoundError`, `IsADirectoryError`, `NotADirectoryError` and `PermissionError`.
fn dist_read_text(fs: &Fs, path: &PyPath) -> PyResult<Option<String>> {
    match fs.read_text(path) {
        Ok(text) => Ok(Some(text)),
        Err(e)
            if matches!(
                e.kind,
                Kind::FileNotFoundError
                    | Kind::IsADirectoryError
                    | Kind::NotADirectoryError
                    | Kind::PermissionError
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// The lines of a text with their ends (`\r\n`, `\r` or `\n`), as the feed parser of
/// `email` cuts them.
fn lines_with_ends(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                out.push(&text[start..=i]);
                start = i + 1;
            }
            b'\r' => {
                let end = if bytes.get(i + 1) == Some(&b'\n') {
                    i + 1
                } else {
                    i
                };
                out.push(&text[start..=end]);
                start = end + 1;
                i = end;
            }
            _ => {}
        }
        i += 1;
    }
    if start < bytes.len() {
        out.push(&text[start..]);
    }
    out
}

/// `headerRE` of `email.feedparser`: `^(From |[\041-\071\073-\176]*:|[\t ])`.
fn is_header_line(line: &str) -> bool {
    if line.starts_with("From ") || line.starts_with(['\t', ' ']) {
        return true;
    }
    for c in line.chars() {
        if c == ':' {
            return true;
        }
        if !matches!(u32::from(c), 0x21..=0x39 | 0x3b..=0x7e) {
            return false;
        }
    }
    false
}

/// The headers of `email.message_from_string(text)` (policy `compat32`): the header part
/// of `FeedParser._parsegen` and `_parse_headers`, each value as `header_source_parse`
/// joins it.
fn parse_headers(text: &str) -> Vec<(String, String)> {
    let mut lines: Vec<&str> = Vec::new();
    for line in lines_with_ends(text) {
        if !is_header_line(line) {
            break;
        }
        lines.push(line);
    }
    let mut headers = Vec::new();
    let mut last: Vec<&str> = Vec::new();
    let flush = |last: &mut Vec<&str>, headers: &mut Vec<(String, String)>| {
        if let Some((first, rest)) = last.split_first() {
            let (name, value) = first.split_once(':').unwrap_or((first, ""));
            // `''.join((value, *sourcelines[1:])).lstrip(' \t\r\n')`, then
            // `rstrip('\r\n')`: a value that starts on the next line loses its fold.
            let mut joined = value.to_owned();
            for line in rest {
                joined.push_str(line);
            }
            let value = joined
                .trim_start_matches([' ', '\t', '\r', '\n'])
                .trim_end_matches(['\r', '\n']);
            headers.push((name.to_owned(), value.to_owned()));
        }
        last.clear();
    };
    for line in &lines {
        if line.starts_with([' ', '\t']) {
            if !last.is_empty() {
                last.push(line);
            }
            continue;
        }
        flush(&mut last, &mut headers);
        if line.starts_with("From ") {
            // The unix-from line (the first), a line pushed back into the body (the last,
            // so no header follows) or a misplaced one: none is a header.
            continue;
        }
        let i = line.find(':').unwrap_or(0);
        if i == 0 {
            continue;
        }
        last.push(line);
    }
    flush(&mut last, &mut headers);
    headers
}

/// `textwrap.dedent(text)`.
fn dedent(text: &str) -> String {
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            if !line.is_empty() && line.chars().all(|c| c == ' ' || c == '\t') {
                String::new()
            } else {
                line.to_owned()
            }
        })
        .collect();
    let mut margin: Option<String> = None;
    for line in &lines {
        let indent: String = line
            .chars()
            .take_while(|&c| c == ' ' || c == '\t')
            .collect();
        if indent.len() == line.len() {
            continue;
        }
        margin = Some(match margin {
            None => indent,
            Some(m) if indent.starts_with(&m) => m,
            Some(m) if m.starts_with(&indent) => indent,
            Some(m) => {
                let common = m
                    .chars()
                    .zip(indent.chars())
                    .take_while(|(x, y)| x == y)
                    .count();
                m[..common].to_owned()
            }
        });
    }
    match margin {
        Some(m) if !m.is_empty() => lines
            .iter()
            .map(|line| line.strip_prefix(m.as_str()).unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => lines.join("\n"),
    }
}

/// `redent` of `importlib.metadata._adapters.Message`.
fn redent(value: &str) -> String {
    if value.is_empty() || !value.contains('\n') {
        return value.to_owned();
    }
    dedent(&format!("        {value}"))
}

/// `Distribution.at(path).version`: the first `Version` header of `METADATA`, else
/// `PKG-INFO`, else of the path itself; `None` if there is none.
///
/// # Errors
///
/// What `read_text` does not suppress: other `OSError`s and `UnicodeDecodeError`.
pub fn distribution_version(fs: &Fs, path: &PyPath) -> PyResult<Option<String>> {
    let mut text = String::new();
    for name in [&b"METADATA"[..], b"PKG-INFO", b""] {
        if let Some(found) = dist_read_text(fs, &path.join(name))?
            && !found.is_empty()
        {
            text = found;
            break;
        }
    }
    Ok(parse_headers(&text)
        .into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("version"))
        .map(|(_, value)| redent(&value)))
}

/// Whether a name matches the glob pattern `akkudoktor_eos-*.dist-info`.
fn is_wheel_metadata(name: &[u8]) -> bool {
    let (head, tail) = (&b"akkudoktor_eos-"[..], &b".dist-info"[..]);
    name.len() >= head.len() + tail.len() && name.starts_with(head) && name.ends_with(tail)
}

/// `_version_calculate()`: the version of wheel or sdist metadata next to the package,
/// else `VERSION_BASE` with the date digits and the hash digits for a development base.
/// `None` where the metadata has no `Version` (the reference then holds `None`).
///
/// # Errors
///
/// The errors of [`distribution_version`], `is_file()`, [`version_date_hash`], and
/// `IndexError` for a package root with fewer than two parents.
pub fn version_calculate(env: &VersionEnv<'_>) -> PyResult<Option<String>> {
    let parent = env.package_root.parent();
    if let Ok(entries) = env.fs.scandir(&parent)
        && let Some((name, _)) = entries.iter().find(|(name, _)| is_wheel_metadata(name))
    {
        return distribution_version(&env.fs, &parent.join(name));
    }
    let parents = env.package_root.parents();
    let source_root = parents.get(1).ok_or_else(|| parents_index_error(1))?;
    if env.fs.is_file(&source_root.join("PKG-INFO"))? {
        return distribution_version(&env.fs, source_root);
    }
    if env.version_base.ends_with(".dev") {
        let (version_date, version_hash) = version_date_hash(env)?;
        let digits = hash_digits(&version_hash);
        let date_digits = version_date_digits(&version_date)?;
        Ok(Some(format!("{}{date_digits}{digits}", env.version_base)))
    } else {
        Ok(Some(env.version_base.clone()))
    }
}

/// `str(int(hexdigest, 16) % 10**8).zfill(8)`.
fn hash_digits(hexdigest: &str) -> String {
    let modulus = 10u128.pow(VERSION_DEV_HASH_PRECISION as u32);
    let mut rest: u128 = 0;
    for c in hexdigest.chars() {
        let digit = u128::from(c.to_digit(16).unwrap_or(0));
        rest = (rest * 16 + digit) % modulus;
    }
    format!("{rest:0width$}", width = VERSION_DEV_HASH_PRECISION)
}

/// `__version__`: `EOS_BUILD_VERSION` if it is a full version, else `_version_calculate()`.
///
/// # Errors
///
/// The errors of `calculate`.
pub fn module_version(
    build_version: Option<&str>,
    calculate: impl FnOnce() -> PyResult<Option<String>>,
) -> PyResult<Option<String>> {
    let build = build_version.unwrap_or("");
    if build_version_accepted(build)? {
        Ok(Some(build.to_owned()))
    } else {
        calculate()
    }
}

/// `re.fullmatch(r"\d+\.\d+\.\d+(?:rc[1-9]\d*)?(?:\.dev\d+)?", value)` (Python's `\d`).
///
/// # Errors
///
/// None for this constant pattern; the type is that of [`pyre::full`].
pub fn build_version_accepted(value: &str) -> PyResult<bool> {
    Ok(pyre::full(r"\d+\.\d+\.\d+(?:rc[1-9]\d*)?(?:\.dev\d+)?", false, false)?.is_match(value))
}

/// `version()`: the parts of the version string, in the order of the dict of the
/// reference (`base`, `rc` if there is one, `date`, `hash`, `version`).
///
/// # Errors
///
/// `ValueError: Invalid version format: ...`, and `TypeError` for `None`.
pub fn version(version_string: Option<&str>) -> PyResult<Vec<(&'static str, Option<String>)>> {
    let Some(text) = version_string else {
        return Err(PyError::type_error(
            "expected string or bytes-like object, got 'NoneType'",
        ));
    };
    let pattern = pyre::match_start(
        r"(?P<base>\d+\.\d+\.\d+)(?P<rc>rc[1-9]\d*)?(?:\.dev(?P<date>\d{8})(?P<hash>[a-f0-9]+)?)?$",
        false,
        false,
    )?;
    let Some(caps) = pattern.captures(text) else {
        return Err(PyError::value(format!("Invalid version format: {text}")));
    };
    let group = |name: &str| caps.name(name).map(|m| m.as_str().to_owned());
    let mut info = vec![("base", group("base"))];
    if let Some(rc) = group("rc") {
        info.push(("rc", Some(rc)));
    }
    info.push(("date", group("date")));
    info.push(("hash", group("hash")));
    info.push(("version", Some(text.to_owned())));
    Ok(info)
}
