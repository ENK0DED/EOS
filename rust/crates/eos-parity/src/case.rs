//! Loading of golden case files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value as Json;

use crate::compare::{Mismatch, Tolerance, compare_close, compare_identical};
use crate::{Array, DType, Error, Value};

/// The format this crate reads, the `format` entry of a case file.
const FORMAT: &str = "eos-golden/1";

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

/// The machine a case was recorded on. Results of the math library belong to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    /// The operating system, e.g. `Linux`.
    pub system: String,
    /// The processor architecture, e.g. `x86_64`.
    pub machine: String,
    /// The C library with its version, e.g. `glibc 2.43`.
    pub libc: String,
}

/// The Python reference a case was recorded from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    /// The commit of the Python sources.
    pub commit: String,
    /// The Python version.
    pub python: String,
    /// The versions of the libraries, by name.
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

/// One recorded call of the function of a case.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The name of the case, for messages.
    case: String,
    /// The position of the call in the case, from 0.
    pub index: usize,
    /// What the call covers.
    pub label: String,
    args: BTreeMap<String, Value>,
    after: BTreeMap<String, Value>,
    result: Option<Value>,
    raised: Option<Raised>,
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
    shared: &'a BTreeMap<String, Value>,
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

fn text_map(json: &Json, place: &str) -> Parsed<BTreeMap<String, String>> {
    let object = json
        .as_object()
        .ok_or_else(|| format!("{place}: expected an object"))?;
    object
        .iter()
        .map(|(key, value)| Ok((key.clone(), text(value, place)?)))
        .collect()
}

/// Returns the float of a `$f64` object, checked against its decimal text if it has one.
fn float(object: &serde_json::Map<String, Json>, place: &str) -> Parsed<f64> {
    let hex = object["$f64"]
        .as_str()
        .ok_or_else(|| format!("{place}: $f64 is not a string"))?;
    if hex.len() != 16 {
        return Err(format!("{place}: $f64 {hex:?} does not have 16 hex digits"));
    }
    let bits = u64::from_str_radix(hex, 16)
        .map_err(|_| format!("{place}: $f64 {hex:?} does not have 16 hex digits"))?;
    let value = f64::from_bits(bits);
    for (key, other) in object {
        match key.as_str() {
            "$f64" => {}
            "repr" => {
                let decimal: Option<f64> = other.as_str().and_then(|repr| repr.parse().ok());
                let same =
                    decimal.is_some_and(|d| d.to_bits() == bits || (d.is_nan() && value.is_nan()));
                if !same {
                    return Err(format!(
                        "{place}: repr {other} is not the float with bits {hex}"
                    ));
                }
            }
            _ => return Err(format!("{place}: unexpected entry {key:?} next to $f64")),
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

/// Returns the array of the inner object of a `$nd` value.
fn array(inner: &Json, place: &str) -> Parsed<Array> {
    let code = text(entry(inner, "dtype", place)?, place)?;
    let dtype = DType::from_code(&code)
        .ok_or_else(|| format!("{place}: element type {code:?} is not supported"))?;
    let shape = entry(inner, "shape", place)?
        .as_array()
        .ok_or_else(|| format!("{place}: shape is not a list"))?
        .iter()
        .map(|length| length.as_u64().and_then(|n| usize::try_from(n).ok()))
        .collect::<Option<Vec<usize>>>()
        .ok_or_else(|| format!("{place}: shape is not a list of lengths"))?;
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
    Array::from_bytes(dtype, &shape, bytes).map_err(|error| format!("{place}: {error}"))
}

impl Reader<'_> {
    /// Returns the value of a golden value.
    fn value(&self, json: &Json, place: &str) -> Parsed<Value> {
        match json {
            Json::Null => Ok(Value::Null),
            Json::Bool(value) => Ok(Value::Bool(*value)),
            Json::String(value) => Ok(Value::Str(value.clone())),
            Json::Number(number) => number.as_i64().map(Value::Int).ok_or_else(|| {
                format!("{place}: number {number} is not a 64 bit int (floats are $f64 objects)")
            }),
            Json::Array(items) => items
                .iter()
                .enumerate()
                .map(|(position, item)| self.value(item, &format!("{place}[{position}]")))
                .collect::<Parsed<Vec<Value>>>()
                .map(Value::List),
            Json::Object(object) => {
                if object.contains_key("$f64") {
                    float(object, place).map(Value::Float)
                } else if let Some(inner) = object.get("$nd") {
                    array(inner, place).map(Value::Array)
                } else if let Some(encoded) = object.get("$bytes") {
                    decode_base64(encoded, place).map(Value::Bytes)
                } else if let Some(name) = object.get("$shared") {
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

    /// Returns the values of a JSON object, by key.
    fn map(&self, json: &Json, place: &str) -> Parsed<BTreeMap<String, Value>> {
        let object = json
            .as_object()
            .ok_or_else(|| format!("{place}: expected an object"))?;
        object
            .iter()
            .map(|(key, item)| Ok((key.clone(), self.value(item, &format!("{place}.{key}"))?)))
            .collect()
    }

    fn call(&self, json: &Json, case: &str, index: usize) -> Parsed<Call> {
        let place = format!("calls[{index}]");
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
        Ok(Call {
            case: case.to_owned(),
            index,
            label: text(entry(json, "label", &place)?, &place)?,
            args: self.map(entry(json, "args", &place)?, &format!("{place}.args"))?,
            after: match json.get("after") {
                Some(after) => self.map(after, &format!("{place}.after"))?,
                None => BTreeMap::new(),
            },
            result,
            raised,
        })
    }
}

fn parse(json: &Json) -> Parsed<Case> {
    let format = text(entry(json, "format", "case")?, "format")?;
    if format != FORMAT {
        return Err(format!("format is {format:?}, this crate reads {FORMAT:?}"));
    }
    let name = text(entry(json, "case", "case")?, "case")?;
    let reference = entry(json, "reference", "case")?;
    let platform = entry(reference, "platform", "reference")?;
    let empty = BTreeMap::new();
    let shared = match json.get("shared") {
        Some(shared) => Reader { shared: &empty }.map(shared, "shared")?,
        None => BTreeMap::new(),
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
    Ok(Case {
        function: text(entry(json, "function", "case")?, "function")?,
        description: text(entry(json, "description", "case")?, "description")?,
        reference: Reference {
            commit: text(entry(reference, "commit", "reference")?, "reference.commit")?,
            python: text(entry(reference, "python", "reference")?, "reference.python")?,
            libraries: text_map(
                entry(reference, "libraries", "reference")?,
                "reference.libraries",
            )?,
            platform: Platform {
                system: text(entry(platform, "system", "platform")?, "platform.system")?,
                machine: text(entry(platform, "machine", "platform")?, "platform.machine")?,
                libc: text(entry(platform, "libc", "platform")?, "platform.libc")?,
            },
        },
        pinned: text_map(entry(json, "pinned", "case")?, "pinned")?,
        name,
        calls,
    })
}

impl Case {
    /// Loads the case with the given name from the golden folder ([`golden_dir`]).
    ///
    /// The name is the path below the folder without `.json`, e.g.
    /// `models/inverter/ac_charge_factor`.
    ///
    /// # Errors
    ///
    /// If the file cannot be read or is not a golden case of the supported format.
    pub fn load(name: &str) -> Result<Self, Error> {
        Self::load_file(&golden_dir().join(format!("{name}.json")))
    }

    /// Loads the case of a file.
    ///
    /// # Errors
    ///
    /// If the file cannot be read or is not a golden case of the supported format.
    pub fn load_file(path: &Path) -> Result<Self, Error> {
        let content = std::fs::read_to_string(path).map_err(|source| Error::Io {
            path: path.to_owned(),
            source,
        })?;
        Self::from_json(&content).map_err(|message| Error::Format {
            path: path.to_owned(),
            message,
        })
    }

    /// Returns the case of the text of a case file, or what is wrong with the text.
    fn from_json(content: &str) -> Result<Self, String> {
        let json: Json = serde_json::from_str(content).map_err(|error| error.to_string())?;
        parse(&json)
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

    /// Returns the recorded result, or a mismatch if the call raised.
    fn expected_result(&self, actual: &Value) -> Result<&Value, Mismatch> {
        self.result.as_ref().ok_or_else(|| {
            let raised = self
                .raised
                .as_ref()
                .expect("a call has a result or an exception");
            Mismatch::outcome(
                format!("{} result", self.place()),
                format!("exception {}: {}", raised.kind, raised.message),
                actual.describe(),
            )
        })
    }

    /// Compares a result bit for bit with the recorded one (a NaN equals any NaN).
    ///
    /// # Errors
    ///
    /// The differences, or that the recorded call raised.
    pub fn compare_result(&self, actual: impl Into<Value>) -> Result<(), Mismatch> {
        let actual = actual.into();
        let expected = self.expected_result(&actual)?;
        compare_identical(&format!("{} result", self.place()), expected, &actual)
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
        let actual = actual.into();
        let expected = self.expected_result(&actual)?;
        compare_close(
            &format!("{} result", self.place()),
            expected,
            &actual,
            tolerance,
        )
    }

    /// Compares the outcome of a function that can fail like the Python function raises.
    ///
    /// `Ok` is compared like [`Call::compare_result`]. `Err` holds the name of the Python
    /// exception the failure stands for, which must be the recorded one.
    ///
    /// # Errors
    ///
    /// The differences.
    pub fn compare_outcome<V: Into<Value>>(&self, actual: Result<V, &str>) -> Result<(), Mismatch> {
        match actual {
            Ok(value) => self.compare_result(value),
            Err(kind) => self.compare_raised(kind),
        }
    }

    /// Checks that the recorded call raised the exception with the given class name.
    ///
    /// # Errors
    ///
    /// If the recorded call returned or raised another exception.
    pub fn compare_raised(&self, kind: &str) -> Result<(), Mismatch> {
        let expected = match (&self.raised, &self.result) {
            (Some(raised), _) if raised.kind == kind => return Ok(()),
            (Some(raised), _) => format!("exception {}: {}", raised.kind, raised.message),
            (None, Some(result)) => result.describe(),
            (None, None) => unreachable!("a call has a result or an exception"),
        };
        Err(Mismatch::outcome(
            format!("{} result", self.place()),
            expected,
            format!("exception {kind}"),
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

    const HEAD: &str = r#""format": "eos-golden/1", "case": "demo/half",
        "function": "demo:half", "description": "A demo.",
        "reference": {"commit": "abc", "python": "3.13.13",
            "libraries": {"numpy": "2.4.6"},
            "platform": {"system": "Linux", "machine": "x86_64", "libc": "glibc 2.43"}},
        "pinned": {"TZ": "UTC"}"#;

    fn case(rest: &str) -> Result<Case, String> {
        Case::from_json(&format!("{{{HEAD}, {rest}}}"))
    }

    #[test]
    fn a_case_with_every_kind_of_value_loads() {
        let loaded = case(
            r#""shared": {"s0": {"$nd": {"dtype": "<f8", "shape": [2], "b64": "AAAAAAAA8D8AAAAAAAAAgA=="}}},
            "calls": [{"label": "all kinds", "args": {
                "none": null, "flag": true, "count": -3, "text": "abc",
                "x": {"$f64": "3fe0000000000000", "repr": "0.5"},
                "nan": {"$f64": "fff8000000000000", "repr": "nan"},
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
    fn an_exception_is_an_outcome() {
        let loaded = case(
            r#""calls": [{"label": "zero", "args": {},
                "raises": {"type": "ZeroDivisionError", "message": "division by zero"}}]"#,
        )
        .unwrap();
        let call = &loaded.calls[0];
        assert_eq!(call.raised().unwrap().kind, "ZeroDivisionError");
        assert!(call.compare_raised("ZeroDivisionError").is_ok());
        assert!(
            call.compare_outcome::<f64>(Err("ZeroDivisionError"))
                .is_ok()
        );
        let wrong = call.compare_raised("ValueError").unwrap_err().to_string();
        assert!(
            wrong.contains("exception ZeroDivisionError: division by zero"),
            "{wrong}"
        );
        let returned = call.compare_result(1.0).unwrap_err().to_string();
        assert!(returned.contains("float 1.0"), "{returned}");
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
                r#""calls": [{"label": "a", "args": {}, "result": {"$shared": "s9"}}]"#,
                "shared value \"s9\" is missing",
            ),
        ] {
            let error = case(rest).unwrap_err();
            assert!(error.contains(expected), "{rest}: {error}");
        }
        let other = Case::from_json(r#"{"format": "eos-golden/2"}"#).unwrap_err();
        assert!(other.contains("this crate reads"), "{other}");
    }
}
