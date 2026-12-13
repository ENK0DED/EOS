//! Python's `json.dumps` and `json.loads` (CPython 3.13, `Lib/json` and `Modules/_json.c`)
//! on the values of `eos-pydantic`.
//!
//! `PydanticBaseModel.model_dump_json` is `json.dumps(model_dump(...), indent=indent,
//! default=str)` and `from_json` is `model_validate(json.loads(text))`: the standard
//! library's JSON, not pydantic's. [`dumps`] writes as the C encoder does (`indent=None`,
//! separators `", "` and `": "`) or as the pure-Python `_make_iterencode` does with an
//! indent (separators `","` and `": "`, a new line and the indent before every item);
//! [`loads`] reads as the C scanner `scan_once_unicode` does, with its error messages and
//! positions in characters.
//!
//! Limits of the port (the reference's depend on the C stack of the caller): [`loads`]
//! refuses nesting deeper than [`LOADS_DEPTH_LIMIT`] and [`dumps`] deeper than
//! [`DUMPS_DEPTH_LIMIT`] with a `RecursionError`. A string with a lone
//! surrogate (`"\ud800"`), which Python's `str` holds and a Rust `String` cannot, makes
//! [`loads`] return the typed error `LoneSurrogate` once the whole text has been read
//! without another error, if the surrogate is in the result: a value that a later duplicate
//! key replaces does not count, a key always does (Python keeps the first of equal keys).

use eos_pydantic::value::{Dict, EnumKind, Int, Value};
use num_bigint::BigInt;

use crate::error::{PyError, PyResult};

/// The deepest nesting [`loads`] reads: that of `json.loads` of CPython 3.13 in
/// `convert_former_source` called at the top level of a script (9,998 levels read, 9,999
/// raise, for arrays and objects). Python's limit is the C recursion limit less what the
/// call path uses, so a deeper caller reads less (`Case.call` 9,996, the recorder 9,995).
pub const LOADS_DEPTH_LIMIT: usize = 9_998;

/// The deepest nesting [`dumps`] writes (the default `sys.getrecursionlimit()`).
pub const DUMPS_DEPTH_LIMIT: usize = 1_000;

/// The widest indent [`dumps`] writes. Python builds `' ' * indent` of any width and fails
/// only when the memory runs out (`MemoryError`); the port refuses a wider indent with a
/// typed `MemoryError` instead of trying to allocate it.
pub const INDENT_LIMIT: usize = 1 << 24;

/// The most digits of an int Python converts from or to text (`sys.int_info`).
const MAX_STR_DIGITS: usize = 4300;

// --------------------------------------------------------------------------------------
// dumps
// --------------------------------------------------------------------------------------

/// The `default=` function of `json.dumps`: returns a value to write for an object the
/// encoder does not know, or raises.
pub type DefaultFn<'a> = &'a dyn Fn(&Value) -> PyResult<Value>;

/// `default=str`: `str(object)`.
///
/// # Errors
///
/// None; the signature is that of a [`DefaultFn`].
pub fn default_str(value: &Value) -> PyResult<Value> {
    Ok(Value::Str(value.str()))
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

struct Encoder<'a> {
    /// `' ' * indent` (`None`: no indent).
    indent: Option<String>,
    item_separator: &'static str,
    default: DefaultFn<'a>,
    out: String,
}

/// `json.dumps(value, indent=indent, default=default)` with `ensure_ascii=True`,
/// `allow_nan=True` and unsorted keys.
///
/// # Errors
///
/// `TypeError` of a key that is no str, int, float, bool or `None`, the errors of
/// `default`, `ValueError` of an int of more than 4300 digits, `RecursionError` beyond
/// [`DUMPS_DEPTH_LIMIT`], `MemoryError` of an indent wider than [`INDENT_LIMIT`].
pub fn dumps(value: &Value, indent: Option<i64>, default: DefaultFn<'_>) -> PyResult<String> {
    let indent = match indent {
        None => None,
        Some(width) => {
            let width = usize::try_from(width).unwrap_or(0);
            if width > INDENT_LIMIT {
                return Err(PyError::new("MemoryError", ""));
            }
            Some(" ".repeat(width))
        }
    };
    let item_separator = if indent.is_some() { "," } else { ", " };
    let mut encoder = Encoder {
        indent,
        item_separator,
        default,
        out: String::new(),
    };
    encoder.value(value, 0, 0)?;
    Ok(encoder.out)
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

/// `py_encode_basestring_ascii` of `_json.c`.
fn push_string(out: &mut String, text: &str) {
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
        Value::Enum(member)
            if matches!(member.class.kind, EnumKind::IntMixin | EnumKind::IntEnum) =>
        {
            match member.value() {
                Value::Int(int) => Some(int),
                _ => None,
            }
        }
        _ => None,
    }
}

impl Encoder<'_> {
    fn recursion(depth: usize) -> PyResult<()> {
        if depth > DUMPS_DEPTH_LIMIT {
            return Err(PyError::new(
                "RecursionError",
                "maximum recursion depth exceeded while encoding a JSON object",
            ));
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

    /// `_iterencode` / `encoder_listencode_obj`.
    fn value(&mut self, value: &Value, level: usize, depth: usize) -> PyResult<()> {
        Self::recursion(depth)?;
        if let Some(text) = str_like(value) {
            push_string(&mut self.out, text);
            return Ok(());
        }
        match value {
            Value::None => self.out.push_str("null"),
            Value::Bool(true) => self.out.push_str("true"),
            Value::Bool(false) => self.out.push_str("false"),
            Value::Float(float) => self.out.push_str(&float_text(*float)),
            Value::List(items) | Value::Tuple(items) => self.list(items, level, depth)?,
            Value::Dict(dict) => self.dict(dict, level, depth)?,
            other => {
                if let Some(int) = int_like(other) {
                    let text = int_text(int)?;
                    self.out.push_str(&text);
                } else {
                    let replaced = (self.default)(other)?;
                    self.value(&replaced, level, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    /// `_iterencode_list`.
    fn list(&mut self, items: &[Value], level: usize, depth: usize) -> PyResult<()> {
        if items.is_empty() {
            self.out.push_str("[]");
            return Ok(());
        }
        self.out.push('[');
        let inner = level + 1;
        self.newline(inner);
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.out.push_str(self.item_separator);
                self.newline(inner);
            }
            self.value(item, inner, depth + 1)?;
        }
        self.newline(level);
        self.out.push(']');
        Ok(())
    }

    /// `_iterencode_dict`.
    fn dict(&mut self, dict: &Dict, level: usize, depth: usize) -> PyResult<()> {
        if dict.is_empty() {
            self.out.push_str("{}");
            return Ok(());
        }
        self.out.push('{');
        let inner = level + 1;
        self.newline(inner);
        for (i, (key, item)) in dict.iter().enumerate() {
            let key_text = if let Some(text) = str_like(key) {
                text.to_owned()
            } else {
                match key {
                    Value::Float(float) => float_text(*float),
                    Value::Bool(true) => "true".to_owned(),
                    Value::Bool(false) => "false".to_owned(),
                    Value::None => "null".to_owned(),
                    other => match int_like(other) {
                        Some(int) => int_text(int)?,
                        None => {
                            return Err(PyError::type_error(format!(
                                "keys must be str, int, float, bool or None, not {}",
                                other.type_name()
                            )));
                        }
                    },
                }
            };
            if i > 0 {
                self.out.push_str(self.item_separator);
                self.newline(inner);
            }
            push_string(&mut self.out, &key_text);
            self.out.push_str(": ");
            self.value(item, inner, depth + 1)?;
        }
        self.newline(level);
        self.out.push('}');
        Ok(())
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

/// An open array or object of the scanner, with what of it holds a lone surrogate.
enum Frame {
    /// The items, and whether one of them holds a lone surrogate.
    Array(Vec<Value>, bool),
    /// The members, the key of the value being read, and the lone surrogates.
    Object(Dict, String, ObjectSurrogates),
}

/// Where an open object holds a lone surrogate. A key with one stays in the result (a later
/// equal key keeps the first key object), a value only while no later duplicate key
/// replaces it.
#[derive(Default)]
struct ObjectSurrogates {
    /// A key of the object holds one.
    in_key: bool,
    /// Whether the key being read holds one.
    in_current_key: bool,
    /// The keys whose present value holds one.
    in_values: std::collections::HashSet<String>,
}

impl ObjectSurrogates {
    /// Sets the value of `key`, which holds a lone surrogate if `lone`.
    fn set(&mut self, key: &str, lone: bool) {
        self.in_key |= self.in_current_key;
        if lone {
            self.in_values.insert(key.to_owned());
        } else {
            self.in_values.remove(key);
        }
    }

    /// Whether the finished object holds one.
    fn any(&self) -> bool {
        self.in_key || !self.in_values.is_empty()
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
    /// Whether the string [`Scanner::scan_string`] read last holds a lone surrogate.
    lone_surrogate: bool,
}

/// `json.loads(text)`.
///
/// # Errors
///
/// `JSONDecodeError` with the message and position of the C scanner, `ValueError` of an
/// int of more than 4300 digits, `RecursionError` beyond [`LOADS_DEPTH_LIMIT`], the typed
/// error `LoneSurrogate` for a string Rust cannot hold.
pub fn loads(text: &str) -> PyResult<Value> {
    let chars: Vec<char> = text.chars().collect();
    if chars.first() == Some(&'\u{feff}') {
        return Err(decode_error(
            "Unexpected UTF-8 BOM (decode using utf-8-sig)",
            &chars,
            0,
        ));
    }
    let mut scanner = Scanner {
        chars: &chars,
        lone_surrogate: false,
    };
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
    /// the value, the position after it, and whether the value holds a lone surrogate.
    fn scan(&mut self, start: usize) -> Result<(Value, usize, bool), ScanError> {
        let mut stack: Vec<Frame> = Vec::new();
        let mut idx = start;
        loop {
            // A value at idx: a scalar, or the start of a container.
            let mut lone = false;
            let (mut value, mut next) = match self.at(idx) {
                None => return Err(ScanError::Stop(idx)),
                Some('"') => {
                    let (text, next) = self.scan_string(idx + 1)?;
                    lone = self.lone_surrogate;
                    (Value::Str(text), next)
                }
                Some('{') => {
                    Self::enter(&stack, "object")?;
                    let after = self.skip_whitespace(idx + 1);
                    if self.at(after) == Some('}') {
                        (Value::Dict(Dict::new()), after + 1)
                    } else {
                        let (key, after) = self.scan_key(after)?;
                        let surrogates = ObjectSurrogates {
                            in_current_key: self.lone_surrogate,
                            ..ObjectSurrogates::default()
                        };
                        stack.push(Frame::Object(Dict::new(), key, surrogates));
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
                    Some(Frame::Array(items, any)) => {
                        items.push(value);
                        *any |= lone;
                        let after = self.skip_whitespace(next);
                        if self.at(after) == Some(']') {
                            let Some(Frame::Array(items, any)) = stack.pop() else {
                                unreachable!("the frame just matched")
                            };
                            value = Value::List(items);
                            lone = any;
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
                    Some(Frame::Object(dict, key, surrogates)) => {
                        surrogates.set(key, lone);
                        dict.insert(Value::Str(std::mem::take(key)), value);
                        let after = self.skip_whitespace(next);
                        if self.at(after) == Some('}') {
                            let Some(Frame::Object(dict, _, surrogates)) = stack.pop() else {
                                unreachable!("the frame just matched")
                            };
                            value = Value::Dict(dict);
                            lone = surrogates.any();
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
                        let (new_key, after_key) = self.scan_key(following)?;
                        *key = new_key;
                        surrogates.in_current_key = self.lone_surrogate;
                        idx = after_key;
                        break;
                    }
                }
            }
        }
    }

    /// `Py_EnterRecursiveCall` before an array or object, with the container in the
    /// message as `_parse_array_unicode` and `_parse_object_unicode` name it.
    fn enter(stack: &[Frame], container: &str) -> Result<(), ScanError> {
        if stack.len() >= LOADS_DEPTH_LIMIT {
            return Err(ScanError::Raised(PyError::new(
                "RecursionError",
                format!(
                    "maximum recursion depth exceeded while decoding a JSON {container} from a \
                     unicode string"
                ),
            )));
        }
        Ok(())
    }

    /// Reads `"key" :` and the white space after it; returns the key and the position of
    /// the value.
    fn scan_key(&mut self, idx: usize) -> Result<(String, usize), ScanError> {
        if self.at(idx) != Some('"') {
            return Err(self.error("Expecting property name enclosed in double quotes", idx));
        }
        let (key, after) = self.scan_string(idx + 1)?;
        let after = self.skip_whitespace(after);
        if self.at(after) != Some(':') {
            return Err(self.error("Expecting ':' delimiter", after));
        }
        Ok((key, self.skip_whitespace(after + 1)))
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

    /// `scanstring_unicode` (strict): the string after the opening quote at `end - 1`.
    fn scan_string(&mut self, mut end: usize) -> Result<(String, usize), ScanError> {
        let begin = end - 1;
        self.lone_surrogate = false;
        let len = self.chars.len();
        let mut text = String::new();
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
                return Ok((text, next));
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
                        self.lone_surrogate = true;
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
