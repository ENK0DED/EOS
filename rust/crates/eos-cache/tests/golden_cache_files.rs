//! Replays the golden cases of the file store of `akkudoktoreos.core.cache`
//! (`parity/targets/corecache.py`, `run_file_script`).
//!
//! Each call is a script of operations on a fresh process ([`Registry`]) with a
//! temporary folder: the configuration's `cache.path()` is `{dir}/cache` (or as the
//! script says), `tempfile.tempdir` is `{dir}/tmp`, the clock is frozen until an `at`
//! operation moves it. Texts are compared with the folder as `{dir}` and the random
//! names of temporary files as `{tmpN}` in the order they appear, as the recorder writes
//! them.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eos_cache::cache_in_file::{
    CacheInFile, Control, Function, KeyContextFn, Options, ParamKind, Parameter, Signature,
    cache_key_arguments,
};
use eos_cache::coreabc::{ConfigInit, Handle, Registry, Singleton};
use eos_cache::filestore::{
    self, CacheFileStore, CreateOptions, Filter, Validity, register_cache_path, set_tempdir,
};
use eos_cache::pyfile::{self, Data, PyFile};
use eos_coremodel::error::PyError;
use eos_parity::{Case, Error, Map, Report, Value};
use eos_pydantic::value::{Dict, Int, Value as Py};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::datetimeutil::Input;
use eos_time::tzdb::TzSource;

/// `FILE_NOW` of the recorder.
const FILE_NOW: i64 = 1_718_446_830_123_456;

fn bad(message: impl Into<String>) -> Error {
    Error::Value(message.into())
}

/// The stand-in configuration (`coreabc._config_eos`).
struct StandInConfig;

impl Singleton for StandInConfig {
    fn class_name() -> &'static str {
        "ConfigEOS"
    }
    fn blank() -> Self {
        Self
    }
}

/// A folder of its own below the system's temporary folder, removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Result<Self, Error> {
        static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("eos-cache-files-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("tmp")).map_err(|e| bad(e.to_string()))?;
        Ok(Self(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = chmod_all(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn chmod_all(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut stack = vec![path.to_path_buf()];
    while let Some(folder) = stack.pop() {
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700))?;
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    Ok(())
}

struct Script {
    registry: Arc<Registry>,
    folder: Folder,
    config: Arc<Mutex<String>>,
    files: Vec<Arc<PyFile>>,
    names: Vec<String>,
    now: i64,
    base: Context,
    cached: Vec<(String, CacheInFile)>,
    calls: usize,
    context: Arc<Mutex<Py>>,
}

fn is_name_char(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'
}

impl Script {
    fn new(config: &str) -> Result<Self, Error> {
        let registry = Arc::new(Registry::new());
        let folder = Folder::new()?;
        let mode = Arc::new(Mutex::new(config.to_owned()));
        if config != "absent" {
            registry.register_config::<StandInConfig>(Arc::new(|_| Ok(Arc::new(()) as Handle)));
            registry
                .get_config(&ConfigInit::Bool(true))
                .map_err(|e| bad(format!("{e:?}")))?;
        }
        let (root, shared) = (folder.0.clone(), mode.clone());
        register_cache_path(
            &registry,
            Arc::new(move |_| {
                let mode = shared.lock().map(|m| m.clone()).unwrap_or_default();
                match mode.as_str() {
                    "path" => Ok(Some(root.join("cache"))),
                    "under_file" => Ok(Some(root.join("blocker").join("cache"))),
                    "none" => Ok(None),
                    _ => Err(eos_time::error::PyError::new(
                        eos_time::error::Kind::RuntimeError,
                        "cache path failed",
                    )),
                }
            }),
        );
        set_tempdir(&registry, Some(folder.0.join("tmp")));
        registry.take_logs();
        Ok(Self {
            registry,
            folder,
            config: mode,
            files: Vec::new(),
            names: Vec::new(),
            now: FILE_NOW,
            base: Context::new(
                TzSource::Bundled,
                Environ::tz("UTC"),
                Clock::Frozen(FILE_NOW),
            ),
            cached: Vec::new(),
            calls: 0,
            context: Arc::new(Mutex::new(Py::Str("a".to_owned()))),
        })
    }

    /// The recorder's `text`: the folder as `{dir}`, temporary names as `{tmpN}`.
    fn text(&mut self, value: &str) -> String {
        let folder = self.folder.0.to_string_lossy().into_owned();
        let value = value.replace(&folder, "{dir}");
        let bytes = value.as_bytes();
        let mut out = String::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i..].starts_with(b"tmp")
                && bytes.len() >= i + 11
                && bytes[i + 3..i + 11].iter().all(|b| is_name_char(*b))
            {
                let name = value[i..i + 11].to_owned();
                let n = match self.names.iter().position(|known| *known == name) {
                    Some(n) => n,
                    None => {
                        self.names.push(name);
                        self.names.len() - 1
                    }
                };
                out.push_str(&format!("{{tmp{n}}}"));
                i += 11;
            } else {
                let c = value[i..].chars().next().unwrap_or('\0');
                out.push(c);
                i += c.len_utf8();
            }
        }
        out
    }

    fn number(&mut self, file: &Arc<PyFile>) -> i64 {
        let n = match self.files.iter().position(|f| Arc::ptr_eq(f, file)) {
            Some(n) => n,
            None => {
                self.files.push(file.clone());
                self.files.len() - 1
            }
        };
        i64::try_from(n).unwrap_or(-1)
    }

    fn file_value(&mut self, file: &Arc<PyFile>) -> Value {
        let n = self.number(file);
        let name = file.name_text().map(|n| self.text(&n));
        Value::map([
            ("file", Value::Int(n)),
            (
                "name",
                name.map_or(Value::Null, |n| Value::from(n.as_str())),
            ),
            (
                "mode",
                file.mode().map_or(Value::Null, |m| Value::from(m.as_str())),
            ),
        ])
    }

    fn encode(&mut self, value: &Py) -> Result<Value, Error> {
        Ok(match value {
            Py::None => Value::Null,
            Py::Bool(b) => Value::Bool(*b),
            Py::Int(Int::Small(i)) => Value::Int(*i),
            Py::Float(f) => Value::Float(*f),
            Py::Str(s) => {
                let text = self.text(s);
                Value::from(text.as_str())
            }
            Py::List(items) => Value::List(
                items
                    .iter()
                    .map(|item| self.encode(item))
                    .collect::<Result<_, _>>()?,
            ),
            Py::Dict(dict) => {
                let mut entries = Vec::new();
                for (key, item) in dict.iter() {
                    let key = self.text(&key.try_str().unwrap_or_default());
                    entries.push((key, self.encode(item)?));
                }
                Value::Map(entries.into_iter().collect::<Map>())
            }
            other => return Err(bad(format!("cannot encode {other:?}"))),
        })
    }

    fn data(&mut self, data: &Data) -> Value {
        match data {
            Data::Bytes(b) => Value::map([("hex", Value::from(hex(b).as_str()))]),
            Data::Text(t) => {
                let text = self.text(t);
                Value::from(text.as_str())
            }
        }
    }

    fn disk(&mut self) -> Result<Value, Error> {
        let root = self.folder.0.clone();
        let mut found = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(folder) = stack.pop() {
            for entry in std::fs::read_dir(&folder).map_err(|e| bad(e.to_string()))? {
                let path = entry.map_err(|e| bad(e.to_string()))?.path();
                if path.is_dir() {
                    stack.push(path.clone());
                }
                found.push(path);
            }
        }
        found.sort();
        let mut entries: Vec<(String, String, String, bool)> = Vec::new();
        for path in found {
            let relative = path
                .strip_prefix(&root)
                .map_err(|e| bad(e.to_string()))?
                .to_string_lossy()
                .into_owned();
            let relative = self.text(&relative);
            if path.is_dir() {
                entries.push((relative, "dir".to_owned(), String::new(), false));
            } else {
                let data = std::fs::read(&path).map_err(|e| bad(e.to_string()))?;
                match String::from_utf8(data) {
                    Ok(text) => {
                        let text = self.text(&text);
                        entries.push((relative, "text".to_owned(), text, true));
                    }
                    Err(e) => entries.push((relative, "bytes".to_owned(), hex(e.as_bytes()), true)),
                }
            }
        }
        entries.sort();
        Ok(Value::List(
            entries
                .into_iter()
                .map(|(relative, kind, content, has)| {
                    let mut items =
                        vec![Value::from(relative.as_str()), Value::from(kind.as_str())];
                    if has {
                        items.push(Value::from(content.as_str()));
                    }
                    Value::List(items)
                })
                .collect(),
        ))
    }

    fn sizes(&mut self) -> Result<Value, Error> {
        let root = self.folder.0.clone();
        let mut found = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(folder) = stack.pop() {
            for entry in std::fs::read_dir(&folder).map_err(|e| bad(e.to_string()))? {
                let path = entry.map_err(|e| bad(e.to_string()))?.path();
                let meta = std::fs::metadata(&path).map_err(|e| bad(e.to_string()))?;
                if meta.is_dir() {
                    stack.push(path);
                } else {
                    let relative = path
                        .strip_prefix(&root)
                        .map_err(|e| bad(e.to_string()))?
                        .to_string_lossy()
                        .into_owned();
                    found.push((relative, meta.len()));
                }
            }
        }
        found.sort();
        let mut out = Vec::new();
        for (relative, size) in found {
            let relative = self.text(&relative);
            out.push((relative, size));
        }
        out.sort();
        Ok(Value::List(
            out.into_iter()
                .map(|(relative, size)| {
                    Value::list([
                        Value::from(relative.as_str()),
                        Value::Int(i64::try_from(size).unwrap_or(-1)),
                    ])
                })
                .collect(),
        ))
    }

    fn file(&self, n: &Value) -> Result<Arc<PyFile>, Error> {
        self.files
            .get(n.as_usize()?)
            .cloned()
            .ok_or_else(|| bad("unknown file"))
    }

    fn operation(&mut self, op: &[Value]) -> Result<Result<Value, PyError>, Error> {
        let r = self.registry.clone();
        let store = || CacheFileStore::new(&r);
        let kind = op[0].as_str()?;
        let key = op
            .get(1)
            .and_then(|v| v.as_str().ok())
            .unwrap_or("")
            .to_owned();
        Ok(match kind {
            "create" => {
                let options = create_options(&op[2])?;
                match store().and_then(|s| s.create(&r, &key, &options)) {
                    Ok(file) => Ok(self.file_value(&file)),
                    Err(e) => Err(e),
                }
            }
            "set" => {
                let spec = op[2].as_map()?;
                let file = if let Some(n) = spec.get("file") {
                    self.file(n)?
                } else if let Some(h) = spec.get("bytes_io") {
                    Arc::new(PyFile::bytes_io(unhex(h.as_str()?)?))
                } else {
                    Arc::new(PyFile::string_io(spec["string_io"].as_str()?))
                };
                self.number(&file);
                let validity = validity(&op[3])?;
                store()
                    .and_then(|s| s.set(&r, &key, file, &validity))
                    .map(|()| Value::Null)
            }
            "get" => {
                let filter = filter(&op[2])?;
                match store().and_then(|s| s.get(&r, &key, &filter)) {
                    Ok(Some(file)) => Ok(self.file_value(&file)),
                    Ok(None) => Ok(Value::Null),
                    Err(e) => Err(e),
                }
            }
            "delete" => {
                let kw = op[2].as_map()?;
                let arg = |name: &str| kw.get(name).map_or(Ok(Input::None), input);
                let (until_date, until_datetime, before) = (
                    arg("until_date")?,
                    arg("until_datetime")?,
                    arg("before_datetime")?,
                );
                store()
                    .and_then(|s| s.delete(&r, &key, &until_date, &until_datetime, &before))
                    .map(|()| Value::Null)
            }
            "clear" => {
                let kw = op[1].as_map()?;
                let clear_all = kw
                    .get("clear_all")
                    .is_some_and(|v| matches!(v, Value::Bool(true)));
                let before = kw.get("before_datetime").map_or(Ok(Input::None), input)?;
                store()
                    .and_then(|s| s.clear(&r, clear_all, &before))
                    .map(|()| Value::Null)
            }
            "current_store" | "save_store" | "load_store" | "cache_save" | "cache_load" => {
                let result = match kind {
                    "current_store" => store().and_then(|s| s.current_store()),
                    "save_store" => store().and_then(|s| s.save_store(&r)),
                    "load_store" => store().and_then(|s| s.load_store(&r)),
                    "cache_save" => filestore::cache_save(&r),
                    _ => filestore::cache_load(&r),
                };
                match result {
                    Ok(value) => Ok(self.encode(&value)?),
                    Err(e) => Err(e),
                }
            }
            "cache_clear" => {
                filestore::cache_clear(&r, matches!(op[1], Value::Bool(true))).map(|()| Value::Null)
            }
            "reset" => {
                r.reset_instance::<CacheFileStore>();
                // The recorder keeps the records of `akkudoktoreos.core.cache` only.
                r.take_logs();
                Ok(Value::Null)
            }
            "release" => {
                // The script's reference to the file object; the store may hold another.
                let n = op[1].as_usize()?;
                let slot = self.files.get_mut(n).ok_or_else(|| bad("unknown file"))?;
                *slot = Arc::new(PyFile::bytes_io(Vec::new()));
                Ok(Value::Null)
            }
            "write" => {
                let data = match &op[2] {
                    Value::Map(m) => Data::Bytes(unhex(m["hex"].as_str()?)?),
                    other => Data::Text(other.as_str()?.to_owned()),
                };
                self.file(&op[1])?
                    .write(&data)
                    .map(|n| Value::Int(i64::try_from(n).unwrap_or(-1)))
            }
            "read" => match self.file(&op[1])?.read() {
                Ok(data) => Ok(self.data(&data)),
                Err(e) => Err(e),
            },
            "seek" => self
                .file(&op[1])?
                .seek(offset(&op[2])?.unwrap_or(0))
                .map(|n| Value::Int(i64::try_from(n).unwrap_or(-1))),
            "tell" => self
                .file(&op[1])?
                .tell()
                .map(|n| Value::Int(i64::try_from(n).unwrap_or(-1))),
            "flush" => self.file(&op[1])?.flush().map(|()| Value::Null),
            "truncate" => self
                .file(&op[1])?
                .truncate(offset(&op[2])?)
                .map(|n| Value::Int(i64::try_from(n).unwrap_or(-1))),
            "close" => self.file(&op[1])?.close().map(|()| Value::Null),
            "closed" => Ok(Value::Bool(self.file(&op[1])?.closed())),
            "at" => {
                self.now = op[1].as_i64()?;
                Ok(Value::Null)
            }
            "call" => {
                let (args, kwargs, control) = call_arguments(&op[2], &op[3])?;
                self.cached_call(op[1].as_str()?, &args, &kwargs, &control)
            }
            "calls" => {
                let before = self.calls;
                let first = op[2].as_usize()?;
                let mut outcome = Ok(());
                for x in first..first + op[3].as_usize()? {
                    if let Err(e) =
                        self.cached_call(op[1].as_str()?, &[int(x)], &[], &Control::default())
                    {
                        outcome = Err(e);
                        break;
                    }
                }
                self.registry.take_logs();
                outcome.map(|()| Value::Int(i64::try_from(self.calls - before).unwrap_or(i64::MAX)))
            }
            "context" => {
                if let Ok(mut context) = self.context.lock() {
                    *context = Py::Str(op[1].as_str()?.to_owned());
                }
                Ok(Value::Null)
            }
            "store_disk" => store().and_then(|s| {
                let mut out = Vec::new();
                for file in s.files() {
                    let path = file.name().ok_or_else(|| PyError::unported("no name"))?;
                    let data = std::fs::read(path).map_err(|e| pyfile::os_error(&e, path))?;
                    out.push(Value::from(hex(&data).as_str()));
                }
                Ok(Value::List(out))
            }),
            "keys" => store()
                .map(|s| Value::List(s.keys().iter().map(|k| Value::from(k.as_str())).collect())),
            "corrupt" => {
                let text = op.get(1).map_or(Ok("junk"), Value::as_str)?.to_owned();
                store().and_then(|s| {
                    for file in s.files() {
                        file.seek(0)?;
                        file.truncate(None)?;
                        let data = if file.mode()?.contains('b') {
                            Data::Bytes(text.as_bytes().to_vec())
                        } else {
                            Data::Text(text.clone())
                        };
                        file.write(&data)?;
                    }
                    Ok(Value::Null)
                })
            }
            "config" => {
                if let Ok(mut mode) = self.config.lock() {
                    *mode = op[1].as_str()?.to_owned();
                }
                Ok(Value::Null)
            }
            "disk" => Ok(self.disk()?),
            "sizes" => Ok(self.sizes()?),
            "blksize" => {
                use std::os::unix::fs::MetadataExt;
                let file = self.file(&op[1])?;
                let name = file.name().ok_or_else(|| bad("no name"))?;
                let meta = std::fs::metadata(name).map_err(|e| bad(e.to_string()))?;
                Ok(Value::Int(i64::try_from(meta.blksize()).unwrap_or(-1)))
            }
            "write_disk" => {
                let path = self.folder.0.join(op[1].as_str()?);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| bad(e.to_string()))?;
                }
                let data = match &op[2] {
                    Value::Map(m) => unhex(m["hex"].as_str()?)?,
                    other => other
                        .as_str()?
                        .replace("{dir}", &self.folder.0.to_string_lossy())
                        .into_bytes(),
                };
                std::fs::write(&path, data).map_err(|e| bad(e.to_string()))?;
                Ok(Value::Null)
            }
            "unlink_file" => {
                let file = self.file(&op[1])?;
                let name = file.name().ok_or_else(|| bad("no name"))?;
                std::fs::remove_file(name).map_err(|e| bad(e.to_string()))?;
                Ok(Value::Null)
            }
            "mkdir_disk" => {
                pyfile::mkdir_parents(&self.folder.0.join(op[1].as_str()?)).map(|()| Value::Null)
            }
            "remove_disk" => {
                let path = self.folder.0.join(op[1].as_str()?);
                let removed = if path.is_dir() {
                    std::fs::remove_dir_all(&path)
                } else {
                    std::fs::remove_file(&path)
                };
                removed.map_err(|e| bad(e.to_string()))?;
                Ok(Value::Null)
            }
            "chmod_disk" => {
                use std::os::unix::fs::PermissionsExt;
                let mode = u32::try_from(op[2].as_i64()?).unwrap_or(0o700);
                std::fs::set_permissions(
                    self.folder.0.join(op[1].as_str()?),
                    std::fs::Permissions::from_mode(mode),
                )
                .map_err(|e| bad(e.to_string()))?;
                Ok(Value::Null)
            }
            other => return Err(bad(format!("unknown operation {other}"))),
        })
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Result<Vec<u8>, Error> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2).unwrap_or(""), 16))
        .collect::<Result<_, _>>()
        .map_err(|e| bad(e.to_string()))
}

fn input(value: &Value) -> Result<Input, Error> {
    Ok(match value {
        Value::Null => Input::None,
        Value::Bool(b) => Input::Bool(*b),
        Value::Int(i) => Input::Int(*i),
        Value::Float(f) => Input::Float(*f),
        Value::Str(s) => Input::Str(s.clone()),
        other => return Err(bad(format!("no input of {other:?}"))),
    })
}

fn validity(kw: &Value) -> Result<Validity, Error> {
    let kw = kw.as_map()?;
    let arg = |name: &str| kw.get(name).map_or(Ok(Input::None), input);
    Ok(Validity {
        until_date: arg("until_date")?,
        until_datetime: arg("until_datetime")?,
        with_ttl: arg("with_ttl")?,
    })
}

fn create_options(kw: &Value) -> Result<CreateOptions, Error> {
    let map = kw.as_map()?;
    let mut options = CreateOptions {
        validity: validity(kw)?,
        ..CreateOptions::default()
    };
    if let Some(mode) = map.get("mode") {
        options.mode = mode.as_str()?.to_owned();
    }
    if let Some(delete) = map.get("delete") {
        options.delete = delete.as_bool()?;
    }
    if let Some(suffix) = map.get("suffix") {
        options.suffix = Some(suffix.as_str()?.to_owned());
    }
    Ok(options)
}

fn filter(kw: &Value) -> Result<Filter, Error> {
    let kw = kw.as_map()?;
    let arg = |name: &str| kw.get(name).map_or(Ok(Input::None), input);
    Ok(Filter {
        until_date: arg("until_date")?,
        until_datetime: arg("until_datetime")?,
        at_datetime: arg("at_datetime")?,
        before_datetime: arg("before_datetime")?,
        ttl_duration: arg("ttl_duration")?,
    })
}

fn run_script(config: &str, ops: &[Value]) -> Result<Value, Error> {
    run_script_with(config, ops, |_| Ok(()))
}

fn run_script_with(
    config: &str,
    ops: &[Value],
    setup: impl FnOnce(&mut Script) -> Result<(), Error>,
) -> Result<Value, Error> {
    let mut script = Script::new(config)?;
    setup(&mut script)?;
    let mut outcomes = Vec::new();
    for op in ops {
        let context = Context::new(
            TzSource::Bundled,
            Environ::tz("UTC"),
            Clock::Frozen(script.now),
        )
        .same_process(&script.base);
        let reads = script.base.clock_reads();
        let op = op.as_list()?;
        let outcome = with_context(context, || script.operation(op))?;
        let mut entries = Vec::new();
        match outcome {
            Ok(result) => entries.push(("result".to_owned(), result)),
            Err(e) => {
                let message = script.text(&e.message);
                entries.push((
                    "raises".to_owned(),
                    Value::list([Value::from(e.class), Value::from(message.as_str())]),
                ));
            }
        }
        entries.push((
            "reads".to_owned(),
            Value::Int(script.base.clock_reads() - reads),
        ));
        let logs: Vec<Value> = script
            .registry
            .take_logs()
            .into_iter()
            // The recorder keeps the records of `akkudoktoreos.core.cache`; the reset of
            // a singleton is one of `coreabc` (a body that resets the store).
            .filter(|record| {
                !record
                    .message
                    .ends_with(" singleton instance has been reset.")
            })
            .map(|record| {
                let message = script.text(&record.message);
                Value::list([record.level.name(), message.as_str()])
            })
            .collect();
        entries.push(("logs".to_owned(), Value::List(logs)));
        outcomes.push(Value::Map(entries.into_iter().collect::<Map>()));
    }
    Ok(Value::List(outcomes))
}

// ------------------------------------------------------------------- cache_in_file

/// `_build` of the recorder for the arguments of `cache_in_file` calls.
fn build(spec: &Value) -> Result<Py, Error> {
    Ok(match spec {
        Value::Null => Py::None,
        Value::Bool(b) => Py::Bool(*b),
        Value::Int(i) => Py::Int(Int::Small(*i)),
        Value::Float(f) => Py::Float(*f),
        Value::Str(s) => Py::Str(s.clone()),
        Value::List(items) => Py::List(items.iter().map(build).collect::<Result<_, _>>()?),
        Value::Map(map) => {
            let (tag, arg) = map.iter().next().ok_or_else(|| bad("an empty spec"))?;
            let items = || -> Result<Vec<Py>, Error> { arg.as_list()?.iter().map(build).collect() };
            match tag.as_str() {
                "tuple" => Py::Tuple(items()?),
                "set" => Py::Set(eos_pydantic::value::py_set(items()?)),
                "frozenset" => Py::FrozenSet(eos_pydantic::value::py_set(items()?)),
                "bytes" => Py::Bytes(unhex(arg.as_str()?)?),
                "dict" => {
                    let mut dict = Dict::new();
                    for pair in arg.as_list()? {
                        let pair = pair.as_list()?;
                        dict.insert(build(&pair[0])?, build(&pair[1])?);
                    }
                    Py::Dict(dict)
                }
                other => return Err(bad(format!("unknown tag {other}"))),
            }
        }
        other => return Err(bad(format!("cannot build {other:?}"))),
    })
}

fn int(n: usize) -> Py {
    Py::Int(Int::Small(i64::try_from(n).unwrap_or(i64::MAX)))
}

fn py_str(value: &Py) -> String {
    match value {
        Py::Str(text) => text.clone(),
        other => other.repr(),
    }
}

/// The functions of the recorder: their signature, options and body.
fn cached_functions(
    hashes: &Value,
    context: &Arc<Mutex<Py>>,
) -> Result<Vec<(String, CacheInFile)>, Error> {
    use ParamKind::{KeywordOnly, PositionalOrKeyword as Pok, VarKeyword, VarPositional};
    let p = Parameter::new;
    let x = || p("x", Pok, false);
    let shared = context.clone();
    let key_context: KeyContextFn =
        Arc::new(move |_, _| Ok(shared.lock().map(|v| v.repr()).unwrap_or_default()));
    let specs: Vec<(&str, Vec<Parameter>, Options)> = vec![
        (
            "cached_compute",
            vec![
                x(),
                p("y", Pok, true),
                p("rest", VarPositional, false),
                p("flag", KeywordOnly, true),
                p("extra", VarKeyword, false),
            ],
            Options::default(),
        ),
        (
            "cached_ttl",
            vec![x(), p("noise", Pok, true), p("extra", VarKeyword, false)],
            Options {
                ignore_params: vec!["noise".to_owned(), "stamp".to_owned()],
                validity: Validity {
                    with_ttl: Input::Str("1 hour".to_owned()),
                    ..Validity::default()
                },
                ..Options::default()
            },
        ),
        (
            "cached_text",
            vec![x()],
            Options {
                mode: "w+".to_owned(),
                suffix: Some(".txt".to_owned()),
                ..Options::default()
            },
        ),
        ("cached_fail", vec![x()], Options::default()),
        (
            "cached_deep",
            vec![p("levels", Pok, false)],
            Options::default(),
        ),
        (
            "cached_context",
            vec![x()],
            Options {
                key_context: Some(key_context),
                key_context_hold: Input::Str("1 hour".to_owned()),
                validity: Validity {
                    with_ttl: Input::Str("2 hours".to_owned()),
                    ..Validity::default()
                },
                ..Options::default()
            },
        ),
        ("cached_wrapper", vec![x()], Options::default()),
        (
            "cached_reset",
            vec![x()],
            Options {
                mode: "w+".to_owned(),
                suffix: Some(".txt".to_owned()),
                ..Options::default()
            },
        ),
    ];
    specs
        .into_iter()
        .map(|(name, params, options)| {
            // functools.wraps gives the wrapper the names of the function it wraps.
            let shown = if name == "cached_wrapper" {
                "_wrapped_inner"
            } else {
                name
            };
            let func = Function {
                name: shown.to_owned(),
                qualname: shown.to_owned(),
                signature: Signature(params),
                code_hash: hashes.get(name)?.as_str()?.to_owned(),
            };
            let cached = CacheInFile::new(func, options).map_err(|e| bad(e.message))?;
            Ok((name.to_owned(), cached))
        })
        .collect()
}

impl Script {
    /// The body of a recorder function, the `n`-th body called.
    fn body(
        &self,
        name: &str,
        args: &[Py],
        kwargs: &[(String, Py)],
        n: usize,
    ) -> Result<Py, PyError> {
        let arg = |i: usize, key: &str| {
            args.get(i).cloned().or_else(|| {
                kwargs
                    .iter()
                    .find(|(k, _)| k == key)
                    .map(|(_, v)| v.clone())
            })
        };
        let x = arg(0, "x").unwrap_or(Py::None);
        Ok(match name {
            "cached_compute" => {
                let get = |key: &str| {
                    kwargs
                        .iter()
                        .find(|(k, _)| k == key)
                        .map(|(_, v)| v.clone())
                };
                let extra: Vec<(String, Py)> = kwargs
                    .iter()
                    .filter(|(k, _)| !["x", "y", "flag"].contains(&k.as_str()))
                    .cloned()
                    .collect();
                let rest = args.get(2..).map(<[Py]>::to_vec).unwrap_or_default();
                Py::Dict(Dict::from_str_pairs(vec![
                    ("x".to_owned(), x),
                    ("y".to_owned(), arg(1, "y").unwrap_or(int(2))),
                    ("rest".to_owned(), Py::Tuple(rest)),
                    ("flag".to_owned(), get("flag").unwrap_or(Py::Bool(false))),
                    ("extra".to_owned(), Py::Dict(Dict::from_str_pairs(extra))),
                    ("n".to_owned(), int(n)),
                ]))
            }
            "cached_ttl" => Py::List(vec![x, int(n)]),
            "cached_text" => match &x {
                Py::Str(text) if text == "int" => int(n),
                _ => Py::Str(format!("text {} {n}", py_str(&x))),
            },
            "cached_fail" => return Err(PyError::value(format!("fail {}", py_str(&x)))),
            "cached_deep" => {
                let levels = match arg(0, "levels") {
                    Some(Py::Int(Int::Small(levels))) => usize::try_from(levels).unwrap_or(0),
                    _ => 0,
                };
                let mut value = int(n);
                for _ in 0..levels {
                    value = Py::List(vec![value]);
                }
                value
            }
            "cached_context" => {
                let context = self.context.lock().map(|v| v.clone()).unwrap_or(Py::None);
                Py::List(vec![x, context, int(n)])
            }
            "cached_reset" => {
                self.registry.reset_instance::<CacheFileStore>();
                x
            }
            _ => Py::List(vec![
                Py::Tuple(args.to_vec()),
                Py::Dict(Dict::from_str_pairs(kwargs.to_vec())),
                int(n),
            ]),
        })
    }

    /// `_cached_call`: the result's `repr` and the number of bodies called.
    fn cached_call(
        &mut self,
        name: &str,
        args: &[Py],
        kwargs: &[(String, Py)],
        control: &Control,
    ) -> Result<Value, PyError> {
        let before = self.calls;
        let index = self
            .cached
            .iter()
            .position(|(n, _)| n == name)
            .ok_or_else(|| PyError::key(name))?;
        let registry = self.registry.clone();
        let calls = std::cell::Cell::new(self.calls);
        let result = {
            let (_, cached) = &self.cached[index];
            cached.call(&registry, args, kwargs, control, |a, k| {
                calls.set(calls.get() + 1);
                self.body(name, a, k, calls.get())
            })
        };
        self.calls = calls.get();
        let result = result?;
        let shown = if name == "cached_deep" {
            result.type_name()
        } else {
            result.repr()
        };
        Ok(Value::map([
            (
                "calls",
                Value::Int(i64::try_from(self.calls - before).unwrap_or(i64::MAX)),
            ),
            ("repr", Value::from(shown.as_str())),
        ]))
    }
}

/// Positional and keyword arguments and the control parameters of a call.
type CallArguments = (Vec<Py>, Vec<(String, Py)>, Control);

/// The arguments of a `call` operation: the call's arguments and control parameters.
fn call_arguments(args: &Value, kwargs: &Value) -> Result<CallArguments, Error> {
    let args = args
        .as_list()?
        .iter()
        .map(build)
        .collect::<Result<_, _>>()?;
    let mut rest = Vec::new();
    let mut control = Control::default();
    for (key, value) in kwargs.as_map()?.iter() {
        match key.as_str() {
            "force_update" => control.force_update = Some(value.as_bool()?),
            "until_datetime" => control.until_datetime = Some(input(value)?),
            "with_ttl" => control.with_ttl = Some(input(value)?),
            "until_date" => control.until_date = Some(input(value)?),
            _ => rest.push((key.clone(), build(value)?)),
        }
    }
    Ok((args, rest, control))
}

/// `run_cached_script`: the `cache_in_file` scripts, with the code hashes of the
/// recorder's functions as their input.
#[test]
fn cached_script() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/cache/files/run_cached_script")?.calls {
        let hashes = call
            .result()
            .ok_or_else(|| bad("no result"))?
            .get("hashes")?
            .clone();
        call.skip_result_entry(
            "hashes",
            "the input of the port: the code hash of each function",
        );
        let outcomes = run_script_with("path", call.arg("ops")?.as_list()?, |script| {
            script.cached = cached_functions(&hashes, &script.context)?;
            Ok(())
        })?;
        report.add(call.compare_result_entry("outcomes", outcomes));
    }
    report.finish();
    Ok(())
}

/// The int (or `None`) of a `seek` or `truncate` operation; the recorder writes one
/// beyond 64 bits as `{"int": text}`.
fn offset(value: &Value) -> Result<Option<i128>, Error> {
    match value {
        Value::Null => Ok(None),
        Value::Map(m) => m["int"]
            .as_str()?
            .parse()
            .map(Some)
            .map_err(|_| bad("an offset beyond 128 bits")),
        other => Ok(Some(i128::from(other.as_i64()?))),
    }
}

/// `RECORDED_BLKSIZE` of the recorder.
const RECORDED_BLKSIZE: u64 = 4096;

/// Why this host cannot replay the script, if it cannot: the write buffer cases need the
/// block size they were recorded with, the permission cases a user that a read-only
/// folder stops (the recorder refuses to record them otherwise).
fn host_differs(ops: &[Value]) -> Result<Option<String>, Error> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let uses = |kind: &str| {
        ops.iter().any(|op| {
            op.as_list()
                .ok()
                .and_then(|o| o.first())
                .and_then(|k| k.as_str().ok())
                == Some(kind)
        })
    };
    let folder = Folder::new()?;
    if uses("blksize") {
        let probe = folder.0.join("probe");
        std::fs::write(&probe, b"").map_err(|e| bad(e.to_string()))?;
        let blksize = std::fs::metadata(&probe)
            .map_err(|e| bad(e.to_string()))?
            .blksize();
        if blksize != RECORDED_BLKSIZE {
            return Ok(Some(format!(
                "st_blksize of the temporary folder is {blksize}; the write buffer cases \
                 were recorded with {RECORDED_BLKSIZE}"
            )));
        }
    }
    if uses("chmod_disk") {
        let locked = folder.0.join("locked");
        std::fs::create_dir(&locked).map_err(|e| bad(e.to_string()))?;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500))
            .map_err(|e| bad(e.to_string()))?;
        if std::fs::write(locked.join("probe"), b"").is_ok() {
            return Ok(Some(
                "this user writes into a read-only folder (root): the permission cases need \
                 an unprivileged user"
                    .to_owned(),
            ));
        }
    }
    Ok(None)
}

#[test]
fn file_script() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/cache/files/run_file_script")?.calls {
        if let Some(reason) = host_differs(call.arg("ops")?.as_list()?)? {
            call.skip(&reason);
            continue;
        }
        let outcomes = run_script(call.arg("config")?.as_str()?, call.arg("ops")?.as_list()?)?;
        report.add(call.compare_result(outcomes));
    }
    report.finish();
    Ok(())
}

/// Threads that create one key at once get one file (`_store_lock` around the lookup
/// and the creation).
#[test]
fn threads_create_one_file() -> Result<(), Error> {
    let script = Script::new("path")?;
    let registry = script.registry.clone();
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let registry = registry.clone();
            std::thread::spawn(move || {
                CacheFileStore::new(&registry)
                    .and_then(|store| store.create(&registry, "k", &CreateOptions::default()))
            })
        })
        .collect();
    let files: Vec<_> = handles
        .into_iter()
        .map(|h| {
            h.join()
                .map_err(|_| bad("thread panicked"))?
                .map_err(|e| bad(e.message))
        })
        .collect::<Result<_, _>>()?;
    assert!(files.iter().all(|f| Arc::ptr_eq(f, &files[0])));
    let current = CacheFileStore::new(&registry)
        .map_err(|e| bad(e.message))?
        .current_store()
        .map_err(|e| bad(e.message))?;
    assert!(matches!(current, Py::Dict(d) if d.len() == 1));
    Ok(())
}

/// `mkdir(parents=True)` of a deep folder needs no stack: 1000 missing levels on a
/// thread of 2 MiB.
#[test]
fn deep_folders_need_no_stack() -> Result<(), Error> {
    let folder = Folder::new()?;
    let deep = (0..1000).fold(folder.0.clone(), |path, _| path.join("a"));
    let made = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || pyfile::mkdir_parents(&deep).map(|()| deep.is_dir()))
        .map_err(|e| bad(e.to_string()))?
        .join()
        .map_err(|_| bad("thread panicked"))?;
    assert!(matches!(made, Ok(true)));
    Ok(())
}

/// `os.path.normpath` and `PurePosixPath` on the paths the store builds.
#[test]
fn paths_normalize_like_python() {
    let cases = [
        ("a//b/./c/", "a/b/c", "a/b/c"),
        ("//a/../b", "//b", "//a/../b"),
        ("///a", "/a", "/a"),
        ("../x/..", "..", "../x/.."),
        ("", ".", "."),
        ("/..", "/", "/.."),
    ];
    for (path, normpath, pure) in cases {
        assert_eq!(
            pyfile::normpath(Path::new(path)),
            PathBuf::from(normpath),
            "{path}"
        );
        assert_eq!(
            pyfile::pathlib_normalize(Path::new(path)),
            PathBuf::from(pure),
            "{path}"
        );
    }
    assert_eq!(pyfile::pathlib_parent(Path::new("a")), PathBuf::from("."));
    assert_eq!(pyfile::pathlib_parent(Path::new("/a")), PathBuf::from("/"));
    assert_eq!(pyfile::pathlib_parent(Path::new("/")), PathBuf::from("/"));
    assert_eq!(pyfile::pathlib_parent(Path::new("a/b")), PathBuf::from("a"));
}

/// `run_key_arguments`: `_cache_key_arguments` of calls that bind and calls that fall
/// back, with `dict()` of the `**kw` entry.
#[test]
fn key_arguments() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/cache/files/run_key_arguments")?.calls {
        let params = call
            .arg("params")?
            .as_list()?
            .iter()
            .map(|param| {
                let param = param.as_list()?;
                let kind = match param[1].as_i64()? {
                    0 => ParamKind::PositionalOnly,
                    1 => ParamKind::PositionalOrKeyword,
                    2 => ParamKind::VarPositional,
                    3 => ParamKind::KeywordOnly,
                    _ => ParamKind::VarKeyword,
                };
                Ok(Parameter::new(
                    param[0].as_str()?,
                    kind,
                    param[2].as_bool()?,
                ))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let signature = Signature(params);
        let mut outcomes = Vec::new();
        for spec in call.arg("calls")?.as_list()? {
            let spec = spec.as_list()?;
            let args = spec[0]
                .as_list()?
                .iter()
                .map(build)
                .collect::<Result<Vec<_>, _>>()?;
            let kwargs = spec[1]
                .as_list()?
                .iter()
                .map(|pair| {
                    let pair = pair.as_list()?;
                    Ok((pair[0].as_str()?.to_owned(), build(&pair[1])?))
                })
                .collect::<Result<Vec<_>, Error>>()?;
            let ignore = spec[2]
                .as_list()?
                .iter()
                .map(|name| name.as_str().map(str::to_owned))
                .collect::<Result<Vec<_>, _>>()?;
            outcomes.push(
                match cache_key_arguments(&signature, &args, &kwargs, &ignore) {
                    Ok(dict) => Value::from(Py::Dict(dict).repr().as_str()),
                    Err(e) => Value::map([(
                        "raises",
                        Value::list([Value::from(e.class), Value::from(e.message.as_str())]),
                    )]),
                },
            );
        }
        report.add(call.compare_result(Value::List(outcomes)));
    }
    report.finish();
    Ok(())
}
