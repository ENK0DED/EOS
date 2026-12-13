//! `pickle.loads(data)` of CPython 3.13 (`Modules/_pickle.c`, the C unpickler reading a
//! `bytes` object).
//!
//! Python's unpickler imports any module a pickle names and calls what it finds. This one
//! knows the classes and functions a record dump of EOS holds (date-times, durations and
//! zones of pendulum, its pydantic subclasses and the standard library, `numpy.float64`,
//! `builtins.getattr` for `Timezone._unpickle`, `UNBOUND_WINDOW`) and builds them with the
//! checks of their constructors. Everything else ends with [`PickleError::Unsupported`],
//! a typed `NotImplementedError` where Python goes on: other globals, the opcodes of
//! protocol 0 and 1 with a text argument or an older form (`FLOAT`, `INT`, `LONG`,
//! `STRING`, `BINSTRING`, `SHORT_BINSTRING`, `UNICODE`, `GET`, `PUT`, `INST`, `OBJ`),
//! sets, `bytearray`, out-of-band buffers, `NEWOBJ`, `NEWOBJ_EX`, and states and
//! arguments of other forms than CPython writes. Nothing here recurses.

use std::rc::Rc;

use num_bigint::BigInt;

use super::PickleError;
use super::value::{
    DateTimeForm, DateTimeObj, DeltaObj, DtypeObj, Global, MethodObj, PyInt, PyStr, Value, ZoneObj,
};

/// Bound the quadratic equality checks used by the pickle dict reader.
pub const MAX_RECORD_FIELDS: usize = 4096;

/// `HIGHEST_PROTOCOL`.
const HIGHEST_PROTOCOL: u8 = 5;
/// `PY_SSIZE_T_MAX`.
const SSIZE_MAX: u64 = i64::MAX as u64;

/// What a known global is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Known {
    DateTime(DateTimeForm),
    Delta,
    ZoneKey,
    Fixed,
    StdZone,
    Getattr,
    Scalar,
    Dtype,
    Object,
}

/// Returns what a global of the reference is, `None` for names this reader does not know.
fn known(module: &str, name: &str) -> Option<Known> {
    Some(match (module, name) {
        ("pendulum.datetime", "DateTime") | ("pydantic_extra_types.pendulum_dt", "DateTime") => {
            Known::DateTime(DateTimeForm::Pendulum)
        }
        ("datetime", "datetime") => Known::DateTime(DateTimeForm::Stdlib),
        ("pendulum.duration", "Duration")
        | ("pydantic_extra_types.pendulum_dt", "Duration")
        | ("datetime", "timedelta") => Known::Delta,
        ("pendulum.tz.timezone", "Timezone") | ("zoneinfo", "ZoneInfo") => Known::ZoneKey,
        ("pendulum.tz.timezone", "FixedTimezone") => Known::Fixed,
        ("datetime", "timezone") => Known::StdZone,
        ("builtins", "getattr") => Known::Getattr,
        ("numpy._core.multiarray", "scalar") => Known::Scalar,
        ("numpy", "dtype") => Known::Dtype,
        ("akkudoktoreos.core.databaseabc", "UNBOUND_WINDOW") => Known::Object,
        _ => return None,
    })
}

fn unpickling<T>(message: impl Into<String>) -> Result<T, PickleError> {
    Err(PickleError::Raised {
        class_name: "UnpicklingError",
        message: message.into(),
    })
}

fn raised<T>(class_name: &'static str, message: impl Into<String>) -> Result<T, PickleError> {
    Err(PickleError::Raised {
        class_name,
        message: message.into(),
    })
}

fn unsupported<T>(what: impl Into<String>) -> Result<T, PickleError> {
    Err(PickleError::Unsupported(what.into()))
}

/// The eight bytes of a float (`read(8)` and the checked length give eight).
fn eight_bytes(bytes: &[u8]) -> Result<[u8; 8], PickleError> {
    <[u8; 8]>::try_from(bytes).or_else(|_| unsupported("a float of other than eight bytes"))
}

struct Unpickler<'a> {
    data: &'a [u8],
    index: usize,
    stack: Vec<Value>,
    marks: Vec<usize>,
    memo: std::collections::HashMap<u64, Value>,
    proto: u8,
    /// Restrict database dumps to the acyclic, string-keyed trees EOS writes.
    record: bool,
    /// `datetime.timezone.utc`, which `timezone(timedelta(0))` returns.
    utc: Option<Value>,
    /// The zones made through the cache of their class, by class and key: one object
    /// per key.
    zones: std::collections::HashMap<(String, String), Value>,
}

/// Returns `pickle.loads(data)`.
///
/// # Errors
///
/// The exception of Python's unpickler or of the constructors it calls, with class and
/// message, or [`PickleError::Unsupported`].
pub fn loads(data: &[u8]) -> Result<Value, PickleError> {
    read_pickle(data, false)
}

/// Load a record dump or its metadata with bounded dictionaries and no shared
/// mutable containers. Restrict aliases before building a cyclic object graph.
///
/// # Errors
/// As [`loads`], or a refusal of forms that EOS does not store.
pub fn loads_record(data: &[u8]) -> Result<Value, PickleError> {
    read_pickle(data, true)
}

fn read_pickle(data: &[u8], record: bool) -> Result<Value, PickleError> {
    let mut unpickler = Unpickler {
        data,
        index: 0,
        stack: Vec::new(),
        marks: Vec::new(),
        memo: std::collections::HashMap::new(),
        proto: 0,
        record,
        utc: None,
        zones: std::collections::HashMap::new(),
    };
    unpickler.run()
}

/// Checks UTF-8 as Python decodes it with `surrogatepass`, with CPython's
/// `UnicodeDecodeError`; a lone surrogate is valid in Python and refused here.
fn decode_utf8(bytes: &[u8]) -> Result<String, PickleError> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.to_owned()),
        Err(error) => {
            let position = error.valid_up_to();
            let rest = &bytes[position..];
            if let [0xed, 0xa0..=0xbf, 0x80..=0xbf, ..] = rest {
                return unsupported("a str with a lone surrogate");
            }
            let (end, reason) = match error.error_len() {
                None => (bytes.len(), "unexpected end of data"),
                Some(_) if matches!(rest[0], 0x80..=0xc1 | 0xf5..=0xff) => {
                    (position + 1, "invalid start byte")
                }
                Some(length) => (position + length, "invalid continuation byte"),
            };
            let place = if end == position + 1 {
                format!("byte 0x{:02x} in position {position}", rest[0])
            } else {
                format!("bytes in position {position}-{}", end - 1)
            };
            raised(
                "UnicodeDecodeError",
                format!("'utf-8' codec can't decode {place}: {reason}"),
            )
        }
    }
}

/// Returns the int of little-endian two's complement bytes.
fn decode_long(bytes: &[u8]) -> PyInt {
    if bytes.is_empty() {
        return PyInt::Small(0);
    }
    let big = BigInt::from_signed_bytes_le(bytes);
    match i64::try_from(&big) {
        Ok(small) => PyInt::Small(small),
        Err(_) => PyInt::Big(big),
    }
}

/// Python's `==` of two keys of a dict, `None` where this reader does not know the
/// answer (keys of other types).
fn key_eq(a: &Value, b: &Value) -> Result<bool, PickleError> {
    let mut pending = vec![(a.clone(), b.clone())];
    while let Some((a, b)) = pending.pop() {
        let equal = match (&a, &b) {
            (Value::Str(x), Value::Str(y)) => x.text == y.text,
            (Value::Bytes(x), Value::Bytes(y)) => x == y,
            (Value::None, Value::None) => true,
            (Value::Tuple(x), Value::Tuple(y)) => {
                if x.items.len() != y.items.len() {
                    false
                } else {
                    pending.extend(x.items.iter().cloned().zip(y.items.iter().cloned()));
                    true
                }
            }
            (Value::Global(x), Value::Global(y)) => x == y,
            _ => match (number(&a), number(&b)) {
                (Some(x), Some(y)) => x == y,
                (None, None) if same_kind(&a, &b) => {
                    return unsupported(format!(
                        "a dict key of type {} beside one of type {}",
                        a.type_name(),
                        b.type_name()
                    ));
                }
                _ => false,
            },
        };
        if !equal {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether two values are of types this reader cannot compare as keys.
fn same_kind(a: &Value, b: &Value) -> bool {
    !matches!(
        a,
        Value::Str(_) | Value::Bytes(_) | Value::None | Value::Tuple(_) | Value::Global(_)
    ) || !matches!(
        b,
        Value::Str(_) | Value::Bytes(_) | Value::None | Value::Tuple(_) | Value::Global(_)
    )
}

/// The number of a numeric key as an exact rational comparison key: `1 == 1.0 == True`.
#[derive(PartialEq)]
enum Number {
    Int(BigInt),
    Float(f64),
}

fn number(value: &Value) -> Option<Number> {
    match value {
        Value::Bool(b) => Some(Number::Int(BigInt::from(i64::from(*b)))),
        Value::Int(PyInt::Small(i)) => Some(Number::Int(BigInt::from(*i))),
        Value::Int(PyInt::Big(b)) => Some(Number::Int(b.clone())),
        Value::Float(x) => Some(float_number(*x)),
        Value::Float64(x) => Some(float_number(**x)),
        _ => None,
    }
}

/// A float that holds an integral value compares as that int.
fn float_number(x: f64) -> Number {
    if x.is_finite() && x.fract() == 0.0 {
        use num_traits::FromPrimitive;
        if let Some(int) = BigInt::from_f64(x) {
            return Number::Int(int);
        }
    }
    Number::Float(x)
}

/// Checks that a key can be hashed: `TypeError: unhashable type`.
fn check_hashable(key: &Value) -> Result<(), PickleError> {
    // `hash(tuple)` hashes the items from the left.
    let mut pending = vec![key.clone()];
    while let Some(value) = pending.pop() {
        match &value {
            Value::List(_) => return raised("TypeError", "unhashable type: 'list'"),
            Value::Dict(_) => return raised("TypeError", "unhashable type: 'dict'"),
            Value::Tuple(t) => pending.extend(t.items.iter().rev().cloned()),
            Value::Float(x) if x.is_nan() => {
                return unsupported("a NaN dict key (its identity decides)");
            }
            Value::Float64(x) if x.is_nan() => {
                return unsupported("a NaN dict key (its identity decides)");
            }
            _ => {}
        }
    }
    Ok(())
}

/// `dict[key] = value`: an equal key keeps its place and its object.
fn dict_set(dict: &Value, key: Value, value: Value, record: bool) -> Result<(), PickleError> {
    let Value::Dict(d) = dict else {
        return match dict {
            Value::List(_) => unsupported("item assignment to a list"),
            Value::Global(_) | Value::Method(_) | Value::Dtype(_) => {
                unsupported("item assignment to a class or function")
            }
            other => raised(
                "TypeError",
                format!(
                    "'{}' object does not support item assignment",
                    other.tp_name()
                ),
            ),
        };
    };
    if record && (key.as_str().is_none() || d.items.borrow().len() >= MAX_RECORD_FIELDS) {
        return unsupported("non-string key or too many fields in a stored dictionary");
    }
    check_hashable(&key)?;
    let mut items = d.items.borrow_mut();
    for (existing, slot) in items.iter_mut() {
        if key_eq(existing, &key)? {
            *slot = value;
            return Ok(());
        }
    }
    items.push((key, value));
    Ok(())
}

/// The `int` of an argument of a constructor that takes C ints, `None` for other types.
fn small_int(value: &Value) -> Option<i64> {
    match value {
        Value::Int(PyInt::Small(i)) => Some(*i),
        Value::Bool(b) => Some(i64::from(*b)),
        _ => None,
    }
}

impl Unpickler<'_> {
    /// `timezone(timedelta(0))` without a name is the one object `timezone.utc`.
    fn shared_utc(&mut self, value: Value) -> Value {
        let Value::Zone(zone) = &value else {
            return value;
        };
        if let ZoneObj::Key {
            class,
            key: Value::Str(key),
            from_cache,
        } = zone.as_ref()
        {
            // `_unpickle(key, from_cache)` takes `from_cache` as an unsigned char.
            let cached = match from_cache {
                Value::Bool(b) => *b,
                Value::Int(PyInt::Small(v)) => v & 0xff != 0,
                Value::Int(PyInt::Big(b)) => (b & BigInt::from(0xff)) != BigInt::ZERO,
                _ => false,
            };
            if !cached {
                return value;
            }
            let slot = (format!("{}.{}", class.module, class.name), key.text.clone());
            return self.zones.entry(slot).or_insert(value).clone();
        }
        let ZoneObj::Std {
            offset: Value::Delta(delta),
            name: None,
        } = zone.as_ref()
        else {
            return value;
        };
        if (delta.days, delta.seconds, delta.microseconds) != (0, 0, 0) {
            return value;
        }
        if let Some(utc) = &self.utc {
            return utc.clone();
        }
        self.utc = Some(value.clone());
        value
    }

    fn read(&mut self, count: usize) -> Result<&[u8], PickleError> {
        if (self.index as u64) > SSIZE_MAX - count as u64 {
            return unpickling("read would overflow (invalid bytecode)");
        }
        if count > self.data.len() - self.index {
            return unpickling("pickle data was truncated");
        }
        let bytes = &self.data[self.index..self.index + count];
        self.index += count;
        Ok(bytes)
    }

    fn read_uint(&mut self, count: usize) -> Result<u64, PickleError> {
        let mut value = 0_u64;
        for (index, &byte) in self.read(count)?.iter().enumerate() {
            value |= u64::from(byte) << (8 * index);
        }
        Ok(value)
    }

    /// `_Unpickler_Readline`: a line with its newline.
    fn read_line(&mut self) -> Result<&[u8], PickleError> {
        let rest = &self.data[self.index..];
        match rest.iter().position(|&byte| byte == b'\n') {
            Some(length) => {
                self.index += length + 1;
                Ok(&rest[..=length])
            }
            None => unpickling("pickle data was truncated"),
        }
    }

    fn fence(&self) -> usize {
        self.marks.last().copied().unwrap_or(0)
    }

    fn underflow<T>(&self) -> Result<T, PickleError> {
        unpickling(if self.marks.is_empty() {
            "unpickling stack underflow"
        } else {
            "unexpected MARK found"
        })
    }

    fn pop(&mut self) -> Result<Value, PickleError> {
        if self.stack.len() <= self.fence() {
            return self.underflow();
        }
        match self.stack.pop() {
            Some(value) => Ok(value),
            None => self.underflow(),
        }
    }

    fn top(&self) -> Result<Value, PickleError> {
        if self.stack.len() <= self.fence() {
            return self.underflow();
        }
        Ok(self.stack[self.stack.len() - 1].clone())
    }

    fn marker(&mut self) -> Result<usize, PickleError> {
        match self.marks.pop() {
            Some(mark) => Ok(mark),
            None => unpickling("could not find MARK"),
        }
    }

    fn pop_from(&mut self, start: usize) -> Result<Vec<Value>, PickleError> {
        if start < self.fence() || start > self.stack.len() {
            return self.underflow();
        }
        Ok(self.stack.split_off(start))
    }

    fn memo_put(&mut self, index: u64) -> Result<(), PickleError> {
        let value = self.top()?;
        if self.record && matches!(value, Value::Int(PyInt::Big(_))) {
            return unsupported("memoized big integer in a database record");
        }
        self.memo.insert(index, value);
        Ok(())
    }

    fn memo_get(&mut self, index: u64) -> Result<(), PickleError> {
        match self.memo.get(&index) {
            Some(value) => {
                if self.record && matches!(value, Value::Dict(_) | Value::List(_) | Value::Tuple(_))
                {
                    return unsupported("shared containers in a database record");
                }
                self.stack.push(value.clone());
                Ok(())
            }
            None => unpickling(format!("Memo value not found at index {index}")),
        }
    }

    fn push_str(&mut self, length: usize) -> Result<(), PickleError> {
        let text = decode_utf8(self.read(length)?)?;
        // CPython keeps one interned object per string of length 0 and 1 below U+0100.
        let mut chars = text.chars();
        let interned = match (chars.next(), chars.next()) {
            (None, _) => true,
            (Some(c), None) => u32::from(c) < 256,
            _ => false,
        };
        self.stack
            .push(Value::Str(Rc::new(PyStr { text, interned })));
        Ok(())
    }

    fn push_bytes(&mut self, length: usize) -> Result<(), PickleError> {
        let data = self.read(length)?.to_vec();
        self.stack.push(Value::Bytes(Rc::new(data)));
        Ok(())
    }

    /// Returns an 8-byte length with the `OverflowError` of a length beyond
    /// `PY_SSIZE_T_MAX`.
    fn read_size8(&mut self, what: &str) -> Result<usize, PickleError> {
        let size = self.read_uint(8)?;
        if size > SSIZE_MAX {
            return raised(
                "OverflowError",
                format!("{what} exceeds system's maximum size of {SSIZE_MAX} bytes"),
            );
        }
        usize::try_from(size).map_or_else(
            |_| {
                raised(
                    "OverflowError",
                    format!("{what} exceeds system's maximum size"),
                )
            },
            Ok,
        )
    }

    /// `do_append`.
    fn append(&mut self, x: usize) -> Result<(), PickleError> {
        let len = self.stack.len();
        if x > len || x <= self.fence() {
            return self.underflow();
        }
        if len == x {
            return Ok(());
        }
        let target = self.stack[x - 1].clone();
        match &target {
            Value::List(list) => {
                let items = self.stack.split_off(x);
                list.items.borrow_mut().extend(items);
                Ok(())
            }
            Value::Global(_) | Value::Method(_) | Value::Dtype(_) => {
                unsupported("appending to a class or function")
            }
            other => raised(
                "AttributeError",
                format!("'{}' object has no attribute 'append'", other.tp_name()),
            ),
        }
    }

    /// `do_setitems`.
    fn set_items(&mut self, x: usize) -> Result<(), PickleError> {
        let len = self.stack.len();
        if x > len || x <= self.fence() {
            return self.underflow();
        }
        if len == x {
            return Ok(());
        }
        if !(len - x).is_multiple_of(2) {
            return unpickling("odd number of items for SETITEMS");
        }
        let target = self.stack[x - 1].clone();
        let items = self.stack.split_off(x);
        let mut items = items.into_iter();
        while let (Some(key), Some(value)) = (items.next(), items.next()) {
            dict_set(&target, key, value, self.record)?;
        }
        Ok(())
    }

    /// `find_class`.
    fn find_class(&self, module: &str, name: &str) -> Result<Value, PickleError> {
        if self.proto < 3 {
            return unsupported(
                "a global of a pickle of protocol 2 or lower (the Python 2 names of \
                 fix_imports)",
            );
        }
        if known(module, name).is_none() {
            return unsupported(format!("the global {module}.{name}"));
        }
        Ok(Value::Global(Global::new(module, name)))
    }

    fn run(&mut self) -> Result<Value, PickleError> {
        loop {
            if self.index >= self.data.len() {
                return raised("EOFError", "Ran out of input");
            }
            let op = self.data[self.index];
            self.index += 1;
            match op {
                b'.' => {
                    return self.pop();
                }
                b'(' => self.marks.push(self.stack.len()),
                b'0' => {
                    let len = self.stack.len();
                    if self.marks.last() == Some(&len) {
                        self.marks.pop();
                    } else if len <= self.fence() {
                        return self.underflow();
                    } else {
                        self.stack.pop();
                    }
                }
                b'1' => {
                    let mark = self.marker()?;
                    self.stack.truncate(mark);
                }
                b'2' => {
                    if self.record {
                        return unsupported("DUP in a database record");
                    }
                    let top = self.top()?;
                    self.stack.push(top);
                }
                b'N' => self.stack.push(Value::None),
                0x88 => self.stack.push(Value::Bool(true)),
                0x89 => self.stack.push(Value::Bool(false)),
                b'J' => {
                    let value = self.read_uint(4)? as u32 as i32;
                    self.stack.push(Value::int(i64::from(value)));
                }
                b'K' => {
                    let value = self.read_uint(1)?;
                    self.stack.push(Value::int(value as i64));
                }
                b'M' => {
                    let value = self.read_uint(2)?;
                    self.stack.push(Value::int(value as i64));
                }
                0x8a => {
                    let length = self.read_uint(1)? as usize;
                    let bytes = self.read(length)?.to_vec();
                    self.stack.push(Value::Int(decode_long(&bytes)));
                }
                0x8b => {
                    let length = self.read_uint(4)? as u32 as i32;
                    if length < 0 {
                        return unpickling("LONG pickle has negative byte count");
                    }
                    let bytes = self.read(length as usize)?.to_vec();
                    self.stack.push(Value::Int(decode_long(&bytes)));
                }
                b'G' => {
                    let bytes = eight_bytes(self.read(8)?)?;
                    self.stack.push(Value::Float(f64::from_be_bytes(bytes)));
                }
                0x8c => {
                    let length = self.read_uint(1)? as usize;
                    self.push_str(length)?;
                }
                b'X' => {
                    let length = self.read_uint(4)? as usize;
                    self.push_str(length)?;
                }
                0x8d => {
                    let length = self.read_size8("BINUNICODE")?;
                    self.push_str(length)?;
                }
                b'C' => {
                    let length = self.read_uint(1)? as usize;
                    self.push_bytes(length)?;
                }
                b'B' => {
                    let length = self.read_uint(4)? as usize;
                    self.push_bytes(length)?;
                }
                0x8e => {
                    let length = self.read_size8("BINBYTES")?;
                    self.push_bytes(length)?;
                }
                b')' => self.stack.push(Value::tuple(Vec::new())),
                b't' => {
                    let mark = self.marker()?;
                    let items = self.pop_from(mark)?;
                    self.stack.push(Value::tuple(items));
                }
                0x85..=0x87 => {
                    let count = usize::from(op - 0x84);
                    let start = self.stack.len().checked_sub(count);
                    let Some(start) = start.filter(|&s| s >= self.fence()) else {
                        return self.underflow();
                    };
                    let items = self.pop_from(start)?;
                    self.stack.push(Value::tuple(items));
                }
                b']' => self.stack.push(Value::list(Vec::new())),
                b'l' => {
                    let mark = self.marker()?;
                    let items = self.pop_from(mark)?;
                    self.stack.push(Value::list(items));
                }
                b'}' => self.stack.push(Value::dict(Vec::new())),
                b'd' => {
                    let mark = self.marker()?;
                    if !(self.stack.len() - mark).is_multiple_of(2) {
                        return unpickling("odd number of items for DICT");
                    }
                    let items = self.pop_from(mark)?;
                    let dict = Value::dict(Vec::new());
                    let mut items = items.into_iter();
                    while let (Some(key), Some(value)) = (items.next(), items.next()) {
                        dict_set(&dict, key, value, self.record)?;
                    }
                    self.stack.push(dict);
                }
                b'a' => {
                    let x = self.stack.len().saturating_sub(1);
                    if self.stack.is_empty() {
                        return self.underflow();
                    }
                    self.append(x)?;
                }
                b'e' => {
                    let mark = self.marker()?;
                    self.append(mark)?;
                }
                b's' => {
                    if self.stack.len() < 2 {
                        return self.underflow();
                    }
                    let x = self.stack.len() - 2;
                    self.set_items(x)?;
                }
                b'u' => {
                    let mark = self.marker()?;
                    self.set_items(mark)?;
                }
                b'h' => {
                    let index = self.read_uint(1)?;
                    self.memo_get(index)?;
                }
                b'j' => {
                    let index = self.read_uint(4)?;
                    self.memo_get(index)?;
                }
                b'q' => {
                    let index = self.read_uint(1)?;
                    self.memo_put(index)?;
                }
                b'r' => {
                    let index = self.read_uint(4)?;
                    self.memo_put(index)?;
                }
                0x94 => {
                    let index = self.memo.len() as u64;
                    self.memo_put(index)?;
                }
                0x80 => {
                    let protocol = self.read(1)?[0];
                    if protocol > HIGHEST_PROTOCOL {
                        return raised(
                            "ValueError",
                            format!("unsupported pickle protocol: {protocol}"),
                        );
                    }
                    self.proto = protocol;
                }
                0x95 => {
                    let length = self.read_uint(8)?;
                    if length > SSIZE_MAX {
                        return raised(
                            "OverflowError",
                            format!("FRAME length exceeds system's maximum of {SSIZE_MAX} bytes"),
                        );
                    }
                    let length = usize::try_from(length).unwrap_or(usize::MAX);
                    self.read(length)?;
                    self.index -= length;
                }
                0x93 => {
                    let name = self.pop()?;
                    let module = self.pop()?;
                    let (Value::Str(module), Value::Str(name)) = (&module, &name) else {
                        return unpickling("STACK_GLOBAL requires str");
                    };
                    let global = self.find_class(&module.text, &name.text)?;
                    self.stack.push(global);
                }
                b'c' => {
                    let module = self.read_line()?.to_vec();
                    if module.len() < 2 {
                        return unpickling("pickle data was truncated");
                    }
                    let module = decode_utf8(&module[..module.len() - 1])?;
                    let name = self.read_line()?.to_vec();
                    if name.len() < 2 {
                        return unpickling("pickle data was truncated");
                    }
                    let name = decode_utf8(&name[..name.len() - 1])?;
                    let global = self.find_class(&module, &name)?;
                    self.stack.push(global);
                }
                b'R' => {
                    let args = self.pop()?;
                    let callable = self.pop()?;
                    let result = call(&callable, &args)?;
                    let result = self.shared_utc(result);
                    self.stack.push(result);
                }
                b'b' => {
                    if self.stack.len() < 2 || self.stack.len() - 2 < self.fence() {
                        return self.underflow();
                    }
                    let state = self.pop()?;
                    let index = self.stack.len() - 1;
                    let instance = self.stack[index].clone();
                    self.stack[index] = build(&instance, &state)?;
                }
                b'P' => {
                    self.read_line()?;
                    return unpickling(
                        "A load persistent id instruction was encountered, but no \
                         persistent_load function was specified.",
                    );
                }
                b'Q' => {
                    self.pop()?;
                    return unpickling(
                        "A load persistent id instruction was encountered, but no \
                         persistent_load function was specified.",
                    );
                }
                0x82..=0x84 => {
                    let size = [1, 2, 4][usize::from(op - 0x82)];
                    let raw = self.read_uint(size)?;
                    let code = if size == 4 {
                        i64::from(raw as u32 as i32)
                    } else {
                        raw as i64
                    };
                    if code <= 0 {
                        return unpickling("EXT specifies code <= 0");
                    }
                    return raised("ValueError", format!("unregistered extension code {code}"));
                }
                0x97 => {
                    return unpickling(
                        "pickle stream refers to out-of-band data but no *buffers* argument \
                         was given",
                    );
                }
                b'F'
                | b'I'
                | b'L'
                | b'S'
                | b'T'
                | b'U'
                | b'V'
                | b'g'
                | b'p'
                | b'i'
                | b'o'
                | 0x81
                | 0x8f..=0x92
                | 0x96
                | 0x98 => {
                    return unsupported(format!("the pickle opcode 0x{op:02x}"));
                }
                _ => {
                    return unpickling(
                        if (0x20..=0x7e).contains(&op) && op != b'\'' && op != b'\\' {
                            format!("invalid load key, '{}'.", char::from(op))
                        } else {
                            format!("invalid load key, '\\x{op:02x}'.")
                        },
                    );
                }
            }
        }
    }
}

/// `REDUCE`: calls a known callable with the checks of its constructor.
fn call(callable: &Value, args: &Value) -> Result<Value, PickleError> {
    let Value::Tuple(arguments) = args else {
        return raised("TypeError", "argument list must be a tuple");
    };
    let items = &arguments.items;
    let class = match callable {
        Value::Global(g) => Rc::clone(g),
        Value::Method(m) if m.name == "_unpickle" => return unpickle_zone(&m.class, items),
        Value::Method(_) | Value::Dtype(_) | Value::Zone(_) | Value::Enum(_) => {
            return unsupported(format!("a call of a {}", callable.tp_name()));
        }
        other => {
            return raised(
                "TypeError",
                format!("'{}' object is not callable", other.tp_name()),
            );
        }
    };
    let Some(kind) = known(&class.module, &class.name) else {
        return unsupported(format!("a call of {}.{}", class.module, class.name));
    };
    match kind {
        Known::Getattr => match items.as_slice() {
            [Value::Global(target), Value::Str(name)]
                if known(&target.module, &target.name) == Some(Known::ZoneKey)
                    && name.text == "_unpickle" =>
            {
                Ok(Value::Method(Rc::new(MethodObj {
                    class: Rc::clone(target),
                    name: name.text.clone(),
                })))
            }
            _ => unsupported("getattr of other objects than Timezone._unpickle"),
        },
        Known::DateTime(DateTimeForm::Pendulum) => pendulum_datetime(&class, items),
        Known::DateTime(DateTimeForm::Stdlib) => stdlib_datetime(&class, items),
        Known::Delta => delta(&class, items),
        Known::Fixed => fixed_zone(items),
        Known::StdZone => std_zone(items),
        Known::Dtype => match items.as_slice() {
            [Value::Str(code), Value::Bool(false), Value::Bool(true)] if code.text == "f8" => {
                Ok(Value::Dtype(Rc::new(DtypeObj {
                    code: code.text.clone(),
                    built: std::cell::Cell::new(false),
                })))
            }
            _ => unsupported("a dtype other than float64"),
        },
        Known::Scalar => match items.as_slice() {
            [Value::Dtype(dtype), Value::Bytes(data)] if dtype.built.get() && data.len() == 8 => {
                let bytes = eight_bytes(data)?;
                Ok(Value::Float64(Rc::new(f64::from_le_bytes(bytes))))
            }
            _ => unsupported("a numpy scalar other than float64"),
        },
        Known::Object => raised(
            "TypeError",
            "'_DatabaseTimeWindowUnbound' object is not callable",
        ),
        Known::ZoneKey => unsupported(format!("a call of {}.{}", class.module, class.name)),
    }
}

/// `ZoneInfo._unpickle(key, from_cache)`: `cls(key)` or `cls.no_cache(key)`.
fn unpickle_zone(class: &Rc<Global>, items: &[Value]) -> Result<Value, PickleError> {
    let [key, from_cache] = items else {
        return unsupported("Timezone._unpickle with other than two arguments");
    };
    let Value::Str(text) = key else {
        return unsupported("a zone key that is no str");
    };
    if !matches!(from_cache, Value::Bool(_) | Value::Int(_)) {
        return unsupported("a from_cache flag that is no int");
    }
    let zone_class = if class.module == "zoneinfo" {
        eos_time::tz::ZoneClass::Stdlib
    } else {
        eos_time::tz::ZoneClass::Pendulum
    };
    // `_unpickle` calls the C constructor of `ZoneInfo`, not the `__new__` of pendulum
    // that turns `ZoneInfoNotFoundError` into `InvalidTimezone`.
    let _ = zone_class;
    if let Err(error) = eos_time::tz::zone(&text.text, eos_time::tz::ZoneClass::Stdlib) {
        return Err(PickleError::from(error));
    }
    Ok(Value::Zone(Rc::new(ZoneObj::Key {
        class: Rc::clone(class),
        key: key.clone(),
        from_cache: from_cache.clone(),
    })))
}

/// `DateTime(year, month, day, hour, minute, second, microsecond, tzinfo)`.
fn pendulum_datetime(class: &Rc<Global>, items: &[Value]) -> Result<Value, PickleError> {
    if items.len() != 8 {
        return unsupported("a pendulum DateTime with other than 8 arguments");
    }
    let mut fields = [0_i64; 7];
    for (field, item) in fields.iter_mut().zip(items) {
        let Some(value) = small_int(item) else {
            return unsupported("a date-time field that is no int");
        };
        *field = value;
    }
    let tz = &items[7];
    let [y, mo, d, h, mi, s, us] = fields;
    eos_time::datetime::Naive::new(y, mo, d, h, mi, s, us).map_err(PickleError::from)?;
    check_tzinfo(tz)?;
    Ok(Value::DateTime(Rc::new(DateTimeObj {
        class: Rc::clone(class),
        form: DateTimeForm::Pendulum,
        fields,
        fold: 0,
        tz: tz.clone(),
    })))
}

/// The `TypeError` of a tzinfo that is no zone.
fn check_tzinfo(tz: &Value) -> Result<(), PickleError> {
    match tz {
        Value::None | Value::Zone(_) => Ok(()),
        Value::Global(_) | Value::Method(_) | Value::Dtype(_) => {
            unsupported("a tzinfo that is a class or function")
        }
        other => raised(
            "TypeError",
            format!(
                "tzinfo argument must be None or of a tzinfo subclass, not type '{}'",
                other.type_name()
            ),
        ),
    }
}

/// `datetime(state_bytes[, tzinfo])`, the fast path of `datetime_new` for a state.
fn stdlib_datetime(class: &Rc<Global>, items: &[Value]) -> Result<Value, PickleError> {
    let (state, tz) = match items {
        [Value::Bytes(state)] => (state, Value::None),
        [Value::Bytes(state), tz] => (state, tz.clone()),
        _ => return unsupported("a datetime of other arguments than its state"),
    };
    if state.len() != 10 || !(1..=12).contains(&(state[2] & 0x7f)) {
        return unsupported("a datetime state of another form");
    }
    if !matches!(tz, Value::None | Value::Zone(_)) {
        return raised("TypeError", "bad tzinfo state arg");
    }
    let fields = [
        (i64::from(state[0]) << 8) | i64::from(state[1]),
        i64::from(state[2] & 0x7f),
        i64::from(state[3]),
        i64::from(state[4]),
        i64::from(state[5]),
        i64::from(state[6]),
        (i64::from(state[7]) << 16) | (i64::from(state[8]) << 8) | i64::from(state[9]),
    ];
    let [y, mo, d, h, mi, s, us] = fields;
    if eos_time::datetime::Naive::new(y, mo, d, h, mi, s, us).is_err() {
        return unsupported("a datetime state with fields out of range");
    }
    Ok(Value::DateTime(Rc::new(DateTimeObj {
        class: Rc::clone(class),
        form: DateTimeForm::Stdlib,
        fields,
        fold: u8::from(state[2] & 0x80 != 0),
        tz,
    })))
}

/// `timedelta(days, seconds, microseconds)` and `Duration(days, seconds, microseconds)`.
fn delta(class: &Rc<Global>, items: &[Value]) -> Result<Value, PickleError> {
    let [days, seconds, microseconds] = items else {
        return unsupported("a timedelta with other than three arguments");
    };
    let (Some(days), Some(seconds), Some(microseconds)) =
        (small_int(days), small_int(seconds), small_int(microseconds))
    else {
        return unsupported("a timedelta argument that is no int");
    };
    use eos_time::timedelta::{Num, TimeDelta};
    let delta = TimeDelta::new(
        Num::Int(days),
        Num::Int(seconds),
        Num::Int(microseconds),
        Num::Int(0),
        Num::Int(0),
        Num::Int(0),
        Num::Int(0),
    )
    .map_err(PickleError::from)?;
    Ok(Value::Delta(Rc::new(DeltaObj {
        class: Rc::clone(class),
        days: delta.days(),
        seconds: delta.seconds(),
        microseconds: delta.microseconds(),
    })))
}

/// `FixedTimezone(offset, name)`, before the state of `BUILD`.
fn fixed_zone(items: &[Value]) -> Result<Value, PickleError> {
    let [offset, name] = items else {
        return unsupported("a FixedTimezone with other than two arguments");
    };
    let Some(seconds) = small_int(offset).filter(|_| matches!(offset, Value::Int(_))) else {
        return unsupported("a FixedTimezone offset that is no int");
    };
    let name = match name {
        Value::Str(text) if !text.text.is_empty() => name.clone(),
        Value::Str(_) | Value::None => {
            let eos_time::tz::Tz::Fixed(fixed) = eos_time::tz::fixed(seconds, None) else {
                return unsupported("a FixedTimezone name");
            };
            Value::str(&fixed.name)
        }
        _ => return unsupported("a FixedTimezone name that is no str"),
    };
    let utcoffset = delta(
        &Global::new("datetime", "timedelta"),
        &[Value::int(0), Value::int(seconds), Value::int(0)],
    )?;
    Ok(Value::Zone(Rc::new(ZoneObj::Fixed {
        offset: offset.clone(),
        name,
        utcoffset,
    })))
}

/// `timezone(offset[, name])`.
fn std_zone(items: &[Value]) -> Result<Value, PickleError> {
    let (offset, name) = match items {
        [offset] => (offset, None),
        [offset, Value::Str(_)] => (offset, Some(items[1].clone())),
        _ => return unsupported("a timezone of other arguments"),
    };
    let Value::Delta(delta) = offset else {
        return unsupported("a timezone offset that is no timedelta");
    };
    let micros = (delta.days * 86_400 + delta.seconds) * 1_000_000 + delta.microseconds;
    if micros.abs() >= 86_400 * 1_000_000 {
        return unsupported("a timezone offset of a day or more");
    }
    Ok(Value::Zone(Rc::new(ZoneObj::Std {
        offset: offset.clone(),
        name,
    })))
}

/// `BUILD`: the states CPython writes for a `FixedTimezone` and the `float64` dtype.
fn build(instance: &Value, state: &Value) -> Result<Value, PickleError> {
    match instance {
        Value::Zone(zone) => {
            let ZoneObj::Fixed {
                offset,
                name,
                utcoffset,
            } = zone.as_ref()
            else {
                return unsupported("a state of a zone other than FixedTimezone");
            };
            let Value::Dict(dict) = state else {
                return unsupported("a FixedTimezone state that is no dict");
            };
            let items = dict.items.borrow();
            let [(k1, new_name), (k2, new_offset), (k3, new_utcoffset)] = items.as_slice() else {
                return unsupported("a FixedTimezone state of other entries");
            };
            let keys = [k1, k2, k3].map(|k| k.as_str().map(str::to_owned));
            let same_offset =
                small_int(new_offset) == small_int(offset) && matches!(new_offset, Value::Int(_));
            let same_name = new_name.as_str() == name.as_str();
            let same_utcoffset = match (new_utcoffset, utcoffset) {
                (Value::Delta(a), Value::Delta(b)) => {
                    a.class.module == "datetime"
                        && a.class.name == "timedelta"
                        && (a.days, a.seconds, a.microseconds)
                            == (b.days, b.seconds, b.microseconds)
                }
                _ => false,
            };
            if keys
                != [
                    Some("_name".to_owned()),
                    Some("_offset".to_owned()),
                    Some("_utcoffset".to_owned()),
                ]
                || !same_offset
                || !same_name
                || !same_utcoffset
            {
                return unsupported("a FixedTimezone state of other values");
            }
            Ok(Value::Zone(Rc::new(ZoneObj::Fixed {
                offset: new_offset.clone(),
                name: new_name.clone(),
                utcoffset: new_utcoffset.clone(),
            })))
        }
        Value::Dtype(dtype) => {
            let expected = |items: &[Value]| -> bool {
                matches!(
                    items,
                    [
                        Value::Int(PyInt::Small(3)),
                        Value::Str(order),
                        Value::None,
                        Value::None,
                        Value::None,
                        Value::Int(PyInt::Small(-1)),
                        Value::Int(PyInt::Small(-1)),
                        Value::Int(PyInt::Small(0)),
                    ] if order.text == "<"
                )
            };
            match state {
                Value::Tuple(t) if expected(&t.items) => {
                    dtype.built.set(true);
                    Ok(instance.clone())
                }
                _ => unsupported("a dtype state of another form"),
            }
        }
        _ => unsupported(format!("a state of a {}", instance.tp_name())),
    }
}
