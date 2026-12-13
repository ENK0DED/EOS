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

use eos_cache::coreabc::{ConfigInit, Handle, Registry, Singleton};
use eos_cache::filestore::{
    self, CacheFileStore, CreateOptions, Filter, Validity, register_cache_path, set_tempdir,
};
use eos_cache::pyfile::{self, Data, PyFile};
use eos_coremodel::error::PyError;
use eos_parity::{Case, Error, Map, Report, Value};
use eos_pydantic::value::{Int, Value as Py};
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
                .seek(u64::try_from(op[2].as_i64()?).unwrap_or(0))
                .map(|n| Value::Int(i64::try_from(n).unwrap_or(-1))),
            "close" => self.file(&op[1])?.close().map(|()| Value::Null),
            "closed" => Ok(Value::Bool(self.file(&op[1])?.closed())),
            "at" => {
                self.now = op[1].as_i64()?;
                Ok(Value::Null)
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
    let mut script = Script::new(config)?;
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

#[test]
fn file_script() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/cache/files/run_file_script")?.calls {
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
