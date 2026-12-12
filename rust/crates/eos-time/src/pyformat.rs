//! `str.format(**kwargs)` of CPython 3.13 for keyword arguments that are `int` or `str`.
//!
//! A port of `Objects/stringlib/unicode_format.h` (the markup iterator, field names with
//! attribute and index lookups, automatic numbering, `!r`/`!s`/`!a`, nested format
//! specifications and the recursion limit) and of `Python/formatter_unicode.c` (the
//! format-specification mini-language of `int.__format__` and `str.__format__`, the float
//! presentation types `e E f F g G %` of an `int`, `c`, grouping with zero padding, the
//! C locale of `n`). Each error keeps the class, the message and the order in which Python
//! raises it.
//!
//! Attribute lookups reach the objects behind an `int` or `str`: `real`, `imag`,
//! `numerator`, `denominator`, `__doc__`, `__class__` and the bound methods, and on these
//! `__name__`, `__qualname__`, `__module__` and `__self__`. Not ported
//! (`NotImplementedError`): `str()` of a bound method (it shows a memory address), the
//! other attributes of a type object or a bound method, attributes of `None`, and `c` of a
//! lone surrogate (a Rust `String` cannot hold one). `datetimeutil.py` reaches this module
//! only through `to_duration(..., as_string=<format string>)`, which no caller of EOS uses.

use crate::error::{Kind, PyError, PyResult};
use crate::pyint::{self, BigInt};
use crate::pystr;

/// A keyword argument.
#[derive(Clone, Debug)]
pub enum Arg {
    /// An `int`.
    Int(i128),
    /// A `str`.
    Str(String),
}

const INT_DOC: &str = "int([x]) -> integer\nint(x, base=10) -> integer\n\nConvert a number or string to an integer, or return 0 if no arguments\nare given.  If x is a number, return x.__int__().  For floating-point\nnumbers, this truncates towards zero.\n\nIf x is not a number or if base is given, then x must be a string,\nbytes, or bytearray instance representing an integer literal in the\ngiven base.  The literal can be preceded by '+' or '-' and be surrounded\nby whitespace.  The base defaults to 10.  Valid bases are 0 and 2-36.\nBase 0 means to interpret the base from the string as an integer literal.\n>>> int('0b100', base=0)\n4";
const STR_DOC: &str = "str(object='') -> str\nstr(bytes_or_buffer[, encoding[, errors]]) -> str\n\nCreate a new string object from the given object. If encoding or\nerrors is specified, then the object must expose a data buffer\nthat will be decoded using the given encoding and error handler.\nOtherwise, returns the result of object.__str__() (if defined)\nor repr(object).\nencoding defaults to 'utf-8'.\nerrors defaults to 'strict'.";

/// `builtin_function_or_method` attributes of an `int` (`dir(5)`).
const INT_BUILTINS: &[&str] = &[
    "__ceil__",
    "__dir__",
    "__floor__",
    "__format__",
    "__getnewargs__",
    "__getstate__",
    "__init_subclass__",
    "__new__",
    "__reduce__",
    "__reduce_ex__",
    "__round__",
    "__sizeof__",
    "__subclasshook__",
    "__trunc__",
    "as_integer_ratio",
    "bit_count",
    "bit_length",
    "conjugate",
    "from_bytes",
    "is_integer",
    "to_bytes",
];

/// `method-wrapper` attributes of an `int`.
const INT_WRAPPERS: &[&str] = &[
    "__abs__",
    "__add__",
    "__and__",
    "__bool__",
    "__delattr__",
    "__divmod__",
    "__eq__",
    "__float__",
    "__floordiv__",
    "__ge__",
    "__getattribute__",
    "__gt__",
    "__hash__",
    "__index__",
    "__init__",
    "__int__",
    "__invert__",
    "__le__",
    "__lshift__",
    "__lt__",
    "__mod__",
    "__mul__",
    "__ne__",
    "__neg__",
    "__or__",
    "__pos__",
    "__pow__",
    "__radd__",
    "__rand__",
    "__rdivmod__",
    "__repr__",
    "__rfloordiv__",
    "__rlshift__",
    "__rmod__",
    "__rmul__",
    "__ror__",
    "__rpow__",
    "__rrshift__",
    "__rshift__",
    "__rsub__",
    "__rtruediv__",
    "__rxor__",
    "__setattr__",
    "__str__",
    "__sub__",
    "__truediv__",
    "__xor__",
];

/// `builtin_function_or_method` attributes of a `str`.
const STR_BUILTINS: &[&str] = &[
    "__dir__",
    "__format__",
    "__getnewargs__",
    "__getstate__",
    "__init_subclass__",
    "__new__",
    "__reduce__",
    "__reduce_ex__",
    "__sizeof__",
    "__subclasshook__",
    "capitalize",
    "casefold",
    "center",
    "count",
    "encode",
    "endswith",
    "expandtabs",
    "find",
    "format",
    "format_map",
    "index",
    "isalnum",
    "isalpha",
    "isascii",
    "isdecimal",
    "isdigit",
    "isidentifier",
    "islower",
    "isnumeric",
    "isprintable",
    "isspace",
    "istitle",
    "isupper",
    "join",
    "ljust",
    "lower",
    "lstrip",
    "maketrans",
    "partition",
    "removeprefix",
    "removesuffix",
    "replace",
    "rfind",
    "rindex",
    "rjust",
    "rpartition",
    "rsplit",
    "rstrip",
    "split",
    "splitlines",
    "startswith",
    "strip",
    "swapcase",
    "title",
    "translate",
    "upper",
    "zfill",
];

/// `method-wrapper` attributes of a `str`.
const STR_WRAPPERS: &[&str] = &[
    "__add__",
    "__contains__",
    "__delattr__",
    "__eq__",
    "__ge__",
    "__getattribute__",
    "__getitem__",
    "__gt__",
    "__hash__",
    "__init__",
    "__iter__",
    "__le__",
    "__len__",
    "__lt__",
    "__mod__",
    "__mul__",
    "__ne__",
    "__repr__",
    "__rmod__",
    "__rmul__",
    "__setattr__",
    "__str__",
];

/// `int` or `str`, the two types of the arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ty {
    Int,
    Str,
}

impl Ty {
    fn name(self) -> &'static str {
        match self {
            Ty::Int => "int",
            Ty::Str => "str",
        }
    }

    fn doc(self) -> &'static str {
        match self {
            Ty::Int => INT_DOC,
            Ty::Str => STR_DOC,
        }
    }

    fn methods(self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            Ty::Int => (INT_BUILTINS, INT_WRAPPERS),
            Ty::Str => (STR_BUILTINS, STR_WRAPPERS),
        }
    }
}

/// A bound method of an `int` or `str`.
#[derive(Clone, Debug)]
struct Method {
    /// `method-wrapper` (a slot wrapper) rather than `builtin_function_or_method`.
    wrapper: bool,
    name: &'static str,
    owner: Ty,
    /// `__self__`.
    bound: Value,
}

impl Method {
    fn type_name(&self) -> &'static str {
        if self.wrapper {
            "method-wrapper"
        } else {
            "builtin_function_or_method"
        }
    }

    fn qualname(&self) -> String {
        let defined_on = match (self.owner, self.name) {
            (_, "__delattr__" | "__init__" | "__setattr__")
            | (Ty::Int, "__str__")
            | (Ty::Str, "__getattribute__") => "object",
            (ty, _) => ty.name(),
        };
        format!("{defined_on}.{}", self.name)
    }
}

/// An object a field name can reach.
#[derive(Clone, Debug)]
enum Value {
    Int(i128),
    Str(String),
    Type(Ty),
    Method(Box<Method>),
    None,
    /// An object reached by a lookup that is not ported: using it raises
    /// `NotImplementedError`, so the errors Python raises first (in a nested
    /// specification) still come first.
    Unported(String),
    /// An object of a known type (a tuple, a descriptor, ...) whose `str()` is not ported.
    Opaque(&'static str),
    /// The `str()` or `repr()` of an object whose text is not ported: a `str`, so a
    /// format specification is checked as for any `str` before `NotImplementedError`.
    OpaqueStr,
}

impl Value {
    fn type_name(&self) -> &'static str {
        match self {
            Value::Int(_) => "int",
            Value::Str(_) => "str",
            Value::Type(_) => "type",
            Value::Method(m) => m.type_name(),
            Value::None => "NoneType",
            Value::Opaque(type_name) => type_name,
            Value::OpaqueStr => "str",
            Value::Unported(_) => "object",
        }
    }
}

fn not_ported(what: &str) -> PyError {
    PyError::new(
        Kind::NotImplementedError,
        format!("str.format: {what} is not ported"),
    )
}

fn memory_error() -> PyError {
    PyError::new(Kind::MemoryError, "")
}

/// Appends `n` copies of `c`, with `MemoryError` where Python's allocation fails.
fn push_fill(out: &mut String, c: char, n: i64) -> PyResult<()> {
    if n <= 0 {
        return Ok(());
    }
    let count = usize::try_from(n).map_err(|_| memory_error())?;
    let bytes = count.checked_mul(c.len_utf8()).ok_or_else(memory_error)?;
    out.try_reserve(bytes).map_err(|_| memory_error())?;
    out.extend(std::iter::repeat_n(c, count));
    Ok(())
}

fn char_count(s: &[char]) -> i64 {
    i64::try_from(s.len()).unwrap_or(i64::MAX)
}

/// `fmt.format(**kwargs)`.
///
/// # Errors
///
/// `ValueError`, `KeyError`, `IndexError`, `TypeError`, `AttributeError`,
/// `OverflowError` and `MemoryError` as `str.format` raises them.
pub fn format(fmt: &str, kwargs: &[(&str, Arg)]) -> PyResult<String> {
    let chars: Vec<char> = fmt.chars().collect();
    let mut auto = AutoNumber {
        state: AutoState::Init,
        next: 0,
    };
    build_string(&chars, kwargs, 2, &mut auto)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AutoState {
    Init,
    Auto,
    Manual,
}

struct AutoNumber {
    state: AutoState,
    next: i64,
}

/// `build_string`: renders `input`, raising past two levels of nested specifications.
fn build_string(
    input: &[char],
    kwargs: &[(&str, Arg)],
    depth: i32,
    auto: &mut AutoNumber,
) -> PyResult<String> {
    if depth <= 0 {
        return Err(PyError::value("Max string recursion exceeded"));
    }
    let mut out = String::new();
    let mut pos = 0;
    // MarkupIterator_next
    while pos < input.len() {
        let start = pos;
        let mut c = '\0';
        let mut markup = false;
        while pos < input.len() {
            c = input[pos];
            pos += 1;
            if c == '{' || c == '}' {
                markup = true;
                break;
            }
        }
        let at_end = pos >= input.len();
        let mut len = pos - start;
        if c == '}' && (at_end || input[pos] != '}') {
            return Err(PyError::value("Single '}' encountered in format string"));
        }
        if at_end && c == '{' {
            return Err(PyError::value("Single '{' encountered in format string"));
        }
        if !at_end {
            if c == input[pos] {
                // An escaped brace: the literal keeps one of the two.
                pos += 1;
                markup = false;
            } else {
                len -= 1;
            }
        }
        out.extend(&input[start..start + len]);
        if !markup {
            continue;
        }
        let field = parse_field(input, &mut pos)?;
        out.push_str(&output_markup(input, &field, kwargs, depth, auto)?);
    }
    Ok(out)
}

struct Field {
    name: (usize, usize),
    conversion: Option<char>,
    spec: (usize, usize),
    expand: bool,
}

/// `parse_field`: the field after an opening brace, up to its closing brace.
fn parse_field(s: &[char], pos: &mut usize) -> PyResult<Field> {
    let name_start = *pos;
    let mut c = '\0';
    while *pos < s.len() {
        c = s[*pos];
        *pos += 1;
        match c {
            '{' => return Err(PyError::value("unexpected '{' in field name")),
            '[' => {
                while *pos < s.len() && s[*pos] != ']' {
                    *pos += 1;
                }
            }
            '}' | ':' | '!' => break,
            _ => {}
        }
    }
    let mut field = Field {
        name: (name_start, *pos - 1),
        conversion: None,
        spec: (0, 0),
        expand: false,
    };
    if c == '!' || c == ':' {
        if c == '!' {
            if *pos >= s.len() {
                return Err(PyError::value(
                    "end of string while looking for conversion specifier",
                ));
            }
            // `conversion` starts as '\0', which render_field reads as "no conversion".
            field.conversion = Some(s[*pos]).filter(|&c| c != '\0');
            *pos += 1;
            if *pos < s.len() {
                let next = s[*pos];
                *pos += 1;
                if next == '}' {
                    return Ok(field);
                }
                if next != ':' {
                    return Err(PyError::value("expected ':' after conversion specifier"));
                }
            }
        }
        let spec_start = *pos;
        let mut count = 1;
        while *pos < s.len() {
            let ch = s[*pos];
            *pos += 1;
            match ch {
                '{' => {
                    field.expand = true;
                    count += 1;
                }
                '}' => {
                    count -= 1;
                    if count == 0 {
                        field.spec = (spec_start, *pos - 1);
                        return Ok(field);
                    }
                }
                _ => {}
            }
        }
        return Err(PyError::value("unmatched '{' in format spec"));
    }
    if c != '}' {
        return Err(PyError::value("expected '}' before end of string"));
    }
    // The name ends before the closing brace (`name.1` is already `pos - 1`).
    Ok(field)
}

fn output_markup(
    s: &[char],
    field: &Field,
    kwargs: &[(&str, Arg)],
    depth: i32,
    auto: &mut AutoNumber,
) -> PyResult<String> {
    let mut value = field_object(&s[field.name.0..field.name.1], kwargs, auto)?;
    if let Some(conversion) = field.conversion {
        value = convert(&value, conversion)?;
    }
    let spec = &s[field.spec.0..field.spec.1];
    if field.expand {
        let expanded: Vec<char> = build_string(spec, kwargs, depth - 1, auto)?
            .chars()
            .collect();
        render(&value, &expanded)
    } else {
        render(&value, spec)
    }
}

/// `get_integer` of a field name: `None` for an empty or non-decimal name.
fn field_integer(s: &[char]) -> PyResult<Option<i64>> {
    if s.is_empty() {
        return Ok(None);
    }
    let mut acc: i64 = 0;
    for &c in s {
        let Some(digit) = pystr::decimal_value(c) else {
            return Ok(None);
        };
        let digit = i64::from(digit);
        if acc > (i64::MAX - digit) / 10 {
            return Err(PyError::value("Too many decimal digits in format string"));
        }
        acc = acc * 10 + digit;
    }
    Ok(Some(acc))
}

/// `get_field_object`: the argument and the lookups after it.
fn field_object(name: &[char], kwargs: &[(&str, Arg)], auto: &mut AutoNumber) -> PyResult<Value> {
    // field_name_split
    let split = name
        .iter()
        .position(|&c| c == '.' || c == '[')
        .unwrap_or(name.len());
    let first = &name[..split];
    let rest = &name[split..];
    let mut index = field_integer(first)?;
    let empty = first.is_empty();
    let numeric = empty || index.is_some();
    if auto.state == AutoState::Init && numeric {
        auto.state = if empty {
            AutoState::Auto
        } else {
            AutoState::Manual
        };
    }
    if numeric {
        if auto.state == AutoState::Manual {
            if empty {
                return Err(PyError::value(
                    "cannot switch from manual field specification to automatic field numbering",
                ));
            }
        } else if !empty {
            return Err(PyError::value(
                "cannot switch from automatic field numbering to manual field specification",
            ));
        }
    }
    if empty {
        index = Some(auto.next);
        auto.next += 1;
    }
    let mut value = if let Some(i) = index {
        // `str.format(**kwargs)` has an empty tuple of positional arguments.
        return Err(PyError::new(
            Kind::IndexError,
            format!("Replacement index {i} out of range for positional args tuple"),
        ));
    } else {
        let key: String = first.iter().collect();
        match kwargs.iter().find(|(k, _)| *k == key) {
            Some((_, Arg::Int(v))) => Value::Int(*v),
            Some((_, Arg::Str(v))) => Value::Str(v.clone()),
            None => return Err(PyError::key(Kind::KeyError, &key)),
        }
    };
    // FieldNameIterator_next
    let mut i = 0;
    while i < rest.len() {
        let c = rest[i];
        i += 1;
        let start = i;
        match c {
            '.' => {
                while i < rest.len() && rest[i] != '.' && rest[i] != '[' {
                    i += 1;
                }
                let attr = &rest[start..i];
                if attr.is_empty() {
                    return Err(PyError::value("Empty attribute in format string"));
                }
                value = attribute(value, &attr.iter().collect::<String>())?;
            }
            '[' => {
                let mut seen = false;
                while i < rest.len() {
                    let ch = rest[i];
                    i += 1;
                    if ch == ']' {
                        seen = true;
                        break;
                    }
                }
                if !seen {
                    return Err(PyError::value("Missing ']' in format string"));
                }
                let key = &rest[start..i - 1];
                let number = field_integer(key)?;
                if key.is_empty() {
                    return Err(PyError::value("Empty attribute in format string"));
                }
                value = item(&value, number)?;
            }
            _ => {
                return Err(PyError::value(
                    "Only '.' or '[' may follow ']' in format field specifier",
                ));
            }
        }
    }
    Ok(value)
}

fn method(owner: Ty, name: &str, bound: Value) -> Option<Value> {
    let (builtins, wrappers) = owner.methods();
    let (wrapper, name) = if let Some(n) = builtins.iter().find(|n| **n == name) {
        (false, *n)
    } else {
        (true, *wrappers.iter().find(|n| **n == name)?)
    };
    let bound = match (owner, name) {
        (_, "__init_subclass__" | "__new__" | "__subclasshook__") | (Ty::Int, "from_bytes") => {
            Value::Type(owner)
        }
        (Ty::Str, "maketrans") => Value::None,
        _ => bound,
    };
    Some(Value::Method(Box::new(Method {
        wrapper,
        name,
        owner,
        bound,
    })))
}

/// `getattr(value, name)`.
fn attribute(value: Value, name: &str) -> PyResult<Value> {
    let missing = |what: String| {
        PyError::new(
            Kind::AttributeError,
            format!("{what} has no attribute '{name}'"),
        )
    };
    match value {
        Value::Int(v) => match name {
            "real" | "numerator" => Ok(Value::Int(v)),
            "imag" => Ok(Value::Int(0)),
            "denominator" => Ok(Value::Int(1)),
            "__doc__" => Ok(Value::Str(INT_DOC.to_owned())),
            "__class__" => Ok(Value::Type(Ty::Int)),
            _ => method(Ty::Int, name, Value::Int(v))
                .ok_or_else(|| missing("'int' object".to_owned())),
        },
        Value::Str(s) => match name {
            "__doc__" => Ok(Value::Str(STR_DOC.to_owned())),
            "__class__" => Ok(Value::Type(Ty::Str)),
            _ => method(Ty::Str, name, Value::Str(s))
                .ok_or_else(|| missing("'str' object".to_owned())),
        },
        Value::Type(ty) => type_attribute(ty, name),
        Value::Method(m) => match name {
            "__name__" => Ok(Value::Str(m.name.to_owned())),
            "__qualname__" => Ok(Value::Str(m.qualname())),
            "__self__" => Ok(m.bound),
            "__module__" if !m.wrapper => Ok(Value::None),
            "__objclass__" if m.wrapper => Ok(Value::Opaque("type")),
            "__class__" => Ok(Value::Opaque("type")),
            "__doc__" | "__text_signature__" => Ok(Value::Unported(format!(
                "the attribute {name} of a bound method"
            ))),
            "__call__" | "__delattr__" | "__eq__" | "__ge__" | "__getattribute__" | "__gt__"
            | "__hash__" | "__init__" | "__le__" | "__lt__" | "__ne__" | "__repr__"
            | "__setattr__" | "__str__" => Ok(Value::Opaque("method-wrapper")),
            "__dir__" | "__format__" | "__getstate__" | "__init_subclass__" | "__new__"
            | "__reduce__" | "__reduce_ex__" | "__sizeof__" | "__subclasshook__" => {
                Ok(Value::Opaque("builtin_function_or_method"))
            }
            _ => Err(missing(format!("'{}' object", m.type_name()))),
        },
        Value::None => Ok(Value::Unported(format!("the attribute {name} of None"))),
        Value::Opaque(type_name) => Ok(Value::Unported(format!(
            "the attribute {name} of a {type_name} object"
        ))),
        Value::OpaqueStr | Value::Unported(_) => Err(not_ported(&value_what(&value))),
    }
}

/// `getattr(int, name)` or `getattr(str, name)`, as `dir(type)` and `dir(int)` list them.
fn type_attribute(ty: Ty, name: &str) -> PyResult<Value> {
    let (builtins, wrappers) = ty.methods();
    let int = ty == Ty::Int;
    Ok(match name {
        "__name__" | "__qualname__" => Value::Str(ty.name().to_owned()),
        "__module__" => Value::Str("builtins".to_owned()),
        "__doc__" => Value::Str(ty.doc().to_owned()),
        "__text_signature__" => Value::None,
        "__basicsize__" => Value::Int(if int { 24 } else { 64 }),
        "__flags__" => Value::Int(if int { 20_976_898 } else { 272_635_138 }),
        "__itemsize__" => Value::Int(if int { 4 } else { 0 }),
        "__dictoffset__" | "__weakrefoffset__" => Value::Int(0),
        "__abstractmethods__" => {
            return Err(PyError::new(Kind::AttributeError, "__abstractmethods__"));
        }
        "__class__" | "__base__" => Value::Opaque("type"),
        "__bases__" | "__mro__" | "__type_params__" => Value::Opaque("tuple"),
        "__dict__" => Value::Opaque("mappingproxy"),
        "__call__" => Value::Opaque("method-wrapper"),
        "__or__" | "__ror__" if !int => Value::Opaque("method-wrapper"),
        "__init_subclass__" | "__instancecheck__" | "__new__" | "__prepare__"
        | "__subclasscheck__" | "__subclasses__" | "__subclasshook__" | "mro" => {
            Value::Opaque("builtin_function_or_method")
        }
        "from_bytes" if int => Value::Opaque("builtin_function_or_method"),
        "maketrans" if !int => Value::Opaque("builtin_function_or_method"),
        "real" | "imag" | "numerator" | "denominator" if int => Value::Opaque("getset_descriptor"),
        _ if builtins.contains(&name) => Value::Opaque("method_descriptor"),
        _ if wrappers.contains(&name) => Value::Opaque("wrapper_descriptor"),
        _ => {
            return Err(PyError::new(
                Kind::AttributeError,
                format!("type object '{}' has no attribute '{name}'", ty.name()),
            ));
        }
    })
}

/// What is not ported about an object of unknown text.
fn value_what(value: &Value) -> String {
    match value {
        Value::Unported(what) => what.clone(),
        Value::Method(_) | Value::OpaqueStr => {
            "str() of a bound method (it shows a memory address)".to_owned()
        }
        other => format!("str() of a {} object", other.type_name()),
    }
}

/// `value[key]`: an index for a decimal key, else the key as a string.
fn item(value: &Value, index: Option<i64>) -> PyResult<Value> {
    match value {
        Value::Unported(_) | Value::OpaqueStr => Err(not_ported(&value_what(value))),
        Value::Opaque(type_name) => Err(not_ported(&format!("an item of a {type_name} object"))),
        Value::Str(s) => match index {
            Some(i) => usize::try_from(i)
                .ok()
                .and_then(|i| s.chars().nth(i))
                .map(|c| Value::Str(c.to_string()))
                .ok_or_else(|| PyError::new(Kind::IndexError, "string index out of range")),
            None => Err(PyError::type_error(
                "string indices must be integers, not 'str'",
            )),
        },
        Value::Type(ty) => Err(PyError::type_error(format!(
            "type '{}' is not subscriptable",
            ty.name()
        ))),
        other => Err(PyError::type_error(format!(
            "'{}' object is not subscriptable",
            other.type_name()
        ))),
    }
}

/// `str()` of a value (`repr()` too, except for a `str`).
///
/// # Errors
///
/// `NotImplementedError` for a bound method, whose text holds a memory address, and for
/// an object of an unported lookup.
fn to_str(value: &Value) -> PyResult<String> {
    match value {
        Value::Int(v) => Ok(v.to_string()),
        Value::Str(s) => Ok(s.clone()),
        Value::Type(ty) => Ok(format!("<class '{}'>", ty.name())),
        Value::None => Ok("None".to_owned()),
        other => Err(not_ported(&value_what(other))),
    }
}

/// `ascii()`: `repr()` with every non-ASCII character escaped.
fn ascii(repr: &str) -> String {
    let mut out = String::with_capacity(repr.len());
    for c in repr.chars() {
        let code = u32::from(c);
        if code < 0x80 {
            out.push(c);
        } else if code <= 0xff {
            out.push_str(&format!("\\x{code:02x}"));
        } else if code <= 0xffff {
            out.push_str(&format!("\\u{code:04x}"));
        } else {
            out.push_str(&format!("\\U{code:08x}"));
        }
    }
    out
}

/// `do_conversion`: `!r`, `!s` and `!a`.
fn convert(value: &Value, conversion: char) -> PyResult<Value> {
    let repr = || match value {
        Value::Str(s) => Ok(Value::Str(pystr::repr(s))),
        other => opaque_str(other),
    };
    let ascii_of = |v: Value| match v {
        Value::Str(r) => Value::Str(ascii(&r)),
        other => other,
    };
    match conversion {
        'r' => repr(),
        's' => opaque_str(value),
        'a' => repr().map(ascii_of),
        c => {
            let code = u32::from(c);
            Err(PyError::value(if code > 32 && code < 127 {
                format!("Unknown conversion specifier {c}")
            } else {
                format!("Unknown conversion specifier \\x{code:x}")
            }))
        }
    }
}

/// `str()` of a value as a value: `OpaqueStr` where the text is not ported.
fn opaque_str(value: &Value) -> PyResult<Value> {
    match value {
        Value::Method(_) | Value::Opaque(_) => Ok(Value::OpaqueStr),
        other => to_str(other).map(Value::Str),
    }
}

/// `PyObject_Format(value, spec)`.
fn render(value: &Value, spec: &[char]) -> PyResult<String> {
    match value {
        Value::Int(v) => {
            if spec.is_empty() {
                Ok(v.to_string())
            } else {
                format_int(*v, spec)
            }
        }
        Value::Str(s) => {
            if spec.is_empty() {
                Ok(s.clone())
            } else {
                format_str(s, spec)
            }
        }
        Value::OpaqueStr => {
            if !spec.is_empty() {
                str_spec(spec)?;
            }
            Err(not_ported(&value_what(value)))
        }
        Value::Unported(what) => Err(not_ported(what)),
        other => {
            if !spec.is_empty() {
                return Err(PyError::type_error(format!(
                    "unsupported format string passed to {}.__format__",
                    other.type_name()
                )));
            }
            to_str(other)
        }
    }
}

/// `enum LocaleType`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Grouping {
    None,
    Comma,
    Underscore,
    UnderscoreFour,
    Current,
}

/// `InternalFormatSpec`.
struct Spec {
    fill: char,
    align: char,
    alternate: bool,
    no_neg_0: bool,
    sign: char,
    width: i64,
    grouping: Grouping,
    precision: i64,
    ty: char,
}

/// `get_integer` of `formatter_unicode.c`: digits consumed, or `ValueError` on overflow.
fn spec_integer(s: &[char], pos: &mut usize) -> PyResult<(usize, i64)> {
    let mut acc: i64 = 0;
    let mut consumed = 0;
    while *pos < s.len() {
        let Some(digit) = pystr::decimal_value(s[*pos]) else {
            break;
        };
        let digit = i64::from(digit);
        if acc > (i64::MAX - digit) / 10 {
            return Err(PyError::value("Too many decimal digits in format string"));
        }
        acc = acc * 10 + digit;
        *pos += 1;
        consumed += 1;
    }
    Ok((consumed, acc))
}

fn code_text(c: char) -> String {
    let code = u32::from(c);
    if code > 32 && code < 128 {
        c.to_string()
    } else {
        format!("\\x{code:x}")
    }
}

/// `parse_internal_render_format_spec`.
fn parse_spec(
    spec: &[char],
    type_name: &str,
    default_type: char,
    default_align: char,
) -> PyResult<Spec> {
    let is_align = |c: char| matches!(c, '<' | '>' | '=' | '^');
    let end = spec.len();
    let mut pos = 0;
    let mut f = Spec {
        fill: ' ',
        align: default_align,
        alternate: false,
        no_neg_0: false,
        sign: '\0',
        width: -1,
        grouping: Grouping::None,
        precision: -1,
        ty: default_type,
    };
    let mut align_specified = false;
    let mut fill_specified = false;
    if end - pos >= 2 && is_align(spec[pos + 1]) {
        f.align = spec[pos + 1];
        f.fill = spec[pos];
        fill_specified = true;
        align_specified = true;
        pos += 2;
    } else if end - pos >= 1 && is_align(spec[pos]) {
        f.align = spec[pos];
        align_specified = true;
        pos += 1;
    }
    if end - pos >= 1 && matches!(spec[pos], ' ' | '+' | '-') {
        f.sign = spec[pos];
        pos += 1;
    }
    if end - pos >= 1 && spec[pos] == 'z' {
        f.no_neg_0 = true;
        pos += 1;
    }
    if end - pos >= 1 && spec[pos] == '#' {
        f.alternate = true;
        pos += 1;
    }
    if !fill_specified && end - pos >= 1 && spec[pos] == '0' {
        f.fill = '0';
        if !align_specified && default_align == '>' {
            f.align = '=';
        }
        pos += 1;
    }
    let (consumed, width) = spec_integer(spec, &mut pos)?;
    if consumed > 0 {
        f.width = width;
    }
    let both = || PyError::value("Cannot specify both ',' and '_'.");
    if pos < end && spec[pos] == ',' {
        f.grouping = Grouping::Comma;
        pos += 1;
    }
    if pos < end && spec[pos] == '_' {
        if f.grouping != Grouping::None {
            return Err(both());
        }
        f.grouping = Grouping::Underscore;
        pos += 1;
    }
    if pos < end && spec[pos] == ',' && f.grouping == Grouping::Underscore {
        return Err(both());
    }
    if pos < end && spec[pos] == '.' {
        pos += 1;
        let (consumed, precision) = spec_integer(spec, &mut pos)?;
        if consumed == 0 {
            return Err(PyError::value("Format specifier missing precision"));
        }
        f.precision = precision;
    }
    if end - pos > 1 {
        let text: String = spec.iter().collect();
        return Err(PyError::value(format!(
            "Invalid format specifier '{text}' for object of type '{type_name}'"
        )));
    }
    if end - pos == 1 {
        f.ty = spec[pos];
    }
    if f.grouping != Grouping::None {
        match f.ty {
            'd' | 'e' | 'f' | 'g' | 'E' | 'G' | '%' | 'F' | '\0' => {}
            'b' | 'o' | 'x' | 'X' if f.grouping == Grouping::Underscore => {
                f.grouping = Grouping::UnderscoreFour;
            }
            ty => {
                let sep = if f.grouping == Grouping::Comma {
                    ','
                } else {
                    '_'
                };
                return Err(PyError::value(format!(
                    "Cannot specify '{sep}' with '{}'.",
                    code_text(ty)
                )));
            }
        }
    }
    Ok(f)
}

fn unknown_type(ty: char, type_name: &str) -> PyError {
    PyError::value(format!(
        "Unknown format code '{}' for object of type '{type_name}'",
        code_text(ty)
    ))
}

/// `calc_padding` and `fill_padding` around `body` (`len` characters).
fn pad(body: &str, len: i64, f: &Spec) -> PyResult<String> {
    let total = f.width.max(len);
    let left = match f.align {
        '>' => total - len,
        '^' => (total - len) / 2,
        _ => 0,
    };
    let right = total - len - left;
    let mut out = String::new();
    push_fill(&mut out, f.fill, left)?;
    out.push_str(body);
    push_fill(&mut out, f.fill, right)?;
    Ok(out)
}

/// The checks of `_PyUnicode_FormatAdvancedWriter` and `format_string_internal`.
fn str_spec(spec: &[char]) -> PyResult<Spec> {
    let f = parse_spec(spec, "str", 's', '<')?;
    if f.ty != 's' {
        return Err(unknown_type(f.ty, "str"));
    }
    if f.sign == ' ' {
        return Err(PyError::value(
            "Space not allowed in string format specifier",
        ));
    }
    if f.sign != '\0' {
        return Err(PyError::value(
            "Sign not allowed in string format specifier",
        ));
    }
    if f.no_neg_0 {
        return Err(PyError::value(
            "Negative zero coercion (z) not allowed in string format specifier",
        ));
    }
    if f.alternate {
        return Err(PyError::value(
            "Alternate form (#) not allowed in string format specifier",
        ));
    }
    if f.align == '=' {
        return Err(PyError::value(
            "'=' alignment not allowed in string format specifier",
        ));
    }
    Ok(f)
}

/// `format_string_internal`.
fn format_str(s: &str, spec: &[char]) -> PyResult<String> {
    let f = str_spec(spec)?;
    let chars: Vec<char> = s.chars().collect();
    let mut len = char_count(&chars);
    if (f.width == -1 || f.width <= len) && (f.precision == -1 || f.precision >= len) {
        return Ok(s.to_owned());
    }
    if f.precision >= 0 && len >= f.precision {
        len = f.precision;
    }
    let body: String = chars[..usize::try_from(len).unwrap_or(0)].iter().collect();
    pad(&body, len, &f)
}

/// Grouping of `get_locale_info`: the group size (`None`: no grouping), the separator.
fn locale(grouping: Grouping) -> (Option<i64>, &'static str) {
    match grouping {
        Grouping::Comma => (Some(3), ","),
        Grouping::Underscore => (Some(3), "_"),
        Grouping::UnderscoreFour => (Some(4), "_"),
        // The C locale (`LC_NUMERIC` is never set in EOS): no separator, no grouping.
        Grouping::None | Grouping::Current => (None, ""),
    }
}

/// `_PyUnicode_InsertThousandsGrouping`: `digits` (ASCII) grouped, padded with zeros
/// to `min_width`.
///
/// # Errors
///
/// `MemoryError` where the result, at least `min_width` characters, cannot be allocated:
/// Python counts the groups, then allocates the result. (For a width near 2**63 with a
/// separator it counts 2**61 groups first, which takes longer than anyone waits; the
/// allocation that follows fails.)
fn insert_grouping(
    digits: &[char],
    min_width: i64,
    size: Option<i64>,
    sep: &str,
) -> PyResult<String> {
    let mut min_width = min_width.max(0);
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve(usize::try_from(min_width).map_err(|_| memory_error())?)
        .map_err(|_| memory_error())?;
    let sep_len = char_count(&sep.chars().collect::<Vec<_>>());
    let mut remaining = char_count(digits);
    let mut end = digits.len();
    // The pieces from the right, each written reversed; the whole is reversed at the end.
    let piece = |out: &mut Vec<u8>, len: i64, remaining: i64, end: &mut usize| {
        let zeros = (len - remaining).max(0);
        let chars = remaining.min(len).max(0);
        let n = usize::try_from(chars).unwrap_or(0);
        let zeros = usize::try_from(zeros).map_err(|_| memory_error())?;
        out.try_reserve(n.checked_add(zeros).ok_or_else(memory_error)?)
            .map_err(|_| memory_error())?;
        // ASCII digits: one byte each.
        out.extend(digits[*end - n..*end].iter().rev().map(|&c| c as u8));
        out.extend(std::iter::repeat_n(b'0', zeros));
        *end -= n;
        Ok::<i64, PyError>(chars)
    };
    let mut broken = false;
    if let Some(size) = size {
        loop {
            let len = size.min(remaining.max(min_width).max(1));
            let used = piece(&mut out, len, remaining, &mut end)?;
            remaining -= used;
            min_width -= len;
            if remaining <= 0 && min_width <= 0 {
                broken = true;
                break;
            }
            min_width -= sep_len;
            out.try_reserve(sep.len()).map_err(|_| memory_error())?;
            out.extend(sep.bytes().rev());
        }
    }
    if !broken {
        let len = remaining.max(min_width).max(1);
        piece(&mut out, len, remaining, &mut end)?;
    }
    out.reverse();
    String::from_utf8(out).map_err(|_| memory_error())
}

/// A number laid out by `calc_number_widths` and `fill_number`: `sign_char` is `'-'`
/// for a negative number, `digits` the integer digits, `remainder` what follows the
/// decimal point (or the exponent).
#[allow(clippy::too_many_arguments)]
fn layout(
    negative: bool,
    prefix: &str,
    digits: &[char],
    decimal: bool,
    remainder: &str,
    f: &Spec,
    grouping: Grouping,
    upper: bool,
) -> PyResult<String> {
    let (sign, n_sign) = match f.sign {
        '+' => (if negative { "-" } else { "+" }, 1),
        ' ' => (if negative { "-" } else { " " }, 1),
        _ if negative => ("-", 1),
        _ => ("", 0),
    };
    let n_prefix = char_count(&prefix.chars().collect::<Vec<_>>());
    let n_remainder = char_count(&remainder.chars().collect::<Vec<_>>());
    let n_non_digit = n_sign + n_prefix + i64::from(decimal) + n_remainder;
    let min_width = if f.fill == '0' && f.align == '=' {
        f.width - n_non_digit
    } else {
        0
    };
    let (size, sep) = locale(grouping);
    let mut grouped = if digits.is_empty() {
        String::new()
    } else {
        insert_grouping(digits, min_width, size, sep)?
    };
    let n_grouped = char_count(&grouped.chars().collect::<Vec<_>>());
    let padding = f.width - (n_non_digit + n_grouped);
    let (mut left, mut middle, mut right) = (0, 0, 0);
    if padding > 0 {
        match f.align {
            '<' => right = padding,
            '^' => {
                left = padding / 2;
                right = padding - left;
            }
            '=' => middle = padding,
            _ => left = padding,
        }
    }
    let mut prefix = prefix.to_owned();
    if upper {
        prefix = prefix.to_ascii_uppercase();
        grouped = grouped.to_ascii_uppercase();
    }
    let mut out = String::new();
    push_fill(&mut out, f.fill, left)?;
    out.push_str(sign);
    out.push_str(&prefix);
    push_fill(&mut out, f.fill, middle)?;
    out.push_str(&grouped);
    if decimal {
        out.push('.');
    }
    out.push_str(remainder);
    push_fill(&mut out, f.fill, right)?;
    Ok(out)
}

/// `_PyLong_FormatAdvancedWriter` with a non-empty specification.
fn format_int(v: i128, spec: &[char]) -> PyResult<String> {
    let f = parse_spec(spec, "int", 'd', '>')?;
    match f.ty {
        'b' | 'c' | 'd' | 'o' | 'x' | 'X' | 'n' => format_long(v, &f),
        // PyNumber_Float: an i128 always fits, rounded half to even like int.__float__.
        #[allow(clippy::cast_precision_loss)]
        'e' | 'E' | 'f' | 'F' | 'g' | 'G' | '%' => format_float(v as f64, &f),
        ty => Err(unknown_type(ty, "int")),
    }
}

/// `format_long_internal`.
fn format_long(v: i128, f: &Spec) -> PyResult<String> {
    if f.precision != -1 {
        return Err(PyError::value(
            "Precision not allowed in integer format specifier",
        ));
    }
    if f.no_neg_0 {
        return Err(PyError::value(
            "Negative zero coercion (z) not allowed in integer format specifier",
        ));
    }
    let grouping = if f.ty == 'n' {
        Grouping::Current
    } else {
        f.grouping
    };
    if f.ty == 'c' {
        if f.sign != '\0' {
            return Err(PyError::value(
                "Sign not allowed with integer format specifier 'c'",
            ));
        }
        if f.alternate {
            return Err(PyError::value(
                "Alternate form (#) not allowed with integer format specifier 'c'",
            ));
        }
        let x = pyint::c_long(&BigInt::from_i128(v))?;
        if !(0..=0x10_ffff).contains(&x) {
            return Err(PyError::overflow("%c arg not in range(0x110000)"));
        }
        let c = u32::try_from(x)
            .ok()
            .and_then(char::from_u32)
            .ok_or_else(|| not_ported("'c' of a lone surrogate"))?;
        return layout(false, "", &[], false, &c.to_string(), f, grouping, false);
    }
    let magnitude = v.unsigned_abs();
    let (digits, prefix) = match f.ty {
        'b' => (format!("{magnitude:b}"), "0b"),
        'o' => (format!("{magnitude:o}"), "0o"),
        'x' | 'X' => (format!("{magnitude:x}"), "0x"),
        _ => (magnitude.to_string(), ""),
    };
    let digits: Vec<char> = digits.chars().collect();
    let prefix = if f.alternate { prefix } else { "" };
    layout(v < 0, prefix, &digits, false, "", f, grouping, f.ty == 'X')
}

/// `_Py_dg_dtoa` of a finite, integer-valued, non-negative double in mode 2
/// (`ndigits` significant digits) or mode 3 (`ndigits` after the point): the digits
/// without trailing zeros and the position of the decimal point.
fn dtoa_integer(x: f64, mode: u8, ndigits: i64) -> PyResult<(Vec<u8>, i64)> {
    if x == 0.0 {
        return Ok((b"0".to_vec(), 1));
    }
    let mut digits = BigInt::from_f64(x)?.to_string().into_bytes();
    let mut decpt = i64::try_from(digits.len()).unwrap_or(i64::MAX);
    if mode == 2 && decpt > ndigits {
        // Round half to even on the exact value at `ndigits` digits.
        let keep = usize::try_from(ndigits).unwrap_or(0);
        let first = digits[keep];
        let rest_zero = digits[keep + 1..].iter().all(|&d| d == b'0');
        let up = first > b'5'
            || (first == b'5' && (!rest_zero || (keep > 0 && (digits[keep - 1] - b'0') % 2 == 1)));
        digits.truncate(keep);
        if up {
            let mut i = keep;
            loop {
                if i == 0 {
                    digits.insert(0, b'1');
                    decpt += 1;
                    break;
                }
                i -= 1;
                if digits[i] == b'9' {
                    digits[i] = b'0';
                } else {
                    digits[i] += 1;
                    break;
                }
            }
        }
    }
    while digits.len() > 1 && digits.last() == Some(&b'0') {
        digits.pop();
    }
    Ok((digits, decpt))
}

/// `PyOS_double_to_string` (`format_float_short`) for an integer-valued double.
fn double_to_string(val: f64, code: char, precision: i64, alt: bool) -> PyResult<String> {
    let (upper, code) = match code {
        'E' => (true, 'e'),
        'F' => (true, 'f'),
        'G' => (true, 'g'),
        c => (false, c),
    };
    let (mode, precision) = match code {
        'e' => (2, precision + 1),
        'f' => (3, precision),
        _ => (2, if precision == 0 { 1 } else { precision }),
    };
    let (digits, mut decpt) = dtoa_integer(val.abs(), mode, precision)?;
    let digits_len = i64::try_from(digits.len()).unwrap_or(i64::MAX);
    let mut vdigits_end = digits_len;
    let mut use_exp = false;
    match code {
        'e' => {
            use_exp = true;
            vdigits_end = precision;
        }
        'f' => vdigits_end = decpt + precision,
        _ => {
            if decpt <= -4 || decpt > precision {
                use_exp = true;
            }
            if alt {
                vdigits_end = precision;
            }
        }
    }
    let mut exp = 0;
    if use_exp {
        exp = decpt - 1;
        decpt = 1;
    }
    let vdigits_start = if decpt <= 0 { decpt - 1 } else { 0 };
    vdigits_end = vdigits_end.max(decpt);
    let mut out = String::new();
    if val.is_sign_negative() {
        out.push('-');
    }
    let text = |d: &[u8]| String::from_utf8_lossy(d).into_owned();
    if decpt <= 0 {
        push_fill(&mut out, '0', decpt - vdigits_start)?;
        out.push('.');
        push_fill(&mut out, '0', -decpt)?;
    } else {
        push_fill(&mut out, '0', -vdigits_start)?;
    }
    if 0 < decpt && decpt <= digits_len {
        let split = usize::try_from(decpt).unwrap_or(0);
        out.push_str(&text(&digits[..split]));
        out.push('.');
        out.push_str(&text(&digits[split..]));
    } else {
        out.push_str(&text(&digits));
    }
    if digits_len < decpt {
        push_fill(&mut out, '0', decpt - digits_len)?;
        out.push('.');
        push_fill(&mut out, '0', vdigits_end - decpt)?;
    } else {
        push_fill(&mut out, '0', vdigits_end - digits_len)?;
    }
    if out.ends_with('.') && !alt {
        out.pop();
    }
    if use_exp {
        out.push(if upper { 'E' } else { 'e' });
        out.push_str(&format!("{exp:+03}"));
    }
    Ok(out)
}

/// `format_float_internal` for the float presentation types of an `int`.
fn format_float(value: f64, f: &Spec) -> PyResult<String> {
    if f.precision > i64::from(i32::MAX) {
        return Err(PyError::value("precision too big"));
    }
    let mut val = value;
    let mut ty = f.ty;
    let add_pct = ty == '%';
    if add_pct {
        ty = 'f';
        val *= 100.0;
    }
    let precision = if f.precision < 0 { 6 } else { f.precision };
    let mut buf = double_to_string(val, ty, precision, f.alternate)?;
    if add_pct {
        buf.push('%');
    }
    if f.sign != '+' && f.sign != ' ' && f.width == -1 && f.grouping == Grouping::None {
        return Ok(buf);
    }
    let (negative, body) = match buf.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, buf.as_str()),
    };
    // parse_number
    let digit_end = body
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(body.len());
    let digits: Vec<char> = body[..digit_end].chars().collect();
    let after = &body[digit_end..];
    let (decimal, remainder) = match after.strip_prefix('.') {
        Some(r) => (true, r),
        None => (false, after),
    };
    layout(
        negative, "", &digits, decimal, remainder, f, f.grouping, false,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kw() -> [(&'static str, Arg); 4] {
        [
            ("S", Arg::Int(300)),
            ("M", Arg::Int(5)),
            ("H", Arg::Int(0)),
            ("f", Arg::Str("5 minutes".into())),
        ]
    }

    fn run(fmt: &str) -> String {
        match format(fmt, &kw()) {
            Ok(s) => s,
            Err(e) => format!("{}: {}", e.kind.name(), e.message),
        }
    }

    #[test]
    fn widths_beyond_memory() {
        // CPython 3.13 raises MemoryError (no text) for these; with a separator it counts
        // the 2**61 groups of zeros first. No test allocates by the width.
        for fmt in [
            "{S:09223372036854775807,d}",
            "{S:0=9223372036854775807_x}",
            "{S:09223372036854775807d}",
            "{S:x>4611686018427387904}",
        ] {
            assert_eq!(run(fmt), "MemoryError: ", "{fmt}");
        }
        assert_eq!(run("{S:06,d}"), "00,300");
    }

    #[test]
    fn like_python() {
        for (fmt, want) in [
            ("{S} {f}", "300 5 minutes"),
            ("{S:>5}|{S:05}|{S:,}|{S:x}", "  300|00300|300|12c"),
            ("{{S}}", "{S}"),
            ("{x}", "KeyError: 'x'"),
            ("{H:010,d}", "00,000,000"),
            ("{S:010,.1f}", "0,000,300.0"),
            ("{f:08}", "5 minutes"),
            ("{", "ValueError: Single '{' encountered in format string"),
            ("{S!}", "ValueError: unmatched '{' in format spec"),
            ("{S!}}", "ValueError: Unknown conversion specifier }"),
            ("{S! }", "ValueError: Unknown conversion specifier \\x20"),
            (
                "{S!\u{20ac}}",
                "ValueError: Unknown conversion specifier \\x20ac",
            ),
            ("{S:{M:{H}}}", "ValueError: Max string recursion exceeded"),
            ("{S:%}", "30000.000000%"),
            ("{S:#.0f}", "300."),
            ("{S:#g}", "300.000"),
            ("{S:.0g}", "3e+02"),
            ("{S:e}", "3.000000e+02"),
            ("{S:c}", "\u{12c}"),
            (
                "{S:\u{e9}}",
                "ValueError: Unknown format code '\\xe9' for object of type 'int'",
            ),
            ("{S:,_}", "ValueError: Cannot specify both ',' and '_'."),
            ("{f:_}", "ValueError: Cannot specify '_' with 's'."),
            ("{S.__class__}", "<class 'int'>"),
            ("{S.__add__.__qualname__}", "int.__add__"),
            ("{S.__str__.__qualname__}", "object.__str__"),
            ("{S.bit_length.__self__:x}", "12c"),
            (
                "{S.__class__[0]}",
                "TypeError: type 'int' is not subscriptable",
            ),
            (
                "{S.zz}",
                "AttributeError: 'int' object has no attribute 'zz'",
            ),
            (
                "{f[a]}",
                "TypeError: string indices must be integers, not 'str'",
            ),
            ("{f[30]}", "IndexError: string index out of range"),
            ("{f[\u{663}]}", "i"),
            ("{f!a}", "'5 minutes'"),
            (
                "{0}",
                "IndexError: Replacement index 0 out of range for positional args tuple",
            ),
            (
                "{}{0}",
                "IndexError: Replacement index 0 out of range for positional args tuple",
            ),
            ("{S:_b}", "1_0010_1100"),
            ("{S:#X}", "0X12C"),
            ("{S:=+8}", "+    300"),
            ("{S:^7}", "  300  "),
            ("{S:n}", "300"),
            ("{S:08n}", "00000300"),
        ] {
            assert_eq!(run(fmt), want, "{fmt}");
        }
    }

    #[test]
    fn rounding_half_even() {
        let at = |v: i128, spec: &str| format(&format!("{{v:{spec}}}"), &[("v", Arg::Int(v))]).ok();
        assert_eq!(at(25, ".0e").as_deref(), Some("2e+01"));
        assert_eq!(at(35, ".0e").as_deref(), Some("4e+01"));
        assert_eq!(at(999, ".1e").as_deref(), Some("1.0e+03"));
        assert_eq!(at(1 << 60, "e").as_deref(), Some("1.152922e+18"));
        assert_eq!(at(-251, ".2g").as_deref(), Some("-2.5e+02"));
    }
}
