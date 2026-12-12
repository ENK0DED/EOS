//! Loading of golden case files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use eos_numeric::PyException;

use crate::compare::{Mismatch, Tolerance, compare_close, compare_identical};
use crate::json::{self, Json};
use crate::value::{Layout, Map};
use crate::{Array, DType, Error, Value, replay};

/// The format this crate reads, the `format` entry of a case file.
const FORMAT: &str = "eos-golden/2";

/// Returns the folder of the golden cases.
///
/// It is `parity/golden` of the repository. The environment variable `EOS_GOLDEN_DIR`
/// names another folder, e.g. for cases recorded on another machine.
#[must_use]
pub fn golden_dir() -> PathBuf {
    match std::env::var_os("EOS_GOLDEN_DIR") {
        Some(folder) => PathBuf::from(folder),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../parity/golden"),
    }
}

/// The machine a case was recorded on. Results of the math library and of numpy's vector
/// code belong to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    /// The operating system, e.g. `Linux`.
    pub system: String,
    /// The processor architecture, e.g. `x86_64`.
    pub machine: String,
    /// The C library with its version, e.g. `glibc 2.43`.
    pub libc: String,
    /// The instruction sets numpy used, e.g. `X86_V2` and `X86_V3` (AVX2).
    pub simd: Vec<String>,
}

/// The Python reference a case was recorded from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The commit of the Python sources.
    pub commit: String,
    /// The Python version.
    pub python: String,
    /// The SHA-256 of `uv.lock`, which pins the version of every library.
    pub lock: String,
    /// The versions of the main libraries, by name.
    pub libraries: BTreeMap<String, String>,
    /// The machine of the recording.
    pub platform: Platform,
}

/// The exception a recorded call raised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raised {
    /// The name of the exception class, e.g. `ZeroDivisionError`.
    pub kind: String,
    /// The message of the exception.
    pub message: String,
}

/// A Python exception by class name and message, for a replay that has no error type of
/// its own for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exception {
    class: &'static str,
    message: String,
}

impl Exception {
    /// Returns the exception of the given class with the given message.
    #[must_use]
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Exception {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Exception {}

impl PyException for Exception {
    fn class_name(&self) -> &'static str {
        self.class
    }
}

/// A call that applied the reference once per element of some of its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sweep {
    /// The number of elements: the length of each swept argument and of each result.
    pub count: usize,
    /// The names of the swept arguments.
    pub args: Vec<String>,
}

/// How the values of an alias group belong together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasKind {
    /// The paths are one Python object: a change through one shows through the others.
    Same,
    /// The paths are different arrays that share memory (views of one array).
    Overlap,
}

/// Arguments and results of a call that were one object or shared memory in the reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alias {
    /// Whether the paths are one object or overlapping views.
    pub kind: AliasKind,
    /// The paths, e.g. `args.out`, `args.parts[0]`, `result`, `result.soc`.
    pub paths: Vec<String>,
}

/// One recorded call of the function of a case.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The name of the case, for messages.
    case: String,
    /// The position of the call in the case, from 0.
    pub index: usize,
    /// What the call covers.
    pub label: String,
    sweep: Option<Sweep>,
    args: Map,
    after: Map,
    result: Option<Value>,
    raised: Option<Raised>,
    aliases: Vec<Alias>,
}

/// A golden case: the calls of one function of the Python reference.
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    /// The name: the path below the golden folder without `.json`.
    pub name: String,
    /// The Python function, `module:qualified name`.
    pub function: String,
    /// What the case covers.
    pub description: String,
    /// The reference the case was recorded from.
    pub reference: Reference,
    /// The settings pinned for the recording (time zone, threads, ...), by name.
    pub pinned: BTreeMap<String, String>,
    /// The recorded calls, in the order of the recording.
    pub calls: Vec<Call>,
}

/// Reads the parts of a case file. Messages say where in the file something is wrong.
struct Reader<'a> {
    shared: &'a Map,
}

type Parsed<T> = Result<T, String>;

fn text(json: &Json, place: &str) -> Parsed<String> {
    json.as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{place}: expected a string"))
}

fn entry<'j>(json: &'j Json, key: &str, place: &str) -> Parsed<&'j Json> {
    json.get(key)
        .ok_or_else(|| format!("{place}: entry {key:?} is missing"))
}

fn object<'j>(json: &'j Json, place: &str) -> Parsed<&'j [(String, Json)]> {
    json.as_object()
        .ok_or_else(|| format!("{place}: expected an object"))
}

fn text_map(json: &Json, place: &str) -> Parsed<BTreeMap<String, String>> {
    object(json, place)?
        .iter()
        .map(|(key, value)| Ok((key.clone(), text(value, place)?)))
        .collect()
}

fn text_list(json: &Json, place: &str) -> Parsed<Vec<String>> {
    json.as_array()
        .ok_or_else(|| format!("{place}: expected a list"))?
        .iter()
        .map(|item| text(item, place))
        .collect()
}

/// Returns an error if an object holds other entries than the allowed ones.
fn only(entries: &[(String, Json)], allowed: &[&str], place: &str) -> Parsed<()> {
    match entries
        .iter()
        .find(|(key, _)| !allowed.contains(&key.as_str()))
    {
        Some((key, _)) => Err(format!("{place}: unexpected entry {key:?}")),
        None => Ok(()),
    }
}

/// Returns the float of a `$f64` object, checked against its decimal text if it has one.
fn float(json: &Json, place: &str) -> Parsed<f64> {
    let entries = object(json, place)?;
    only(entries, &["$f64", "repr"], place)?;
    let hex = entry(json, "$f64", place)?
        .as_str()
        .ok_or_else(|| format!("{place}: $f64 is not a string"))?;
    if hex.len() != 16 {
        return Err(format!("{place}: $f64 {hex:?} does not have 16 hex digits"));
    }
    let bits = u64::from_str_radix(hex, 16)
        .map_err(|_| format!("{place}: $f64 {hex:?} does not have 16 hex digits"))?;
    let value = f64::from_bits(bits);
    if let Some(repr) = json.get("repr") {
        let decimal: Option<f64> = repr.as_str().and_then(|repr| repr.parse().ok());
        let same = decimal.is_some_and(|d| d.to_bits() == bits || (d.is_nan() && value.is_nan()));
        if !same {
            return Err(format!(
                "{place}: repr {repr:?} is not the float with bits {hex}"
            ));
        }
    }
    Ok(value)
}

fn decode_base64(json: &Json, place: &str) -> Parsed<Vec<u8>> {
    let encoded = json
        .as_str()
        .ok_or_else(|| format!("{place}: expected a base64 string"))?;
    STANDARD
        .decode(encoded)
        .map_err(|error| format!("{place}: {error}"))
}

/// Returns the memory layout of the inner object of a `$nd` value.
fn layout(inner: &Json, dimensions: usize, place: &str) -> Parsed<Layout> {
    let order = match inner.get("order") {
        None => {
            if inner.get("strides").is_some() {
                return Err(format!("{place}: strides without the order \"strided\""));
            }
            return Ok(Layout::C);
        }
        Some(order) => text(order, place)?,
    };
    match order.as_str() {
        "F" => Ok(Layout::Fortran),
        "strided" => {
            let strides = entry(inner, "strides", place)?
                .as_array()
                .ok_or_else(|| format!("{place}: strides is not a list"))?
                .iter()
                .map(|stride| match stride {
                    Json::Int(bytes) => isize::try_from(*bytes).ok(),
                    _ => None,
                })
                .collect::<Option<Vec<isize>>>()
                .ok_or_else(|| format!("{place}: strides is not a list of ints"))?;
            if strides.len() != dimensions {
                return Err(format!(
                    "{place}: {} strides for {dimensions} dimensions",
                    strides.len()
                ));
            }
            Ok(Layout::Strided(strides))
        }
        other => Err(format!("{place}: array order {other:?} is not supported")),
    }
}

/// Returns the array of the inner object of a `$nd` or `$np` value.
fn array(inner: &Json, scalar: bool, place: &str) -> Parsed<Array> {
    let allowed: &[&str] = if scalar {
        &["dtype", "b64"]
    } else {
        &["dtype", "shape", "order", "strides", "b64", "zlib"]
    };
    only(object(inner, place)?, allowed, place)?;
    let code = text(entry(inner, "dtype", place)?, place)?;
    let dtype = DType::from_code(&code)
        .ok_or_else(|| format!("{place}: element type {code:?} is not supported"))?;
    let shape = if scalar {
        Vec::new()
    } else {
        entry(inner, "shape", place)?
            .as_array()
            .ok_or_else(|| format!("{place}: shape is not a list"))?
            .iter()
            .map(Json::as_usize)
            .collect::<Option<Vec<usize>>>()
            .ok_or_else(|| format!("{place}: shape is not a list of lengths"))?
    };
    let size = shape
        .iter()
        .try_fold(dtype.size(), |product, &n| product.checked_mul(n))
        .ok_or_else(|| format!("{place}: shape {shape:?} is too large"))?;
    let bytes = if let Some(packed) = inner.get("zlib") {
        let packed = decode_base64(packed, place)?;
        miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&packed, size)
            .map_err(|error| format!("{place}: zlib data cannot be read: {error}"))?
    } else {
        decode_base64(entry(inner, "b64", place)?, place)?
    };
    let layout = layout(inner, shape.len(), place)?;
    Array::from_bytes(dtype, &shape, bytes)
        .map(|array| array.with_layout(layout))
        .map_err(|error| format!("{place}: {error}"))
}

/// Returns the length of the first dimension of an array or a list.
fn length(value: &Value) -> Option<usize> {
    match value {
        Value::Array(array) => array.shape().first().copied(),
        Value::List(items) => Some(items.len()),
        _ => None,
    }
}

/// Returns whether a case name names its function: one part of the name is the simple
/// name of the function, or starts with it and `_`. The leading underscores of a private
/// function are left out.
fn names_function(case: &str, function: &str) -> bool {
    let simple = function.rsplit(':').next().unwrap_or(function);
    let simple = simple.rsplit('.').next().unwrap_or(simple);
    let simple = simple.trim_start_matches('_');
    !simple.is_empty()
        && case.split('/').any(|part| {
            part == simple
                || part
                    .strip_prefix(simple)
                    .is_some_and(|rest| rest.starts_with('_'))
        })
}

impl Reader<'_> {
    /// Returns the value of a golden value.
    fn value(&self, json: &Json, place: &str) -> Parsed<Value> {
        match json {
            Json::Null => Ok(Value::Null),
            Json::Bool(value) => Ok(Value::Bool(*value)),
            Json::Str(value) => Ok(Value::Str(value.clone())),
            Json::Int(number) => Ok(Value::Int(*number)),
            Json::Number(number) => Err(format!(
                "{place}: number {number} is not a 64 bit int (floats are $f64 objects)"
            )),
            Json::Array(items) => items
                .iter()
                .enumerate()
                .map(|(position, item)| self.value(item, &format!("{place}[{position}]")))
                .collect::<Parsed<Vec<Value>>>()
                .map(Value::List),
            Json::Object(entries) => {
                if json.get("$f64").is_some() {
                    float(json, place).map(Value::Float)
                } else if let Some(inner) = json.get("$np") {
                    only(entries, &["$np", "repr"], place)?;
                    array(inner, true, place).map(Value::NumpyScalar)
                } else if let Some(inner) = json.get("$nd") {
                    only(entries, &["$nd"], place)?;
                    array(inner, false, place).map(Value::Array)
                } else if let Some(encoded) = json.get("$bytes") {
                    only(entries, &["$bytes"], place)?;
                    decode_base64(encoded, place).map(Value::Bytes)
                } else if let Some(name) = json.get("$shared") {
                    only(entries, &["$shared"], place)?;
                    let name = text(name, place)?;
                    self.shared
                        .get(&name)
                        .cloned()
                        .ok_or_else(|| format!("{place}: shared value {name:?} is missing"))
                } else {
                    self.map(json, place).map(Value::Map)
                }
            }
        }
    }

    /// Returns the values of a JSON object in the order of the file.
    fn map(&self, json: &Json, place: &str) -> Parsed<Map> {
        object(json, place)?
            .iter()
            .map(|(key, item)| Ok((key.clone(), self.value(item, &format!("{place}.{key}"))?)))
            .collect()
    }

    /// Returns the sweep of a call, checked against its arguments and its result.
    fn sweep(json: &Json, args: &Map, result: Option<&Value>, place: &str) -> Parsed<Sweep> {
        let sweep = Sweep {
            count: entry(json, "count", place)?
                .as_usize()
                .ok_or_else(|| format!("{place}: count is not a length"))?,
            args: text_list(entry(json, "args", place)?, place)?,
        };
        if sweep.count == 0 || sweep.args.is_empty() {
            return Err(format!("{place}: a sweep has swept arguments and elements"));
        }
        for name in &sweep.args {
            let found = args.get(name).and_then(length);
            if found != Some(sweep.count) {
                return Err(format!(
                    "{place}: the sweep has {} elements, its argument {name:?} has {found:?}",
                    sweep.count
                ));
            }
        }
        let result = result.ok_or_else(|| format!("{place}: a sweep does not raise"))?;
        let lengths: Vec<Option<usize>> = match result {
            Value::Map(entries) => entries.values().map(length).collect(),
            other => vec![length(other)],
        };
        let measured: Vec<usize> = lengths.iter().flatten().copied().collect();
        if measured.is_empty() || measured.iter().any(|&found| found != sweep.count) {
            return Err(format!(
                "{place}: the sweep has {} elements, its results have {lengths:?}",
                sweep.count
            ));
        }
        Ok(sweep)
    }

    fn aliases(json: &Json, place: &str) -> Parsed<Vec<Alias>> {
        json.as_array()
            .ok_or_else(|| format!("{place}: expected a list"))?
            .iter()
            .map(|group| {
                let kind = match text(entry(group, "kind", place)?, place)?.as_str() {
                    "same" => AliasKind::Same,
                    "overlap" => AliasKind::Overlap,
                    other => return Err(format!("{place}: alias kind {other:?} is not known")),
                };
                let paths = text_list(entry(group, "paths", place)?, place)?;
                let known = |path: &String| path.starts_with("args.") || path.starts_with("result");
                if paths.len() < 2 || !paths.iter().all(known) {
                    return Err(format!(
                        "{place}: an alias group holds at least two paths into args or result"
                    ));
                }
                Ok(Alias { kind, paths })
            })
            .collect()
    }

    fn call(&self, json: &Json, case: &str, index: usize) -> Parsed<Call> {
        let place = format!("calls[{index}]");
        only(
            object(json, &place)?,
            &[
                "label", "sweep", "args", "result", "raises", "after", "aliases",
            ],
            &place,
        )?;
        let result = match json.get("result") {
            Some(result) => Some(self.value(result, &format!("{place}.result"))?),
            None => None,
        };
        let raised = match json.get("raises") {
            Some(raises) => Some(Raised {
                kind: text(entry(raises, "type", &place)?, &place)?,
                message: text(entry(raises, "message", &place)?, &place)?,
            }),
            None => None,
        };
        if result.is_some() == raised.is_some() {
            return Err(format!("{place}: expected either a result or an exception"));
        }
        let args = self.map(entry(json, "args", &place)?, &format!("{place}.args"))?;
        let after = match json.get("after") {
            Some(after) => self.map(after, &format!("{place}.after"))?,
            None => Map::new(),
        };
        if let Some(name) = after.keys().find(|name| !args.contains_key(name)) {
            return Err(format!("{place}.after: {name:?} is not an argument"));
        }
        let sweep = match json.get("sweep") {
            Some(sweep) => Some(Self::sweep(
                sweep,
                &args,
                result.as_ref(),
                &format!("{place}.sweep"),
            )?),
            None => None,
        };
        Ok(Call {
            case: case.to_owned(),
            index,
            label: text(entry(json, "label", &place)?, &place)?,
            sweep,
            args,
            after,
            result,
            raised,
            aliases: match json.get("aliases") {
                Some(aliases) => Self::aliases(aliases, &format!("{place}.aliases"))?,
                None => Vec::new(),
            },
        })
    }
}

fn parse(json: &Json) -> Parsed<Case> {
    let format = text(entry(json, "format", "case")?, "format")?;
    if format != FORMAT {
        return Err(format!(
            "format is {format:?}, this crate reads {FORMAT:?}: record the case again"
        ));
    }
    only(
        object(json, "case")?,
        &[
            "format",
            "case",
            "function",
            "description",
            "reference",
            "pinned",
            "shared",
            "calls",
        ],
        "case",
    )?;
    let name = text(entry(json, "case", "case")?, "case")?;
    let function = text(entry(json, "function", "case")?, "function")?;
    if !names_function(&name, &function) {
        return Err(format!(
            "the case {name:?} does not name its function {function:?}: one part of the case \
             name must be the name of the function, or start with it and '_'"
        ));
    }
    let reference = entry(json, "reference", "case")?;
    let platform = entry(reference, "platform", "reference")?;
    let empty = Map::new();
    let shared = match json.get("shared") {
        Some(shared) => Reader { shared: &empty }.map(shared, "shared")?,
        None => Map::new(),
    };
    let reader = Reader { shared: &shared };
    let calls = entry(json, "calls", "case")?
        .as_array()
        .ok_or("calls: expected a list")?
        .iter()
        .enumerate()
        .map(|(index, call)| reader.call(call, &name, index))
        .collect::<Parsed<Vec<Call>>>()?;
    if calls.is_empty() {
        return Err("calls: a case has at least one call".to_owned());
    }
    for (index, call) in calls.iter().enumerate() {
        if calls[..index].iter().any(|other| other.label == call.label) {
            return Err(format!(
                "calls[{index}]: label {:?} is used twice",
                call.label
            ));
        }
    }
    Ok(Case {
        function,
        description: text(entry(json, "description", "case")?, "description")?,
        reference: Reference {
            commit: text(entry(reference, "commit", "reference")?, "reference.commit")?,
            python: text(entry(reference, "python", "reference")?, "reference.python")?,
            lock: text(entry(reference, "lock", "reference")?, "reference.lock")?,
            libraries: text_map(
                entry(reference, "libraries", "reference")?,
                "reference.libraries",
            )?,
            platform: Platform {
                system: text(entry(platform, "system", "platform")?, "platform.system")?,
                machine: text(entry(platform, "machine", "platform")?, "platform.machine")?,
                libc: text(entry(platform, "libc", "platform")?, "platform.libc")?,
                simd: text_list(entry(platform, "simd", "platform")?, "platform.simd")?,
            },
        },
        pinned: text_map(entry(json, "pinned", "case")?, "pinned")?,
        name,
        calls,
    })
}

impl Case {
    /// Loads the case with the given name from the golden folder ([`golden_dir`]), to
    /// replay it.
    ///
    /// The name is the path below the folder without `.json`, e.g.
    /// `models/inverter/ac_charge_factor`. The file must hold the case of that name.
    ///
    /// The calls of the case are registered for the thread: [`crate::Report::finish`]
    /// fails unless each of them was compared or skipped ([`Call::skip`]). To look at a
    /// case without replaying it, use [`Case::inspect`].
    ///
    /// # Errors
    ///
    /// If the file cannot be read, is not a golden case of the supported format, or holds
    /// another case than its name says.
    pub fn load(name: &str) -> Result<Self, Error> {
        let case = Self::inspect(name)?;
        case.register();
        Ok(case)
    }

    /// Loads the case with the given name like [`Case::load`], without registering its
    /// calls for a replay.
    ///
    /// # Errors
    ///
    /// Those of [`Case::load`].
    pub fn inspect(name: &str) -> Result<Self, Error> {
        let path = golden_dir().join(format!("{name}.json"));
        let case = Self::read(&path)?;
        if case.name == name {
            Ok(case)
        } else {
            Err(Error::Format {
                path,
                message: format!("the file holds the case {:?}, not {name:?}", case.name),
            })
        }
    }

    /// Loads the case of a file, to replay it. The path must end with the name of the
    /// case and `.json`.
    ///
    /// # Errors
    ///
    /// If the file cannot be read, is not a golden case of the supported format, or holds
    /// a case with another name than its path.
    pub fn load_file(path: &Path) -> Result<Self, Error> {
        let case = Self::read(path)?;
        if !path.with_extension("").ends_with(&case.name) {
            return Err(Error::Format {
                path: path.to_owned(),
                message: format!("the file holds the case {:?}", case.name),
            });
        }
        case.register();
        Ok(case)
    }

    fn read(path: &Path) -> Result<Self, Error> {
        let content = std::fs::read_to_string(path).map_err(|source| Error::Io {
            path: path.to_owned(),
            source,
        })?;
        Self::from_json(&content).map_err(|message| Error::Format {
            path: path.to_owned(),
            message,
        })
    }

    fn register(&self) {
        let expected = self
            .calls
            .iter()
            .map(|call| replay::Expected {
                label: call.label.clone(),
                entries: match &call.result {
                    Some(Value::Map(entries)) => entries.keys().cloned().collect(),
                    _ => Vec::new(),
                },
                changed: call.after.keys().cloned().collect(),
            })
            .collect();
        replay::register(&self.name, expected);
    }

    /// Returns the case of the text of a case file, or what is wrong with the text.
    fn from_json(content: &str) -> Result<Self, String> {
        parse(&json::parse(content)?)
    }
}

impl Call {
    /// Returns where the call is, for messages: case, position and label.
    #[must_use]
    pub fn place(&self) -> String {
        format!("{} call {} ({:?})", self.case, self.index, self.label)
    }

    /// Returns the argument with the given parameter name, as it was before the call.
    ///
    /// # Errors
    ///
    /// If the call has no such argument.
    pub fn arg(&self, name: &str) -> Result<&Value, Error> {
        self.args
            .get(name)
            .ok_or_else(|| Error::Value(format!("{}: no argument {name:?}", self.place())))
    }

    /// Returns all arguments by parameter name as they were before the call, in the order
    /// of the parameters.
    #[must_use]
    pub fn args(&self) -> &Map {
        &self.args
    }

    /// Returns the argument with the given parameter name, as it was after the call.
    ///
    /// For an argument the call changed (an output array) that is its new content, for
    /// every other argument the same as [`Call::arg`].
    ///
    /// # Errors
    ///
    /// If the call has no such argument.
    pub fn arg_after(&self, name: &str) -> Result<&Value, Error> {
        match self.after.get(name) {
            Some(value) => Ok(value),
            None => self.arg(name),
        }
    }

    /// Returns the names of the arguments the call changed.
    pub fn changed(&self) -> impl Iterator<Item = &str> {
        self.after.keys().map(String::as_str)
    }

    /// Returns the result, `None` if the call raised.
    #[must_use]
    pub fn result(&self) -> Option<&Value> {
        self.result.as_ref()
    }

    /// Returns the exception, `None` if the call returned.
    #[must_use]
    pub fn raised(&self) -> Option<&Raised> {
        self.raised.as_ref()
    }

    /// Returns the sweep, if the call applied the reference once per element of some of
    /// its arguments.
    #[must_use]
    pub fn sweep(&self) -> Option<&Sweep> {
        self.sweep.as_ref()
    }

    /// Returns the number of elements of a sweep: the length that each swept argument and
    /// each result has (the loader checks that).
    ///
    /// A replay loops over `0..call.sweep_count()?`, so that it cannot run over fewer
    /// elements than were recorded.
    ///
    /// # Errors
    ///
    /// If the call is not a sweep.
    pub fn sweep_count(&self) -> Result<usize, Error> {
        self.sweep
            .as_ref()
            .map(|sweep| sweep.count)
            .ok_or_else(|| Error::Value(format!("{}: the call is not a sweep", self.place())))
    }

    /// Returns which arguments and results were one object or shared memory in the
    /// reference.
    ///
    /// Two equal arrays say nothing about that: a function that writes to one argument
    /// changes the other only if they are one array. A replay of a call with aliases must
    /// read them (and pass the Rust function the same structure): the comparisons of such
    /// a call fail until it has.
    #[must_use]
    pub fn aliases(&self) -> &[Alias] {
        replay::read_aliases(&self.case, self.index);
        &self.aliases
    }

    /// Ticks the call off without comparing it, for a call the Rust port cannot replay
    /// (e.g. an input no Rust type can hold). The reason is for the reader of the test.
    ///
    /// Without it [`crate::Report::finish`] fails for a call that was not compared in
    /// full: its result (as a whole, or each entry of a dict) or its exception, and each
    /// argument the call changed.
    ///
    /// # Panics
    ///
    /// If the reason is empty.
    pub fn skip(&self, reason: &str) {
        assert!(
            !reason.trim().is_empty(),
            "{}: skipping a call needs a reason",
            self.place()
        );
        replay::skipped(&self.case, self.index);
    }

    /// Ticks one entry of a result that is a dict off without comparing it bit for bit,
    /// for an entry the test checks in its own way (e.g. a count of differences that the
    /// port documents). The reason is for the reader of the test.
    ///
    /// # Panics
    ///
    /// If the reason is empty.
    pub fn skip_result_entry(&self, key: &str, reason: &str) {
        assert!(
            !reason.trim().is_empty(),
            "{}: skipping a result entry needs a reason",
            self.place()
        );
        replay::entry(&self.case, self.index, key);
    }

    /// Returns a mismatch if the call has aliases the test did not read.
    fn begin(&self, what: &str) -> Result<(), Mismatch> {
        if self.aliases.is_empty() || replay::has_read_aliases(&self.case, self.index) {
            return Ok(());
        }
        let groups: Vec<String> = self
            .aliases
            .iter()
            .map(|alias| format!("{:?} {}", alias.kind, alias.paths.join(" = ")))
            .collect();
        Err(Mismatch::outcome(
            what.to_owned(),
            format!("a replay that reads `Call::aliases`: {}", groups.join("; ")),
            "the aliases of the call were not read".to_owned(),
        ))
    }

    /// Returns the recorded exception as text.
    fn raised_text(&self) -> String {
        let raised = self
            .raised
            .as_ref()
            .expect("a call has a result or an exception");
        format!("exception {}: {}", raised.kind, raised.message)
    }

    /// Returns the recorded result, or a mismatch if the call raised.
    fn expected_result(&self, what: &str, actual: &Value) -> Result<&Value, Mismatch> {
        self.result.as_ref().ok_or_else(|| {
            Mismatch::outcome(what.to_owned(), self.raised_text(), actual.describe())
        })
    }

    /// Compares a result bit for bit with the recorded one (a NaN equals any NaN).
    ///
    /// # Errors
    ///
    /// The differences, or that the recorded call raised.
    pub fn compare_result(&self, actual: impl Into<Value>) -> Result<(), Mismatch> {
        let what = format!("{} result", self.place());
        replay::outcome(&self.case, self.index);
        self.begin(&what)?;
        let actual = actual.into();
        let expected = self.expected_result(&what, &actual)?;
        compare_identical(&what, expected, &actual)
    }

    /// Compares one entry of a result that is a dict bit for bit with the recorded entry.
    ///
    /// # Errors
    ///
    /// The differences, or that the recorded call raised or has no such entry.
    pub fn compare_result_entry(
        &self,
        key: &str,
        actual: impl Into<Value>,
    ) -> Result<(), Mismatch> {
        let what = format!("{} result.{key}", self.place());
        replay::entry(&self.case, self.index, key);
        self.begin(&what)?;
        let actual = actual.into();
        let result = self.expected_result(&what, &actual)?;
        match result.get(key) {
            Ok(expected) => compare_identical(&what, expected, &actual),
            Err(error) => Err(Mismatch::outcome(
                what,
                error.to_string(),
                actual.describe(),
            )),
        }
    }

    /// Compares a result with the recorded one within a tolerance.
    ///
    /// Only for the parts of EOS that the plan exempts from bit identity. Everything but
    /// floats (ints, shapes, strings) must still be equal.
    ///
    /// # Errors
    ///
    /// The differences, or that the recorded call raised.
    pub fn compare_result_close(
        &self,
        actual: impl Into<Value>,
        tolerance: &Tolerance,
    ) -> Result<(), Mismatch> {
        let what = format!("{} result", self.place());
        replay::outcome(&self.case, self.index);
        self.begin(&what)?;
        let actual = actual.into();
        let expected = self.expected_result(&what, &actual)?;
        compare_close(&what, expected, &actual, tolerance)
    }

    /// Compares the outcome of a function that can fail like the Python function raises.
    ///
    /// `Ok` is compared like [`Call::compare_result`]. `Err` holds the error that stands
    /// for the Python exception, compared like [`Call::compare_raised`]: class and
    /// message.
    ///
    /// # Errors
    ///
    /// The differences.
    pub fn compare_outcome<V: Into<Value>, E: PyException>(
        &self,
        actual: Result<V, E>,
    ) -> Result<(), Mismatch> {
        match actual {
            Ok(value) => self.compare_result(value),
            Err(error) => self.compare_raised(&error),
        }
    }

    /// Checks that the recorded call raised the exception an error stands for: the same
    /// class and the same message.
    ///
    /// # Errors
    ///
    /// If the recorded call returned, or raised another class or another message.
    pub fn compare_raised(&self, actual: &impl PyException) -> Result<(), Mismatch> {
        let what = format!("{} result", self.place());
        replay::outcome(&self.case, self.index);
        self.begin(&what)?;
        let (class, message) = (actual.class_name(), actual.to_string());
        let expected = match (&self.raised, &self.result) {
            (Some(raised), _) if raised.kind == class && raised.message == message => {
                return Ok(());
            }
            (Some(_), _) => self.raised_text(),
            (None, Some(result)) => result.describe(),
            (None, None) => unreachable!("a call has a result or an exception"),
        };
        Err(Mismatch::outcome(
            what,
            expected,
            format!("exception {class}: {message}"),
        ))
    }

    /// Compares an argument after the call bit for bit with the recorded one.
    ///
    /// For output arguments: pass what the Rust function wrote. It also catches a write to
    /// an argument the Python function left alone.
    ///
    /// # Errors
    ///
    /// The differences, or that the call has no such argument.
    pub fn compare_after(&self, name: &str, actual: impl Into<Value>) -> Result<(), Mismatch> {
        let what = format!("{} argument {name:?} after the call", self.place());
        replay::after(&self.case, self.index, name);
        self.begin(&what)?;
        match self.arg_after(name) {
            Ok(expected) => compare_identical(&what, expected, &actual.into()),
            Err(error) => Err(Mismatch::outcome(
                what,
                "an argument".to_owned(),
                error.to_string(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Report;

    const REFERENCE: &str = r#""reference": {"commit": "abc", "python": "3.13.13", "lock": "0f",
            "libraries": {"numpy": "2.4.6"},
            "platform": {"system": "Linux", "machine": "x86_64", "libc": "glibc 2.43",
                "simd": ["X86_V2", "X86_V3"]}},
        "pinned": {"TZ": "UTC"}"#;

    fn named(name: &str, function: &str, rest: &str) -> Result<Case, String> {
        Case::from_json(&format!(
            r#"{{"format": "eos-golden/2", "case": "{name}", "function": "{function}",
                "description": "A demo.", {REFERENCE}, {rest}}}"#
        ))
    }

    fn case(rest: &str) -> Result<Case, String> {
        named("demo/half", "demo:half", rest)
    }

    /// Returns a case that is registered for a replay, like a case loaded from a file.
    fn replayed(rest: &str) -> Case {
        let loaded = case(rest).unwrap();
        loaded.register();
        loaded
    }

    /// Returns the message `Report::finish` fails with.
    fn failure(report: Report) -> String {
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| report.finish()))
            .expect_err("the report must fail");
        panic.downcast_ref::<String>().cloned().unwrap_or_default()
    }

    #[test]
    fn a_case_with_every_kind_of_value_loads() {
        let loaded = case(
            r#""shared": {"s0": {"$nd": {"dtype": "<f8", "shape": [2], "b64": "AAAAAAAA8D8AAAAAAAAAgA=="}}},
            "calls": [{"label": "all kinds", "args": {
                "none": null, "flag": true, "count": -3, "text": "abc",
                "x": {"$f64": "3fe0000000000000", "repr": "0.5"},
                "nan": {"$f64": "fff8000000000000", "repr": "nan"},
                "scalar": {"$np": {"dtype": "<f8", "b64": "AAAAAAAA4D8="}, "repr": "0.5"},
                "raw": {"$bytes": "AAEC"},
                "values": {"$shared": "s0"},
                "ints": {"$nd": {"dtype": "<i8", "shape": [1, 1], "b64": "/v////////8="}},
                "nested": {"items": [1, {"$f64": "8000000000000000"}]}},
              "after": {"values": {"$nd": {"dtype": "<f8", "shape": [2], "b64": "AAAAAAAAAAAAAAAAAAAAAA=="}}},
              "result": {"$f64": "3fd0000000000000", "repr": "0.25"}}]"#,
        )
        .unwrap();
        assert_eq!(loaded.name, "demo/half");
        assert_eq!(loaded.reference.platform.libc, "glibc 2.43");
        assert_eq!(loaded.reference.platform.simd, ["X86_V2", "X86_V3"]);
        assert_eq!(loaded.reference.lock, "0f");
        assert_eq!(loaded.reference.libraries["numpy"], "2.4.6");
        assert_eq!(loaded.pinned["TZ"], "UTC");
        let call = &loaded.calls[0];
        assert!(call.arg("none").unwrap().is_null());
        assert!(call.arg("flag").unwrap().as_bool().unwrap());
        assert_eq!(call.arg("count").unwrap().as_i64().unwrap(), -3);
        assert_eq!(call.arg("text").unwrap().as_str().unwrap(), "abc");
        assert_eq!(
            call.arg("x").unwrap().as_f64().unwrap().to_bits(),
            0.5_f64.to_bits()
        );
        assert!(call.arg("nan").unwrap().as_f64().unwrap().is_nan());
        assert_eq!(call.arg("raw").unwrap().as_bytes().unwrap(), &[0, 1, 2]);
        let values = call.arg("values").unwrap().to_f64s().unwrap();
        assert_eq!(values[0].to_bits(), 1.0_f64.to_bits());
        assert_eq!(values[1].to_bits(), (-0.0_f64).to_bits());
        let ints = call.arg("ints").unwrap().to_ndarray_i64().unwrap();
        assert_eq!((ints.shape(), ints[[0, 0]]), (&[1, 1][..], -2));
        let items = call
            .arg("nested")
            .unwrap()
            .get("items")
            .unwrap()
            .as_list()
            .unwrap();
        assert_eq!(items[1].as_f64().unwrap().to_bits(), (-0.0_f64).to_bits());
        assert_eq!(
            call.arg_after("values").unwrap().to_f64s().unwrap(),
            vec![0.0, 0.0]
        );
        assert_eq!(call.arg_after("count").unwrap().as_i64().unwrap(), -3);
        assert_eq!(call.changed().collect::<Vec<_>>(), vec!["values"]);
        assert!(call.compare_result(0.25).is_ok());
        // The arguments keep the order of the parameters.
        let names: Vec<&str> = call.args().keys().map(String::as_str).collect();
        assert_eq!(
            names,
            [
                "none", "flag", "count", "text", "x", "nan", "scalar", "raw", "values", "ints",
                "nested"
            ]
        );
    }

    #[test]
    fn a_numpy_scalar_is_not_a_python_float() {
        let loaded = case(
            r#""calls": [{"label": "scalar", "args": {
                "x": {"$np": {"dtype": "<f8", "b64": "AAAAAAAA4D8="}, "repr": "0.5"},
                "n": {"$np": {"dtype": "<i8", "b64": "/v////////8="}, "repr": "-2"},
                "flag": {"$np": {"dtype": "|b1", "b64": "AQ=="}, "repr": "True"}},
              "result": {"$np": {"dtype": "<f8", "b64": "AAAAAAAA0D8="}, "repr": "0.25"}}]"#,
        )
        .unwrap();
        let call = &loaded.calls[0];
        assert_eq!(call.arg("x").unwrap().as_np_f64().unwrap(), 0.5);
        assert_eq!(call.arg("n").unwrap().as_np_i64().unwrap(), -2);
        assert!(call.arg("flag").unwrap().as_np_bool().unwrap());
        // The typed readers of Python values refuse a numpy scalar and the other way round.
        assert!(call.arg("x").unwrap().as_f64().is_err());
        assert!(call.arg("n").unwrap().as_i64().is_err());
        assert!(call.arg("flag").unwrap().as_bool().is_err());
        assert!(call.compare_result(Value::np_f64(0.25)).is_ok());
        let float = call.compare_result(0.25).unwrap_err().to_string();
        assert!(float.contains("numpy"), "{float}");
    }

    #[test]
    fn the_memory_layout_of_an_array_is_kept() {
        // np.asfortranarray([[1., 2.], [3., 4.]]) and a[::2] of arange(4.): bytes in index order.
        let loaded = case(
            r#""calls": [{"label": "layouts", "args": {
                "fortran": {"$nd": {"dtype": "<f8", "shape": [2, 2], "order": "F",
                    "b64": "AAAAAAAA8D8AAAAAAAAAQAAAAAAAAAhAAAAAAAAAEEA="}},
                "view": {"$nd": {"dtype": "<f8", "shape": [2], "order": "strided", "strides": [16],
                    "b64": "AAAAAAAAAAAAAAAAAAAAQA=="}}},
              "result": null}]"#,
        )
        .unwrap();
        let call = &loaded.calls[0];
        let fortran = call.arg("fortran").unwrap().as_array().unwrap();
        assert_eq!(fortran.layout(), &Layout::Fortran);
        // A reader that takes the elements in C order must say that it ignores the layout.
        assert!(fortran.to_f64().is_err());
        assert_eq!(
            fortran.in_c_order().to_f64().unwrap(),
            vec![1.0, 2.0, 3.0, 4.0]
        );
        let view = call.arg("view").unwrap().as_array().unwrap();
        assert_eq!(view.layout(), &Layout::Strided(vec![16]));
        assert!(call.arg("view").unwrap().to_f64s().is_err());
        assert_eq!(view.in_c_order().to_f64().unwrap(), vec![0.0, 2.0]);
    }

    #[test]
    fn a_compressed_array_loads() {
        // base64 of zlib.compress(np.zeros(40).tobytes(), 9)
        let loaded = case(
            r#""calls": [{"label": "zeros", "args": {}, "result":
                {"$nd": {"dtype": "<f8", "shape": [40], "zlib": "eNpjYBgFlAAAAUAAAQ=="}}}]"#,
        )
        .unwrap();
        assert_eq!(
            loaded.calls[0].result().unwrap().to_f64s().unwrap(),
            vec![0.0; 40]
        );
    }

    #[test]
    fn an_exception_is_compared_by_class_and_message() {
        let loaded = case(
            r#""calls": [{"label": "zero", "args": {},
                "raises": {"type": "ZeroDivisionError", "message": "float division by zero"}}]"#,
        )
        .unwrap();
        let call = &loaded.calls[0];
        assert_eq!(call.raised().unwrap().kind, "ZeroDivisionError");
        let same = eos_numeric::py::ZeroDivisionError::FloatDivision;
        assert!(call.compare_raised(&same).is_ok());
        assert!(call.compare_outcome::<f64, _>(Err(same)).is_ok());
        let by_name = Exception::new("ZeroDivisionError", "float division by zero");
        assert!(call.compare_raised(&by_name).is_ok());

        // The message of numba for the same division.
        let other_message = eos_numeric::py::ZeroDivisionError::Division;
        let wrong = call.compare_raised(&other_message).unwrap_err().to_string();
        assert!(
            wrong.contains("expected exception ZeroDivisionError: float division by zero"),
            "{wrong}"
        );
        assert!(
            wrong.contains("actual   exception ZeroDivisionError: division by zero"),
            "{wrong}"
        );
        let other_class = Exception::new("ValueError", "float division by zero");
        assert!(call.compare_raised(&other_class).is_err());
        let returned = call.compare_result(1.0).unwrap_err().to_string();
        assert!(returned.contains("float 1.0"), "{returned}");

        let returns = case(r#""calls": [{"label": "one", "args": {}, "result": 1}]"#).unwrap();
        let raised = returns.calls[0].compare_raised(&same).unwrap_err();
        assert_eq!(raised.differences[0].expected, "int 1");
    }

    #[test]
    fn malformed_cases_are_rejected() {
        for (rest, expected) in [
            (r#""calls": []"#, "at least one call"),
            (
                r#""calls": [{"label": "a", "args": {}}]"#,
                "either a result or an exception",
            ),
            (
                r#""calls": [{"label": "a", "args": {"x": 0.5}, "result": null}]"#,
                "floats are $f64 objects",
            ),
            (
                r#""calls": [{"label": "a", "args": {}, "result": {"$f64": "3fe0", "repr": "0.5"}}]"#,
                "16 hex digits",
            ),
            (
                r#""calls": [{"label": "a", "args": {},
                    "result": {"$f64": "3fe0000000000000", "repr": "0.25"}}]"#,
                "is not the float with bits",
            ),
            (
                r#""calls": [{"label": "a", "args": {},
                    "result": {"$nd": {"dtype": "<f8", "shape": [3], "b64": "AAAAAAAA8D8="}}}]"#,
                "cannot have 8 bytes",
            ),
            (
                r#""calls": [{"label": "a", "args": {},
                    "result": {"$nd": {"dtype": "<c16", "shape": [0], "b64": ""}}}]"#,
                "is not supported",
            ),
            (
                r#""calls": [{"label": "a", "args": {},
                    "result": {"$nd": {"dtype": ">f8", "shape": [0], "b64": ""}}}]"#,
                "is not supported",
            ),
            (
                r#""calls": [{"label": "a", "args": {}, "result": {"$shared": "s9"}}]"#,
                "shared value \"s9\" is missing",
            ),
            (
                // A bool array holds the bytes 0 and 1 only.
                r#""calls": [{"label": "a", "args": {},
                    "result": {"$nd": {"dtype": "|b1", "shape": [2], "b64": "Av8="}}}]"#,
                "bool",
            ),
            (
                r#""calls": [{"label": "a", "args": {},
                    "result": {"$nd": {"dtype": "<f8", "shape": [0], "order": "K", "b64": ""}}}]"#,
                "array order \"K\" is not supported",
            ),
            (
                r#""calls": [{"label": "a", "args": {},
                    "result": {"$nd": {"dtype": "<f8", "shape": [0], "order": "strided", "b64": ""}}}]"#,
                "\"strides\" is missing",
            ),
            (
                r#""calls": [{"label": "a", "args": {}, "result": {"a": 1, "a": 2}}]"#,
                "holds the key \"a\" twice",
            ),
            (
                r#""calls": [{"label": "a", "args": {}, "result": 1},
                    {"label": "a", "args": {}, "result": 2}]"#,
                "label \"a\" is used twice",
            ),
            (
                r#""calls": [{"label": "a", "args": {}, "result": 1, "extra": 2}]"#,
                "unexpected entry \"extra\"",
            ),
            (
                r#""calls": [{"label": "a", "args": {}, "after": {"x": 1}, "result": 1}]"#,
                "\"x\" is not an argument",
            ),
            (
                r#""calls": [{"label": "a", "args": {}, "result": 1,
                    "aliases": [{"kind": "equal", "paths": ["args.a", "result"]}]}]"#,
                "alias kind \"equal\" is not known",
            ),
            (
                r#""calls": [{"label": "a", "args": {}, "result": 1,
                    "aliases": [{"kind": "same", "paths": ["args.a"]}]}]"#,
                "at least two paths",
            ),
        ] {
            let error = case(rest).unwrap_err();
            assert!(error.contains(expected), "{rest}: {error}");
        }
        let other = Case::from_json(r#"{"format": "eos-golden/1"}"#).unwrap_err();
        assert!(other.contains("this crate reads"), "{other}");
    }

    #[test]
    fn a_case_names_its_function() {
        let calls = r#""calls": [{"label": "a", "args": {}, "result": 1}]"#;
        for (name, function) in [
            ("demo/half", "demo:half"),
            ("demo/half_each", "demo:half"),
            ("models/inverter/half", "akkudoktoreos.models:Inverter.half"),
            (
                "numeric/njit_true_div",
                "parity.targets.numeric:njit_true_div",
            ),
            ("half/zeros", "demo:half"),
        ] {
            assert!(named(name, function, calls).is_ok(), "{name} {function}");
        }
        for (name, function) in [
            // The file of one function under the name of another.
            (
                "numeric/njit_true_div",
                "parity.targets.numeric:python_true_div",
            ),
            ("demo/halfway", "demo:half"),
            ("demo/other", "demo:half"),
            ("demo/half", "demo:"),
        ] {
            let error = named(name, function, calls).unwrap_err();
            assert!(error.contains("does not name its function"), "{error}");
        }
    }

    #[test]
    fn a_file_holds_the_case_of_its_name() {
        let folder = std::env::temp_dir().join(format!("eos-parity-test-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("demo")).unwrap();
        let content = format!(
            r#"{{"format": "eos-golden/2", "case": "demo/half", "function": "demo:half",
                "description": "A demo.", {REFERENCE},
                "calls": [{{"label": "a", "args": {{}}, "result": 1}}]}}"#
        );
        let right = folder.join("demo/half.json");
        let wrong = folder.join("demo/half_other.json");
        std::fs::write(&right, &content).unwrap();
        std::fs::write(&wrong, &content).unwrap();
        let loaded = Case::load_file(&right);
        let refused = Case::load_file(&wrong);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(loaded.unwrap().name, "demo/half");
        let error = refused.unwrap_err().to_string();
        assert!(
            error.contains("the file holds the case \"demo/half\""),
            "{error}"
        );
        // Forget the registered case.
        drop(Report::new());
    }

    const SWEEP: &str = r#""calls": [{"label": "sweep", "sweep": {"count": 2, "args": ["x"]},
        "args": {"x": {"$nd": {"dtype": "<f8", "shape": [2], "b64": "AAAAAAAA8D8AAAAAAAAAQA=="}},
            "scale": 2},
        "result": {"$nd": {"dtype": "<f8", "shape": [2], "b64": "AAAAAAAA4D8AAAAAAADwPw=="}}}]"#;

    #[test]
    fn a_sweep_says_how_many_elements_it_has() {
        let loaded = case(SWEEP).unwrap();
        let call = &loaded.calls[0];
        assert_eq!(call.sweep().unwrap().args, ["x"]);
        assert_eq!(call.sweep_count().unwrap(), 2);
        let plain = case(r#""calls": [{"label": "a", "args": {}, "result": 1}]"#).unwrap();
        assert!(plain.calls[0].sweep().is_none());
        assert!(plain.calls[0].sweep_count().is_err());
    }

    #[test]
    fn an_emptied_or_shortened_sweep_is_rejected() {
        let empty = r#"{"$nd": {"dtype": "<f8", "shape": [0], "b64": ""}}"#;
        let empty_int = r#"{"$nd": {"dtype": "<i4", "shape": [0], "b64": ""}}"#;
        let two = r#"{"$nd": {"dtype": "<f8", "shape": [2], "b64": "AAAAAAAA8D8AAAAAAAAAQA=="}}"#;
        let call = |count: usize, x: &str, result: &str| {
            format!(
                r#""calls": [{{"label": "sweep", "sweep": {{"count": {count}, "args": ["x"]}},
                    "args": {{"x": {x}}}, "result": {result}}}]"#
            )
        };
        assert!(case(&call(2, two, two)).is_ok());
        assert!(case(&call(2, two, &format!(r#"{{"a": {two}, "n": 3}}"#))).is_ok());
        for (rest, expected) in [
            // Every array emptied, the count with them.
            (call(0, empty, empty), "has swept arguments and elements"),
            // The arrays emptied, the count kept.
            (call(2, empty, empty), "its argument \"x\" has Some(0)"),
            // The result replaced by an empty array of another type.
            (call(2, two, empty_int), "its results have [Some(0)]"),
            (call(2, two, "1"), "its results have [None]"),
            (
                call(2, two, &format!(r#"{{"a": {two}, "b": {empty}}}"#)),
                "its results have [Some(2), Some(0)]",
            ),
            (call(2, "2", two), "its argument \"x\" has None"),
            (
                r#""calls": [{"label": "sweep", "sweep": {"count": 2, "args": ["y"]},
                    "args": {}, "result": 1}]"#
                    .to_owned(),
                "its argument \"y\" has None",
            ),
            (
                r#""calls": [{"label": "sweep", "sweep": {"count": 2, "args": []},
                    "args": {}, "result": 1}]"#
                    .to_owned(),
                "has swept arguments and elements",
            ),
        ] {
            let error = case(&rest).unwrap_err();
            assert!(error.contains(expected), "{rest}: {error}");
        }
    }

    const TWO_CALLS: &str = r#""calls": [
        {"label": "first", "args": {"out": [1]}, "after": {"out": [2]}, "result": 1},
        {"label": "second", "args": {}, "result": {"a": 1, "b": 2}}]"#;

    #[test]
    fn a_report_passes_when_every_call_was_compared_in_full() {
        let loaded = replayed(TWO_CALLS);
        let mut report = Report::new();
        report.add(loaded.calls[0].compare_result(1_i64));
        report.add(loaded.calls[0].compare_after("out", Value::list([2_i64])));
        report.add(loaded.calls[1].compare_result_entry("a", 1_i64));
        report.add(loaded.calls[1].compare_result_entry("b", 2_i64));
        report.finish();

        let loaded = replayed(TWO_CALLS);
        let mut report = Report::new();
        report.add(loaded.calls[0].compare_result(1_i64));
        report.add(loaded.calls[0].compare_after("out", Value::list([2_i64])));
        loaded.calls[1].skip("no Rust type holds this input");
        report.finish();
    }

    #[test]
    fn a_report_fails_for_calls_that_were_not_compared() {
        let loaded = replayed(TWO_CALLS);
        let mut report = Report::new();
        report.add(loaded.calls[0].compare_result(1_i64));
        report.add(loaded.calls[0].compare_after("out", Value::list([2_i64])));
        let message = failure(report);
        assert!(
            message.contains(
                "demo/half: 1 of 2 calls were not compared in full, the first is call 1 \
                 (\"second\"): the result not compared"
            ),
            "{message}"
        );
        // The failed report left nothing behind.
        let mut next = Report::new();
        next.add(Ok(()));
        next.finish();
    }

    #[test]
    fn a_report_fails_for_a_changed_argument_that_was_not_compared() {
        let loaded = replayed(TWO_CALLS);
        let mut report = Report::new();
        report.add(loaded.calls[0].compare_result(1_i64));
        report.add(loaded.calls[1].compare_result(Value::map([("a", 1_i64), ("b", 2)])));
        let message = failure(report);
        assert!(
            message.contains("call 0 (\"first\"): the changed argument \"out\" not compared"),
            "{message}"
        );
    }

    #[test]
    fn a_report_fails_for_a_result_entry_that_was_not_compared() {
        let loaded = replayed(TWO_CALLS);
        let mut report = Report::new();
        report.add(loaded.calls[0].compare_result(1_i64));
        report.add(loaded.calls[0].compare_after("out", Value::list([2_i64])));
        report.add(loaded.calls[1].compare_result_entry("a", 1_i64));
        let message = failure(report);
        assert!(
            message.contains("call 1 (\"second\"): the result entries [\"b\"] not compared"),
            "{message}"
        );
        let missing = loaded.calls[1]
            .compare_result_entry("c", 1_i64)
            .unwrap_err();
        assert!(missing.to_string().contains("\"c\""), "{missing}");
    }

    #[test]
    fn an_inspected_case_is_not_replayed() {
        let loaded = case(TWO_CALLS).unwrap();
        let mut report = Report::new();
        report.add(loaded.calls[0].compare_result(1_i64));
        report.finish();
    }

    #[test]
    #[should_panic(expected = "skipping a call needs a reason")]
    fn a_skip_needs_a_reason() {
        let loaded = case(TWO_CALLS).unwrap();
        loaded.calls[0].skip(" ");
    }

    const ALIASED: &str = r#""calls": [{"label": "in place",
        "args": {"a": {"$shared": "s0"}, "out": {"$shared": "s0"}},
        "after": {"a": [2], "out": [2]}, "result": {"$shared": "s0"},
        "aliases": [{"kind": "same", "paths": ["args.a", "args.out"]},
            {"kind": "overlap", "paths": ["args.out", "result"]}]}],
        "shared": {"s0": [1]}"#;

    #[test]
    fn the_aliases_of_a_call_must_be_read() {
        let loaded = replayed(ALIASED);
        let call = &loaded.calls[0];
        let unread = call.compare_result(Value::list([1_i64])).unwrap_err();
        let message = unread.to_string();
        assert!(
            message.contains("Same args.a = args.out; Overlap args.out = result"),
            "{message}"
        );
        assert!(
            message.contains("the aliases of the call were not read"),
            "{message}"
        );
        assert!(call.compare_after("out", Value::list([2_i64])).is_err());

        let aliases = call.aliases();
        assert_eq!(aliases[0].kind, AliasKind::Same);
        assert_eq!(aliases[0].paths, ["args.a", "args.out"]);
        assert_eq!(aliases[1].kind, AliasKind::Overlap);
        let mut report = Report::new();
        report.add(call.compare_result(Value::list([1_i64])));
        report.add(call.compare_after("a", Value::list([2_i64])));
        report.add(call.compare_after("out", Value::list([2_i64])));
        report.finish();
    }
}
