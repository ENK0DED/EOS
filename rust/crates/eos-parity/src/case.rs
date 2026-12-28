//! Loading of golden case files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use eos_numeric::PyException;

use crate::compare::{Mismatch, Tolerance, compare_close, compare_identical};
use crate::json::{self, Json};
use crate::replay::Part;
use crate::value::{Layout, Map};
use crate::{Array, DType, Error, Value, replay};

/// The format this crate reads, the `format` entry of a case file.
const FORMAT: &str = "eos-golden/3";

/// The commit of the Python sources that are the reference: `COMMIT` of
/// `parity/reference.py`. A case recorded from another commit does not load.
pub const REFERENCE_COMMIT: &str = "d7ec2cbeddcde44327d22a8e899880f965bcbf5c";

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
    /// The exception it was raised from (`__cause__`), `None` without a cause.
    pub cause: Option<Box<Raised>>,
}

impl Raised {
    /// The chain as text: `exception Class: message`, each cause after ` from `.
    fn describe(&self) -> String {
        let mut text = format!("exception {}: {}", self.kind, self.message);
        let mut cause = self.cause.as_deref();
        while let Some(raised) = cause {
            text.push_str(&format!(" from {}: {}", raised.kind, raised.message));
            cause = raised.cause.as_deref();
        }
        text
    }

    /// Returns whether `actual` is this exception: the same class and message, and with
    /// `causes` the same at every level of the chain of causes, and a chain as long.
    fn matches(&self, actual: &dyn PyException, causes: bool) -> bool {
        self.kind == actual.class_name()
            && self.message == actual.to_string()
            && (!causes
                || match (self.cause.as_deref(), actual.cause()) {
                    (None, None) => true,
                    (Some(expected), Some(actual)) => expected.matches(actual, causes),
                    _ => false,
                })
    }
}

/// An error as text like [`Raised::describe`], with the chain of its causes if `causes`.
fn describe_exception(actual: &dyn PyException, causes: bool) -> String {
    let mut text = format!("exception {}: {actual}", actual.class_name());
    let mut cause = actual.cause().filter(|_| causes);
    while let Some(raised) = cause {
        text.push_str(&format!(" from {}: {raised}", raised.class_name()));
        cause = raised.cause();
    }
    text
}

/// A Python exception by class name and message, for a replay that has no error type of
/// its own for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exception {
    class: &'static str,
    message: String,
    cause: Option<Box<Exception>>,
}

impl Exception {
    /// Returns the exception of the given class with the given message.
    #[must_use]
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
            cause: None,
        }
    }

    /// Returns the exception raised from `cause` (`raise self from cause`).
    #[must_use]
    pub fn with_cause(mut self, cause: Exception) -> Self {
        self.cause = Some(Box::new(cause));
        self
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

    fn cause(&self) -> Option<&dyn PyException> {
        self.cause.as_deref().map(|cause| cause as &dyn PyException)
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

/// One step of a path into a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathPart {
    /// `args` or `result` at the start of a path, then the name of an argument, a key of
    /// a dict or a field of a dataclass.
    Name(String),
    /// A position in a list or a tuple.
    Index(usize),
}

/// Where a value is in a call: `args`, the name of an argument and the way into it, or
/// `result` and the way into it.
///
/// A list of parts and not a text, so that the key `a.b` of a dict is not the key `b` of
/// a dict `a`. As text ([`std::fmt::Display`]): `args.out`, `args.parts[0]`, `result`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValuePath {
    parts: Vec<PathPart>,
}

impl ValuePath {
    /// Returns the parts of the path. The first is the name `args` or `result`.
    #[must_use]
    pub fn parts(&self) -> &[PathPart] {
        &self.parts
    }

    /// Returns the name of the argument the path leads to or into, `None` for a path
    /// into the result.
    #[must_use]
    pub fn argument(&self) -> Option<&str> {
        match self.parts.as_slice() {
            [PathPart::Name(root), PathPart::Name(name), ..] if root == "args" => Some(name),
            _ => None,
        }
    }

    /// Returns whether the path leads to or into the result.
    #[must_use]
    pub fn is_result(&self) -> bool {
        matches!(self.parts.first(), Some(PathPart::Name(root)) if root == "result")
    }
}

impl std::fmt::Display for ValuePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (position, part) in self.parts.iter().enumerate() {
            match part {
                PathPart::Index(index) => write!(f, "[{index}]")?,
                PathPart::Name(name) if position == 0 => f.write_str(name)?,
                PathPart::Name(name)
                    if !name.is_empty()
                        && name
                            .chars()
                            .all(|letter| letter.is_alphanumeric() || letter == '_') =>
                {
                    write!(f, ".{name}")?;
                }
                PathPart::Name(name) => write!(f, "[{name:?}]")?,
            }
        }
        Ok(())
    }
}

/// An array of a group of arrays that share memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// Where the array is in the call.
    pub path: ValuePath,
    /// The distance in bytes of the first element of the array (the one with the index 0
    /// in every dimension) from the lowest address of the group.
    pub offset: usize,
}

/// Arguments and results of a call that were one object or shared memory in the reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Alias {
    /// The paths are one Python object (an array, a list, a dict, a dataclass that is not
    /// frozen): a change through one shows through the others.
    Same {
        /// The paths of the object.
        paths: Vec<ValuePath>,
    },
    /// Different arrays that are connected by shared elements (views of one array).
    ///
    /// The element with the index `i` of a member is at the address
    /// `offset + sum(i[d] * strides[d])` of the group ([`Array::strides`]), so the offsets
    /// say for every pair of members which of their elements are the same memory. The
    /// members need not overlap in pairs: of `x[:2]`, `x[1:4]` and `x[3:]` the first and
    /// the last share nothing.
    Overlap {
        /// The arrays of the group, in the order of the arguments, the result last.
        members: Vec<Member>,
    },
}

impl Alias {
    /// Returns whether the paths are one object or overlapping arrays.
    #[must_use]
    pub fn kind(&self) -> AliasKind {
        match self {
            Self::Same { .. } => AliasKind::Same,
            Self::Overlap { .. } => AliasKind::Overlap,
        }
    }

    /// Returns the paths of the group.
    #[must_use]
    pub fn paths(&self) -> Vec<&ValuePath> {
        match self {
            Self::Same { paths } => paths.iter().collect(),
            Self::Overlap { members } => members.iter().map(|member| &member.path).collect(),
        }
    }

    /// Returns the group as text, for messages.
    fn describe(&self) -> String {
        match self {
            Self::Same { paths } => {
                let paths: Vec<String> = paths.iter().map(ToString::to_string).collect();
                format!("one object: {}", paths.join(" = "))
            }
            Self::Overlap { members } => {
                let members: Vec<String> = members
                    .iter()
                    .map(|member| format!("{} at byte {}", member.path, member.offset))
                    .collect();
                format!("shared memory: {}", members.join(", "))
            }
        }
    }
}

/// The alias groups of a call.
///
/// The function got its arguments as `before` says. A call can change that: it can put
/// one argument into another, and its result can be an argument or a view of one. `after`
/// holds the groups of the arguments and the result as they were after the call (equal to
/// `before` if the call changed nothing and its result is a new object).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Aliases {
    /// The groups of the arguments before the call.
    pub before: Vec<Alias>,
    /// The groups of the arguments and the result after the call.
    pub after: Vec<Alias>,
}

impl Aliases {
    /// Returns whether the call has no alias group, neither before nor after.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.before.is_empty() && self.after.is_empty()
    }

    /// Returns the groups before the call, then those after it.
    pub fn all(&self) -> impl Iterator<Item = &Alias> {
        self.before.iter().chain(&self.after)
    }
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
    /// The case records the causes of exceptions, which are then compared.
    causes: bool,
    aliases: Aliases,
    /// Where the comparisons of the call are noted.
    replay: replay::Place,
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
    /// The case records the causes of exceptions (`"causes": true`).
    causes: bool,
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

/// Returns the exception of a `raises` entry, with the chain of its causes in a case that
/// records them.
fn raised(json: &Json, place: &str, causes: bool) -> Parsed<Raised> {
    let allowed: &[&str] = if causes {
        &["type", "message", "cause"]
    } else {
        &["type", "message"]
    };
    only(object(json, place)?, allowed, place)?;
    let cause = match json.get("cause") {
        Some(cause) => Some(Box::new(raised(cause, &format!("{place}.cause"), causes)?)),
        None => None,
    };
    Ok(Raised {
        kind: text(entry(json, "type", place)?, place)?,
        message: text(entry(json, "message", place)?, place)?,
        cause,
    })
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

/// Returns whether numpy takes an array with these strides as C-contiguous (`fortran`:
/// as Fortran-contiguous). An array without elements is both, and the stride of a
/// dimension of the length 1 does not count.
fn contiguous(shape: &[usize], strides: &[isize], size: usize, fortran: bool) -> bool {
    if shape.contains(&0) {
        return true;
    }
    let mut step = isize::try_from(size).expect("at most 8 bytes");
    let mut dimensions: Vec<usize> = (0..shape.len()).collect();
    if !fortran {
        dimensions.reverse();
    }
    for dimension in dimensions {
        if shape[dimension] != 1 {
            if strides[dimension] != step {
                return false;
            }
            step = step.saturating_mul(isize::try_from(shape[dimension]).unwrap_or(isize::MAX));
        }
    }
    true
}

/// Returns the memory layout of the inner object of a `$nd` value.
///
/// The recorder writes one form for each layout: nothing for an array numpy takes as
/// C-contiguous, `F` for one that is Fortran-contiguous only, the strides for every other.
/// Another form is rejected: it would be a second text for the same array, or a layout no
/// array has.
fn layout(inner: &Json, shape: &[usize], size: usize, place: &str) -> Parsed<Layout> {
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
        "F" => {
            if inner.get("strides").is_some() {
                return Err(format!("{place}: strides with the order \"F\""));
            }
            let mut strides = vec![0_isize; shape.len()];
            let mut step = isize::try_from(size).expect("at most 8 bytes");
            for (stride, &length) in strides.iter_mut().zip(shape) {
                *stride = step;
                step = step.saturating_mul(isize::try_from(length).unwrap_or(isize::MAX));
            }
            if contiguous(shape, &strides, size, false) {
                return Err(format!(
                    "{place}: an array of the shape {shape:?} in Fortran order is in C order \
                     as well, which has no order entry"
                ));
            }
            Ok(Layout::Fortran)
        }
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
            if strides.len() != shape.len() {
                return Err(format!(
                    "{place}: {} strides for {} dimensions",
                    strides.len(),
                    shape.len()
                ));
            }
            for (fortran, name) in [
                (false, "C order, which has no order entry"),
                (true, "Fortran order, which is the order \"F\""),
            ] {
                if contiguous(shape, &strides, size, fortran) {
                    return Err(format!(
                        "{place}: the strides {strides:?} of an array of the shape {shape:?} \
                         are {name}"
                    ));
                }
            }
            // numpy takes an array as aligned if its strides are multiples of the
            // alignment of an element, which is its size for every type of a case. The
            // stride of a dimension of the length 1 does not count.
            let element = isize::try_from(size).expect("at most 8 bytes");
            if let Some((dimension, stride)) = strides
                .iter()
                .enumerate()
                .find(|&(dimension, stride)| shape[dimension] > 1 && stride % element != 0)
            {
                return Err(format!(
                    "{place}: the stride {stride} of dimension {dimension} is not a multiple \
                     of the {size} bytes of an element: the memory of such an array is not \
                     aligned, and the recorder refuses it"
                ));
            }
            Ok(Layout::Strided(strides))
        }
        other => Err(format!("{place}: array order {other:?} is not supported")),
    }
}

/// Returns an error if two elements of a strided array that are one place in memory hold
/// different values (a stride of 0, as `np.broadcast_to` gives it).
fn one_value_per_place(array: &Array, place: &str) -> Parsed<()> {
    let Layout::Strided(strides) = array.layout() else {
        return Ok(());
    };
    let shape = array.shape();
    let mut first_at: BTreeMap<isize, usize> = BTreeMap::new();
    let mut index = vec![0_usize; shape.len()];
    for position in 0..array.len() {
        let address: isize = index
            .iter()
            .zip(strides)
            .map(|(&i, &stride)| {
                isize::try_from(i)
                    .unwrap_or(isize::MAX)
                    .saturating_mul(stride)
            })
            .fold(0, isize::saturating_add);
        let first = *first_at.entry(address).or_insert(position);
        if array.element(first) != array.element(position) {
            return Err(format!(
                "{place}: with the strides {strides:?} the elements {first} and {position} are \
                 one place in memory, and they hold different values"
            ));
        }
        for dimension in (0..shape.len()).rev() {
            index[dimension] += 1;
            if index[dimension] < shape[dimension] {
                break;
            }
            index[dimension] = 0;
        }
    }
    Ok(())
}

/// Returns the bytes that an array without an empty dimension occupies, as ranges from
/// the first one to the one after the last, in rising order and joined where they touch.
/// `first` is the place of its first element.
fn occupied(array: &Array, first: isize) -> Vec<(isize, isize)> {
    let size = isize::try_from(array.dtype().size()).expect("at most 8 bytes");
    let strides = match array.layout() {
        Layout::Strided(strides) => strides,
        // The elements of a contiguous array follow each other.
        _ => {
            let bytes = isize::try_from(array.len())
                .unwrap_or(isize::MAX)
                .saturating_mul(size);
            return vec![(first, first.saturating_add(bytes))];
        }
    };
    let shape = array.shape();
    let mut ranges = Vec::with_capacity(array.len());
    let mut index = vec![0_usize; shape.len()];
    for _ in 0..array.len() {
        let address = index
            .iter()
            .zip(strides)
            .map(|(&i, &stride)| {
                isize::try_from(i)
                    .unwrap_or(isize::MAX)
                    .saturating_mul(stride)
            })
            .fold(first, isize::saturating_add);
        ranges.push((address, address.saturating_add(size)));
        for dimension in (0..shape.len()).rev() {
            index[dimension] += 1;
            if index[dimension] < shape[dimension] {
                break;
            }
            index[dimension] = 0;
        }
    }
    ranges.sort_unstable();
    let mut joined: Vec<(isize, isize)> = Vec::new();
    for (low, high) in ranges {
        match joined.last_mut() {
            Some(last) if low <= last.1 => last.1 = last.1.max(high),
            _ => joined.push((low, high)),
        }
    }
    joined
}

/// Returns the byte at every address that an array without an empty dimension occupies,
/// in rising order of the addresses. `first` is the place of its first element.
fn held(array: &Array, first: isize) -> Vec<(isize, u8)> {
    let strides = array.strides();
    let shape = array.shape();
    let mut bytes = Vec::with_capacity(array.len().saturating_mul(array.dtype().size()));
    let mut index = vec![0_usize; shape.len()];
    for position in 0..array.len() {
        let mut address = index
            .iter()
            .zip(&strides)
            .map(|(&i, &stride)| {
                isize::try_from(i)
                    .unwrap_or(isize::MAX)
                    .saturating_mul(stride)
            })
            .fold(first, isize::saturating_add);
        for &byte in array.element(position) {
            bytes.push((address, byte));
            address = address.saturating_add(1);
        }
        for dimension in (0..shape.len()).rev() {
            index[dimension] += 1;
            if index[dimension] < shape[dimension] {
                break;
            }
            index[dimension] = 0;
        }
    }
    // Elements at one place hold one value (`one_value_per_place`), so one of them stays.
    bytes.sort_unstable();
    bytes.dedup_by_key(|(address, _)| *address);
    bytes
}

/// Returns the first address at which two arrays hold different bytes, see [`held`].
fn different_at(one: &[(isize, u8)], other: &[(isize, u8)]) -> Option<isize> {
    let (mut i, mut j) = (0, 0);
    while i < one.len() && j < other.len() {
        match one[i].0.cmp(&other[j].0) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                if one[i].1 != other[j].1 {
                    return Some(one[i].0);
                }
                i += 1;
                j += 1;
            }
        }
    }
    None
}

/// Returns whether two values can be one Python object: the same types, the keys of a
/// dict in the same order, element type, shape, memory layout and read-only mark of an
/// array, and the same bits. One object has one bit pattern, so a NaN is here only the
/// NaN with the same sign and payload (the comparison of a result takes any NaN for a
/// NaN), and `0.0` is not `-0.0`. `codec.py` decides the same way.
fn one_object(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::Float(one), Value::Float(other)) => one.to_bits() == other.to_bits(),
        (Value::List(one), Value::List(other)) => {
            one.len() == other.len() && one.iter().zip(other).all(|(a, b)| one_object(a, b))
        }
        (Value::Map(one), Value::Map(other)) => {
            one.len() == other.len()
                && one
                    .iter()
                    .zip(other.iter())
                    .all(|((key, a), (other_key, b))| key == other_key && one_object(a, b))
        }
        // An array and a numpy scalar are equal with their bytes, everything else has no
        // float in it.
        _ => one == other,
    }
}

/// Where a member of an overlap group lies in the memory of its group.
struct Placed {
    /// The address of its first element: the offset of the member.
    first: isize,
    /// The size of an element in bytes.
    size: usize,
    /// The bytes the array occupies, see [`occupied`].
    bytes: Vec<(isize, isize)>,
    /// The byte at each address, see [`held`].
    held: Vec<(isize, u8)>,
}

/// Returns whether two lists of byte ranges, each in rising order, have a byte in common.
fn share_a_byte(one: &[(isize, isize)], other: &[(isize, isize)]) -> bool {
    let (mut i, mut j) = (0, 0);
    while i < one.len() && j < other.len() {
        if one[i].0 < other[j].1 && other[j].0 < one[i].1 {
            return true;
        }
        if one[i].1 <= other[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    false
}

/// Returns an error if the members of an overlap group are not arrays that the recorder
/// puts into one group: aligned together, with the same bytes where two of them lie at
/// the same place, and connected by shared memory.
fn check_overlap(members: &[Member], places: &[Placed], place: &str) -> Parsed<()> {
    // numpy puts an array at a multiple of the size of its elements (the recorder refuses
    // other arrays). The address of the group is not in the file, so the offsets are
    // compared with each other: an array with the largest elements lies at a multiple of
    // every element size, and each array a multiple of its own size away from it. A
    // uint8 view may start one byte before a float64 array, an int16 array may not.
    let mut widest = 0;
    for (position, placed) in places.iter().enumerate() {
        if placed.size > places[widest].size {
            widest = position;
        }
    }
    for (member, placed) in members.iter().zip(places) {
        let distance = placed.first.abs_diff(places[widest].first);
        if distance % placed.size != 0 {
            return Err(format!(
                "{place}: the array at {} lies {distance} bytes from the array at {}, which is \
                 not a multiple of the {} bytes of its elements: the two are not both aligned",
                member.path, members[widest].path, placed.size
            ));
        }
    }
    // One address holds one byte, whichever array it is read through.
    for (later, placed) in places.iter().enumerate() {
        for earlier in 0..later {
            if let Some(address) = different_at(&places[earlier].held, &placed.held) {
                return Err(format!(
                    "{place}: the arrays at {} and {} hold different bytes at the offset \
                     {address} of their group, which is one place in memory",
                    members[earlier].path, members[later].path
                ));
            }
        }
    }
    // The recorder writes a group for arrays that are connected by shared elements: from
    // the first member every other one is reached over pairs with a byte in common.
    let mut reached = vec![false; members.len()];
    let mut open: Vec<usize> = Vec::new();
    if let Some(first) = reached.first_mut() {
        *first = true;
        open.push(0);
    }
    while let Some(from) = open.pop() {
        for to in 0..members.len() {
            if !reached[to] && share_a_byte(&places[from].bytes, &places[to].bytes) {
                reached[to] = true;
                open.push(to);
            }
        }
    }
    match reached.iter().position(|reached| !reached) {
        Some(alone) => Err(format!(
            "{place}: the array at {} shares no memory with the others of its group",
            members[alone].path
        )),
        None => Ok(()),
    }
}

/// Returns the array of the inner object of a `$nd` or `$np` value.
fn array(inner: &Json, scalar: bool, place: &str) -> Parsed<Array> {
    let allowed: &[&str] = if scalar {
        &["dtype", "b64"]
    } else {
        &[
            "dtype",
            "shape",
            "order",
            "strides",
            "writeable",
            "b64",
            "zlib",
        ]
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
    let bytes = match (inner.get("zlib"), inner.get("b64")) {
        (Some(_), Some(_)) => {
            return Err(format!(
                "{place}: an array holds its bytes once, as \"b64\" or as \"zlib\""
            ));
        }
        (Some(packed), None) => {
            let packed = decode_base64(packed, place)?;
            miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&packed, size)
                .map_err(|error| format!("{place}: zlib data cannot be read: {error}"))?
        }
        (None, _) => decode_base64(entry(inner, "b64", place)?, place)?,
    };
    let layout = layout(inner, &shape, dtype.size(), place)?;
    let read_only = match inner.get("writeable") {
        None => false,
        Some(Json::Bool(false)) => true,
        Some(_) => {
            return Err(format!(
                "{place}: the entry \"writeable\" is only written as false"
            ));
        }
    };
    let array = Array::from_bytes(dtype, &shape, bytes)
        .map(|array| array.with_layout(layout))
        .map_err(|error| format!("{place}: {error}"))?;
    one_value_per_place(&array, place)?;
    Ok(if read_only { array.read_only() } else { array })
}

/// Returns an error if the decimal text of a numpy scalar is not its value.
///
/// The recorder writes `repr(value.item())`: the Python float, int or bool of the scalar.
fn check_scalar_repr(scalar: &Array, repr: &Json, place: &str) -> Parsed<()> {
    let written = repr
        .as_str()
        .ok_or_else(|| format!("{place}: repr is not a string"))?;
    let bytes = scalar.element(0);
    let same_float = |value: f64| {
        written.parse::<f64>().is_ok_and(|decimal| {
            decimal.to_bits() == value.to_bits() || (decimal.is_nan() && value.is_nan())
        })
    };
    let same = match scalar.dtype() {
        DType::Bool => written == if bytes[0] == 0 { "False" } else { "True" },
        DType::F64 => same_float(f64::from_le_bytes(bytes.try_into().expect("8 bytes"))),
        DType::F32 => same_float(f64::from(f32::from_le_bytes(
            bytes.try_into().expect("4 bytes"),
        ))),
        _ => written == scalar.describe_scalar(),
    };
    if same {
        Ok(())
    } else {
        Err(format!(
            "{place}: repr {written:?} is not the numpy scalar {} of {}",
            scalar.describe_scalar(),
            scalar.dtype().code()
        ))
    }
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
                    let scalar = array(inner, true, place)?;
                    if let Some(repr) = json.get("repr") {
                        check_scalar_repr(&scalar, repr, place)?;
                    }
                    Ok(Value::NumpyScalar(scalar))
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

    /// Returns the path of an alias group.
    fn path(json: &Json, place: &str) -> Parsed<ValuePath> {
        let parts = json
            .as_array()
            .ok_or_else(|| format!("{place}: a path is a list of names and positions"))?
            .iter()
            .map(|part| match part {
                Json::Str(name) => Ok(PathPart::Name(name.clone())),
                other => other
                    .as_usize()
                    .map(PathPart::Index)
                    .ok_or_else(|| format!("{place}: a path is a list of names and positions")),
            })
            .collect::<Parsed<Vec<PathPart>>>()?;
        Ok(ValuePath { parts })
    }

    /// Returns the value a path leads to. `args` are the arguments as they were when the
    /// groups were taken, `result` is the result if there was one then.
    fn resolve<'v>(
        path: &ValuePath,
        args: &dyn Fn(&str) -> Option<&'v Value>,
        result: Option<&'v Value>,
        place: &str,
    ) -> Parsed<&'v Value> {
        let missing = || format!("{place}: the path {path} does not exist in the call");
        let (mut value, rest) = match path.parts.as_slice() {
            [PathPart::Name(root), PathPart::Name(name), rest @ ..] if root == "args" => {
                (args(name).ok_or_else(missing)?, rest)
            }
            [PathPart::Name(root), rest @ ..] if root == "result" => {
                (result.ok_or_else(missing)?, rest)
            }
            _ => {
                return Err(format!(
                    "{place}: the path {path} does not start with an argument or the result"
                ));
            }
        };
        for part in rest {
            value = match (value, part) {
                (Value::Map(entries), PathPart::Name(key)) => entries.get(key),
                (Value::List(items), PathPart::Index(position)) => items.get(*position),
                _ => None,
            }
            .ok_or_else(missing)?;
        }
        Ok(value)
    }

    /// Returns the alias groups of a list, checked against the values of the call.
    fn alias_groups<'v>(
        json: &Json,
        args: &dyn Fn(&str) -> Option<&'v Value>,
        result: Option<&'v Value>,
        place: &str,
    ) -> Parsed<Vec<Alias>> {
        json.as_array()
            .ok_or_else(|| format!("{place}: expected a list"))?
            .iter()
            .map(|group| {
                let entries = object(group, place)?;
                let kind = text(entry(group, "kind", place)?, place)?;
                let list = |key: &str| {
                    entry(group, key, place)?
                        .as_array()
                        .ok_or_else(|| format!("{place}: {key} is not a list"))
                };
                let alias = match kind.as_str() {
                    "same" => {
                        only(entries, &["kind", "paths"], place)?;
                        let paths = list("paths")?
                            .iter()
                            .map(|path| Self::path(path, place))
                            .collect::<Parsed<Vec<ValuePath>>>()?;
                        let mut first: Option<&Value> = None;
                        for path in &paths {
                            let value = Self::resolve(path, args, result, place)?;
                            if !matches!(value, Value::Array(_) | Value::List(_) | Value::Map(_)) {
                                return Err(format!(
                                    "{place}: the path {path} leads to {}, which is no object \
                                     that can be changed in place",
                                    value.describe()
                                ));
                            }
                            let one = *first.get_or_insert(value);
                            if !one_object(one, value) {
                                return Err(format!(
                                    "{place}: the paths {} and {path} are one object and hold \
                                     different values",
                                    paths[0]
                                ));
                            }
                        }
                        Alias::Same { paths }
                    }
                    "overlap" => {
                        only(entries, &["kind", "members"], place)?;
                        let mut lowest: Option<isize> = None;
                        let mut members = Vec::new();
                        let mut places: Vec<Placed> = Vec::new();
                        for member in list("members")? {
                            only(object(member, place)?, &["path", "offset"], place)?;
                            let path = Self::path(entry(member, "path", place)?, place)?;
                            let offset =
                                entry(member, "offset", place)?.as_usize().ok_or_else(|| {
                                    format!("{place}: offset is not a count of bytes")
                                })?;
                            let Value::Array(array) = Self::resolve(&path, args, result, place)?
                            else {
                                return Err(format!("{place}: the path {path} leads to no array"));
                            };
                            if array.is_empty() {
                                return Err(format!(
                                    "{place}: the array at {path} has no elements to share"
                                ));
                            }
                            // The lowest address of the array: its first element, moved
                            // by the dimensions that run backwards.
                            let below: isize = array
                                .shape()
                                .iter()
                                .zip(array.strides())
                                .filter(|(_, stride)| *stride < 0)
                                .map(|(&length, stride)| {
                                    isize::try_from(length - 1)
                                        .unwrap_or(isize::MAX)
                                        .saturating_mul(stride)
                                })
                                .fold(0, isize::saturating_add);
                            let low = isize::try_from(offset)
                                .unwrap_or(isize::MAX)
                                .saturating_add(below);
                            lowest = Some(lowest.map_or(low, |found| found.min(low)));
                            let first = isize::try_from(offset).unwrap_or(isize::MAX);
                            places.push(Placed {
                                first,
                                size: array.dtype().size(),
                                bytes: occupied(array, first),
                                held: held(array, first),
                            });
                            members.push(Member { path, offset });
                        }
                        if lowest.is_some_and(|lowest| lowest != 0) {
                            return Err(format!(
                                "{place}: the offsets of a group count from its lowest \
                                 address, the lowest of these arrays is at {}",
                                lowest.unwrap_or_default()
                            ));
                        }
                        check_overlap(&members, &places, place)?;
                        Alias::Overlap { members }
                    }
                    other => return Err(format!("{place}: alias kind {other:?} is not known")),
                };
                let paths = alias.paths();
                if paths.len() < 2 {
                    return Err(format!("{place}: an alias group holds at least two paths"));
                }
                if let Some((position, path)) = paths
                    .iter()
                    .enumerate()
                    .find(|(position, path)| paths[..*position].contains(path))
                {
                    return Err(format!(
                        "{place}: the path {path} is in the group twice (position {position})"
                    ));
                }
                Ok(alias)
            })
            .collect()
    }

    /// Returns the alias groups of a call, checked against its values.
    fn aliases(
        json: &Json,
        args: &Map,
        after: &Map,
        result: Option<&Value>,
        place: &str,
    ) -> Parsed<Aliases> {
        only(object(json, place)?, &["before", "after"], place)?;
        let before = Self::alias_groups(
            entry(json, "before", place)?,
            &|name| args.get(name),
            None,
            &format!("{place}.before"),
        )?;
        let after = match json.get("after") {
            Some(groups) => {
                let after = Self::alias_groups(
                    groups,
                    &|name| after.get(name).or_else(|| args.get(name)),
                    result,
                    &format!("{place}.after"),
                )?;
                if after == before {
                    return Err(format!(
                        "{place}: the groups after the call are only written if they differ \
                         from those before it"
                    ));
                }
                after
            }
            None => {
                // The groups before the call are those after it, so they must fit the
                // values after it as well: a path that the call removed, or one object
                // with two values, is no group that the recorder left unchanged.
                Self::alias_groups(
                    entry(json, "before", place)?,
                    &|name| after.get(name).or_else(|| args.get(name)),
                    result,
                    &format!("{place}.before, after the call"),
                )?
            }
        };
        if before.is_empty() && after.is_empty() {
            return Err(format!("{place}: a call without alias groups has no entry"));
        }
        Ok(Aliases { before, after })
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
            Some(raises) => Some(raised(raises, &format!("{place}.raises"), self.causes)?),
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
            replay: replay::Place::inspected(),
            case: case.to_owned(),
            index,
            label: text(entry(json, "label", &place)?, &place)?,
            aliases: match json.get("aliases") {
                Some(aliases) => Self::aliases(
                    aliases,
                    &args,
                    &after,
                    result.as_ref(),
                    &format!("{place}.aliases"),
                )?,
                None => Aliases::default(),
            },
            sweep,
            args,
            after,
            result,
            raised,
            causes: self.causes,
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
            "causes",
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
        Some(shared) => Reader {
            shared: &empty,
            causes: false,
        }
        .map(shared, "shared")?,
        None => Map::new(),
    };
    let causes = match json.get("causes") {
        None => false,
        Some(Json::Bool(true)) => true,
        Some(_) => return Err("causes: expected true, or no entry".to_owned()),
    };
    let reader = Reader {
        shared: &shared,
        causes,
    };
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
    let commit = text(entry(reference, "commit", "reference")?, "reference.commit")?;
    if commit != REFERENCE_COMMIT {
        return Err(format!(
            "reference.commit is {commit:?}, the reference is the commit {REFERENCE_COMMIT:?}: \
             the case was recorded from other sources"
        ));
    }
    let libraries = text_map(
        entry(reference, "libraries", "reference")?,
        "reference.libraries",
    )?;
    let pinned = text_map(entry(json, "pinned", "case")?, "pinned")?;
    for (map, place) in [(&libraries, "reference.libraries"), (&pinned, "pinned")] {
        if map.is_empty() {
            return Err(format!(
                "{place}: a recording names its libraries and its pinned settings, this \
                 entry is empty"
            ));
        }
    }
    Ok(Case {
        function,
        description: text(entry(json, "description", "case")?, "description")?,
        reference: Reference {
            commit,
            python: text(entry(reference, "python", "reference")?, "reference.python")?,
            lock: text(entry(reference, "lock", "reference")?, "reference.lock")?,
            libraries,
            platform: Platform {
                system: text(entry(platform, "system", "platform")?, "platform.system")?,
                machine: text(entry(platform, "machine", "platform")?, "platform.machine")?,
                libc: text(entry(platform, "libc", "platform")?, "platform.libc")?,
                simd: text_list(entry(platform, "simd", "platform")?, "platform.simd")?,
            },
        },
        pinned,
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
    /// The calls belong to the recording that was loaded, the text of the file. Loading
    /// the same text again shares what was compared; a comparison of a call of a case
    /// that was only inspected ticks nothing off.
    ///
    /// # Errors
    ///
    /// If the file cannot be read, is not a golden case of the supported format, or holds
    /// another case than its name says. Also if the thread has loaded a file of another
    /// content under this name since its last [`crate::Report::finish`]: a test replays
    /// one recording of a case.
    pub fn load(name: &str) -> Result<Self, Error> {
        let (path, case, content) = Self::read_named(name)?;
        case.registered(&path, &content)
    }

    /// Replaces recorded log messages by those of this port, where the port says something
    /// else on purpose: the reference quotes the answers of others in its log.
    ///
    /// Each row is one message `[level, module, text]` of the recording, by its text, and
    /// the text of the port, or `None` if the port does not log it. The rows are in the
    /// order of the recording. A row stands for one message, the last row of a text also
    /// for the later messages of the same text. The first row of a text also stands for
    /// every error `[class, text]`. A row that ends with `…` is the start of a text.
    ///
    /// The text of a failed request is replaced by rule, in messages and in errors: the
    /// port names the server and the status, not the URL and the phrase of the server.
    /// Everything else stays as it is recorded. A row is compared after that rule.
    ///
    /// # Errors
    ///
    /// If a row stands for no message.
    pub fn own_messages(mut self, rows: &[(&str, Option<&str>)]) -> Result<Self, Error> {
        fn stands_for(row: &str, text: &str) -> bool {
            match row.strip_suffix('…') {
                Some(start) => text.starts_with(start),
                None => row == text,
            }
        }
        fn walk(value: &mut Value, rows: &[(&str, Option<&str>)], used: &mut [bool]) {
            match value {
                Value::Str(text) => *text = told(text),
                // An error: its class and its text.
                Value::List(items) if matches!(items[..], [Value::Str(_), Value::Str(_)]) => {
                    let Some(Value::Str(text)) = items.last_mut() else {
                        return;
                    };
                    *text = told(text);
                    let row = rows
                        .iter()
                        .position(|row| row.1.is_some() && stands_for(row.0, text));
                    if let Some(n) = row
                        && let Some(own) = rows[n].1
                    {
                        used[n] = true;
                        *text = own.to_owned();
                    }
                }
                Value::List(items) => items.retain_mut(|item| {
                    if let Value::List(message) = item
                        && let [Value::Str(_), Value::Str(_), Value::Str(text)] = &mut message[..]
                    {
                        *text = told(text);
                        let mut same = rows
                            .iter()
                            .enumerate()
                            .filter(|(_, row)| stands_for(row.0, text));
                        let next = same.clone().find(|(n, _)| !used[*n]);
                        if let Some((n, (_, own))) = next.or_else(|| same.next_back()) {
                            used[n] = true;
                            let Some(own) = own else { return false };
                            *text = (*own).to_owned();
                        }
                    } else {
                        walk(item, rows, used);
                    }
                    true
                }),
                Value::Map(map) => {
                    let entries = std::mem::take(map);
                    *map = entries
                        .iter()
                        .map(|(key, value)| {
                            let mut value = value.clone();
                            walk(&mut value, rows, used);
                            (key.to_owned(), value)
                        })
                        .collect();
                }
                _ => {}
            }
        }
        let mut used = vec![false; rows.len()];
        for call in &mut self.calls {
            if let Some(result) = &mut call.result {
                walk(result, rows, &mut used);
            }
            if let Some(raised) = &mut call.raised
                && let Some(n) = rows
                    .iter()
                    .position(|row| stands_for(row.0, &raised.message))
                && let Some(own) = rows[n].1
            {
                used[n] = true;
                raised.message = own.to_owned();
            }
        }
        match used.iter().position(|used| !used) {
            Some(n) => Err(Error::Value(format!(
                "{}: no recorded message {:?}",
                self.name, rows[n].0
            ))),
            None => Ok(self),
        }
    }

    /// Loads the case with the given name like [`Case::load`], without registering its
    /// calls for a replay.
    ///
    /// # Errors
    ///
    /// If the file cannot be read, is not a golden case of the supported format, or holds
    /// another case than its name says.
    pub fn inspect(name: &str) -> Result<Self, Error> {
        Self::read_named(name).map(|(_, case, _)| case)
    }

    /// Loads the case of a file, to replay it. The path must end with the name of the
    /// case and `.json`.
    ///
    /// # Errors
    ///
    /// If the file cannot be read, is not a golden case of the supported format, or holds
    /// a case with another name than its path. Also if the thread has loaded a file of
    /// another content under the name of the case since its last
    /// [`crate::Report::finish`], see [`Case::load`].
    pub fn load_file(path: &Path) -> Result<Self, Error> {
        let (case, content) = Self::read(path)?;
        if !path.with_extension("").ends_with(&case.name) {
            return Err(Error::Format {
                path: path.to_owned(),
                message: format!("the file holds the case {:?}", case.name),
            });
        }
        case.registered(path, &content)
    }

    /// Returns the path, the case and the text of the file of a case in the golden folder.
    fn read_named(name: &str) -> Result<(PathBuf, Self, String), Error> {
        let path = golden_dir().join(format!("{name}.json"));
        let (case, content) = Self::read(&path)?;
        if case.name == name {
            Ok((path, case, content))
        } else {
            Err(Error::Format {
                path,
                message: format!("the file holds the case {:?}, not {name:?}", case.name),
            })
        }
    }

    /// Returns the case of a file and the text of the file.
    fn read(path: &Path) -> Result<(Self, String), Error> {
        let content = std::fs::read_to_string(path).map_err(|source| Error::Io {
            path: path.to_owned(),
            source,
        })?;
        match Self::from_json(&content) {
            Ok(case) => Ok((case, content)),
            Err(message) => Err(Error::Format {
                path: path.to_owned(),
                message,
            }),
        }
    }

    /// Returns the case with its calls registered for a replay.
    fn registered(mut self, path: &Path, content: &str) -> Result<Self, Error> {
        self.register(content).map_err(|message| Error::Format {
            path: path.to_owned(),
            message,
        })?;
        Ok(self)
    }

    /// Registers the calls for a replay, as those of the recording with the given text.
    fn register(&mut self, content: &str) -> Result<(), String> {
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
        let place = replay::register(&self.name, content, expected)?;
        for call in &mut self.calls {
            call.replay = place;
        }
        Ok(())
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
    /// reference, before the call and after it.
    ///
    /// Two equal arrays say nothing about that: a function that writes to one argument
    /// changes the other only if they are one array. A replay of a call with aliases must
    /// read them (and pass the Rust function the same structure): the comparisons of such
    /// a call fail until it has.
    #[must_use]
    pub fn aliases(&self) -> &Aliases {
        replay::read_aliases(self.replay, &self.case, self.index);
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
        replay::skipped(self.replay, &self.case, self.index);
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
        replay::skipped_entry(self.replay, &self.case, self.index, key);
    }

    /// Returns a mismatch if the call has aliases the test did not read.
    fn begin(&self, what: &str) -> Result<(), Mismatch> {
        if self.aliases.is_empty() || replay::has_read_aliases(self.replay, &self.case, self.index)
        {
            return Ok(());
        }
        let describe = |groups: &[Alias]| {
            let groups: Vec<String> = groups.iter().map(Alias::describe).collect();
            if groups.is_empty() {
                "none".to_owned()
            } else {
                groups.join("; ")
            }
        };
        Err(Mismatch::outcome(
            what.to_owned(),
            format!(
                "a replay that reads `Call::aliases` (before the call: {}; after it: {})",
                describe(&self.aliases.before),
                describe(&self.aliases.after)
            ),
            "the aliases of the call were not read".to_owned(),
        ))
    }

    /// Notes the outcome of a comparison for the replay of the thread and returns it: a
    /// comparison that passed ticks its part of the call off, one that failed is kept, so
    /// that [`crate::Report::finish`] fails for it even if the test dropped it.
    fn settle(&self, part: Part, outcome: Result<(), Mismatch>) -> Result<(), Mismatch> {
        match &outcome {
            Ok(()) => replay::passed(self.replay, &self.case, self.index, part),
            Err(mismatch) => replay::failed(self.replay, mismatch),
        }
        outcome
    }

    /// Returns the recorded exception as text.
    fn raised_text(&self) -> String {
        let raised = self
            .raised
            .as_ref()
            .expect("a call has a result or an exception");
        raised.describe()
    }

    /// Returns the recorded result, or a mismatch if the call raised.
    fn expected_result(&self, what: &str, actual: &Value) -> Result<&Value, Mismatch> {
        self.result.as_ref().ok_or_else(|| {
            Mismatch::outcome(what.to_owned(), self.raised_text(), actual.describe())
        })
    }

    /// Compares a result bit for bit with the recorded one (a NaN equals any NaN).
    ///
    /// An array must also have the memory layout and the read-only mark of the recorded
    /// one, see [`Array::as_recorded`].
    ///
    /// # Errors
    ///
    /// The differences, or that the recorded call raised.
    pub fn compare_result(&self, actual: impl Into<Value>) -> Result<(), Mismatch> {
        let what = format!("{} result", self.place());
        let actual = actual.into();
        let outcome = self.begin(&what).and_then(|()| {
            let expected = self.expected_result(&what, &actual)?;
            compare_identical(&what, expected, &actual)
        });
        self.settle(Part::Outcome, outcome)
    }

    /// Compares one entry of a result that is a dict bit for bit with the recorded entry.
    ///
    /// This is for a dict that a *target* of the recorder assembled, e.g. one entry per
    /// quantity of a sweep: the test compares the entries one by one, and a replay is
    /// complete when each recorded key was compared. It does not see the order of the keys
    /// or a key the Rust result has in addition. A dict that the function of the reference
    /// itself returns is a value with an order: compare it whole with
    /// [`Call::compare_result`].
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
        let actual = actual.into();
        let outcome = self.begin(&what).and_then(|()| {
            let result = self.expected_result(&what, &actual)?;
            match result.get(key) {
                Ok(expected) => compare_identical(&what, expected, &actual),
                Err(error) => Err(Mismatch::outcome(
                    what.clone(),
                    error.to_string(),
                    actual.describe(),
                )),
            }
        });
        self.settle(Part::Entry(key.to_owned()), outcome)
    }

    /// Compares a result with the recorded one within a tolerance.
    ///
    /// Only for the parts of EOS that the plan exempts from bit identity, and only for
    /// their cases: the name of the case must start with the prefix of the part of the
    /// tolerance ([`crate::Exempt::case_prefix`]). A part can further restrict cases and
    /// fields. Everything but eligible floats (ints, shapes, strings, layouts) stays exact.
    ///
    /// # Errors
    ///
    /// The differences, that the recorded call raised, or that the case is not one of the
    /// exempt part.
    pub fn compare_result_close(
        &self,
        actual: impl Into<Value>,
        tolerance: &Tolerance,
    ) -> Result<(), Mismatch> {
        let what = format!("{} result", self.place());
        let actual = actual.into();
        let outcome = self.begin(&what).and_then(|()| {
            let expected = self.expected_result(&what, &actual)?;
            compare_close(&self.case, &what, expected, &actual, tolerance)
        });
        self.settle(Part::Outcome, outcome)
    }

    /// Compares the outcome of a function that can fail like the Python function raises.
    ///
    /// `Ok` is compared like [`Call::compare_result`]. `Err` holds the error that stands
    /// for the Python exception, compared like [`Call::compare_raised`]: class, message
    /// and, where the case records them, causes.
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

    /// Like [`Call::compare_outcome`], with a tolerance on successful results only.
    ///
    /// # Errors
    ///
    /// The differences from [`Call::compare_result_close`] or [`Call::compare_raised`].
    pub fn compare_outcome_close<V: Into<Value>, E: PyException>(
        &self,
        actual: Result<V, E>,
        tolerance: &Tolerance,
    ) -> Result<(), Mismatch> {
        match actual {
            Ok(value) => self.compare_result_close(value, tolerance),
            Err(error) => self.compare_raised(&error),
        }
    }

    /// Checks that the recorded call raised the exception an error stands for: the same
    /// class and the same message, and in a case that records causes (`"causes": true`)
    /// the same at every level of the chain of causes ([`PyException::cause`],
    /// `raise ... from cause`). Elsewhere the cause of `actual` is not compared.
    ///
    /// # Errors
    ///
    /// If the recorded call returned, or raised another class or another message at some
    /// level, or a chain of another length.
    pub fn compare_raised(&self, actual: &impl PyException) -> Result<(), Mismatch> {
        let what = format!("{} result", self.place());
        let outcome = self.begin(&what).and_then(|()| {
            let expected = match (&self.raised, &self.result) {
                (Some(raised), _) if raised.matches(actual, self.causes) => return Ok(()),
                (Some(_), _) => self.raised_text(),
                (None, Some(result)) => result.describe(),
                (None, None) => unreachable!("a call has a result or an exception"),
            };
            Err(Mismatch::outcome(
                what.clone(),
                expected,
                describe_exception(actual, self.causes),
            ))
        });
        self.settle(Part::Outcome, outcome)
    }

    /// Compares an argument after the call bit for bit with the recorded one.
    ///
    /// For output arguments: pass what the Rust function wrote. It also catches a write to
    /// an argument the Python function left alone. An array must also have the memory
    /// layout and the read-only mark of the recorded one, see [`Array::as_recorded`].
    ///
    /// # Errors
    ///
    /// The differences, or that the call has no such argument.
    pub fn compare_after(&self, name: &str, actual: impl Into<Value>) -> Result<(), Mismatch> {
        let what = format!("{} argument {name:?} after the call", self.place());
        let outcome = self.begin(&what).and_then(|()| match self.arg_after(name) {
            Ok(expected) => compare_identical(&what, expected, &actual.into()),
            Err(error) => Err(Mismatch::outcome(
                what.clone(),
                "an argument".to_owned(),
                error.to_string(),
            )),
        });
        self.settle(Part::After(name.to_owned()), outcome)
    }
}

/// The text of a failed request as `eos_requests::Error::told` has it.
fn told(text: &str) -> String {
    // The path of a URL, which ends at a space or a closing parenthesis of the sentence, or
    // with the text, which can be a part of a JSON document.
    let without_path = |url: &str| -> String {
        let end = url.find([' ', ')', '\n', '"']).unwrap_or(url.len());
        let host = url.find("://").map_or(0, |at| at + 3);
        let path = url[host..end].find(['/', '?']).map_or(end, |at| host + at);
        format!("{}{}", &url[..path], &url[end..])
    };
    if let Some((start, url)) = text.split_once(" for url: ")
        && let Some((status, _)) = start.rsplit_once(" Error: ")
    {
        return format!("{status} Error for url: {}", without_path(url));
    }
    if let Some((start, rest)) = text.split_once(" with url: ")
        && let Some((_, cause)) = rest.split_once(' ')
    {
        return format!("{start} {cause}");
    }
    let mut told = text.to_owned();
    for before in [
        " fixture fails GET ",
        " fixture fails POST ",
        " fixture for GET ",
        " fixture for POST ",
        " response shape from ",
    ] {
        let mut parts = told.split(before);
        let start = parts.next().unwrap_or_default().to_owned();
        told = parts.fold(start, |told, url| told + before + &without_path(url));
    }
    told
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Report;

    /// Returns the `reference` and `pinned` entries of a case file.
    fn recorded_from(commit: &str, libraries: &str, pinned: &str) -> String {
        format!(
            r#""reference": {{"commit": "{commit}", "python": "3.13.13", "lock": "0f",
                "libraries": {libraries},
                "platform": {{"system": "Linux", "machine": "x86_64", "libc": "glibc 2.43",
                    "simd": ["X86_V2", "X86_V3"]}}}},
            "pinned": {pinned}"#
        )
    }

    /// Returns the text of a case file.
    fn document(name: &str, function: &str, reference: &str, rest: &str) -> String {
        format!(
            r#"{{"format": "eos-golden/3", "case": "{name}", "function": "{function}",
                "description": "A demo.", {reference}, {rest}}}"#
        )
    }

    /// Returns the text of a case file with the reference of the tests.
    fn named_text(name: &str, function: &str, rest: &str) -> String {
        let reference = recorded_from(
            REFERENCE_COMMIT,
            r#"{"numpy": "2.4.6"}"#,
            r#"{"TZ": "UTC"}"#,
        );
        document(name, function, &reference, rest)
    }

    fn named(name: &str, function: &str, rest: &str) -> Result<Case, String> {
        Case::from_json(&named_text(name, function, rest))
    }

    fn case(rest: &str) -> Result<Case, String> {
        named("demo/half", "demo:half", rest)
    }

    /// Returns a case that is registered for a replay like a case loaded from a file, or
    /// why the thread cannot load it.
    fn try_replayed(rest: &str) -> Result<Case, String> {
        let text = named_text("demo/half", "demo:half", rest);
        let mut loaded = Case::from_json(&text)?;
        loaded.register(&text)?;
        Ok(loaded)
    }

    /// Returns a case that is registered for a replay, like a case loaded from a file.
    fn replayed(rest: &str) -> Case {
        try_replayed(rest).unwrap()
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
    fn a_raised_exception_matches_at_every_level_of_its_causes() {
        let loaded = case(
            r#""causes": true, "calls": [{"label": "chain", "args": {},
                "raises": {"type": "ValueError", "message": "Invalid timezone: x",
                    "cause": {"type": "KeyError", "message": "'x'",
                        "cause": {"type": "OSError", "message": "deep"}}}}]"#,
        )
        .unwrap();
        let call = &loaded.calls[0];
        let chain = |outer: &str, middle: &str, deep: Option<&str>| {
            let mut middle = Exception::new("KeyError", middle.to_owned());
            if let Some(deep) = deep {
                middle = middle.with_cause(Exception::new("OSError", deep.to_owned()));
            }
            Exception::new("ValueError", outer.to_owned()).with_cause(middle)
        };
        let same = chain("Invalid timezone: x", "'x'", Some("deep"));
        assert!(call.compare_raised(&same).is_ok());
        assert!(call.compare_outcome::<f64, _>(Err(same)).is_ok());
        let recorded = "exception ValueError: Invalid timezone: x from KeyError: 'x' \
                        from OSError: deep";
        for (wrong, text) in [
            (
                chain("Invalid timezone: y", "'x'", Some("deep")),
                "exception ValueError: Invalid timezone: y from KeyError: 'x' from OSError: deep",
            ),
            (
                chain("Invalid timezone: x", "'y'", Some("deep")),
                "exception ValueError: Invalid timezone: x from KeyError: 'y' from OSError: deep",
            ),
            (
                chain("Invalid timezone: x", "'x'", Some("other")),
                "exception ValueError: Invalid timezone: x from KeyError: 'x' from OSError: other",
            ),
            (
                chain("Invalid timezone: x", "'x'", None),
                "exception ValueError: Invalid timezone: x from KeyError: 'x'",
            ),
            (
                Exception::new("ValueError", "Invalid timezone: x"),
                "exception ValueError: Invalid timezone: x",
            ),
            (
                Exception::new("TypeError", "Invalid timezone: x")
                    .with_cause(Exception::new("KeyError", "'x'")),
                "exception TypeError: Invalid timezone: x from KeyError: 'x'",
            ),
            (
                Exception::new("ValueError", "Invalid timezone: x").with_cause(
                    Exception::new("KeyError", "'x'")
                        .with_cause(Exception::new("TimeoutError", "deep")),
                ),
                "exception ValueError: Invalid timezone: x from KeyError: 'x' \
                 from TimeoutError: deep",
            ),
        ] {
            let message = call.compare_raised(&wrong).unwrap_err().to_string();
            assert!(
                message.contains(&format!("expected {recorded}")),
                "{message}"
            );
            assert!(message.contains(&format!("actual   {text}")), "{message}");
            // The same mismatch through the outcome of a call.
            let message = call
                .compare_outcome::<f64, _>(Err(wrong.clone()))
                .unwrap_err()
                .to_string();
            assert!(message.contains(&format!("actual   {text}")), "{message}");
        }

        // In a case that records causes, an exception without a cause rejects an error
        // with one. A case without causes compares class and message only.
        let plain = r#""calls": [{"label": "plain", "args": {},
                "raises": {"type": "ValueError", "message": "no"}}]"#;
        let with_causes = case(&format!(r#""causes": true, {plain}"#)).unwrap();
        let without = case(plain).unwrap();
        let caused = Exception::new("ValueError", "no").with_cause(Exception::new("KeyError", "k"));
        let bare = Exception::new("ValueError", "no");
        assert!(with_causes.calls[0].compare_raised(&caused).is_err());
        assert!(with_causes.calls[0].compare_raised(&bare).is_ok());
        assert!(without.calls[0].compare_raised(&caused).is_ok());
        assert!(without.calls[0].compare_raised(&bare).is_ok());
        let other = Exception::new("ValueError", "yes").with_cause(Exception::new("KeyError", "k"));
        let message = without.calls[0]
            .compare_raised(&other)
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("actual   exception ValueError: yes\n"),
            "{message}"
        );

        // A cause is an entry only of a case that records causes, and its entries are
        // checked like those of the exception.
        let error = case(
            r#""calls": [{"label": "bad", "args": {},
                "raises": {"type": "ValueError", "message": "no",
                    "cause": {"type": "KeyError", "message": "k"}}}]"#,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("calls[0].raises: unexpected entry \"cause\""),
            "{error}"
        );
        for causes in ["false", "1", "\"yes\""] {
            let error = case(&format!(r#""causes": {causes}, {plain}"#))
                .unwrap_err()
                .to_string();
            assert!(error.contains("causes: expected true"), "{error}");
        }
        let error = case(
            r#""causes": true, "calls": [{"label": "bad", "args": {},
                "raises": {"type": "ValueError", "message": "no",
                    "cause": {"type": "KeyError", "message": "k", "notes": []}}}]"#,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("calls[0].raises.cause: unexpected entry \"notes\""),
            "{error}"
        );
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
        ] {
            let error = case(rest).unwrap_err();
            assert!(error.contains(expected), "{rest}: {error}");
        }
        for format in ["eos-golden/1", "eos-golden/2"] {
            let other = Case::from_json(&format!(r#"{{"format": "{format}"}}"#)).unwrap_err();
            assert!(other.contains("this crate reads"), "{other}");
        }
    }

    #[test]
    fn a_case_of_another_recording_is_rejected() {
        // The reported defect: any commit and empty maps of libraries and settings loaded.
        let calls = r#""calls": [{"label": "a", "args": {}, "result": 1}]"#;
        let (libraries, pinned) = (r#"{"numpy": "2.4.6"}"#, r#"{"TZ": "UTC"}"#);
        let load = |commit: &str, libraries: &str, pinned: &str| {
            let reference = recorded_from(commit, libraries, pinned);
            Case::from_json(&document("demo/half", "demo:half", &reference, calls))
        };
        assert!(load(REFERENCE_COMMIT, libraries, pinned).is_ok());
        let parent = "0000000000000000000000000000000000000000";
        for (commit, libraries, pinned, expected) in [
            ("abc", libraries, pinned, "reference.commit is \"abc\""),
            (parent, libraries, pinned, "was recorded from other sources"),
            ("", libraries, pinned, "reference.commit is \"\""),
            (
                REFERENCE_COMMIT,
                "{}",
                pinned,
                "reference.libraries: a recording names",
            ),
            (
                REFERENCE_COMMIT,
                libraries,
                "{}",
                "pinned: a recording names",
            ),
        ] {
            let error = load(commit, libraries, pinned).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn the_reference_commit_is_that_of_the_recorder() {
        let recorder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../parity/reference.py");
        let source = std::fs::read_to_string(&recorder).unwrap();
        let line = format!("\nCOMMIT = \"{REFERENCE_COMMIT}\"\n");
        assert!(
            source.contains(&line),
            "parity/reference.py does not hold the line {line:?}: REFERENCE_COMMIT of \
             eos-parity must be its COMMIT"
        );
    }

    /// Returns the error of a case whose only call returns the given array.
    fn array_error(inner: &str) -> String {
        let rest =
            format!(r#""calls": [{{"label": "a", "args": {{}}, "result": {{"$nd": {inner}}}}}]"#);
        case(&rest).unwrap_err()
    }

    #[test]
    fn an_array_has_one_text() {
        // The reported defects: layouts that no array has, or that the recorder writes
        // in another form, and bytes that are stored twice.
        let two = "AAAAAAAA8D8AAAAAAAAAQA==";
        let four = "AAAAAAAA8D8AAAAAAAAAQAAAAAAAAAhAAAAAAAAAEEA=";
        for (inner, expected) in [
            // One dimension, a single row and a single column are C order.
            (
                format!(r#"{{"dtype": "<f8", "shape": [2], "order": "F", "b64": "{two}"}}"#),
                "in Fortran order is in C order as well",
            ),
            (
                format!(r#"{{"dtype": "<f8", "shape": [2, 1], "order": "F", "b64": "{two}"}}"#),
                "in Fortran order is in C order as well",
            ),
            (
                r#"{"dtype": "<f8", "shape": [0, 3], "order": "F", "b64": ""}"#.to_owned(),
                "in Fortran order is in C order as well",
            ),
            (
                format!(
                    r#"{{"dtype": "<f8", "shape": [2, 2], "order": "F", "strides": [8, 16],
                        "b64": "{four}"}}"#
                ),
                "strides with the order \"F\"",
            ),
            (
                format!(
                    r#"{{"dtype": "<f8", "shape": [2, 2], "strides": [16, 8], "b64": "{four}"}}"#
                ),
                "strides without the order \"strided\"",
            ),
            // The strides of C order and of Fortran order are not "strided".
            (
                format!(
                    r#"{{"dtype": "<f8", "shape": [2, 2], "order": "strided", "strides": [16, 8],
                        "b64": "{four}"}}"#
                ),
                "are C order, which has no order entry",
            ),
            (
                format!(
                    r#"{{"dtype": "<f8", "shape": [2, 2], "order": "strided", "strides": [8, 16],
                        "b64": "{four}"}}"#
                ),
                "are Fortran order, which is the order \"F\"",
            ),
            (
                format!(
                    r#"{{"dtype": "<f8", "shape": [2], "order": "strided", "strides": [8, 8],
                        "b64": "{two}"}}"#
                ),
                "2 strides for 1 dimensions",
            ),
            // np.broadcast_to(x, (2,)) holds one element: both must be that one.
            (
                format!(
                    r#"{{"dtype": "<f8", "shape": [2], "order": "strided", "strides": [0],
                        "b64": "{two}"}}"#
                ),
                "the elements 0 and 1 are one place in memory",
            ),
            (
                format!(
                    r#"{{"dtype": "<f8", "shape": [2, 2], "order": "strided", "strides": [0, 8],
                        "b64": "{four}"}}"#
                ),
                "the elements 0 and 2 are one place in memory",
            ),
            // numpy takes an array whose strides are not multiples of the element size
            // as unaligned, and the recorder refuses such an array.
            (
                format!(
                    r#"{{"dtype": "<f8", "shape": [2], "order": "strided", "strides": [1],
                        "b64": "{two}"}}"#
                ),
                "the stride 1 of dimension 0 is not a multiple of the 8 bytes of an element",
            ),
            (
                format!(
                    r#"{{"dtype": "<f8", "shape": [2, 2], "order": "strided", "strides": [32, -12],
                        "b64": "{four}"}}"#
                ),
                "the stride -12 of dimension 1 is not a multiple of the 8 bytes of an element",
            ),
            (
                format!(
                    r#"{{"dtype": "<f8", "shape": [2], "b64": "{two}", "zlib": "eNpjYBgFlAAAAUAAAQ=="}}"#
                ),
                "holds its bytes once",
            ),
            (
                format!(r#"{{"dtype": "<f8", "shape": [2], "b64": "{two}", "zlib": "{two}"}}"#),
                "holds its bytes once",
            ),
            (
                format!(r#"{{"dtype": "<f8", "shape": [2], "writeable": true, "b64": "{two}"}}"#),
                "\"writeable\" is only written as false",
            ),
            (
                format!(r#"{{"dtype": "<f8", "shape": [2], "writeable": 0, "b64": "{two}"}}"#),
                "\"writeable\" is only written as false",
            ),
        ] {
            let error = array_error(&inner);
            assert!(error.contains(expected), "{inner}: {error}");
        }
        // What the recorder writes for a broadcast array and for a column loads.
        let ones = "AAAAAAAA8D8AAAAAAADwPw==";
        let loaded = case(&format!(
            r#""calls": [{{"label": "a", "args": {{}}, "result": [
                {{"$nd": {{"dtype": "<f8", "shape": [2], "order": "strided", "strides": [0],
                    "writeable": false, "b64": "{ones}"}}}},
                {{"$nd": {{"dtype": "<f8", "shape": [2], "order": "strided", "strides": [24],
                    "b64": "{two}"}}}},
                {{"$nd": {{"dtype": "<f8", "shape": [2, 2], "order": "F", "b64": "{four}"}}}},
                {{"$nd": {{"dtype": "<f8", "shape": [2, 1], "b64": "{two}"}}}},
                {{"$nd": {{"dtype": "|u1", "shape": [2], "order": "strided", "strides": [3],
                    "b64": "AQI="}}}}]}}]"#
        ))
        .unwrap();
        let arrays = loaded.calls[0].result().unwrap().as_list().unwrap();
        let broadcast = arrays[0].as_array().unwrap();
        assert!(broadcast.is_read_only());
        assert_eq!(broadcast.strides(), [0]);
        assert!(!arrays[1].as_array().unwrap().is_read_only());
        assert_eq!(arrays[1].as_array().unwrap().strides(), [24]);
        assert_eq!(arrays[2].as_array().unwrap().strides(), [8, 16]);
        assert_eq!(arrays[3].as_array().unwrap().strides(), [8, 8]);
    }

    #[test]
    fn a_read_only_result_is_compared_as_one() {
        let loaded = case(
            r#""calls": [{"label": "a", "args": {}, "result": {"$nd": {"dtype": "<f8",
                "shape": [2], "writeable": false, "b64": "AAAAAAAA8D8AAAAAAAAAQA=="}}}]"#,
        )
        .unwrap();
        let call = &loaded.calls[0];
        let recorded = call.result().unwrap().as_array().unwrap();
        assert!(recorded.is_read_only());
        let actual = Array::from_f64(&[2], &[1.0, 2.0]);
        let writeable = call.compare_result(actual.clone()).unwrap_err().to_string();
        assert!(
            writeable.contains("expected an array in C order, read-only"),
            "{writeable}"
        );
        assert!(call.compare_result(actual.clone().read_only()).is_ok());
        assert!(call.compare_result(actual.as_recorded(recorded)).is_ok());
    }

    #[test]
    fn the_text_of_a_numpy_scalar_is_its_value() {
        // The reported defect: the decimal text of a numpy scalar was not looked at.
        let scalar = |dtype: &str, b64: &str, repr: &str| {
            case(&format!(
                r#""calls": [{{"label": "a", "args": {{}}, "result":
                    {{"$np": {{"dtype": "{dtype}", "b64": "{b64}"}}, "repr": {repr}}}}}]"#
            ))
        };
        for (dtype, b64, repr) in [
            ("<f8", "AAAAAAAA4D8=", r#""0.5""#),
            ("<f8", "AAAAAAAA+H8=", r#""nan""#),
            ("<f8", "AAAAAAAA8P8=", r#""-inf""#),
            ("<f8", "AAAAAAAAAIA=", r#""-0.0""#),
            // np.float32(0.1) as the Python float it converts to.
            ("<f4", "zczMPQ==", r#""0.10000000149011612""#),
            ("<i8", "/v////////8=", r#""-2""#),
            ("<u8", "//////////8=", r#""18446744073709551615""#),
            ("<i4", "+f///w==", r#""-7""#),
            ("|b1", "AQ==", r#""True""#),
            ("|b1", "AA==", r#""False""#),
        ] {
            assert!(scalar(dtype, b64, repr).is_ok(), "{dtype} {b64} {repr}");
        }
        for (dtype, b64, repr) in [
            ("<f8", "AAAAAAAA4D8=", r#""0.25""#),
            ("<f8", "AAAAAAAAAIA=", r#""0.0""#),
            ("<f8", "AAAAAAAA4D8=", r#""nan""#),
            ("<f8", "AAAAAAAA4D8=", "0.5"),
            ("<f4", "zczMPQ==", r#""0.1""#),
            ("<i8", "/v////////8=", r#""2""#),
            ("<i8", "/v////////8=", r#""-2.0""#),
            ("<u8", "//////////8=", r#""-1""#),
            ("|b1", "AQ==", r#""False""#),
            ("|b1", "AQ==", r#""1""#),
        ] {
            let error = scalar(dtype, b64, repr).unwrap_err();
            assert!(
                error.contains("is not the numpy scalar") || error.contains("repr is not a string"),
                "{dtype} {b64} {repr}: {error}"
            );
        }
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
        let reference = recorded_from(
            REFERENCE_COMMIT,
            r#"{"numpy": "2.4.6"}"#,
            r#"{"TZ": "UTC"}"#,
        );
        let content = document(
            "demo/half",
            "demo:half",
            &reference,
            r#""calls": [{"label": "a", "args": {}, "result": 1}]"#,
        );
        let right = folder.join("demo/half.json");
        let wrong = folder.join("demo/half_other.json");
        std::fs::write(&right, &content).unwrap();
        std::fs::write(&wrong, &content).unwrap();
        let loaded = Case::load_file(&right);
        let refused = Case::load_file(&wrong);
        std::fs::remove_dir_all(&folder).unwrap();
        let loaded = loaded.unwrap();
        assert_eq!(loaded.name, "demo/half");
        let error = refused.unwrap_err().to_string();
        assert!(
            error.contains("the file holds the case \"demo/half\""),
            "{error}"
        );
        // The file was loaded for a replay.
        let mut report = Report::new();
        report.add(loaded.calls[0].compare_result(1_i64));
        report.finish();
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
        let other = case(TWO_CALLS).unwrap();
        let mut next = Report::new();
        next.add(other.calls[0].compare_result(1_i64));
        next.finish();
    }

    #[test]
    fn a_comparison_that_failed_does_not_tick_its_call_off() {
        // The reported defect: a comparison ticked its call off before it knew the
        // outcome, so a wrong result whose outcome was dropped left the call "compared".
        let loaded = replayed(TWO_CALLS);
        let mut report = Report::new();
        let _ = loaded.calls[0].compare_result(7_i64);
        let _ = loaded.calls[0].compare_after("out", Value::list([7_i64]));
        let _ = loaded.calls[1].compare_result_entry("a", 7_i64);
        report.add(loaded.calls[1].compare_result_entry("b", 2_i64));
        let message = failure(report);
        assert!(
            message.contains(
                "demo/half: 2 of 2 calls were not compared in full, the first is call 0 \
                 (\"first\"): the result, the changed argument \"out\" not compared"
            ),
            "{message}"
        );

        // An exception that is not the recorded one does not tick the call off either.
        let raises = r#""calls": [{"label": "zero", "args": {},
            "raises": {"type": "ZeroDivisionError", "message": "float division by zero"}}]"#;
        let loaded = replayed(raises);
        let other = Exception::new("ValueError", "float division by zero");
        let _ = loaded.calls[0].compare_raised(&other);
        let message = failure(Report::new());
        assert!(
            message.contains("call 0 (\"zero\"): the result not compared"),
            "{message}"
        );
    }

    #[test]
    fn a_comparison_that_failed_fails_the_report_even_if_its_outcome_was_dropped() {
        // Every call is compared in full by comparisons that passed, and one comparison
        // failed: the test must not pass because nobody added its outcome.
        let loaded = replayed(TWO_CALLS);
        let mut report = Report::new();
        let _ = loaded.calls[0].compare_result(7_i64);
        report.add(loaded.calls[0].compare_result(1_i64));
        report.add(loaded.calls[0].compare_after("out", Value::list([2_i64])));
        report.add(loaded.calls[1].compare_result(Value::map([("a", 1_i64), ("b", 2)])));
        assert!(report.mismatches().is_empty());
        let message = failure(report);
        assert!(
            message.contains(
                "1 comparisons differ from the Python reference: the test made 4 comparisons \
                 with recorded values and added 3 outcomes to the report"
            ),
            "{message}"
        );
        assert!(
            message.contains("1 of them were not added to the report"),
            "{message}"
        );
        assert!(message.contains("expected int 1"), "{message}");
        assert!(
            !message.contains("did not replay every recorded call"),
            "{message}"
        );

        // A failed comparison that was added is counted once.
        let loaded = replayed(TWO_CALLS);
        let mut report = Report::new();
        report.add(loaded.calls[0].compare_result(7_i64));
        loaded.calls[0].skip("the failure above is what this test is about");
        loaded.calls[1].skip("the failure above is what this test is about");
        let message = failure(report);
        assert!(
            message.contains(
                "1 comparisons differ from the Python reference: the test made 1 comparisons \
                 with recorded values and added 1 outcomes to the report"
            ),
            "{message}"
        );
        assert!(!message.contains("not added to the report"), "{message}");

        // The same holds for a case that was only inspected.
        let inspected = case(TWO_CALLS).unwrap();
        let mut report = Report::new();
        let _ = inspected.calls[0].compare_result(7_i64);
        report.add(inspected.calls[0].compare_result(1_i64));
        let message = failure(report);
        assert!(
            message.contains("1 comparisons differ from the Python reference: the test made 2"),
            "{message}"
        );
    }

    #[test]
    fn adding_an_outcome_is_not_a_comparison() {
        // The reported defect: `report.add(Ok(()))` counted as a comparison, so a test
        // passed without one comparison with a recorded value.
        let mut report = Report::new();
        report.add(Ok(()));
        assert_eq!(report.compared(), 1);
        let message = failure(report);
        assert!(
            message.contains("the test compared nothing with the golden case"),
            "{message}"
        );

        // Skipping every call is no comparison either.
        let loaded = replayed(TWO_CALLS);
        loaded.calls[0].skip("no Rust type holds this input");
        loaded.calls[1].skip("no Rust type holds this input");
        let mut report = Report::new();
        report.add(Ok(()));
        let message = failure(report);
        assert!(
            message.contains("the test compared nothing with the golden case"),
            "{message}"
        );
    }

    #[test]
    fn dropping_another_report_takes_nothing_away() {
        // The reported defect: the drop of any report forgot the loaded cases, so the
        // report of the test had nothing left to prove.
        let loaded = replayed(TWO_CALLS);
        drop(Report::new());
        let mut unfinished = Report::new();
        unfinished.add(Ok(()));
        drop(unfinished);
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
    }

    #[test]
    fn a_report_that_a_panic_drops_takes_nothing_away() {
        // The reported defect: such a report forgot what the thread had loaded and
        // compared, and a test that caught the panic passed with a failed comparison.
        let loaded = replayed(TWO_CALLS);
        let _ = loaded.calls[0].compare_result(7_i64);
        let panicked = std::panic::catch_unwind(|| {
            let _report = Report::new();
            panic!("a panic that the test catches");
        });
        assert!(panicked.is_err());
        let mut report = Report::new();
        report.add(loaded.calls[0].compare_result(1_i64));
        report.add(loaded.calls[0].compare_after("out", Value::list([2_i64])));
        let message = failure(report);
        assert!(message.contains("actual   int 7"), "{message}");
        assert!(
            message.contains("1 of 2 calls were not compared in full, the first is call 1"),
            "{message}"
        );
    }

    #[test]
    fn a_call_of_an_inspected_case_ticks_nothing_off() {
        // The reported defect: the calls were found by the name of the case, so those of
        // a case that was only inspected stood for the calls of the loaded one.
        let _loaded = replayed(TWO_CALLS);
        let inspected = case(TWO_CALLS).unwrap();
        let mut report = Report::new();
        report.add(inspected.calls[0].compare_result(1_i64));
        report.add(inspected.calls[0].compare_after("out", Value::list([2_i64])));
        report.add(inspected.calls[1].compare_result(Value::map([("a", 1_i64), ("b", 2)])));
        inspected.calls[1].skip("a skip of an inspected call skips nothing");
        let message = failure(report);
        assert!(
            message.contains("demo/half: 2 of 2 calls were not compared in full"),
            "{message}"
        );
    }

    #[test]
    fn another_text_under_the_name_of_a_loaded_case_is_refused() {
        let loaded = replayed(TWO_CALLS);
        let other = r#""calls": [{"label": "first", "args": {}, "result": 1}]"#;
        let refused = try_replayed(other).unwrap_err();
        assert!(
            refused.contains("another recording of the case \"demo/half\" is loaded already"),
            "{refused}"
        );
        // The same text again shares what was compared.
        let again = replayed(TWO_CALLS);
        assert_eq!(loaded, again);
        let mut report = Report::new();
        report.add(loaded.calls[0].compare_result(1_i64));
        report.add(again.calls[0].compare_after("out", Value::list([2_i64])));
        report.add(again.calls[1].compare_result(Value::map([("a", 1_i64), ("b", 2)])));
        report.finish();
        // After `finish` the thread has loaded nothing, and another text is a new case.
        let loaded = replayed(other);
        let mut report = Report::new();
        report.add(loaded.calls[0].compare_result(1_i64));
        report.finish();
    }

    #[test]
    fn a_tolerance_is_for_the_cases_of_its_part() {
        use crate::Exempt;

        let calls = r#""calls": [{"label": "a", "args": {},
            "result": {"$f64": "3ff0000000000000", "repr": "1.0"}}]"#;
        let close = 1.000_000_000_5;
        let thermal = Tolerance::approved(Exempt::ThermalModelFitting);
        let gbm = Tolerance::approved(Exempt::GradientBoostingPriceForecast);
        // The reported defect: this passed for a case of any part.
        let inverter = named("models/inverter/half", "demo:half", calls).unwrap();
        let refused = inverter.calls[0]
            .compare_result_close(close, &thermal)
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("the case \"models/inverter/half\", which must be bit-identical"),
            "{refused}"
        );
        let forecast = named("gbm/half", "demo:half", calls).unwrap();
        assert!(forecast.calls[0].compare_result_close(close, &gbm).is_ok());
        assert!(
            forecast.calls[0]
                .compare_result_close(close, &thermal)
                .is_err()
        );
        assert!(forecast.calls[0].compare_result(close).is_err());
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
        "after": {"a": {"$shared": "s1"}, "out": {"$shared": "s1"}}, "result": {"$shared": "s1"},
        "aliases": {
            "before": [{"kind": "same", "paths": [["args", "a"], ["args", "out"]]}],
            "after": [{"kind": "same", "paths": [["args", "a"], ["args", "out"], ["result"]]}]}}],
        "shared": {"s0": [1], "s1": [2]}"#;

    #[test]
    fn the_aliases_of_a_call_must_be_read() {
        let loaded = replayed(ALIASED);
        let call = &loaded.calls[0];
        let unread = call.compare_result(Value::list([2_i64])).unwrap_err();
        let message = unread.to_string();
        assert!(
            message.contains(
                "before the call: one object: args.a = args.out; \
                 after it: one object: args.a = args.out = result"
            ),
            "{message}"
        );
        assert!(
            message.contains("the aliases of the call were not read"),
            "{message}"
        );
        assert!(call.compare_after("out", Value::list([2_i64])).is_err());
        // Both comparisons failed, and a failed comparison fails the report.
        let message = failure(Report::new());
        assert!(message.contains("2 comparisons differ"), "{message}");

        let loaded = replayed(ALIASED);
        let call = &loaded.calls[0];
        let aliases = call.aliases();
        assert!(!aliases.is_empty());
        assert_eq!(aliases.all().count(), 2);
        assert_eq!(aliases.before[0].kind(), AliasKind::Same);
        let paths: Vec<String> = aliases.before[0]
            .paths()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(paths, ["args.a", "args.out"]);
        let after = aliases.after[0].paths();
        assert_eq!(after[0].argument(), Some("a"));
        assert!(after[2].is_result() && after[2].argument().is_none());
        let mut report = Report::new();
        report.add(call.compare_result(Value::list([2_i64])));
        report.add(call.compare_after("a", Value::list([2_i64])));
        report.add(call.compare_after("out", Value::list([2_i64])));
        report.finish();
    }

    /// Returns a call with the arguments `a = x[:2]`, `b = x[1:4]`, `c = x[3:]` of
    /// `x = np.arange(6.)`, a list, a table and the given alias entry.
    fn with_aliases(aliases: &str) -> Result<Case, String> {
        case(&format!(
            r#""calls": [{{"label": "views", "args": {{
                "a": {{"$nd": {{"dtype": "<f8", "shape": [2], "b64": "AAAAAAAAAAAAAAAAAADwPw=="}}}},
                "b": {{"$nd": {{"dtype": "<f8", "shape": [3],
                    "b64": "AAAAAAAA8D8AAAAAAAAAQAAAAAAAAAhA"}}}},
                "c": {{"$nd": {{"dtype": "<f8", "shape": [3],
                    "b64": "AAAAAAAACEAAAAAAAAAQQAAAAAAAABRA"}}}},
                "back": {{"$nd": {{"dtype": "<f8", "shape": [2], "order": "strided",
                    "strides": [-8], "b64": "AAAAAAAA8D8AAAAAAAAAAA=="}}}},
                "parts": [[1], [1], {{"$f64": "3ff0000000000000"}}],
                "table": {{"a.b": [1], "a": {{"b": [1]}}, "n": 1}}}},
              "result": [1], "aliases": {aliases}}}]"#
        ))
    }

    #[test]
    fn the_aliases_of_a_call_say_where_the_arrays_overlap() {
        let loaded = with_aliases(
            r#"{"before": [
                {"kind": "same", "paths": [["args", "parts", 0], ["args", "table", "a.b"]]},
                {"kind": "overlap", "members": [
                    {"path": ["args", "a"], "offset": 0},
                    {"path": ["args", "b"], "offset": 8},
                    {"path": ["args", "c"], "offset": 24},
                    {"path": ["args", "back"], "offset": 8}]}],
              "after": [
                {"kind": "same", "paths": [["args", "parts", 0], ["args", "table", "a", "b"],
                    ["result"]]}]}"#,
        )
        .unwrap();
        let aliases = loaded.calls[0].aliases();
        let Alias::Same { paths } = &aliases.before[0] else {
            panic!("the first group is one object");
        };
        assert_eq!(
            paths[1].parts(),
            [
                PathPart::Name("args".to_owned()),
                PathPart::Name("table".to_owned()),
                PathPart::Name("a.b".to_owned())
            ]
        );
        // The key "a.b" is not the key "b" of the dict "a".
        assert_eq!(paths[1].to_string(), r#"args.table["a.b"]"#);
        assert_eq!(aliases.after[0].paths()[1].to_string(), "args.table.a.b");
        assert_eq!(paths[0].to_string(), "args.parts[0]");
        let Alias::Overlap { members } = &aliases.before[1] else {
            panic!("the second group is shared memory");
        };
        assert_eq!(aliases.before[1].kind(), AliasKind::Overlap);
        let offsets: Vec<usize> = members.iter().map(|member| member.offset).collect();
        assert_eq!(offsets, [0, 8, 24, 8]);
        assert_eq!(members[3].path.argument(), Some("back"));
        // Without groups after the call in the file, they are those before it.
        let unchanged = with_aliases(
            r#"{"before": [{"kind": "same", "paths": [["args", "parts", 0], ["args", "parts", 1]]}]}"#,
        )
        .unwrap();
        let aliases = unchanged.calls[0].aliases();
        assert_eq!(aliases.before, aliases.after);
        // A call can create the first groups.
        let created = with_aliases(
            r#"{"before": [], "after": [{"kind": "same", "paths": [["args", "parts", 0], ["result"]]}]}"#,
        )
        .unwrap();
        assert!(created.calls[0].aliases().before.is_empty());
    }

    /// Returns a call with views of `x = np.arange(6.)` as arguments and the given alias
    /// groups before the call: `even = x[::2]`, `odd = x[1::2]`, `low = x[:2]`,
    /// `high = x[4:]`, `all = x` and `bytes = x.view(np.uint8)[4:12]` (eight zero bytes: the
    /// upper half of 0.0 and the lower half of 1.0).
    fn with_views(groups: &str) -> Result<Case, String> {
        let nd = |shape: &str, rest: &str, b64: &str| {
            format!(r#"{{"$nd": {{"dtype": "<f8", "shape": [{shape}]{rest}, "b64": "{b64}"}}}}"#)
        };
        let stepped = r#", "order": "strided", "strides": [16]"#;
        case(&format!(
            r#""calls": [{{"label": "views", "args": {{
                "even": {even}, "odd": {odd}, "low": {low}, "high": {high}, "all": {all},
                "bytes": {{"$nd": {{"dtype": "|u1", "shape": [8], "b64": "AAAAAAAAAAA="}}}}}},
              "result": null, "aliases": {{"before": {groups}}}}}]"#,
            even = nd("3", stepped, "AAAAAAAAAAAAAAAAAAAAQAAAAAAAABBA"),
            odd = nd("3", stepped, "AAAAAAAA8D8AAAAAAAAIQAAAAAAAABRA"),
            low = nd("2", "", "AAAAAAAAAAAAAAAAAADwPw=="),
            high = nd("2", "", "AAAAAAAAEEAAAAAAAAAUQA=="),
            all = nd(
                "6",
                "",
                "AAAAAAAAAAAAAAAAAADwPwAAAAAAAABAAAAAAAAACEAAAAAAAAAQQAAAAAAAABRA"
            ),
        ))
    }

    #[test]
    fn arrays_that_share_no_memory_are_no_overlap_group() {
        let overlap = |members: &str| format!(r#"[{{"kind": "overlap", "members": [{members}]}}]"#);
        let member = |name: &str, offset: usize| {
            format!(r#"{{"path": ["args", "{name}"], "offset": {offset}}}"#)
        };
        // What the recorder writes: views that are connected by shared elements, also
        // where two of them share nothing, and a view of another element type.
        for members in [
            [member("even", 0), member("all", 0), member("odd", 8)].join(", "),
            [member("low", 0), member("all", 0), member("high", 32)].join(", "),
            [member("low", 0), member("bytes", 4)].join(", "),
            [member("bytes", 4), member("all", 0)].join(", "),
        ] {
            let loaded = with_views(&overlap(&members));
            assert!(loaded.is_ok(), "{members}: {loaded:?}");
        }
        // The reported defect: any arrays with offsets from 0 were an overlap group.
        for (members, expected) in [
            // Two arrays with a gap between them.
            (
                [member("low", 0), member("high", 32)].join(", "),
                "the array at args.high shares no memory with the others",
            ),
            (
                [member("low", 0), member("high", 64)].join(", "),
                "the array at args.high shares no memory with the others",
            ),
            // Every second element and the elements between: the same range of
            // addresses, and no byte in common.
            (
                [member("even", 0), member("odd", 8)].join(", "),
                "the array at args.odd shares no memory with the others",
            ),
            // An array of float64 between the elements of another one is not aligned.
            (
                [member("low", 0), member("high", 4)].join(", "),
                "the array at args.high lies 4 bytes from the array at args.low, which is not \
                 a multiple of the 8 bytes of its elements",
            ),
        ] {
            let error = with_views(&overlap(&members)).unwrap_err();
            assert!(error.contains(expected), "{members}: {error}");
        }
        // Two pairs that overlap, and nothing between them.
        let zeros = format!(
            r#""a": {0}, "b": {0}, "c": {0}, "d": {0}"#,
            nd("<f8", "2", "AAAAAAAAAAAAAAAAAAAAAA==")
        );
        let pairs = |c: usize, d: usize| {
            let members = [
                member("a", 0),
                member("b", 8),
                member("c", c),
                member("d", d),
            ];
            with_args(
                &zeros,
                &format!(r#"{{"before": {}}}"#, overlap(&members.join(", "))),
            )
        };
        let error = pairs(32, 40).unwrap_err();
        assert!(
            error.contains("the array at args.c shares no memory with the others"),
            "{error}"
        );
        pairs(16, 24).unwrap();
    }

    /// Returns the text of an array in C order.
    fn nd(dtype: &str, shape: &str, b64: &str) -> String {
        format!(r#"{{"$nd": {{"dtype": "{dtype}", "shape": [{shape}], "b64": "{b64}"}}}}"#)
    }

    /// Returns a case of one call with the given arguments and alias groups.
    fn with_args(args: &str, aliases: &str) -> Result<Case, String> {
        case(&format!(
            r#""calls": [{{"label": "x", "args": {{{args}}}, "result": null,
                "aliases": {aliases}}}]"#
        ))
    }

    /// Returns the alias entry of one overlap group before the call, of the arguments
    /// with the given names and offsets.
    fn overlap_of(members: &[(&str, usize)]) -> String {
        let members: Vec<String> = members
            .iter()
            .map(|(name, offset)| format!(r#"{{"path": ["args", "{name}"], "offset": {offset}}}"#))
            .collect();
        format!(
            r#"{{"before": [{{"kind": "overlap", "members": [{}]}}]}}"#,
            members.join(", ")
        )
    }

    #[test]
    fn arrays_of_different_element_sizes_are_aligned_together() {
        // The reported defect: only arrays with elements up to the size of those at the
        // lowest address were looked at, so a float64 array one byte after an int16
        // array passed. numpy puts a float64 at a multiple of 8, an int16 at an even
        // address.
        let bytes9 = nd("|u1", "9", "AAAAAAAAAAAA");
        let bytes8 = nd("|u1", "8", "AAAAAAAAAAA=");
        let float1 = nd("<f8", "1", "AAAAAAAAAAA=");
        let float2 = nd("<f8", "2", "AAAAAAAAAAAAAAAAAAAAAA==");
        let short2 = nd("<i2", "2", "AAAAAA==");
        let short4 = nd("<i2", "4", "AAAAAAAAAAA=");
        let int1 = nd("<i4", "1", "AAAAAA==");
        for (args, members) in [
            // A uint8 view may start at any byte: one byte before a float64 as well.
            (
                format!(r#""a": {bytes9}, "b": {float1}"#),
                vec![("a", 0), ("b", 1)],
            ),
            (
                format!(r#""a": {bytes8}, "b": {short4}"#),
                vec![("a", 2), ("b", 0)],
            ),
            (
                format!(r#""a": {float2}, "b": {int1}"#),
                vec![("a", 0), ("b", 12)],
            ),
        ] {
            let loaded = with_args(&args, &overlap_of(&members));
            assert!(loaded.is_ok(), "{members:?}: {loaded:?}");
        }
        for (args, members, expected) in [
            (
                format!(r#""a": {short2}, "b": {float1}"#),
                vec![("a", 0), ("b", 1)],
                "the array at args.a lies 1 bytes from the array at args.b, which is not a \
                 multiple of the 2 bytes of its elements",
            ),
            (
                format!(r#""a": {bytes9}, "b": {float1}, "c": {float1}"#),
                vec![("a", 0), ("b", 1), ("c", 2)],
                "the array at args.c lies 1 bytes from the array at args.b, which is not a \
                 multiple of the 8 bytes of its elements",
            ),
            (
                format!(r#""a": {float2}, "b": {int1}"#),
                vec![("a", 0), ("b", 10)],
                "the array at args.b lies 10 bytes from the array at args.a, which is not a \
                 multiple of the 4 bytes of its elements",
            ),
        ] {
            let error = with_args(&args, &overlap_of(&members)).unwrap_err();
            assert!(error.contains(expected), "{members:?}: {error}");
        }
    }

    #[test]
    fn one_object_is_compared_by_its_bits() {
        // The reported defect: the two readers decided differently. This one took any NaN
        // for any NaN, as the comparison of a result does; one object has one bit pattern.
        let same = r#"{"before": [{"kind": "same", "paths": [["args", "a"], ["args", "b"]]}]}"#;
        let one_two = nd("<f8", "2", "AAAAAAAA8D8AAAAAAAAAQA==");
        let nan = nd("<f8", "1", "AAAAAAAA+H8=");
        let negative_nan = nd("<f8", "1", "AAAAAAAA+P8=");
        let signalling_nan = nd("<f8", "1", "AQAAAAAA8H8=");
        let float = |bits: &str| format!(r#"[{{"$f64": "{bits}"}}]"#);
        for (a, b) in [
            // The text of a value does not count: the order of its entries, a repr.
            (
                one_two.clone(),
                r#"{"$nd": {"b64": "AAAAAAAA8D8AAAAAAAAAQA==", "shape": [2], "dtype": "<f8"}}"#
                    .to_owned(),
            ),
            (
                r#"[{"$f64": "3ff0000000000000", "repr": "1.0"}]"#.to_owned(),
                float("3ff0000000000000"),
            ),
            (nan.clone(), nan.clone()),
            (float("fff8000000000000"), float("fff8000000000000")),
            (
                r#"{"x": [1], "y": true}"#.to_owned(),
                r#"{"x": [1], "y": true}"#.to_owned(),
            ),
        ] {
            let loaded = with_args(&format!(r#""a": {a}, "b": {b}"#), same);
            assert!(loaded.is_ok(), "{a} and {b}: {loaded:?}");
        }
        for (a, b) in [
            (nan.clone(), negative_nan),
            (nan, signalling_nan),
            (float("7ff8000000000000"), float("fff8000000000000")),
            (float("0000000000000000"), float("8000000000000000")),
            // Type, layout and the read-only mark belong to the object.
            (one_two.clone(), nd("<f4", "2", "AACAPwAAAEA=")),
            (
                one_two,
                r#"{"$nd": {"dtype": "<f8", "shape": [2], "writeable": false,
                    "b64": "AAAAAAAA8D8AAAAAAAAAQA=="}}"#
                    .to_owned(),
            ),
            ("[1]".to_owned(), "[true]".to_owned()),
            ("[1]".to_owned(), float("3ff0000000000000")),
            (
                r#"{"x": 1, "y": 2}"#.to_owned(),
                r#"{"y": 2, "x": 1}"#.to_owned(),
            ),
        ] {
            let error = with_args(&format!(r#""a": {a}, "b": {b}"#), same).unwrap_err();
            assert!(
                error.contains("are one object and hold different values"),
                "{a} and {b}: {error}"
            );
        }
    }

    #[test]
    fn arrays_that_overlap_hold_the_same_bytes_there() {
        // The reported defect: two arrays at the same place with different values passed,
        // also as a group before the call that was taken over for the time after it.
        let one = nd("<f8", "2", "AAAAAAAA8D8AAAAAAAAAQA==");
        let other = nd("<f8", "2", "AAAAAAAA8D8AAAAAAAAIQA==");
        let group = overlap_of(&[("a", 0), ("b", 0)]);
        with_args(&format!(r#""a": {one}, "b": {one}"#), &group).unwrap();
        let error = with_args(&format!(r#""a": {one}, "b": {other}"#), &group).unwrap_err();
        assert!(
            error.contains(
                "aliases.before: the arrays at args.a and args.b hold different bytes at the \
                 offset 14 of their group"
            ),
            "{error}"
        );
        let stale = case(&format!(
            r#""calls": [{{"label": "x", "args": {{"a": {one}, "b": {one}}},
                "after": {{"b": {other}}}, "result": null, "aliases": {group}}}]"#
        ))
        .unwrap_err();
        assert!(
            stale.contains(
                "aliases.before, after the call: the arrays at args.a and args.b hold \
                 different bytes at the offset 14 of their group"
            ),
            "{stale}"
        );
        // Views of other element types and steps are compared byte by byte:
        // `x = np.arange(6.)` and `x.view(np.uint32)[1::2]`, the upper halves.
        let x = nd(
            "<f8",
            "6",
            "AAAAAAAAAAAAAAAAAADwPwAAAAAAAABAAAAAAAAACEAAAAAAAAAQQAAAAAAAABRA",
        );
        let halves = |b64: &str| {
            format!(
                r#"{{"$nd": {{"dtype": "<u4", "shape": [6], "order": "strided", "strides": [8],
                    "b64": "{b64}"}}}}"#
            )
        };
        let shifted = overlap_of(&[("a", 0), ("b", 4)]);
        let upper = halves("AAAAAAAA8D8AAABAAAAIQAAAEEAAABRA");
        with_args(&format!(r#""a": {x}, "b": {upper}"#), &shifted).unwrap();
        // The third of them one higher.
        let changed = halves("AAAAAAAA8D8BAABAAAAIQAAAEEAAABRA");
        let error = with_args(&format!(r#""a": {x}, "b": {changed}"#), &shifted).unwrap_err();
        assert!(
            error.contains("hold different bytes at the offset 20 of their group"),
            "{error}"
        );
    }

    #[test]
    fn the_groups_before_a_call_hold_after_it_only_if_they_fit_its_values() {
        // The reported defect: without groups after the call those before it were taken
        // over unseen. `a = [[1]]; b = a[0]; a.clear()` ends the group, and a file that
        // leaves `after` out named a path that the call had removed.
        let call = |aliases: &str| {
            case(&format!(
                r#""calls": [{{"label": "clear", "args": {{"a": [[1]], "b": [1]}},
                    "after": {{"a": []}}, "result": null, "aliases": {aliases}}}]"#
            ))
        };
        let group = r#"{"kind": "same", "paths": [["args", "a", 0], ["args", "b"]]}"#;
        let error = call(&format!(r#"{{"before": [{group}]}}"#)).unwrap_err();
        assert!(
            error.contains("the path args.a[0] does not exist in the call"),
            "{error}"
        );
        assert!(error.contains("aliases.before, after the call"), "{error}");
        // What the recorder writes for that call.
        let loaded = call(&format!(r#"{{"before": [{group}], "after": []}}"#)).unwrap();
        assert!(loaded.calls[0].aliases().after.is_empty());
        // One object holds one value after the call as well.
        let changed = case(&format!(
            r#""calls": [{{"label": "write", "args": {{"a": [[1]], "b": [1]}},
                "after": {{"b": [2]}}, "result": null, "aliases": {{"before": [{group}]}}}}]"#
        ))
        .unwrap_err();
        assert!(
            changed.contains("are one object and hold different values"),
            "{changed}"
        );
    }

    #[test]
    fn aliases_that_the_call_does_not_have_are_rejected() {
        // The reported defect: a path was a text that only had to start with "args." or
        // "result".
        let same = |paths: &str| format!(r#"{{"before": [{{"kind": "same", "paths": {paths}}}]}}"#);
        let overlap = |members: &str| {
            format!(r#"{{"before": [{{"kind": "overlap", "members": {members}}}]}}"#)
        };
        for (aliases, expected) in [
            (
                same(r#"[["args", "parts", 0], ["args", "missing"]]"#),
                "the path args.missing does not exist in the call",
            ),
            (
                same(r#"[["args", "parts", 0], ["args", "parts", 3]]"#),
                "the path args.parts[3] does not exist",
            ),
            (
                same(r#"[["args", "parts", 0], ["args", "table", "b"]]"#),
                "the path args.table.b does not exist",
            ),
            (
                same(r#"[["args", "parts", 0], ["args", "parts", "0"]]"#),
                "the path args.parts.0 does not exist",
            ),
            (
                same(r#"[["args", "parts", 0], ["args", "a", 0]]"#),
                "the path args.a[0] does not exist",
            ),
            // Before the call there is no result.
            (
                same(r#"[["args", "parts", 0], ["result"]]"#),
                "the path result does not exist in the call",
            ),
            (
                same(r#"[["args", "parts", 0], ["after", "parts"]]"#),
                "does not start with an argument or the result",
            ),
            (
                same(r#"[["args", "parts", 0], ["args"]]"#),
                "does not start with an argument or the result",
            ),
            (
                same(r#"["args.parts[0]", "args.parts[1]"]"#),
                "a path is a list of names and positions",
            ),
            (
                same(r#"[["args", "parts", 0], ["args", "parts", -1]]"#),
                "a path is a list of names and positions",
            ),
            (
                same(r#"[["args", "parts", 0]]"#),
                "at least two paths",
            ),
            (
                same(r#"[["args", "parts", 0], ["args", "parts", 0]]"#),
                "the path args.parts[0] is in the group twice",
            ),
            // A float and an int cannot be changed in place.
            (
                same(r#"[["args", "parts", 0], ["args", "parts", 2]]"#),
                "which is no object that can be changed in place",
            ),
            (
                same(r#"[["args", "parts", 0], ["args", "table", "n"]]"#),
                "which is no object that can be changed in place",
            ),
            // One object has one value.
            (
                same(r#"[["args", "parts", 0], ["args", "table"]]"#),
                "are one object and hold different values",
            ),
            (
                same(r#"[["args", "a"], ["args", "b"]]"#),
                "are one object and hold different values",
            ),
            (
                overlap(r#"[{"path": ["args", "a"], "offset": 0}, {"path": ["args", "parts", 0], "offset": 8}]"#),
                "the path args.parts[0] leads to no array",
            ),
            (
                overlap(r#"[{"path": ["args", "a"], "offset": 0}, {"path": ["args", "x"], "offset": 8}]"#),
                "the path args.x does not exist",
            ),
            (
                overlap(r#"[{"path": ["args", "a"], "offset": 8}, {"path": ["args", "b"], "offset": 16}]"#),
                "count from its lowest address, the lowest of these arrays is at 8",
            ),
            // The reversed view starts at its highest address: its lowest is 8 below.
            (
                overlap(r#"[{"path": ["args", "a"], "offset": 8}, {"path": ["args", "back"], "offset": 0}]"#),
                "the lowest of these arrays is at -8",
            ),
            (
                overlap(r#"[{"path": ["args", "a"], "offset": 0}, {"path": ["args", "b"]}]"#),
                "entry \"offset\" is missing",
            ),
            (
                overlap(r#"[{"path": ["args", "a"], "offset": 0}, {"path": ["args", "b"], "offset": -8}]"#),
                "offset is not a count of bytes",
            ),
            (
                overlap(r#"[{"path": ["args", "a"], "offset": 0}]"#),
                "at least two paths",
            ),
            (
                r#"{"before": [{"kind": "equal", "paths": [["args", "a"], ["args", "b"]]}]}"#
                    .to_owned(),
                "alias kind \"equal\" is not known",
            ),
            (
                r#"{"before": [{"kind": "same", "paths": [["args", "parts", 0], ["args", "parts", 1]],
                    "members": []}]}"#
                    .to_owned(),
                "unexpected entry \"members\"",
            ),
            // The form of format 2.
            (
                r#"[{"kind": "same", "paths": ["args.parts[0]", "args.parts[1]"]}]"#.to_owned(),
                "expected an object",
            ),
            (r#"{"before": []}"#.to_owned(), "a call without alias groups has no entry"),
            (
                r#"{"after": [{"kind": "same", "paths": [["args", "parts", 0], ["result"]]}]}"#
                    .to_owned(),
                "entry \"before\" is missing",
            ),
            (
                r#"{"before": [{"kind": "same", "paths": [["args", "parts", 0], ["args", "parts", 1]]}],
                    "after": [{"kind": "same", "paths": [["args", "parts", 0], ["args", "parts", 1]]}]}"#
                    .to_owned(),
                "are only written if they differ",
            ),
        ] {
            let error = with_aliases(&aliases).unwrap_err();
            assert!(error.contains(expected), "{aliases}: {error}");
        }
        // After the call the result exists, and a changed argument has its new value.
        let after = case(
            r#""calls": [{"label": "a", "args": {"a": [1], "b": [2]}, "after": {"a": [2]},
                "result": [2], "aliases": {"before": [], "after": [
                    {"kind": "same", "paths": [["args", "a"], ["args", "b"], ["result"]]}]}}]"#,
        );
        assert!(after.is_ok(), "{after:?}");
        let raised = case(
            r#""calls": [{"label": "a", "args": {"a": [1], "b": [1]},
                "raises": {"type": "ValueError", "message": "no"},
                "aliases": {"before": [], "after": [
                    {"kind": "same", "paths": [["args", "a"], ["result"]]}]}}]"#,
        )
        .unwrap_err();
        assert!(
            raised.contains("the path result does not exist"),
            "{raised}"
        );
    }
}
