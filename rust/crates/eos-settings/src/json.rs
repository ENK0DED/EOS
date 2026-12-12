//! `pydantic_settings/sources/providers/json.py:JsonConfigSettingsSource` with the file
//! handling of `sources/base.py:ConfigFileSourceMixin`: all files are checked with
//! `Path.is_file()` first, then those that exist are read as UTF-8 text (universal
//! newlines), decoded with `json.loads` and merged with `dict.update`; the result is the
//! init values of an `InitSettingsSource`.
//!
//! The files are paths the caller names; a relative path counts from `cwd`, a leading `~`
//! takes `HOME` of the given environment.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eos_pydantic::ext::PathObject;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::value::{Dict, Value};

use crate::base::InitSettingsSource;
use crate::config::SettingsConfig;
use crate::deep::Deep;
use crate::exceptions::{Error, PyError};
use crate::pyjson;

/// The `json_file=` argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonFiles {
    /// Not given (`DEFAULT_PATH`): `json_file` of the config.
    FromConfig,
    /// `None`: no file.
    Nothing,
    /// One path or a list of paths.
    Files(Vec<String>),
}

/// `JsonConfigSettingsSource`.
#[derive(Debug, Clone)]
pub struct JsonConfigSettingsSource {
    /// `self.json_data`: the merged content of the files.
    pub json_data: Dict,
    /// The init source over it.
    pub init: InitSettingsSource,
}

impl JsonConfigSettingsSource {
    /// `JsonConfigSettingsSource(settings_cls, json_file=..., json_file_encoding=None)`.
    ///
    /// # Errors
    ///
    /// The `OSError` of `Path.is_file()` other than "not there" (`PermissionError`,
    /// `[Errno 36] File name too long`), before any file is read; what reading a file
    /// raises: `UnicodeDecodeError`, `PermissionError`, `JSONDecodeError`,
    /// `RecursionError`; the errors of `dict.update` for a file whose
    /// JSON is no object; `AttributeError` of a key that is no `str` in a case-insensitive
    /// class; a not ported encoding or home directory.
    pub fn new(
        class: &Arc<ModelClass>,
        config: &SettingsConfig,
        json_file: &JsonFiles,
        environ: &[(String, String)],
        cwd: &Path,
    ) -> Result<Self, Error> {
        let files = match json_file {
            JsonFiles::FromConfig => config.json_file.clone().unwrap_or_default(),
            JsonFiles::Nothing => Vec::new(),
            JsonFiles::Files(files) => files.clone(),
        };
        // `_existing_files`: every name is expanded and checked before the first read.
        let mut existing: Vec<(PathBuf, String)> = Vec::new();
        for file in &files {
            let path = expanduser(&PathObject::new(file, true).text, environ)?;
            let on_disk = cwd.join(&path);
            if crate::fs::is_file(&on_disk, OsStr::new(&path))? {
                existing.push((on_disk, path));
            }
        }
        let mut vars = Dict::new();
        for (on_disk, path) in existing {
            let data = read_encoded(&on_disk, &path, config.json_file_encoding.as_deref())?;
            dict_update(&mut vars, data)?;
        }
        let init = InitSettingsSource::new(
            class,
            config.case_sensitive,
            &vars,
            config.nested_model_default_partial_update,
        )?;
        Ok(Self {
            json_data: vars,
            init,
        })
    }

    /// `source()`.
    ///
    /// # Errors
    ///
    /// `PydanticSerializationError` of the dump with `nested_model_default_partial_update`.
    pub fn call(&self) -> Result<Deep<Dict>, Error> {
        self.init.call()
    }
}

/// `Path.expanduser()` of pathlib 3.13 with `HOME` of the environment; the password
/// database (`~user`, or no `HOME`) is not ported.
///
/// # Errors
///
/// `NotPorted` where Python asks the password database.
pub fn expanduser(path: &str, environ: &[(String, String)]) -> Result<String, Error> {
    let first = path.split('/').next().unwrap_or("");
    if path.starts_with('/') || !first.starts_with('~') {
        return Ok(path.to_owned());
    }
    if first != "~" {
        return Err(Error::NotPorted("Path.expanduser of ~user"));
    }
    let Some((_, home)) = environ.iter().find(|(k, _)| k == "HOME") else {
        return Err(Error::NotPorted("Path.expanduser without HOME"));
    };
    let home = home.trim_end_matches('/');
    let home = if home.is_empty() { "/" } else { home };
    if home.starts_with('~') {
        return Err(Error::Py(PyError::new(
            "RuntimeError",
            "Could not determine home directory.",
        )));
    }
    // `self._from_parsed_parts(drv, root, tail + self._tail[1:])`: the parts after `~`
    // join the parsed home folder as components, also below the root (`HOME=/`), and
    // alone where the home folder parses to no parts (`HOME=.`, shown as `.`).
    let home = PathObject::new(home, true).text;
    let rest = path[first.len()..].trim_start_matches('/');
    Ok(if rest.is_empty() {
        home
    } else if home == "." {
        rest.to_owned()
    } else if home.ends_with('/') {
        format!("{home}{rest}")
    } else {
        format!("{home}/{rest}")
    })
}

/// `ConfigFileSourceMixin._read_file` of the JSON source: the text, `{}` for a blank file.
///
/// # Errors
///
/// `PermissionError`, `OSError`, `UnicodeDecodeError`, and what `json.loads` raises.
pub fn read_file(on_disk: &Path, shown: &str) -> Result<Value, Error> {
    read_encoded(on_disk, shown, None)
}

/// [`read_file`] with `json_file_encoding`: `open` opens the file, then looks the encoding
/// up ([`is_utf8_encoding`]), then reads.
fn read_encoded(on_disk: &Path, shown: &str, encoding: Option<&str>) -> Result<Value, Error> {
    use std::io::Read;
    let mut file = std::fs::File::open(on_disk).map_err(|e| os_error(&e, shown))?;
    if let Some(encoding) = encoding
        && !is_utf8_encoding(encoding)?
    {
        return Err(Error::NotPorted("json_file_encoding other than UTF-8"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| os_error(&e, shown))?;
    let text = decode_utf8(&bytes)?;
    let content = universal_newlines(&text);
    if eos_time::pystr::strip(&content).is_empty() {
        return Ok(Value::Dict(Dict::new()));
    }
    Ok(pyjson::loads(&content)?)
}

/// The `OSError` subclass and message of a failed `open` or `write` (`[Errno 13]
/// Permission denied: 'path'`), with the errno of the system call
/// ([`crate::fs::os_error`]).
#[must_use]
pub fn os_error(error: &std::io::Error, path: &str) -> Error {
    crate::fs::os_error(error, OsStr::new(path))
}

/// The names of `encodings/aliases.py` for the codec `utf_8`.
const UTF8_ALIASES: [&str; 6] = ["cp65001", "u8", "utf", "utf8", "utf8_ucs2", "utf8_ucs4"];

/// Whether `codecs.lookup(name)`, which `open(..., encoding=name)` asks, gives the codec
/// `utf-8`: the name in ASCII lower case, normalized as `encodings.normalize_encoding`
/// does (each run of characters other than letters, digits and `.` becomes one `_`, none
/// at the start), then an alias of `encodings.aliases` (also with `.` as `_`) or the
/// module `encodings.utf_8` itself. `false` for another codec or an unknown name.
///
/// # Errors
///
/// `ValueError: embedded null character` for a NUL; `NotPorted` for a name with a
/// character that is not ASCII, where `str.isalnum` of Python decides the separators.
pub fn is_utf8_encoding(name: &str) -> Result<bool, Error> {
    if name.contains('\0') {
        return Err(PyError::new("ValueError", "embedded null character").into());
    }
    if !name.is_ascii() {
        return Err(Error::NotPorted(
            "json_file_encoding with a character that is not ASCII",
        ));
    }
    let mut norm = String::with_capacity(name.len());
    let mut punct = false;
    for c in name.chars().map(|c| c.to_ascii_lowercase()) {
        if c.is_ascii_alphanumeric() || c == '.' {
            if punct && !norm.is_empty() {
                norm.push('_');
            }
            norm.push(c);
            punct = false;
        } else {
            punct = true;
        }
    }
    let aliased = [norm.clone(), norm.replace('.', "_")]
        .into_iter()
        .find(|name| UTF8_ALIASES.contains(&name.as_str()));
    // The first module name that imports decides; an alias of another codec imports that
    // codec, so only an alias of `utf_8` or the name `utf_8` itself gives UTF-8.
    Ok(aliased.is_some() || norm == "utf_8")
}

/// `bytes.decode('utf-8')` with the message of CPython's `UnicodeDecodeError`.
///
/// # Errors
///
/// `UnicodeDecodeError` at the first invalid sequence.
pub fn decode_utf8(bytes: &[u8]) -> Result<String, Error> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.to_owned()),
        Err(error) => {
            let start = error.valid_up_to();
            let (end, reason) = match error.error_len() {
                None => (bytes.len(), "unexpected end of data"),
                Some(n) => {
                    let lead = bytes[start];
                    let reason = if n == 1 && !(0xC2..=0xF4).contains(&lead) {
                        "invalid start byte"
                    } else {
                        "invalid continuation byte"
                    };
                    (start + n, reason)
                }
            };
            let message = if end - start == 1 {
                format!(
                    "'utf-8' codec can't decode byte 0x{:02x} in position {start}: {reason}",
                    bytes[start]
                )
            } else {
                format!(
                    "'utf-8' codec can't decode bytes in position {start}-{}: {reason}",
                    end - 1
                )
            };
            Err(Error::Py(PyError::new("UnicodeDecodeError", message)))
        }
    }
}

/// The newline translation of a text file opened with `newline=None`: `\r\n` and `\r`
/// become `\n`.
#[must_use]
pub fn universal_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// `vars.update(data)` of a dict with what a JSON file holds.
///
/// # Errors
///
/// `TypeError` and `ValueError` of `dict.update` for data that is no dict and no sequence
/// of pairs.
pub fn dict_update(vars: &mut Dict, data: Value) -> Result<(), Error> {
    let chars =
        |text: &str| -> Vec<Value> { text.chars().map(|c| Value::Str(c.to_string())).collect() };
    let items: Vec<Value> = match data {
        Value::Dict(dict) => {
            for (key, value) in dict.into_pairs() {
                vars.insert(key, value);
            }
            return Ok(());
        }
        Value::List(items) => items,
        Value::Str(text) => chars(&text),
        other => {
            return Err(PyError::new(
                "TypeError",
                format!("'{}' object is not iterable", other.type_name()),
            )
            .into());
        }
    };
    for (index, item) in items.into_iter().enumerate() {
        let pair: Vec<Value> = match item {
            Value::List(pair) => pair,
            Value::Str(text) => chars(&text),
            Value::Dict(dict) => dict.into_pairs().into_iter().map(|(key, _)| key).collect(),
            _ => {
                return Err(PyError::new(
                    "TypeError",
                    format!(
                        "cannot convert dictionary update sequence element #{index} to a sequence"
                    ),
                )
                .into());
            }
        };
        if pair.len() != 2 {
            return Err(PyError::new(
                "ValueError",
                format!(
                    "dictionary update sequence element #{index} has length {}; 2 is required",
                    pair.len()
                ),
            )
            .into());
        }
        let mut pair = pair.into_iter();
        let (Some(key), Some(value)) = (pair.next(), pair.next()) else {
            continue;
        };
        if let Value::List(_) | Value::Dict(_) = &key {
            return Err(PyError::new(
                "TypeError",
                format!("unhashable type: '{}'", key.type_name()),
            )
            .into());
        }
        vars.insert(key, value);
    }
    Ok(())
}

/// The path on disk of a path the reference opens relative to its working directory.
#[must_use]
pub fn on_disk(cwd: &Path, path: &str) -> PathBuf {
    cwd.join(path)
}
