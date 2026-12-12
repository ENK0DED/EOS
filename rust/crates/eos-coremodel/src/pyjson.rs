//! Python's `json.dumps` and `json.loads` (CPython 3.13, `Lib/json` and `Modules/_json.c`)
//! on the values of `eos-pydantic`.
//!
//! `PydanticBaseModel.model_dump_json` is `json.dumps(model_dump(...), indent=indent,
//! default=str)` and `from_json` is `model_validate(json.loads(text))`: the standard
//! library's JSON, not pydantic's. [`dumps`] writes as the C encoder `c_make_encoder`
//! does, with or without an indent (separators `", "` and `": "`, with an indent `","`
//! and `": "` and a new line and the indent before every item); [`loads`] reads as the C
//! scanner `scan_once_unicode` does, with its error messages and positions in characters.
//! Both walk their values with a stack of their own, not by recursion, and so do the
//! comparisons of `sort_keys`.
//!
//! Limits of the port: [`loads`] refuses nesting deeper than [`LOADS_DEPTH_LIMIT`] and
//! [`dumps`] deeper than [`DUMPS_DEPTH_LIMIT`] with a `RecursionError`; CPython's bounds
//! depend on the C stack of the caller, `rust/PORTING.md` states what was measured. A
//! string with a lone surrogate (`"\ud800"`), which Python's `str` holds and a Rust
//! `String` cannot, makes [`loads`] return the typed error `LoneSurrogate` once the whole
//! text has been read without another error, if the str is still in the value: the value
//! of a key that a later item of the same key replaces is not.
//! `sort_keys` refuses to compare a numpy scalar or array with the typed error `Unported`
//! (numpy compares with its ufuncs).

use std::sync::Arc;

use eos_pydantic::value::{Dict, EnumKind, ExtObject, ExtValue, Int, Value, py_compare, py_eq};
use num_bigint::BigInt;

use crate::error::{PyError, PyResult};
use crate::owned::{Owned, OwnedItems, dispose};
use crate::utils::{NumpyArray, NumpyScalar};

/// The deepest nesting [`loads`] reads: the 501st open array or object raises
/// `RecursionError`. CPython 3.13 counts the open containers against its C recursion limit
/// and refuses the 9,999th at the top level of a script, fewer below deeper callers; the
/// port's bound is lower so that every value it returns passes through the model helpers,
/// which refuse values deeper than [`crate::pydantic::DEPTH_LIMIT`].
pub const LOADS_DEPTH_LIMIT: usize = 500;

/// The widest indent [`dumps`] writes. Python builds `' ' * indent` of any width and fails
/// only when the memory runs out (`MemoryError`); the port refuses a wider indent with a
/// typed `MemoryError` instead of trying to allocate it.
pub const INDENT_LIMIT: usize = 1 << 24;

/// The most digits of an int Python converts from or to text (`sys.int_info`).
const MAX_STR_DIGITS: usize = 4300;

// --------------------------------------------------------------------------------------
// dumps
// --------------------------------------------------------------------------------------

/// The open containers and calls of `default` the C encoder of CPython 3.13 holds at most
/// when `json.dumps` runs at the top level of a script: it counts them against its C
/// recursion limit, and the 9,999th open container raises `RecursionError`. Below deeper
/// callers Python fails earlier; the port always counts from the top level.
///
/// An open array or object holds one, and so does the value a `default` returned while it
/// is written. Below those, a call of a Python function as `default` needs two more, a
/// call of `str` one; an exception the C code raises is built one level deeper (so the
/// `TypeError` of `JSONEncoder.default` three); the `repr` in the message of NaN without
/// `allow_nan` and the lookup that finds a circular reference one; each comparison of
/// `sort_keys` one more than the dict, and one more for every level of tuples it walks.
/// Where a level is missing, Python raises `RecursionError` with the message of what
/// needed it (`... while calling a Python object`, `... in comparison`); the port does the
/// same, with the boundaries measured at the top level (`rust/PORTING.md`).
pub const DUMPS_DEPTH_LIMIT: usize = 9_998;

/// `indent=` of `json.dumps`: a number of spaces (none below 1) or a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Indent {
    /// `indent=4`: `' ' * 4`.
    Width(i64),
    /// `indent="\t"`: the text itself.
    Text(String),
}

/// `default=` of `json.dumps`: what it does with an object the encoder does not know.
#[derive(Clone, Copy)]
pub enum JsonDefault<'a> {
    /// No `default` (`JSONEncoder.default`): `TypeError: Object of type <class> is not
    /// JSON serializable`.
    Raise,
    /// `default=str`.
    Str,
    /// A Python function: returns the value to write instead, or raises. It returns
    /// [`argument`] (alone or inside the list, tuple or dict it returns) where the Python
    /// function returns the object it was called with.
    Function(&'a dyn Fn(&Value) -> PyResult<Value>),
}

/// The keyword arguments of `json.dumps`, with Python's defaults (`DumpsOptions::default()`
/// is `json.dumps(obj)`).
#[derive(Clone)]
pub struct DumpsOptions<'a> {
    /// `skipkeys`: leave out the items whose key is no str, int, float, bool or `None`
    /// instead of raising `TypeError`.
    pub skipkeys: bool,
    /// `ensure_ascii`: escape every character beyond ASCII as `\uXXXX`.
    pub ensure_ascii: bool,
    /// `check_circular`: raise `ValueError: Circular reference detected` when `default`
    /// returns its argument ([`argument`]), or a value holding it (see [`dumps`]).
    pub check_circular: bool,
    /// `allow_nan`: write `NaN`, `Infinity` and `-Infinity`, else raise `ValueError`.
    pub allow_nan: bool,
    /// `indent`: `None` writes everything on one line.
    pub indent: Option<Indent>,
    /// `separators`: the item and the key separator, by default `(", ", ": ")`, with an
    /// indent `(",", ": ")`.
    pub separators: Option<(String, String)>,
    /// `default`.
    pub default: JsonDefault<'a>,
    /// `sort_keys`: write the items of every dict sorted as `sorted(d.items())` sorts them.
    pub sort_keys: bool,
}

impl Default for DumpsOptions<'_> {
    fn default() -> Self {
        Self {
            skipkeys: false,
            ensure_ascii: true,
            check_circular: true,
            allow_nan: true,
            indent: None,
            separators: None,
            default: JsonDefault::Raise,
            sort_keys: false,
        }
    }
}

/// `str(object)`, which `eos-pydantic` builds by recursion.
fn str_of(value: &Value) -> PyResult<Value> {
    if crate::pydantic::depth(value, crate::pydantic::DEPTH_LIMIT) > crate::pydantic::DEPTH_LIMIT {
        return Err(str_recursion());
    }
    Ok(Value::Str(value.str()))
}

fn str_recursion() -> PyError {
    PyError::new(
        "RecursionError",
        "maximum recursion depth exceeded while getting the str of an object",
    )
}

/// `JSONEncoder.default` of the standard library: always raises.
///
/// # Errors
///
/// `TypeError: Object of type <class> is not JSON serializable`.
pub fn default_raise(value: &Value) -> PyResult<Value> {
    Err(PyError::type_error(format!(
        "Object of type {} is not JSON serializable",
        value.type_name()
    )))
}

/// A value the encoder writes: one of the input, or one a `default` returned (owned, and
/// taken apart without recursion where the encoder lets go of it).
enum Item<'v> {
    Held(&'v Value),
    Made(Owned),
}

impl Item<'_> {
    fn value(&self) -> &Value {
        match self {
            Self::Held(value) => value,
            Self::Made(value) => value.get(),
        }
    }
}

/// The items of an open array: those of the input are borrowed, those a `default` returned
/// are taken one after the other (the rest is taken apart if the encoder stops early).
enum Items<'v> {
    Held(std::slice::Iter<'v, Value>),
    Made(OwnedItems),
}

impl<'v> Iterator for Items<'v> {
    type Item = Item<'v>;

    fn next(&mut self) -> Option<Item<'v>> {
        match self {
            Self::Held(items) => items.next().map(Item::Held),
            Self::Made(items) => items.next().map(Item::Made),
        }
    }
}

/// What the encoder holds open: an array, an object (its items in the order they are
/// written), or the value of a `default` with the object `default` was called with.
enum Open<'v> {
    Array {
        items: Items<'v>,
        first: bool,
    },
    Object {
        entries: std::vec::IntoIter<(Item<'v>, Item<'v>)>,
        first: bool,
    },
    Default {
        /// The object `default` was called with: the [`argument`] tokens of its value
        /// stand for it, and `check_circular` looks for it.
        argument: Called<'v>,
        /// Whether the value `default` returned holds an [`argument`] token: then only
        /// the token stands for the object (see [`dumps`]).
        tokens: bool,
    },
}

/// The object a `default` was called with: an item, or the object of an outer call of
/// `default` (the frame at that index) that a token handed to `default` again.
enum Called<'v> {
    Item(Item<'v>),
    Same(usize),
}

/// The object [`argument`] returns.
#[derive(Debug)]
struct Argument;

impl ExtObject for Argument {
    fn type_name(&self) -> &str {
        "argument"
    }

    fn repr(&self) -> String {
        "<the argument of default>".to_owned()
    }

    fn str(&self) -> String {
        self.repr()
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        other.as_any().is::<Self>()
    }

    fn is_instance_of(&self, _class: &str) -> bool {
        false
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn json_str(&self) -> Option<String> {
        None
    }
}

/// The token a [`JsonDefault::Function`] returns for the object it was called with
/// (`return obj` in Python), alone or anywhere in a list, tuple or dict it returns (`return
/// [obj]`, `return {obj: 1}`): the encoder writes, compares and looks for that object where
/// it meets the token, as Python meets the same object. A value has no identity of its
/// own (see [`dumps`]).
///
/// Outside a value `default` returned, the token is an object like any other the encoder
/// does not know; inside an object the encoder hands to `default` (a set, a model), it is
/// handed over as it is.
#[must_use]
pub fn argument() -> Value {
    Value::Ext(ExtValue(Arc::new(Argument)))
}

/// Whether `value` is the token of [`argument`].
fn is_argument(value: &Value) -> bool {
    matches!(value, Value::Ext(ext) if ext.0.as_any().is::<Argument>())
}

/// Whether `value` holds a token of [`argument`] where the encoder resolves it: itself, or
/// in its lists, tuples and dicts (keys and values), walked without recursion.
fn holds_argument(value: &Value) -> bool {
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Value::List(items) | Value::Tuple(items) => stack.extend(items.iter()),
            Value::Dict(dict) => {
                for (key, item) in dict.iter() {
                    stack.push(key);
                    stack.push(item);
                }
            }
            _ if is_argument(value) => return true,
            _ => {}
        }
    }
    false
}

struct Encoder<'a, 'o> {
    options: &'o DumpsOptions<'a>,
    /// The indent text (`None`: no indent).
    indent: Option<String>,
    item_separator: String,
    key_separator: String,
    out: String,
}

/// `json.dumps(value, **options)`, written as the C encoder of CPython 3.13 writes it,
/// without recursion.
///
/// Python's `check_circular` finds an object by its identity, which the values of
/// `eos-pydantic` do not have. The port finds an object `default` is still working on:
///
/// - where the value of that `default` holds an [`argument`] token, by the token only (and
///   an extension object by its `Arc`): exactly as Python;
/// - else also in a value of the same type equal to it (within
///   [`crate::pydantic::DEPTH_LIMIT`]). A `default` that returns a copy of its argument
///   then raises `ValueError: Circular reference detected` as Python does with the
///   argument itself, unless the copy is not equal to it (an exception, a float NaN in
///   it, a value deeper than the bound): then `default` is called again with the copy
///   (false negative). One that returns a new object equal to its argument raises it
///   where Python calls `default` again with that object (false positive).
///
/// Without `check_circular`, a token hands the object to `default` again, as Python does.
///
/// # Errors
///
/// `TypeError` of a key that is no str, int, float, bool or `None` (unless `skipkeys`), of
/// keys `sort_keys` cannot order, of an object no `default` converts; `ValueError` of an
/// int of more than 4300 digits, of NaN or infinity without `allow_nan`, of a circular
/// reference; the errors of `default`; `RecursionError` beyond [`DUMPS_DEPTH_LIMIT`];
/// `MemoryError` of an indent wider than [`INDENT_LIMIT`].
pub fn dumps(value: &Value, options: &DumpsOptions<'_>) -> PyResult<String> {
    // `JSONEncoder.encode` writes a str without the encoder (and without the indent).
    if let Some(text) = str_like(value) {
        let mut out = String::new();
        push_string(&mut out, text, options.ensure_ascii);
        return Ok(out);
    }
    let indent = match &options.indent {
        None => None,
        Some(Indent::Text(text)) => Some(text.clone()),
        Some(Indent::Width(width)) => {
            let width = usize::try_from(*width).unwrap_or(0);
            if !indent_allowed(width) {
                return Err(PyError::new("MemoryError", ""));
            }
            Some(" ".repeat(width))
        }
    };
    let (item_separator, key_separator) = match &options.separators {
        Some((item, key)) => (item.clone(), key.clone()),
        None if indent.is_some() => (",".to_owned(), ": ".to_owned()),
        None => (", ".to_owned(), ": ".to_owned()),
    };
    let mut encoder = Encoder {
        options,
        indent,
        item_separator,
        key_separator,
        out: String::new(),
    };
    encoder.run(value)?;
    Ok(encoder.out)
}

/// Whether [`dumps`] builds an indent of `width` spaces: up to [`INDENT_LIMIT`].
fn indent_allowed(width: usize) -> bool {
    width <= INDENT_LIMIT
}

/// `float.__repr__`, or `NaN`, `Infinity`, `-Infinity` (`_floatstr`).
fn float_text(float: f64) -> String {
    if float.is_nan() {
        "NaN".to_owned()
    } else if float == f64::INFINITY {
        "Infinity".to_owned()
    } else if float == f64::NEG_INFINITY {
        "-Infinity".to_owned()
    } else {
        eos_numeric::pyfmt::float_repr(float)
    }
}

/// `int.__repr__`, which refuses more than 4300 digits.
fn int_text(int: &Int) -> PyResult<String> {
    let text = int.to_string();
    if text.trim_start_matches('-').len() > MAX_STR_DIGITS {
        return Err(PyError::value(format!(
            "Exceeds the limit ({MAX_STR_DIGITS} digits) for integer string conversion; use \
             sys.set_int_max_str_digits() to increase the limit"
        )));
    }
    Ok(text)
}

/// `py_encode_basestring_ascii` (`ascii`) or `py_encode_basestring` of `_json.c`.
fn push_string(out: &mut String, text: &str, ascii: bool) {
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ' '..='~' => out.push(c),
            _ if !ascii && c >= ' ' => out.push(c),
            _ => {
                let mut units = [0_u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

/// The value of a str or a member of a str enum (`isinstance(value, str)`).
fn str_like(value: &Value) -> Option<&str> {
    match value {
        Value::Str(text) => Some(text),
        Value::Enum(member)
            if matches!(member.class.kind, EnumKind::StrEnum | EnumKind::StrMixin) =>
        {
            member.value().as_str_like()
        }
        _ => None,
    }
}

/// The int of an int or a member of an int enum (`isinstance(value, int)`, not a bool).
fn int_like(value: &Value) -> Option<&Int> {
    match value {
        Value::Int(int) => Some(int),
        Value::Enum(member) if member.class.kind == EnumKind::IntMixin => match member.value() {
            Value::Int(int) => Some(int),
            _ => None,
        },
        _ => None,
    }
}

/// The float of a float (`isinstance(value, float)`): also of `np.float64`, a subclass
/// of float.
fn float_like(value: &Value) -> Option<f64> {
    match value {
        Value::Float(float) => Some(*float),
        _ => match numpy_scalar(value) {
            Some(NumpyScalar::F64(float)) => Some(float),
            _ => None,
        },
    }
}

/// The numpy scalar a value holds.
fn numpy_scalar(value: &Value) -> Option<NumpyScalar> {
    match value {
        Value::Ext(ext) => ext.0.as_any().downcast_ref::<NumpyScalar>().copied(),
        _ => None,
    }
}

/// `Py_TYPE(value)->tp_name`, as the errors of the encoder and of comparisons name types:
/// qualified for the classes of numpy (`numpy.int64`, `numpy.ndarray`).
fn tp_name(value: &Value) -> String {
    match value {
        Value::Ext(ext) if is_numpy(value) => format!("numpy.{}", ext.0.type_name()),
        other => other.type_name(),
    }
}

/// Whether `value` is a numpy scalar or array.
fn is_numpy(value: &Value) -> bool {
    matches!(
        value,
        Value::Ext(ext) if ext.0.as_any().is::<NumpyScalar>() || ext.0.as_any().is::<NumpyArray>()
    )
}

/// The `RecursionError` of an open container beyond [`DUMPS_DEPTH_LIMIT`].
fn encoding_recursion() -> PyError {
    PyError::new(
        "RecursionError",
        "maximum recursion depth exceeded while encoding a JSON object",
    )
}

/// The `RecursionError` of a call that needs more levels than are left.
fn plain_recursion() -> PyError {
    PyError::new("RecursionError", "maximum recursion depth exceeded")
}

/// The `RecursionError` of building an exception one level beyond [`DUMPS_DEPTH_LIMIT`].
fn calling_recursion() -> PyError {
    PyError::new(
        "RecursionError",
        "maximum recursion depth exceeded while calling a Python object",
    )
}

/// The `RecursionError` of the `repr` of `%R` one level beyond [`DUMPS_DEPTH_LIMIT`].
fn repr_recursion() -> PyError {
    PyError::new(
        "RecursionError",
        "maximum recursion depth exceeded while getting the repr of an object",
    )
}

/// `error`, raised by C code at `level` levels: building the exception object is a call
/// one level deeper, which fails beyond [`DUMPS_DEPTH_LIMIT`].
fn raised(level: usize, error: PyError) -> PyError {
    if level + 1 > DUMPS_DEPTH_LIMIT {
        calling_recursion()
    } else {
        error
    }
}

/// `ValueError: Circular reference detected`, found with `held` levels: the lookup in the
/// markers compares two ints one level deeper.
fn circular(held: usize) -> PyError {
    if held + 1 > DUMPS_DEPTH_LIMIT {
        comparison_recursion()
    } else {
        PyError::value("Circular reference detected")
    }
}

/// The index of the innermost open call of `default`.
fn innermost_default(frames: &[Open<'_>]) -> Option<usize> {
    frames
        .iter()
        .rposition(|frame| matches!(frame, Open::Default { .. }))
}

/// The index of the frame that holds the object of the call of `default` at `index`.
fn root_of(frames: &[Open<'_>], index: usize) -> usize {
    match frames.get(index) {
        Some(Open::Default {
            argument: Called::Same(root),
            ..
        }) => *root,
        _ => index,
    }
}

/// The object the call of `default` at `index` was called with.
fn argument_of<'f>(frames: &'f [Open<'_>], index: usize) -> Option<&'f Value> {
    match frames.get(root_of(frames, index)) {
        Some(Open::Default {
            argument: Called::Item(item),
            ..
        }) => Some(item.value()),
        _ => None,
    }
}

/// The object an [`argument`] token stands for: that of the innermost open call of
/// `default`; any other value is itself.
fn resolved<'f>(frames: &'f [Open<'_>], value: &'f Value) -> &'f Value {
    if is_argument(value)
        && let Some(argument) = innermost_default(frames).and_then(|d| argument_of(frames, d))
    {
        return argument;
    }
    value
}

impl Encoder<'_, '_> {
    /// `Py_EnterRecursiveCall` before a container or the value of a `default`.
    fn enter(frames: &[Open<'_>]) -> PyResult<()> {
        if frames.len() + 1 > DUMPS_DEPTH_LIMIT {
            return Err(encoding_recursion());
        }
        Ok(())
    }

    /// Writes a new line and the indent of `level` (with an indent).
    fn newline(&mut self, level: usize) {
        if let Some(indent) = &self.indent {
            self.out.push('\n');
            for _ in 0..level {
                self.out.push_str(indent);
            }
        }
    }

    /// The item separator, then (with an indent) a new line and the indent of `level`.
    fn separator(&mut self, level: usize) {
        self.out.push_str(&self.item_separator);
        self.newline(level);
    }

    /// `float` as the encoder writes it with `held` levels (`encoder_encode_float`): the
    /// `ValueError` formats the `repr` of the value (`%R`) one level deeper.
    fn float(&self, float: f64, value: &Value, held: usize) -> PyResult<String> {
        if !float.is_finite() && !self.options.allow_nan {
            if held + 1 > DUMPS_DEPTH_LIMIT {
                return Err(repr_recursion());
            }
            return Err(PyError::value(format!(
                "Out of range float values are not JSON compliant: {}",
                value.repr()
            )));
        }
        Ok(float_text(float))
    }

    /// The text of a key with `held` levels (`encoder_encode_key_value`), `None` to leave
    /// the item out.
    fn key(&self, key: &Value, held: usize) -> PyResult<Option<String>> {
        if let Some(text) = str_like(key) {
            return Ok(Some(text.to_owned()));
        }
        if let Some(float) = float_like(key) {
            return self.float(float, key, held).map(Some);
        }
        Ok(Some(match key {
            Value::Bool(true) => "true".to_owned(),
            Value::Bool(false) => "false".to_owned(),
            Value::None => "null".to_owned(),
            other => match int_like(other) {
                Some(int) => int_text(int).map_err(|error| raised(held, error))?,
                None if self.options.skipkeys => return Ok(None),
                None => {
                    return Err(raised(
                        held,
                        PyError::type_error(format!(
                            "keys must be str, int, float, bool or None, not {}",
                            tp_name(other)
                        )),
                    ));
                }
            },
        }))
    }

    /// The value of `default` for `value` with `held` levels. `str` is a type: its call
    /// holds one for `PyObject_Str`. A call of a Python function from C holds two more;
    /// `JSONEncoder.default` builds its `TypeError` one level deeper still.
    fn call_default(&self, value: &Value, held: usize) -> PyResult<Owned> {
        Ok(Owned::new(match self.options.default {
            JsonDefault::Str => {
                if held + 1 > DUMPS_DEPTH_LIMIT {
                    return Err(str_recursion());
                }
                str_of(value)?
            }
            JsonDefault::Raise | JsonDefault::Function(_) if held + 2 > DUMPS_DEPTH_LIMIT => {
                return Err(plain_recursion());
            }
            JsonDefault::Raise => {
                if held + 3 > DUMPS_DEPTH_LIMIT {
                    return Err(calling_recursion());
                }
                default_raise(value)?
            }
            JsonDefault::Function(function) => function(value)?,
        }))
    }

    /// `encoder_listencode_obj` and the functions it calls, with the open containers on a
    /// stack.
    fn run<'v>(&mut self, value: &'v Value) -> PyResult<()> {
        let mut frames: Vec<Open<'v>> = Vec::new();
        // The number of open arrays and objects: the indent level.
        let mut level = 0;
        let mut next: Option<Item<'v>> = Some(Item::Held(value));
        loop {
            if let Some(item) = next.take() {
                next = self.item(item, &mut frames, &mut level)?;
                continue;
            }
            match frames.last_mut() {
                None => return Ok(()),
                Some(Open::Array { items, first }) => {
                    if let Some(item) = items.next() {
                        let separate = !*first;
                        *first = false;
                        if separate {
                            self.separator(level);
                        }
                        next = Some(item);
                        continue;
                    }
                    frames.pop();
                    level -= 1;
                    self.newline(level);
                    self.out.push(']');
                }
                Some(Open::Object { .. }) => {
                    let mut found = None;
                    loop {
                        let Some(Open::Object { entries, .. }) = frames.last_mut() else {
                            return Err(lost());
                        };
                        let Some((key, value)) = entries.next() else {
                            break;
                        };
                        let key = resolved(&frames, key.value());
                        if let Some(text) = self.key(key, frames.len())? {
                            found = Some((text, value));
                            break;
                        }
                    }
                    let Some(Open::Object { first, .. }) = frames.last_mut() else {
                        return Err(lost());
                    };
                    if let Some((text, value)) = found {
                        if *first {
                            *first = false;
                            self.newline(level);
                        } else {
                            self.separator(level);
                        }
                        push_string(&mut self.out, &text, self.options.ensure_ascii);
                        self.out.push_str(&self.key_separator);
                        next = Some(value);
                        continue;
                    }
                    let written = !*first;
                    frames.pop();
                    level -= 1;
                    if written {
                        self.newline(level);
                    }
                    self.out.push('}');
                }
                Some(Open::Default { .. }) => {
                    frames.pop();
                }
            }
        }
    }

    /// Writes a scalar, or opens a container or the value of `default`; returns the item
    /// to write next.
    fn item<'v>(
        &mut self,
        item: Item<'v>,
        frames: &mut Vec<Open<'v>>,
        level: &mut usize,
    ) -> PyResult<Option<Item<'v>>> {
        let held = frames.len();
        let value = item.value();
        if is_argument(value)
            && let Some(called) = innermost_default(frames)
        {
            return self.again(called, frames).map(Some);
        }
        if let Some(text) = str_like(value) {
            push_string(&mut self.out, text, self.options.ensure_ascii);
            return Ok(None);
        }
        if let Some(int) = int_like(value) {
            let text = int_text(int).map_err(|error| raised(held, error))?;
            self.out.push_str(&text);
            return Ok(None);
        }
        if let Some(float) = float_like(value) {
            let text = self.float(float, value, held)?;
            self.out.push_str(&text);
            return Ok(None);
        }
        match value {
            Value::None => self.out.push_str("null"),
            Value::Bool(true) => self.out.push_str("true"),
            Value::Bool(false) => self.out.push_str("false"),
            Value::List(items) | Value::Tuple(items) => {
                Self::enter(frames)?;
                if items.is_empty() {
                    self.out.push_str("[]");
                    return Ok(None);
                }
                self.out.push('[');
                *level += 1;
                self.newline(*level);
                let items = match item {
                    Item::Held(Value::List(items) | Value::Tuple(items)) => {
                        Items::Held(items.iter())
                    }
                    Item::Made(made) => match made.into_inner() {
                        Value::List(items) | Value::Tuple(items) => {
                            Items::Made(OwnedItems::new(items))
                        }
                        other => {
                            dispose(other);
                            return Err(lost());
                        }
                    },
                    Item::Held(_) => return Err(lost()),
                };
                frames.push(Open::Array { items, first: true });
            }
            Value::Dict(dict) => {
                Self::enter(frames)?;
                if dict.is_empty() {
                    self.out.push_str("{}");
                    return Ok(None);
                }
                let mut entries: Vec<(Item<'v>, Item<'v>)> = match item {
                    Item::Held(Value::Dict(dict)) => dict
                        .iter()
                        .map(|(key, value)| (Item::Held(key), Item::Held(value)))
                        .collect(),
                    Item::Made(made) => match made.into_inner() {
                        Value::Dict(dict) => dict
                            .into_pairs()
                            .into_iter()
                            .map(|(key, value)| {
                                (Item::Made(Owned::new(key)), Item::Made(Owned::new(value)))
                            })
                            .collect(),
                        other => {
                            dispose(other);
                            return Err(lost());
                        }
                    },
                    Item::Held(_) => return Err(lost()),
                };
                if self.options.sort_keys {
                    // The dict holds one level, `PyObject_RichCompare` of the items the next.
                    let argument = innermost_default(frames).and_then(|d| argument_of(frames, d));
                    sort_items(&mut entries, held + 2, argument)?;
                }
                self.out.push('{');
                *level += 1;
                frames.push(Open::Object {
                    entries: entries.into_iter(),
                    first: true,
                });
            }
            other => {
                if self.options.check_circular
                    && frames.iter().any(|frame| match frame {
                        Open::Default {
                            argument: Called::Item(marker),
                            tokens,
                        } => same_object(marker.value(), other, !*tokens),
                        _ => false,
                    })
                {
                    return Err(circular(held));
                }
                let replaced = self.call_default(other, held)?;
                Self::enter(frames)?;
                let tokens = holds_argument(replaced.get());
                frames.push(Open::Default {
                    argument: Called::Item(item),
                    tokens,
                });
                return Ok(Some(Item::Made(replaced)));
            }
        }
        Ok(None)
    }

    /// An [`argument`] token in the value of the call of `default` at `called`: the object
    /// that call is still working on. With `check_circular` Python finds it among its
    /// markers; without, it calls `default` with it again.
    fn again<'v>(&self, called: usize, frames: &mut Vec<Open<'v>>) -> PyResult<Item<'v>> {
        let held = frames.len();
        if self.options.check_circular {
            return Err(circular(held));
        }
        let root = root_of(frames, called);
        let replaced = {
            let object = argument_of(frames, root).ok_or_else(lost)?;
            self.call_default(object, held)?
        };
        Self::enter(frames)?;
        let tokens = holds_argument(replaced.get());
        frames.push(Open::Default {
            argument: Called::Same(root),
            tokens,
        });
        Ok(Item::Made(replaced))
    }
}

/// Whether `found` stands for the object `marker` that a `default` is still working on:
/// the same numpy or other extension object, or (with `equal`, when the value of that
/// `default` holds no [`argument`] token) a value of the same type equal to it (see
/// [`dumps`]). Values deeper than [`crate::pydantic::DEPTH_LIMIT`], which `py_eq` would
/// compare by recursion, are taken to differ.
fn same_object(marker: &Value, found: &Value, equal: bool) -> bool {
    if let (Value::Ext(marker), Value::Ext(found)) = (marker, found)
        && Arc::ptr_eq(&marker.0, &found.0)
    {
        return true;
    }
    let limit = crate::pydantic::DEPTH_LIMIT;
    equal
        && marker.type_name() == found.type_name()
        && crate::pydantic::depth(marker, limit) <= limit
        && crate::pydantic::depth(found, limit) <= limit
        && py_eq(marker, found)
}

/// The scanner lost the container it was in: cannot happen.
fn lost_frame() -> PyError {
    PyError::new("RuntimeError", "the JSON scanner lost its place")
}

/// The encoder lost the kind of the value it was at: cannot happen.
fn lost() -> PyError {
    PyError::new("RuntimeError", "the JSON encoder lost its place")
}

/// `PyList_Sort(PyMapping_Items(dct))`: sorts the items as tuples `(key, value)` with
/// `unsafe_tuple_compare`, its comparisons at `level` levels. A single item is not
/// compared. [`argument`] tokens compare as `argument`, the object of the innermost open
/// call of `default`.
fn sort_items(
    entries: &mut Vec<(Item<'_>, Item<'_>)>,
    level: usize,
    argument: Option<&Value>,
) -> PyResult<()> {
    let compare = Compare { argument };
    crate::pysort::sort(entries, |(k1, v1), (k2, v2)| {
        compare.items_lt((k1.value(), v1.value()), (k2.value(), v2.value()), level)
    })
}

fn comparison_recursion() -> PyError {
    PyError::new(
        "RecursionError",
        "maximum recursion depth exceeded in comparison",
    )
}

/// The comparisons of `list.sort` on the items of a dict, without recursion. Every
/// `PyObject_RichCompare` is one level deeper than the one that calls it and fails beyond
/// [`DUMPS_DEPTH_LIMIT`] with `RecursionError: ... in comparison`; an error it raises is
/// built one level deeper still ([`raised`]).
struct Compare<'a> {
    /// What an [`argument`] token stands for.
    argument: Option<&'a Value>,
}

impl<'a> Compare<'a> {
    /// The object `value` stands for.
    fn object<'b>(&self, value: &'b Value) -> &'b Value
    where
        'a: 'b,
    {
        match self.argument {
            Some(argument) if is_argument(value) => argument,
            _ => value,
        }
    }

    /// `unsafe_tuple_compare` of two items `(key, value)` at `level`: `key1 == key2` (keys
    /// of a dict are never the same object), then `<` of the first pair that differs.
    fn items_lt<'b>(
        &self,
        (k1, v1): (&'b Value, &'b Value),
        (k2, v2): (&'b Value, &'b Value),
        level: usize,
    ) -> PyResult<bool>
    where
        'a: 'b,
    {
        if !self.eq(k1, k2, level, false)? {
            return self.lt(k1, k2, level);
        }
        if !self.eq(v1, v2, level, true)? {
            return self.lt(v1, v2, level);
        }
        Ok(false)
    }

    /// `PyObject_RichCompareBool(a, b, Py_EQ)` at `level`: with `shortcut`, the same
    /// object is equal without a comparison. Tuples and lists compare item by item one
    /// level deeper, lists of different lengths without comparing their items.
    fn eq<'b>(&self, a: &'b Value, b: &'b Value, level: usize, shortcut: bool) -> PyResult<bool>
    where
        'a: 'b,
    {
        /// Two sequences compared item by item, `at` the index of the pair compared now.
        struct Pairs<'s> {
            a: &'s [Value],
            b: &'s [Value],
            at: usize,
            level: usize,
        }
        let mut stack: Vec<Pairs<'b>> = Vec::new();
        let mut pending = Some((self.object(a), self.object(b), level, shortcut));
        while let Some((a, b, level, shortcut)) = pending.take() {
            let mut result = None;
            if shortcut && same(a, b) {
                result = Some(true);
            } else {
                if level > DUMPS_DEPTH_LIMIT {
                    return Err(comparison_recursion());
                }
                match (a, b) {
                    (Value::Tuple(a), Value::Tuple(b)) => {
                        stack.push(Pairs { a, b, at: 0, level });
                    }
                    (Value::List(a), Value::List(b)) if a.len() == b.len() => {
                        stack.push(Pairs { a, b, at: 0, level });
                    }
                    (Value::List(_), Value::List(_)) => result = Some(false),
                    _ => result = Some(scalar_eq(a, b)?),
                }
            }
            // Pass the result to the sequences around the pair, closing those it ends.
            loop {
                let Some(top) = stack.last_mut() else {
                    return result.ok_or_else(lost);
                };
                match result {
                    // An item differs: so do all the sequences around it.
                    Some(false) => return Ok(false),
                    Some(true) => top.at += 1,
                    None => {}
                }
                if let (Some(x), Some(y)) = (top.a.get(top.at), top.b.get(top.at)) {
                    pending = Some((self.object(x), self.object(y), top.level + 1, true));
                    break;
                }
                let equal = top.a.len() == top.b.len();
                stack.pop();
                result = Some(equal);
            }
        }
        Err(lost())
    }

    /// `PyObject_RichCompare(a, b, Py_LT)` at `level`: tuples and lists of the same kind
    /// by the first pair of items that differs (one level deeper), else by their lengths.
    fn lt<'b>(&self, a: &'b Value, b: &'b Value, level: usize) -> PyResult<bool>
    where
        'a: 'b,
    {
        let (mut a, mut b, mut level) = (self.object(a), self.object(b), level);
        loop {
            if level > DUMPS_DEPTH_LIMIT {
                return Err(comparison_recursion());
            }
            let (xs, ys) = match (a, b) {
                (Value::Tuple(xs), Value::Tuple(ys)) | (Value::List(xs), Value::List(ys)) => {
                    (xs, ys)
                }
                _ => return scalar_lt(a, b, level),
            };
            let mut differing = None;
            for (x, y) in xs.iter().zip(ys) {
                if !self.eq(x, y, level + 1, true)? {
                    differing = Some((x, y));
                    break;
                }
            }
            let Some((x, y)) = differing else {
                return Ok(xs.len() < ys.len());
            };
            a = self.object(x);
            b = self.object(y);
            level += 1;
        }
    }
}

/// Whether `a` and `b` are the same Python object, as far as values tell: the same value,
/// the same extension object, a singleton (`None`, `True`, `False`, the empty tuple, an enum
/// member), an int from -5 to 256 or a str of at most one Latin-1 character, which CPython
/// keeps once.
fn same(a: &Value, b: &Value) -> bool {
    if std::ptr::eq(a, b) {
        return true;
    }
    match (a, b) {
        (Value::None, Value::None) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(Int::Small(x)), Value::Int(Int::Small(y))) => x == y && (-5..=256).contains(x),
        (Value::Str(x), Value::Str(y)) => {
            let mut chars = x.chars();
            x == y && chars.next().is_none_or(|c| c <= '\u{ff}') && chars.next().is_none()
        }
        (Value::Tuple(x), Value::Tuple(y)) => x.is_empty() && y.is_empty(),
        (Value::Enum(x), Value::Enum(y)) => x.is(y),
        (Value::Ext(x), Value::Ext(y)) => Arc::ptr_eq(&x.0, &y.0),
        _ => false,
    }
}

/// `a == b` of two values that are no tuples or lists of the same kind. `py_eq` compares by
/// recursion: values deeper than [`crate::pydantic::DEPTH_LIMIT`] raise `RecursionError`.
fn scalar_eq(a: &Value, b: &Value) -> PyResult<bool> {
    let limit = crate::pydantic::DEPTH_LIMIT;
    if crate::pydantic::depth(a, limit) > limit || crate::pydantic::depth(b, limit) > limit {
        return Err(comparison_recursion());
    }
    Ok(py_eq(a, b))
}

/// `a < b` at `level` of two values that are no tuples or lists of the same kind: numbers,
/// str, bytes, sets (proper subset); else `TypeError`, built one level deeper. A numpy
/// scalar or array compares through numpy's ufuncs, which are not ported: the typed error
/// `Unported`; any other object of an extension type (a function) takes the `TypeError`.
fn scalar_lt(a: &Value, b: &Value, level: usize) -> PyResult<bool> {
    if is_numpy(a) || is_numpy(b) {
        return Err(PyError::unported(format!(
            "comparing {} and {} (numpy's comparisons)",
            tp_name(a),
            tp_name(b)
        )));
    }
    match (a, b) {
        (Value::Bytes(a), Value::Bytes(b)) => return Ok(a < b),
        (Value::Set(x) | Value::FrozenSet(x), Value::Set(y) | Value::FrozenSet(y)) => {
            let limit = crate::pydantic::DEPTH_LIMIT;
            if crate::pydantic::depth(a, limit) > limit || crate::pydantic::depth(b, limit) > limit
            {
                return Err(comparison_recursion());
            }
            return Ok(x.len() < y.len() && x.iter().all(|p| y.iter().any(|q| py_eq(p, q))));
        }
        _ => {}
    }
    match py_compare(a, b) {
        Ok(order) => Ok(order == Some(std::cmp::Ordering::Less)),
        Err(_) => Err(raised(
            level,
            PyError::type_error(format!(
                "'<' not supported between instances of '{}' and '{}'",
                tp_name(a),
                tp_name(b)
            )),
        )),
    }
}

// --------------------------------------------------------------------------------------
// loads
// --------------------------------------------------------------------------------------

/// `JSONDecodeError(msg, doc, pos)`: `msg: line L column C (char P)`.
fn decode_error(message: &str, chars: &[char], pos: usize) -> PyError {
    let before = &chars[..pos.min(chars.len())];
    let line = before.iter().filter(|c| **c == '\n').count() + 1;
    let column = match before.iter().rposition(|c| *c == '\n') {
        Some(newline) => pos - newline,
        None => pos + 1,
    };
    PyError::new(
        "JSONDecodeError",
        format!("{message}: line {line} column {column} (char {pos})"),
    )
}

fn is_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// An open array or object of the scanner, and whether it holds a lone surrogate.
enum Frame {
    /// The items, and whether one of them holds a lone surrogate.
    Array(Vec<Value>, bool),
    Object(Object),
}

/// An open object: the items so far, the key of the value being read, and which keys and
/// values hold a lone surrogate.
struct Object {
    dict: Dict,
    key: String,
    key_lone: bool,
    /// Whether one of the keys holds a lone surrogate: then the object holds one, whatever
    /// the values (Python keeps the key and its last value).
    keys_lone: bool,
    /// Whether the value now stored under a key holds one: a later value of the same key
    /// replaces the earlier, and its mark with it.
    values_lone: std::collections::HashMap<String, bool>,
}

impl Object {
    fn new(key: String, key_lone: bool) -> Self {
        Self {
            dict: Dict::new(),
            key,
            key_lone,
            keys_lone: false,
            values_lone: std::collections::HashMap::new(),
        }
    }

    /// Stores `value` under the current key (replacing an earlier value of that key).
    fn insert(&mut self, value: Value, lone: bool) {
        let key = std::mem::take(&mut self.key);
        self.keys_lone |= self.key_lone;
        self.values_lone.insert(key.clone(), lone);
        self.dict.insert(Value::Str(key), value);
    }

    fn lone(&self) -> bool {
        self.keys_lone || self.values_lone.values().any(|lone| *lone)
    }
}

/// What went wrong while scanning: a `JSONDecodeError` of the scanner, the `StopIteration`
/// that `raw_decode` turns into `Expecting value`, or another exception.
enum ScanError {
    Stop(usize),
    Raised(PyError),
}

impl From<PyError> for ScanError {
    fn from(error: PyError) -> Self {
        Self::Raised(error)
    }
}

struct Scanner<'a> {
    chars: &'a [char],
}

/// `json.loads(text)`.
///
/// # Errors
///
/// `JSONDecodeError` with the message and position of the C scanner, `ValueError` of an
/// int of more than 4300 digits, `RecursionError` beyond [`LOADS_DEPTH_LIMIT`], the typed
/// error `LoneSurrogate` when the value holds a str with a lone surrogate, which Rust
/// cannot hold: raised after every other error, and only for a str that is still in the
/// value (not for the value of a key that a later item of the same key replaced).
pub fn loads(text: &str) -> PyResult<Value> {
    let chars: Vec<char> = text.chars().collect();
    if chars.first() == Some(&'\u{feff}') {
        return Err(decode_error(
            "Unexpected UTF-8 BOM (decode using utf-8-sig)",
            &chars,
            0,
        ));
    }
    let mut scanner = Scanner { chars: &chars };
    let start = scanner.skip_whitespace(0);
    let (value, end, lone) = match scanner.scan(start) {
        Ok(found) => found,
        Err(ScanError::Stop(pos)) => return Err(decode_error("Expecting value", &chars, pos)),
        Err(ScanError::Raised(error)) => return Err(error),
    };
    let end = scanner.skip_whitespace(end);
    if end != chars.len() {
        return Err(decode_error("Extra data", &chars, end));
    }
    if lone {
        return Err(PyError::new(
            "LoneSurrogate",
            "the text decodes to a str with a lone surrogate, which a Rust String cannot hold",
        ));
    }
    Ok(value)
}

impl Scanner<'_> {
    fn at(&self, idx: usize) -> Option<char> {
        self.chars.get(idx).copied()
    }

    fn skip_whitespace(&self, mut idx: usize) -> usize {
        while self.at(idx).is_some_and(is_whitespace) {
            idx += 1;
        }
        idx
    }

    fn error(&self, message: &str, pos: usize) -> ScanError {
        ScanError::Raised(decode_error(message, self.chars, pos))
    }

    fn matches(&self, idx: usize, word: &str) -> bool {
        word.chars()
            .enumerate()
            .all(|(i, c)| self.at(idx + i) == Some(c))
    }

    /// `scan_once_unicode` without recursion: the open containers are on a stack. Returns
    /// the value, the position after it and whether it holds a lone surrogate.
    fn scan(&mut self, start: usize) -> Result<(Value, usize, bool), ScanError> {
        let mut stack: Vec<Frame> = Vec::new();
        let mut idx = start;
        loop {
            // A value at idx: a scalar, or the start of a container.
            let mut lone = false;
            let (mut value, mut next) = match self.at(idx) {
                None => return Err(ScanError::Stop(idx)),
                Some('"') => {
                    let (text, next, text_lone) = self.scan_string(idx + 1)?;
                    lone = text_lone;
                    (Value::Str(text), next)
                }
                Some('{') => {
                    Self::enter(&stack, "object")?;
                    let after = self.skip_whitespace(idx + 1);
                    if self.at(after) == Some('}') {
                        (Value::Dict(Dict::new()), after + 1)
                    } else {
                        let (key, key_lone, after) = self.scan_key(after)?;
                        stack.push(Frame::Object(Object::new(key, key_lone)));
                        idx = after;
                        continue;
                    }
                }
                Some('[') => {
                    Self::enter(&stack, "array")?;
                    let after = self.skip_whitespace(idx + 1);
                    if self.at(after) == Some(']') {
                        (Value::List(Vec::new()), after + 1)
                    } else {
                        stack.push(Frame::Array(Vec::new(), false));
                        idx = after;
                        continue;
                    }
                }
                Some('n') if idx + 3 < self.chars.len() && self.matches(idx + 1, "ull") => {
                    (Value::None, idx + 4)
                }
                Some('t') if idx + 3 < self.chars.len() && self.matches(idx + 1, "rue") => {
                    (Value::Bool(true), idx + 4)
                }
                Some('f') if idx + 4 < self.chars.len() && self.matches(idx + 1, "alse") => {
                    (Value::Bool(false), idx + 5)
                }
                Some('N') if idx + 2 < self.chars.len() && self.matches(idx + 1, "aN") => {
                    (Value::Float(f64::NAN), idx + 3)
                }
                Some('I') if idx + 7 < self.chars.len() && self.matches(idx + 1, "nfinity") => {
                    (Value::Float(f64::INFINITY), idx + 8)
                }
                Some('-') if idx + 8 < self.chars.len() && self.matches(idx + 1, "Infinity") => {
                    (Value::Float(f64::NEG_INFINITY), idx + 9)
                }
                Some('n' | 't' | 'f' | 'N' | 'I') => return Err(ScanError::Stop(idx)),
                Some(_) => self.scan_number(idx)?,
            };
            // Hand the value to the open containers, closing those that end.
            loop {
                match stack.last_mut() {
                    None => return Ok((value, next, lone)),
                    Some(Frame::Array(items, items_lone)) => {
                        items.push(value);
                        *items_lone |= lone;
                        let after = self.skip_whitespace(next);
                        if self.at(after) == Some(']') {
                            let Some(Frame::Array(items, items_lone)) = stack.pop() else {
                                return Err(ScanError::Raised(lost_frame()));
                            };
                            value = Value::List(items);
                            lone = items_lone;
                            next = after + 1;
                            continue;
                        }
                        if self.at(after) != Some(',') {
                            return Err(self.error("Expecting ',' delimiter", after));
                        }
                        let following = self.skip_whitespace(after + 1);
                        if self.at(following) == Some(']') {
                            return Err(
                                self.error("Illegal trailing comma before end of array", after)
                            );
                        }
                        idx = following;
                        break;
                    }
                    Some(Frame::Object(object)) => {
                        object.insert(value, lone);
                        let after = self.skip_whitespace(next);
                        if self.at(after) == Some('}') {
                            let Some(Frame::Object(object)) = stack.pop() else {
                                return Err(ScanError::Raised(lost_frame()));
                            };
                            lone = object.lone();
                            value = Value::Dict(object.dict);
                            next = after + 1;
                            continue;
                        }
                        if self.at(after) != Some(',') {
                            return Err(self.error("Expecting ',' delimiter", after));
                        }
                        let following = self.skip_whitespace(after + 1);
                        if self.at(following) == Some('}') {
                            return Err(
                                self.error("Illegal trailing comma before end of object", after)
                            );
                        }
                        let (key, key_lone, after_key) = self.scan_key(following)?;
                        object.key = key;
                        object.key_lone = key_lone;
                        idx = after_key;
                        break;
                    }
                }
            }
        }
    }

    /// `Py_EnterRecursiveCall` before an array or object (`kind`), which counts the open
    /// containers.
    fn enter(stack: &[Frame], kind: &str) -> Result<(), ScanError> {
        if stack.len() >= LOADS_DEPTH_LIMIT {
            return Err(ScanError::Raised(PyError::new(
                "RecursionError",
                format!(
                    "maximum recursion depth exceeded while decoding a JSON {kind} from a \
                     unicode string"
                ),
            )));
        }
        Ok(())
    }

    /// Reads `"key" :` and the white space after it; returns the key, whether it holds a
    /// lone surrogate, and the position of the value.
    fn scan_key(&mut self, idx: usize) -> Result<(String, bool, usize), ScanError> {
        if self.at(idx) != Some('"') {
            return Err(self.error("Expecting property name enclosed in double quotes", idx));
        }
        let (key, after, lone) = self.scan_string(idx + 1)?;
        let after = self.skip_whitespace(after);
        if self.at(after) != Some(':') {
            return Err(self.error("Expecting ':' delimiter", after));
        }
        Ok((key, lone, self.skip_whitespace(after + 1)))
    }

    fn hex4(&self, from: usize, error_pos: usize) -> Result<u32, ScanError> {
        let mut code = 0_u32;
        for idx in from..from + 4 {
            let digit = self
                .at(idx)
                .and_then(|c| c.to_digit(16))
                .ok_or_else(|| self.error("Invalid \\uXXXX escape", error_pos))?;
            code = (code << 4) | digit;
        }
        Ok(code)
    }

    /// `scanstring_unicode` (strict): the string after the opening quote at `end - 1`, the
    /// position after it, and whether it holds a lone surrogate (written as U+FFFD).
    fn scan_string(&mut self, mut end: usize) -> Result<(String, usize, bool), ScanError> {
        let begin = end - 1;
        let len = self.chars.len();
        let mut text = String::new();
        let mut lone = false;
        loop {
            let mut next = end;
            let mut c = '\0';
            while next < len {
                c = self.chars[next];
                if c == '"' || c == '\\' {
                    break;
                }
                if c <= '\u{1f}' {
                    return Err(self.error("Invalid control character at", next));
                }
                next += 1;
            }
            if c != '"' && c != '\\' || next >= len {
                return Err(self.error("Unterminated string starting at", begin));
            }
            text.extend(&self.chars[end..next]);
            next += 1;
            if c == '"' {
                return Ok((text, next, lone));
            }
            if next == len {
                return Err(self.error("Unterminated string starting at", begin));
            }
            let escape = self.chars[next];
            if escape == 'u' {
                next += 1;
                end = next + 4;
                if end >= len {
                    return Err(self.error("Invalid \\uXXXX escape", next - 1));
                }
                let mut code = self.hex4(next, end - 5)?;
                if (0xd800..0xdc00).contains(&code)
                    && end + 6 < len
                    && self.chars[end] == '\\'
                    && self.chars[end + 1] == 'u'
                {
                    let low = self.hex4(end + 2, end + 1)?;
                    if (0xdc00..0xe000).contains(&low) {
                        code = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
                        end += 6;
                    }
                }
                match char::from_u32(code) {
                    Some(decoded) => text.push(decoded),
                    None => {
                        lone = true;
                        text.push('\u{fffd}');
                    }
                }
            } else {
                end = next + 1;
                let decoded = match escape {
                    '"' => '"',
                    '\\' => '\\',
                    '/' => '/',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    _ => return Err(self.error("Invalid \\escape", end - 2)),
                };
                text.push(decoded);
            }
        }
    }

    /// `_match_number_unicode`.
    fn scan_number(&self, start: usize) -> Result<(Value, usize), ScanError> {
        let digit = |idx: usize| self.at(idx).is_some_and(|c| c.is_ascii_digit());
        let len = self.chars.len();
        let mut idx = start;
        if self.at(idx) == Some('-') {
            idx += 1;
            if idx >= len {
                return Err(ScanError::Stop(start));
            }
        }
        match self.at(idx) {
            Some('1'..='9') => {
                idx += 1;
                while digit(idx) {
                    idx += 1;
                }
            }
            Some('0') => idx += 1,
            _ => return Err(ScanError::Stop(start)),
        }
        let mut is_float = false;
        if idx + 1 < len && self.chars[idx] == '.' && digit(idx + 1) {
            is_float = true;
            idx += 2;
            while digit(idx) {
                idx += 1;
            }
        }
        if idx + 1 < len && matches!(self.chars[idx], 'e' | 'E') {
            let e_start = idx;
            idx += 1;
            if idx + 1 < len && matches!(self.chars[idx], '-' | '+') {
                idx += 1;
            }
            while digit(idx) {
                idx += 1;
            }
            if digit(idx - 1) {
                is_float = true;
            } else {
                idx = e_start;
            }
        }
        let text: String = self.chars[start..idx].iter().collect();
        if is_float {
            // PyFloat_FromString: correctly rounded, out of range to an infinity.
            let float = text.parse::<f64>().map_err(|_| {
                PyError::value(format!("could not convert string to float: {text}"))
            })?;
            return Ok((Value::Float(float), idx));
        }
        let digits = text.trim_start_matches('-').len();
        if digits > MAX_STR_DIGITS {
            return Err(ScanError::Raised(PyError::value(format!(
                "Exceeds the limit ({MAX_STR_DIGITS} digits) for integer string conversion: \
                 value has {digits} digits; use sys.set_int_max_str_digits() to increase the \
                 limit"
            ))));
        }
        let int = text.parse::<BigInt>().map_err(|_| {
            PyError::value(format!("invalid literal for int() with base 10: {text}"))
        })?;
        Ok((Value::Int(Int::from_big(int)), idx))
    }
}

#[cfg(test)]
mod tests {
    use super::indent_allowed;

    /// The widest indent, as numbers (no indent of that width is built).
    #[test]
    fn an_indent_of_16_777_216_spaces_is_the_widest() {
        assert!(indent_allowed(16_777_216));
        assert!(!indent_allowed(16_777_217));
    }
}
