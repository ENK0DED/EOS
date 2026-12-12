//! Replays the golden cases of `akkudoktoreos.core.version` (`parity/targets/corever.py`).
//!
//! The recorder builds each tree in a fresh folder, changes into it and passes paths
//! relative to it; here the tree is built the same way and the folder is the working
//! folder of [`Fs`]. Paths in results are relative to the folder, and the folder is
//! written as `<tmp>` in messages, as the recorder writes them.

mod common;

use std::ffi::OsString;
use std::fs;

use common::{Tree, build, byte_list, bytes_value, in_folder, str_list};
use eos_core::pathlib::{Fs, PyPath};
use eos_core::version::{self as ver, SystemGit, VersionEnv};
use eos_parity::{Call, Case, Error, Report, Value};
use eos_time::datetime::{DateTime, DtClass, Naive};
use eos_time::error::{PyError, PyResult};
use eos_time::timedelta::TimeDelta;
use eos_time::tz::{self, Tz};

fn paths(value: &Value) -> Result<Vec<PyPath>, Error> {
    Ok(byte_list(value)?.into_iter().map(PyPath::new).collect())
}

fn relative_error(tree: &Tree, mut e: PyError) -> PyError {
    e.message = tree.relative(&e.message);
    e
}

/// `_iso` of the recorder: `isoformat()` and the repr of the zone, always UTC here.
fn iso(value: &DateTime) -> Result<String, Error> {
    let text = value
        .isoformat('T')
        .map_err(|e| Error::Value(e.to_string()))?;
    if !value.tz.as_ref().is_some_and(|z| z.is(&tz::std_utc())) {
        return Err(Error::Value(format!("{text} is not in timezone.utc")));
    }
    Ok(format!("{text} datetime.timezone.utc"))
}

fn iso_value(value: &PyResult<DateTime>) -> Result<PyResult<Value>, Error> {
    Ok(match value {
        Ok(date) => Ok(Value::from(iso(date)?)),
        Err(e) => Err(e.clone()),
    })
}

/// `_datetime` of the recorder: `[y, m, d, H, M, S, us, offset_us or None]`.
fn datetime(desc: &Value) -> Result<DateTime, Error> {
    let items = desc.as_list()?;
    let f: Vec<i64> = items[..7]
        .iter()
        .map(Value::as_i64)
        .collect::<Result<_, _>>()?;
    let n = Naive::new(f[0], f[1], f[2], f[3], f[4], f[5], f[6])
        .map_err(|e| Error::Value(e.to_string()))?;
    let zone: Option<Tz> = if items[7].is_null() {
        None
    } else {
        let offset = TimeDelta::from_microseconds(i128::from(items[7].as_i64()?))
            .map_err(|e| Error::Value(e.to_string()))?;
        Some(tz::std_timezone(offset, None))
    };
    Ok(DateTime::new(n, 0, zone, DtClass::Stdlib))
}

fn now(desc: &Value) -> Result<Naive, Error> {
    let f: Vec<i64> = desc
        .as_list()?
        .iter()
        .map(Value::as_i64)
        .collect::<Result<_, _>>()?;
    Naive::new(f[0], f[1], f[2], f[3], f[4], f[5], f[6]).map_err(|e| Error::Value(e.to_string()))
}

fn config(fs: &Fs, call: &Call) -> Result<PyResult<ver::HashConfig>, Error> {
    Ok(ver::HashConfig::new(
        fs,
        paths(call.arg("paths")?)?,
        str_list(call.arg("allowed_suffixes")?)?,
        str_list(call.arg("excluded_dir_patterns")?)?,
        paths(call.arg("excluded_files")?)?,
    ))
}

#[test]
fn is_excluded_dir_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/version/is_excluded_dir_each")?.calls {
        let patterns: Vec<Vec<String>> = call
            .arg("patterns")?
            .as_list()?
            .iter()
            .map(str_list)
            .collect::<Result<_, _>>()?;
        let mut rows = Vec::new();
        for name in str_list(call.arg("names")?)? {
            let path = PyPath::new(name.as_bytes());
            let row: Vec<Value> = patterns
                .iter()
                .map(|p| Value::Bool(ver::is_excluded_dir(&path, p)))
                .collect();
            rows.push(Value::List(row));
        }
        report.add(call.compare_result(Value::List(rows)));
    }
    report.finish();
    Ok(())
}

#[test]
fn hash_config_tree() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/version/hash_config_tree")?.calls {
        let tree = build(call.arg("tree")?)?;
        let fs = Fs::new(&tree.root);
        let outcome = in_folder(&tree.root, || config(&fs, call))??.map(|c| {
            let mut suffixes = c.allowed_suffixes.clone();
            suffixes.sort();
            let mut patterns = c.excluded_dir_patterns.clone();
            patterns.sort();
            let excluded = eos_core::pathlib::sorted(c.excluded_files.clone());
            Value::map([
                (
                    "paths",
                    bytes_value(c.paths.iter().map(|p| p.as_bytes().to_vec())),
                ),
                ("allowed_suffixes", Value::list(suffixes)),
                ("excluded_dir_patterns", Value::list(patterns)),
                (
                    "excluded_files",
                    bytes_value(excluded.iter().map(|p| tree.rel(p.as_bytes()))),
                ),
            ])
        });
        report.add(call.compare_outcome(outcome.map_err(|e| relative_error(&tree, e))));
    }
    report.finish();
    Ok(())
}

#[test]
fn collect_files_tree() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/version/collect_files_tree")?.calls {
        let tree = build(call.arg("tree")?)?;
        let fs = Fs::new(&tree.root);
        let outcome = in_folder(&tree.root, || {
            Ok::<_, Error>(config(&fs, call)?.and_then(|c| ver::collect_files(&fs, &c)))
        })??
        .map(|files| bytes_value(files.iter().map(|p| tree.rel(p.as_bytes()))));
        report.add(call.compare_outcome(outcome.map_err(|e| relative_error(&tree, e))));
    }
    report.finish();
    Ok(())
}

#[test]
fn hash_files_tree() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/version/hash_files_tree")?.calls {
        let tree = build(call.arg("tree")?)?;
        let fs = Fs::new(&tree.root);
        let files = paths(call.arg("files")?)?;
        let outcome = in_folder(&tree.root, || ver::hash_files(&fs, &files))?.map(Value::from);
        report.add(call.compare_outcome(outcome.map_err(|e| relative_error(&tree, e))));
    }
    report.finish();
    Ok(())
}

#[test]
fn hash_tree_tree() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/version/hash_tree_tree")?.calls {
        let tree = build(call.arg("tree")?)?;
        let fs = Fs::new(&tree.root);
        let excluded = call.arg("excluded_files")?;
        let excluded = if excluded.is_null() {
            None
        } else {
            Some(paths(excluded)?)
        };
        let (roots, suffixes) = (
            paths(call.arg("paths")?)?,
            str_list(call.arg("allowed_suffixes")?)?,
        );
        let patterns = str_list(call.arg("excluded_dir_patterns")?)?;
        let outcome = in_folder(&tree.root, || {
            ver::hash_tree(&fs, roots, suffixes, patterns, excluded)
        })?
        .map(|(digest, files)| {
            Value::list([
                Value::from(digest),
                bytes_value(files.iter().map(|p| tree.rel(p.as_bytes()))),
            ])
        });
        report.add(call.compare_outcome(outcome.map_err(|e| relative_error(&tree, e))));
    }
    report.finish();
    Ok(())
}

#[test]
fn version_date_functions() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/version/version_date_utc_of")?.calls {
        let date = datetime(call.arg("version_date")?)?;
        report.add(call.compare_outcome(iso_value(&ver::version_date_utc(&date))?));
    }
    for call in &Case::load("core/version/version_date_digits_of")?.calls {
        let date = datetime(call.arg("version_date")?)?;
        report.add(call.compare_outcome(ver::version_date_digits(&date).map(Value::from)));
    }
    for call in &Case::load("core/version/format_version_date_file_of")?.calls {
        let date = datetime(call.arg("version_date")?)?;
        report.add(call.compare_outcome(ver::format_version_date_file(&date).map(Value::from)));
    }
    for call in &Case::load("core/version/parse_version_date_file_of")?.calls {
        let outcome = match ver::parse_version_date_file(call.arg("content")?.as_str()?) {
            Ok(Some(date)) => Ok(Value::from(iso(&date)?)),
            Ok(None) => Ok(Value::Null),
            Err(e) => Err(e),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// The entries of the fake git (`_git_tree` of the recorder).
fn git_tree(git: &Value) -> Result<Vec<Value>, Error> {
    let entry = |kind: &str, path: &str, data: Option<Vec<u8>>| {
        let mut entries = vec![
            ("kind", Value::from(kind)),
            ("path", Value::Bytes(path.as_bytes().to_vec())),
        ];
        if let Some(data) = data {
            entries.push(("data", Value::Bytes(data)));
        }
        Value::map(entries)
    };
    let mut out = vec![entry("dir", "bin", None)];
    if git.is_null() {
        return Ok(out);
    }
    let map = git.as_map()?;
    if map.get("broken").is_some() {
        out.push(entry("file", "bin/git", Some(b"#!/bin/sh\n".to_vec())));
        return Ok(out);
    }
    out.push(entry("git", "bin/git", None));
    for command in ["status", "log"] {
        if let Some(answer) = map.get(command) {
            let answer = answer.as_list()?;
            let code = answer[0].as_i64()?.to_string().into_bytes();
            out.push(entry("file", &format!("bin/{command}.code"), Some(code)));
            out.push(entry(
                "file",
                &format!("bin/{command}.out"),
                Some(answer[1].as_bytes()?.to_vec()),
            ));
            out.push(entry(
                "file",
                &format!("bin/{command}.err"),
                Some(answer[2].as_bytes()?.to_vec()),
            ));
        }
    }
    Ok(out)
}

/// The package of a call: its tree and the fake git, the constants of the module.
fn package(call: &Call) -> Result<Tree, Error> {
    let mut entries = call.arg("tree")?.as_list()?.to_vec();
    entries.extend(git_tree(call.arg("git")?)?);
    build(&Value::List(entries))
}

/// `_calls` of the recorder: the argument lists the fake git got.
fn git_calls(tree: &Tree) -> Value {
    let raw = fs::read(tree.root.join("bin/calls")).unwrap_or_default();
    let calls = raw
        .split(|&b| b == 2)
        .filter(|c| !c.is_empty())
        .map(|call| {
            let args = call.split(|&b| b == 1).filter(|_| true).collect::<Vec<_>>();
            bytes_value(args[..args.len() - 1].iter().map(|a| tree.rel(a)))
        });
    Value::List(calls.collect())
}

fn with_env<T>(
    call: &Call,
    tree: &Tree,
    version_base: &str,
    run: impl FnOnce(&VersionEnv<'_>) -> T,
) -> Result<T, Error> {
    let fs = Fs::new(&tree.root);
    let package_root = PyPath::new(
        tree.root
            .join(std::ffi::OsStr::new(
                std::str::from_utf8(call.arg("package_root")?.as_bytes()?)
                    .map_err(|e| Error::Value(e.to_string()))?,
            ))
            .as_os_str()
            .as_encoded_bytes(),
    );
    let date_file = package_root.join("core").join("_version_date.py");
    let clock = now(call.arg("now")?)?;
    let git = SystemGit {
        program: OsString::from(tree.root.join("bin/git")),
    };
    let now_fn = move || clock;
    let env = VersionEnv {
        package_root: fs
            .realpath(&package_root)
            .map_err(|e| Error::Value(e.to_string()))?,
        fs,
        version_date_file: date_file.clone(),
        excluded_files: vec![date_file],
        is_github_actions: call.arg("is_github_actions")?.as_bool()?,
        version_base: version_base.to_owned(),
        git: &git,
        now: &now_fn,
    };
    Ok(run(&env))
}

#[test]
fn newest_commit_or_dirty_datetime_tree() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/version/newest_commit_or_dirty_datetime_tree")?.calls {
        let tree = package(call)?;
        let files: Vec<PyPath> = byte_list(call.arg("files")?)?
            .iter()
            .map(|f| PyPath::new(tree.root.as_os_str().as_encoded_bytes()).join(f))
            .collect();
        let result = with_env(call, &tree, ver::VERSION_BASE, |env| {
            ver::newest_commit_or_dirty_datetime(env, &files)
        })?;
        let outcome = match iso_value(&result)? {
            Ok(date) => Ok(Value::list([date, git_calls(&tree)])),
            Err(e) => Err(relative_error(&tree, e)),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// `_long_folder` of the recorder: a folder below the root whose absolute path has
/// `length` bytes, in names of at most 199 bytes.
fn long_folder(root: &std::path::Path, length: usize) -> Result<std::path::PathBuf, Error> {
    let mut remaining = length
        .checked_sub(root.as_os_str().len() + 1)
        .ok_or_else(|| Error::Value("the root is longer than the folder".into()))?;
    let mut folder = root.to_path_buf();
    while remaining > 200 {
        folder.push("d".repeat(199));
        remaining -= 200;
    }
    folder.push("d".repeat(remaining));
    Ok(folder)
}

#[test]
fn newest_commit_or_dirty_datetime_long_root() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/version/newest_commit_or_dirty_datetime_long_root")?.calls {
        let tree = build(&Value::List(git_tree(call.arg("git")?)?))?;
        let folder = long_folder(&tree.root, call.arg("length")?.as_usize()?)?;
        fs::create_dir_all(&folder).map_err(|e| Error::Value(e.to_string()))?;
        let package_root = PyPath::new(folder.as_os_str().as_encoded_bytes());
        let date_file = package_root.join("core").join("_version_date.py");
        let clock = now(call.arg("now")?)?;
        let now_fn = move || clock;
        let git = SystemGit {
            program: OsString::from(tree.root.join("bin/git")),
        };
        let env = VersionEnv {
            package_root,
            fs: Fs::new(&tree.root),
            version_date_file: date_file,
            excluded_files: Vec::new(),
            is_github_actions: false,
            version_base: ver::VERSION_BASE.to_owned(),
            git: &git,
            now: &now_fn,
        };
        let result = ver::newest_commit_or_dirty_datetime(&env, &[]);
        let outcome = match iso_value(&result)? {
            Ok(date) => Ok(Value::list([date, git_calls(&tree)])),
            Err(e) => Err(relative_error(&tree, e)),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// A git that counts its calls and fails to start, as `Command` fails on a NUL.
struct CountingGit(std::cell::Cell<usize>);

impl ver::Git for CountingGit {
    fn run(
        &self,
        _args: &[OsString],
        _cwd: &std::path::Path,
    ) -> Result<ver::GitOutput, ver::StartError> {
        self.0.set(self.0.get() + 1);
        Err(ver::StartError::Program(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "nul byte found in provided data",
        )))
    }
}

/// A NUL in the package folder (the working folder of git) is the `ValueError` the
/// reference catches before anything starts; with no version date file, Python 3.13
/// then raises `RuntimeError("This should not happen - No version date info
/// available")` (`DIR_PACKAGE_ROOT = Path("<folder>/a\x00b")`, `VERSION_DATE_FILE` below
/// it). The recorder cannot give such a root: it resolves the folder first.
#[test]
fn a_nul_in_the_package_root_starts_no_git() {
    let tree = build(&Value::List(Vec::new())).expect("a folder");
    let package_root = PyPath::new(tree.root.as_os_str().as_encoded_bytes()).join(&b"a\x00b"[..]);
    let date_file = package_root.join("core").join("_version_date.py");
    let git = CountingGit(std::cell::Cell::new(0));
    let clock = Naive::new(2026, 12, 12, 0, 0, 0, 0).expect("a date");
    let now_fn = move || clock;
    let env = VersionEnv {
        package_root,
        fs: Fs::new(&tree.root),
        version_date_file: date_file,
        excluded_files: Vec::new(),
        is_github_actions: false,
        version_base: ver::VERSION_BASE.to_owned(),
        git: &git,
        now: &now_fn,
    };
    let error = ver::newest_commit_or_dirty_datetime(&env, &[]).expect_err("no date");
    assert_eq!(
        (error.kind.name(), error.message.as_str()),
        (
            "RuntimeError",
            "This should not happen - No version date info available"
        )
    );
    assert_eq!(git.0.get(), 0, "git was started");
}

#[test]
fn version_date_hash_tree() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/version/version_date_hash_tree")?.calls {
        let tree = package(call)?;
        let result = with_env(call, &tree, ver::VERSION_BASE, ver::version_date_hash)?;
        let outcome = match result {
            Ok((date, digest)) => Ok(Value::list([
                Value::from(iso(&date)?),
                Value::from(digest),
                git_calls(&tree),
            ])),
            Err(e) => Err(relative_error(&tree, e)),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn version_calculate_tree() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/version/version_calculate_tree")?.calls {
        let tree = package(call)?;
        let base = call.arg("version_base")?.as_str()?.to_owned();
        let result = with_env(call, &tree, &base, ver::version_calculate)?;
        let outcome = match result {
            Ok(version) => Ok(Value::list([
                version.map_or(Value::Null, Value::from),
                git_calls(&tree),
            ])),
            Err(e) => Err(relative_error(&tree, e)),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn version_of() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/version/version_of")?.calls {
        let text = call.arg("version_string")?;
        let text = if text.is_null() {
            None
        } else {
            Some(text.as_str()?)
        };
        let outcome = ver::version(text).map(|info| {
            Value::map(
                info.into_iter()
                    .map(|(k, v)| (k, v.map_or(Value::Null, Value::from))),
            )
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn module_version_accepts() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/version/module_version_accepts")?.calls {
        let value = call.arg("build_version")?.as_str()?;
        let version = ver::module_version(Some(value), || Ok(Some("computed".to_owned())));
        let accepted = version.map(|v| Value::Bool(v.as_deref() == Some(value)));
        report.add(call.compare_outcome(accepted));
    }
    report.finish();
    Ok(())
}
