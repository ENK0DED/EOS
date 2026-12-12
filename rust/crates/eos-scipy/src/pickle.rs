//! The pickle reader of `gridinterpolator::load_grid_interpolator`.
//!
//! The reference reads the table with a `pickle.Unpickler` whose `find_class` only lets
//! through scipy's `RegularGridInterpolator` (replaced by a stand-in), scipy's `asarray`
//! and the three names numpy arrays are rebuilt with. This is that unpickler (CPython
//! 3.13 `Modules/_pickle.c`) for the opcodes of the binary protocols, with the checks of
//! `numpy._core.multiarray._reconstruct`, `numpy.dtype`, `ndarray.__setstate__` and
//! `dtype.__setstate__` (numpy 2.4 `multiarray/methods.c`, `descriptor.c`, `ctors.c`).
//!
//! It builds no Python objects. The values are [`Node`]s in one arena that the stack, the
//! memo and the containers name by index: a container that holds itself is a cycle of
//! indices, and dropping the arena frees everything. Strings, bytes and the data of
//! arrays stay slices of the input, and an array is converted to doubles only when the
//! loader asks for it, so the memory is linear in the length of the input. The data of an
//! array that is a string (the Latin-1 text of a Python 2 pickle) is encoded once per
//! string and shared by every array that names it. Nothing here recurses: nested
//! containers of any depth are read.
//!
//! [`load`] behaves like Python reading from `io.BytesIO` (the recorder passes one):
//! the unpickler keeps the bytes of its last read as a buffer, a frame is read whole and
//! rewound, and a read that needs more than the buffer holds drops the rest of the buffer
//! and reads from the file.
//!
//! [`load_file`] reads a file opened by its path (`open(path, "rb")`, a `BufferedReader`).
//! There the unpickler fills its buffer with `peek` where the file's buffer holds what it
//! needs, skips what it used before it reads again, and so reads on without a gap; where
//! `peek` gives less (a frame longer than what is left in the file's buffer, whose size is
//! `st_blksize`), it reads as from `BytesIO`. [`load_file`] refuses with
//! [`PickleError::Unsupported`] by two rules, each the requested count against the bytes
//! available; a refusal means Python's outcome may differ, not that it does for this file:
//!
//! - An argument (`read`) or a line (`read_line`) that the buffer holds only in part: the
//!   buffer is a frame that ends before what is asked (a malformed pickle), and Python's
//!   outcome depends on the size of the file's buffer. The bytes of a bytes object
//!   (`read_into`, `BINBYTES` and `BYTEARRAY8`) are joined across the end of a frame in
//!   both and read on.
//! - A count of at least `PREFETCH` (131072) bytes that is more than the file still holds,
//!   in `read` and `read_into`: Python allocates the count first (`BufferedReader.read`,
//!   or the bytes object `readinto` fills), so it raises `MemoryError` or `OverflowError`
//!   where that fails and reads short where it succeeds, depending on the machine.
//!   `read_line` asks no count.
//!
//! Everywhere else both give the outcome of `BytesIO`.
//!
//! What it does not read ends with [`PickleError::Unsupported`], a typed error that is
//! not an exception of the reference: `READONLY_BUFFER` (0x98); `BINSTRING`,
//! `SHORT_BINSTRING` and `OBJ` of protocol 1; the opcodes of protocol 0 with a text
//! argument or an older form apart from `GLOBAL` and `PERSID` (`FLOAT`, `INT`, `LONG`,
//! `STRING`, `UNICODE`, `DICT`, `GET`, `INST`, `LIST`, `PUT`; protocol 1 writes a bool as
//! `INT` and a wide int as `LONG`); calls and states of other forms than numpy writes,
//! dtypes other than numbers. Python's unpickler goes on there (mostly into
//! another exception). An allocation that fails in Python for a size the data does not
//! hold (`MemoryError`) is not reproduced: a length beyond the data is
//! `pickle data was truncated` here.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

use crate::openblas::Extended;

/// `PY_SSIZE_T_MAX`: the largest size of a Python object.
const SSIZE_MAX: u64 = i64::MAX.unsigned_abs();
/// `PREFETCH` of `_pickle.c`: reads shorter than this try `peek` first.
const PREFETCH: usize = 8192 * 16;
/// `NPY_MAXDIMS` of numpy 2.
const MAX_DIMENSIONS: usize = 64;

/// An error of reading a pickle: an exception of Python's unpickler, of numpy or of
/// `find_class` of the reference, or [`PickleError::Unsupported`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickleError {
    /// `pickle.UnpicklingError` of `find_class` of the reference: a name it does not let
    /// through.
    UnexpectedObject {
        /// The module of the name.
        module: String,
        /// The name in the module.
        name: String,
    },
    /// `EOFError: Ran out of input`: the data ends where an opcode should follow.
    RanOutOfInput,
    /// `pickle.UnpicklingError: pickle data was truncated`: the data ends inside an
    /// opcode's argument or inside a frame.
    Truncated,
    /// `pickle.UnpicklingError: invalid load key`: a byte that is no opcode.
    InvalidLoadKey(u8),
    /// `pickle.UnpicklingError: unpickling stack underflow`.
    StackUnderflow,
    /// `pickle.UnpicklingError: unexpected MARK found`: an opcode needs an object and
    /// finds a mark.
    UnexpectedMark,
    /// `pickle.UnpicklingError: could not find MARK`.
    NoMark,
    /// `pickle.UnpicklingError: Memo value not found at index ...`.
    MemoMissing(usize),
    /// `ValueError: unsupported pickle protocol: ...`.
    Protocol(u8),
    /// `ValueError: buffer size does not match array size` of `ndarray.__setstate__`.
    BufferSize,
    /// Another exception of Python's unpickler or of numpy, with its class and message.
    Raised {
        /// The name of the Python exception class.
        class_name: &'static str,
        /// The message of the exception.
        message: String,
    },
    /// Something Python's unpickler reads and this one does not. Not an exception of the
    /// reference; its class name is `NotImplementedError`.
    Unsupported(String),
}

impl fmt::Display for PickleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedObject { module, name } => {
                write!(f, "Unexpected object {module}.{name} in grid interpolator.")
            }
            Self::RanOutOfInput => f.write_str("Ran out of input"),
            Self::Truncated => f.write_str("pickle data was truncated"),
            Self::InvalidLoadKey(key) => {
                if (0x20..=0x7e).contains(key) && *key != b'\'' && *key != b'\\' {
                    write!(f, "invalid load key, '{}'.", char::from(*key))
                } else {
                    write!(f, "invalid load key, '\\x{key:02x}'.")
                }
            }
            Self::StackUnderflow => f.write_str("unpickling stack underflow"),
            Self::UnexpectedMark => f.write_str("unexpected MARK found"),
            Self::NoMark => f.write_str("could not find MARK"),
            Self::MemoMissing(index) => write!(f, "Memo value not found at index {index}"),
            Self::Protocol(protocol) => write!(f, "unsupported pickle protocol: {protocol}"),
            Self::BufferSize => f.write_str("buffer size does not match array size"),
            Self::Raised { message, .. } => f.write_str(message),
            Self::Unsupported(what) => {
                write!(f, "Not ported: {what}. The reference goes on there.")
            }
        }
    }
}

impl PickleError {
    /// Returns the name of the Python exception class.
    pub(crate) fn class_name(&self) -> &'static str {
        match self {
            Self::RanOutOfInput => "EOFError",
            Self::Protocol(_) | Self::BufferSize => "ValueError",
            Self::Raised { class_name, .. } => class_name,
            Self::Unsupported(_) => "NotImplementedError",
            _ => "UnpicklingError",
        }
    }
}

/// Returns an exception of a class with a message.
pub(crate) fn raised<T>(
    class_name: &'static str,
    message: impl Into<String>,
) -> Result<T, PickleError> {
    Err(PickleError::Raised {
        class_name,
        message: message.into(),
    })
}

fn type_error<T>(message: impl Into<String>) -> Result<T, PickleError> {
    raised("TypeError", message)
}

fn value_error<T>(message: impl Into<String>) -> Result<T, PickleError> {
    raised("ValueError", message)
}

fn unpickling_error<T>(message: impl Into<String>) -> Result<T, PickleError> {
    raised("UnpicklingError", message)
}

/// Returns an error for something that is not ported.
pub(crate) fn unsupported<T>(what: impl Into<String>) -> Result<T, PickleError> {
    Err(PickleError::Unsupported(what.into()))
}

/// The index of a value in the arena.
pub(crate) type Id = usize;

const NONE: Id = 0;
const FALSE: Id = 1;
const TRUE: Id = 2;

/// A name `find_class` lets through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Global {
    /// `scipy.interpolate...RegularGridInterpolator`: the stand-in class.
    Interpolator,
    /// `scipy...asarray`, which scipy stores on the interpolator: `numpy.asarray`.
    Asarray,
    /// `numpy._core.multiarray._reconstruct` (or `numpy.core.multiarray`).
    Reconstruct,
    /// `numpy.ndarray`.
    Ndarray,
    /// `numpy.dtype`.
    Dtype,
}

impl Global {
    /// Returns whether the object is a class.
    fn is_type(self) -> bool {
        matches!(self, Self::Interpolator | Self::Ndarray | Self::Dtype)
    }

    /// Returns `tp_name` of a class.
    fn class_name(self) -> &'static str {
        match self {
            Self::Interpolator => "_PickledRegularGridInterpolator",
            Self::Ndarray => "numpy.ndarray",
            Self::Dtype => "numpy.dtype",
            Self::Asarray | Self::Reconstruct => "builtin_function_or_method",
        }
    }
}

/// The dtype of a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Bool,
    I1,
    I2,
    I4,
    I8,
    U1,
    U2,
    U4,
    U8,
    F2,
    F4,
    F8,
    /// The x87 long double in 16 bytes.
    F16,
    C8,
    C16,
    C32,
}

impl Kind {
    /// Returns the bytes of an element.
    fn item_size(self) -> usize {
        match self {
            Self::Bool | Self::I1 | Self::U1 => 1,
            Self::I2 | Self::U2 | Self::F2 => 2,
            Self::I4 | Self::U4 | Self::F4 => 4,
            Self::I8 | Self::U8 | Self::F8 | Self::C8 => 8,
            Self::F16 | Self::C16 => 16,
            Self::C32 => 32,
        }
    }

    /// Returns whether the dtype is one of integers (`PyArray_ISINTEGER`: not `bool`).
    fn is_integer(self) -> bool {
        matches!(
            self,
            Self::I1 | Self::I2 | Self::I4 | Self::I8 | Self::U1 | Self::U2 | Self::U4 | Self::U8
        )
    }

    /// Returns whether an element is a complex number: two numbers of half the size.
    fn is_complex(self) -> bool {
        matches!(self, Self::C8 | Self::C16 | Self::C32)
    }

    /// Returns `tp_name` of the class of the dtype.
    fn class_name(self) -> &'static str {
        match self {
            Self::Bool => "numpy.dtypes.BoolDType",
            Self::I1 => "numpy.dtypes.Int8DType",
            Self::I2 => "numpy.dtypes.Int16DType",
            Self::I4 => "numpy.dtypes.Int32DType",
            Self::I8 => "numpy.dtypes.Int64DType",
            Self::U1 => "numpy.dtypes.UInt8DType",
            Self::U2 => "numpy.dtypes.UInt16DType",
            Self::U4 => "numpy.dtypes.UInt32DType",
            Self::U8 => "numpy.dtypes.UInt64DType",
            Self::F2 => "numpy.dtypes.Float16DType",
            Self::F4 => "numpy.dtypes.Float32DType",
            Self::F8 => "numpy.dtypes.Float64DType",
            Self::F16 => "numpy.dtypes.LongDoubleDType",
            Self::C8 => "numpy.dtypes.Complex64DType",
            Self::C16 => "numpy.dtypes.Complex128DType",
            Self::C32 => "numpy.dtypes.CLongDoubleDType",
        }
    }

    /// Returns the dtype of a type string and whether it is big-endian, `None` for a
    /// string that is not one of the numbers ported here.
    fn parse(code: &[u8]) -> Option<(Self, bool)> {
        let (big_endian, body) = match code {
            [b'>', body @ ..] => (true, body),
            [b'<' | b'=' | b'|', body @ ..] => (false, body),
            body => (false, body),
        };
        let prefixed = body.len() != code.len();
        let kind = match body {
            b"b1" | b"?" => Self::Bool,
            b"i1" | b"b" => Self::I1,
            b"i2" | b"h" => Self::I2,
            b"i4" | b"i" => Self::I4,
            b"i8" | b"l" => Self::I8,
            b"u1" | b"B" => Self::U1,
            b"u2" | b"H" => Self::U2,
            b"u4" | b"I" => Self::U4,
            b"u8" | b"L" => Self::U8,
            b"f2" | b"e" => Self::F2,
            b"f4" | b"f" => Self::F4,
            b"f8" | b"d" => Self::F8,
            b"f16" | b"g" => Self::F16,
            b"c8" | b"F" => Self::C8,
            b"c16" | b"D" => Self::C16,
            b"c32" | b"G" => Self::C32,
            _ if prefixed => return None,
            b"bool" => Self::Bool,
            b"int8" => Self::I1,
            b"int16" => Self::I2,
            b"int32" => Self::I4,
            b"int64" => Self::I8,
            b"uint8" => Self::U1,
            b"uint16" => Self::U2,
            b"uint32" => Self::U4,
            b"uint64" => Self::U8,
            b"float16" => Self::F2,
            b"float32" => Self::F4,
            b"float64" => Self::F8,
            b"longdouble" => Self::F16,
            b"complex64" => Self::C8,
            b"complex128" => Self::C16,
            b"clongdouble" => Self::C32,
            _ => return None,
        };
        Some((kind, big_endian))
    }
}

/// A numpy dtype as it is pickled: `numpy.dtype(code, False, True)` and its byte order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PickledDtype {
    kind: Kind,
    big_endian: bool,
    /// Whether `numpy.dtype` made a copy. Without one the object is numpy's own dtype of
    /// that code, and a state changes it for the whole process.
    copied: bool,
}

/// The byte order of the data of an array.
#[derive(Debug, Clone, Copy)]
enum ByteOrder {
    /// Big-endian. `ndarray.__setstate__` swaps such data at once and gives the array
    /// numpy's own dtype: what happens to the pickled dtype later does not reach it.
    Big,
    /// The order of the dtype with this index, which the array shares: a state that the
    /// dtype gets later changes how the data is read.
    Of(Id),
}

/// The bytes of the state of an array.
#[derive(Debug)]
enum ArrayData<'a> {
    /// Bytes of the input.
    Borrowed(&'a [u8]),
    /// The Latin-1 encoding of a string of the input, shared by every array whose state
    /// names that string.
    Latin1(Rc<[u8]>),
}

impl ArrayData<'_> {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Borrowed(bytes) => bytes,
            Self::Latin1(bytes) => bytes,
        }
    }
}

/// A numpy array as it is pickled: the arguments of `_reconstruct` and the state of
/// `ndarray.__setstate__`.
#[derive(Debug)]
pub(crate) struct PickledArray<'a> {
    shape: Vec<usize>,
    kind: Kind,
    order: ByteOrder,
    fortran: bool,
    /// The bytes of the state, `None` for an array without a state.
    data: Option<ArrayData<'a>>,
}

impl PickledArray<'_> {
    /// Returns the shape.
    pub(crate) fn shape(&self) -> &[usize] {
        &self.shape
    }

    /// Returns the number of elements.
    pub(crate) fn len(&self) -> usize {
        // The state and `_reconstruct` checked that the product fits.
        self.shape.iter().product()
    }

    /// Returns whether the elements are complex numbers.
    pub(crate) fn is_complex(&self) -> bool {
        self.kind.is_complex()
    }
}

/// A value of the pickle.
#[derive(Debug)]
pub(crate) enum Node<'a> {
    None,
    Bool(bool),
    Int(i64),
    /// An integer of more than 64 bits: its two's complement, little-endian, without
    /// bytes that only repeat the sign.
    Long(&'a [u8]),
    Float(f64),
    /// A string as UTF-8, which may hold lone surrogates (`surrogatepass`).
    Str(&'a [u8]),
    Bytes(&'a [u8]),
    ByteArray(&'a [u8]),
    Tuple(Vec<Id>),
    List(Vec<Id>),
    /// The items in the order they were set. Keys that are equal are not merged: the
    /// loader looks up strings from the end.
    Dict(Vec<(Id, Id)>),
    /// The elements as they were added, equal ones not merged.
    Set(Vec<Id>),
    /// Like [`Node::Set`].
    FrozenSet(Vec<Id>),
    Global(Global),
    /// An instance of the stand-in class with the state `__setstate__` got, if any.
    Instance(Option<Id>),
    Array(Box<PickledArray<'a>>),
    Dtype(PickledDtype),
}

/// Returns what `find_class` of the reference returns for a name.
fn find_class(module: &[u8], name: &[u8]) -> Result<Global, PickleError> {
    if module.starts_with(b"scipy.interpolate") && name == b"RegularGridInterpolator" {
        return Ok(Global::Interpolator);
    }
    if module.starts_with(b"scipy.") && name == b"asarray" {
        return Ok(Global::Asarray);
    }
    match (module, name) {
        (b"numpy._core.multiarray" | b"numpy.core.multiarray", b"_reconstruct") => {
            Ok(Global::Reconstruct)
        }
        (b"numpy", b"ndarray") => Ok(Global::Ndarray),
        (b"numpy", b"dtype") => Ok(Global::Dtype),
        _ => Err(PickleError::UnexpectedObject {
            module: escaped_text(module),
            name: escaped_text(name),
        }),
    }
}

/// Checks that bytes are UTF-8 as Python decodes it with `surrogatepass` (lone
/// surrogates pass), with the `UnicodeDecodeError` of CPython.
fn check_utf8(bytes: &[u8], surrogates: bool) -> Result<(), PickleError> {
    let mut start = 0;
    while let Err(error) = std::str::from_utf8(&bytes[start..]) {
        let position = start + error.valid_up_to();
        let rest = &bytes[position..];
        if surrogates && let [0xed, 0xa0..=0xbf, 0x80..=0xbf, ..] = rest {
            start = position + 3;
            continue;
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
        return raised(
            "UnicodeDecodeError",
            format!("'utf-8' codec can't decode {place}: {reason}"),
        );
    }
    Ok(())
}

/// Returns the code points of a string of UTF-8 with lone surrogates.
fn code_points(text: &[u8]) -> impl Iterator<Item = u32> + '_ {
    let mut position = 0;
    std::iter::from_fn(move || {
        let lead = *text.get(position)?;
        let (length, mut value) = match lead {
            0x00..=0x7f => (1, u32::from(lead)),
            0x80..=0xdf => (2, u32::from(lead & 0x1f)),
            0xe0..=0xef => (3, u32::from(lead & 0x0f)),
            0xf0..=0xff => (4, u32::from(lead & 0x07)),
        };
        for &byte in text.get(position + 1..position + length).unwrap_or(&[]) {
            value = (value << 6) | u32::from(byte & 0x3f);
        }
        position += length;
        Some(value)
    })
}

/// Returns a string of UTF-8 with lone surrogates (`surrogatepass`) as Rust text.
///
/// A Rust string cannot hold a lone surrogate, which Python's text of an error keeps: each
/// one is written as its escape `\u` and four lowercase hex digits (`\ud810` for
/// `chr(0xd810)`), as `ascii()` would show it. A string that holds that escape itself
/// reads the same; every other code point is kept.
pub(crate) fn escaped_text(text: &[u8]) -> String {
    let mut escaped = String::with_capacity(text.len());
    for code in code_points(text) {
        match char::from_u32(code) {
            Some(character) => escaped.push(character),
            None => escaped.push_str(&format!("\\u{code:04x}")),
        }
    }
    escaped
}

/// Returns the two's complement of an integer without the bytes that only repeat its
/// sign.
fn canonical_long(mut bytes: &[u8]) -> &[u8] {
    while let [rest @ .., previous, last] = bytes {
        let repeats = match last {
            0x00 => previous & 0x80 == 0,
            0xff => previous & 0x80 != 0,
            _ => false,
        };
        if !repeats {
            break;
        }
        bytes = &bytes[..=rest.len()];
    }
    bytes
}

/// Returns an integer of at most 16 bytes of two's complement.
pub(crate) fn long_to_i128(bytes: &[u8]) -> Option<i128> {
    if bytes.len() > 16 {
        return None;
    }
    let negative = bytes.last().is_some_and(|byte| byte & 0x80 != 0);
    let mut buffer = [if negative { 0xff } else { 0 }; 16];
    buffer[..bytes.len()].copy_from_slice(bytes);
    Some(i128::from_le_bytes(buffer))
}

/// `sys.int_info.default_max_str_digits`: Python converts no integer of more decimal
/// digits to a string.
const MAX_STR_DIGITS: usize = 4300;

/// Returns the magnitude of an integer of two's complement, little-endian, and whether it
/// is negative.
fn long_magnitude(bytes: &[u8]) -> (Vec<u8>, bool) {
    let negative = bytes.last().is_some_and(|byte| byte & 0x80 != 0);
    let mut magnitude = bytes.to_vec();
    if negative {
        let mut carry = true;
        for byte in &mut magnitude {
            let (value, overflow) = (!*byte).overflowing_add(u8::from(carry));
            *byte = value;
            carry = overflow;
        }
    }
    (magnitude, negative)
}

/// Returns `str(integer)` of an integer given as two's complement, with the `ValueError`
/// of Python for more than 4300 decimal digits.
pub(crate) fn long_to_decimal(bytes: &[u8]) -> Result<String, PickleError> {
    let too_long = || {
        value_error(format!(
            "Exceeds the limit ({MAX_STR_DIGITS} digits) for integer string conversion; use \
             sys.set_int_max_str_digits() to increase the limit"
        ))
    };
    let bytes = canonical_long(bytes);
    // A canonical integer of more bytes is at least 2^14391 in magnitude: 4333 digits.
    if bytes.len() > 1800 {
        return too_long();
    }
    let (magnitude, negative) = long_magnitude(bytes);
    let mut limbs: Vec<u32> = magnitude
        .chunks(4)
        .map(|chunk| {
            let mut buffer = [0; 4];
            buffer[..chunk.len()].copy_from_slice(chunk);
            u32::from_le_bytes(buffer)
        })
        .collect();
    // Groups of nine digits, the lowest first.
    let mut groups = Vec::new();
    loop {
        while limbs.last() == Some(&0) {
            limbs.pop();
        }
        if limbs.is_empty() {
            break;
        }
        let mut remainder = 0_u64;
        for limb in limbs.iter_mut().rev() {
            let value = (remainder << 32) | u64::from(*limb);
            *limb = u32::try_from(value / 1_000_000_000).expect("below 2^32");
            remainder = value % 1_000_000_000;
        }
        groups.push(remainder);
    }
    let mut digits = match groups.pop() {
        Some(top) => top.to_string(),
        None => "0".to_owned(),
    };
    for group in groups.iter().rev() {
        digits.push_str(&format!("{group:09}"));
    }
    if digits.len() > MAX_STR_DIGITS {
        return too_long();
    }
    Ok(if negative {
        format!("-{digits}")
    } else {
        digits
    })
}

/// Returns `float(integer)` of an integer given as two's complement: rounded to the
/// nearest double, ties to even. `None` is Python's `OverflowError`.
pub(crate) fn long_to_f64(bytes: &[u8]) -> Option<f64> {
    let (magnitude, negative) = long_magnitude(bytes);
    let Some(top) = magnitude.iter().rposition(|&byte| byte != 0) else {
        return Some(0.0);
    };
    let bits = top * 8 + 8 - magnitude[top].leading_zeros() as usize;
    // The largest double has 1024 bits.
    if bits > 1100 {
        return None;
    }
    // The 64 bits from the leading one on, and whether a lower bit is set.
    let bit = |index: usize| magnitude[index / 8] >> (index % 8) & 1;
    let shift = bits.saturating_sub(64);
    let mut mantissa = 0_u64;
    for index in (shift..bits).rev() {
        mantissa = (mantissa << 1) | u64::from(bit(index));
    }
    mantissa <<= 64 - (bits - shift);
    let sticky = (0..shift).any(|index| bit(index) != 0);
    let exponent = i32::try_from(bits).ok()? - 64;
    let value = Extended::from_parts(mantissa | u64::from(sticky), exponent).to_f64();
    if value.is_infinite() {
        return None;
    }
    Some(if negative { -value } else { value })
}

/// Returns the double of an IEEE half.
fn half_to_f64(bits: u16) -> f64 {
    let sign = u64::from(bits >> 15) << 63;
    let exponent = u64::from((bits >> 10) & 0x1f);
    let fraction = u64::from(bits & 0x3ff);
    match exponent {
        // Subnormal: fraction * 2^-24.
        0 => {
            let magnitude = f64::from(bits & 0x3ff) * f64::from_bits((1023 - 24) << 52);
            f64::from_bits(magnitude.to_bits() | sign)
        }
        31 => f64::from_bits(sign | (0x7ff << 52) | (fraction << 42)),
        _ => f64::from_bits(sign | ((exponent + 1023 - 15) << 52) | (fraction << 42)),
    }
}

/// Returns the double numpy converts an x87 long double to (16 bytes, little-endian):
/// rounded to nearest, ties to even. A pattern whose integer bit is not set is no number
/// and gives NaN; one with the exponent 0 is below every double and gives zero.
fn long_double_to_f64(bytes: &[u8; 16]) -> f64 {
    let mantissa = u64::from_le_bytes(bytes[..8].try_into().expect("8 bytes"));
    let head = u16::from_le_bytes([bytes[8], bytes[9]]);
    let exponent = i32::from(head & 0x7fff);
    let magnitude = if exponent == 0 {
        0.0
    } else if mantissa >> 63 == 0 {
        f64::NAN
    } else if exponent == 0x7fff {
        if mantissa == 1 << 63 {
            f64::INFINITY
        } else {
            f64::NAN
        }
    } else {
        Extended::from_parts(mantissa, exponent - 16383 - 63).to_f64()
    };
    if head & 0x8000 == 0 {
        magnitude
    } else {
        -magnitude
    }
}

/// Returns the element of an array as a double (`astype(float)`): of a complex number the
/// real part. `element` holds the bytes in little-endian order.
fn element_to_f64(kind: Kind, element: &[u8]) -> f64 {
    // Integers above 2^53 round to the nearest double, as numpy converts them.
    #[allow(clippy::cast_precision_loss)]
    match kind {
        Kind::Bool => f64::from(u8::from(element[0] != 0)),
        Kind::I1 => f64::from(i8::from_le_bytes([element[0]])),
        Kind::U1 => f64::from(element[0]),
        Kind::I2 => f64::from(i16::from_le_bytes([element[0], element[1]])),
        Kind::U2 => f64::from(u16::from_le_bytes([element[0], element[1]])),
        Kind::F2 => half_to_f64(u16::from_le_bytes([element[0], element[1]])),
        Kind::I4 => f64::from(i32::from_le_bytes(element.try_into().expect("4 bytes"))),
        Kind::U4 => f64::from(u32::from_le_bytes(element.try_into().expect("4 bytes"))),
        Kind::F4 | Kind::C8 => f64::from(f32::from_le_bytes(
            element[..4].try_into().expect("4 bytes"),
        )),
        Kind::I8 => i64::from_le_bytes(element.try_into().expect("8 bytes")) as f64,
        Kind::U8 => u64::from_le_bytes(element.try_into().expect("8 bytes")) as f64,
        Kind::F8 | Kind::C16 => f64::from_le_bytes(element[..8].try_into().expect("8 bytes")),
        Kind::F16 | Kind::C32 => long_double_to_f64(element[..16].try_into().expect("16 bytes")),
    }
}

/// Returns the value of an element of an array of integers. `element` holds the bytes in
/// little-endian order.
fn element_to_i128(kind: Kind, element: &[u8]) -> i128 {
    let mut buffer = [0; 16];
    buffer[..element.len()].copy_from_slice(element);
    let unsigned = i128::from_le_bytes(buffer);
    let bits = 8 * element.len();
    let signed = matches!(kind, Kind::I1 | Kind::I2 | Kind::I4 | Kind::I8);
    if signed && element.last().is_some_and(|byte| byte & 0x80 != 0) {
        unsigned - (1_i128 << bits)
    } else {
        unsigned
    }
}

/// Returns whether an element of an array is not zero (`bool(array)` of one element).
/// `element` holds the bytes in little-endian order.
fn element_is_true(kind: Kind, element: &[u8]) -> bool {
    let part = |bytes: &[u8]| match bytes.len() {
        // Zero has the exponent 0 and no mantissa; the padding does not count.
        16 => bytes[..8].iter().any(|&byte| byte != 0) || bytes[8] != 0 || bytes[9] & 0x7f != 0,
        _ => {
            let (last, rest) = bytes.split_last().expect("an element has bytes");
            rest.iter().any(|&byte| byte != 0) || last & 0x7f != 0
        }
    };
    match kind {
        Kind::F2 | Kind::F4 | Kind::F8 | Kind::F16 => part(element),
        Kind::C8 | Kind::C16 | Kind::C32 => {
            let (real, imaginary) = element.split_at(element.len() / 2);
            part(real) || part(imaginary)
        }
        _ => element.iter().any(|&byte| byte != 0),
    }
}

/// The values of a pickle and the object it leaves.
#[derive(Debug)]
pub(crate) struct Pickle<'a> {
    nodes: Vec<Node<'a>>,
    root: Id,
}

impl<'a> Pickle<'a> {
    /// Returns the object the pickle leaves.
    pub(crate) fn root(&self) -> Id {
        self.root
    }

    /// Returns a value.
    pub(crate) fn node(&self, id: Id) -> &Node<'a> {
        &self.nodes[id]
    }

    /// Returns `tp_name` of the type of a value, as error messages show it.
    pub(crate) fn type_name(&self, id: Id) -> &'static str {
        type_name(&self.nodes, id)
    }

    /// Returns the `AttributeError` of a value without an attribute.
    pub(crate) fn no_attribute(&self, id: Id, attribute: &str) -> PickleError {
        no_attribute(&self.nodes, id, attribute)
    }

    /// Returns the value of a key of a dict that is a string (`dict.get`): the last item
    /// with that key.
    pub(crate) fn get(&self, dict: Id, key: &str) -> Option<Id> {
        let Node::Dict(items) = &self.nodes[dict] else {
            return None;
        };
        items
            .iter()
            .rev()
            .find(|(name, _)| matches!(&self.nodes[*name], Node::Str(name) if *name == key.as_bytes()))
            .map(|&(_, value)| value)
    }

    /// Returns the elements of an array in the order of its data, each in little-endian
    /// order. `None` is an array without a state, whose elements numpy does not set.
    fn elements<'b>(
        &self,
        array: &'b PickledArray<'a>,
    ) -> Option<impl Iterator<Item = Cow<'b, [u8]>>> {
        elements(&self.nodes, array)
    }

    /// Returns the elements of an array as doubles in row-major order
    /// (`np.asarray(array, dtype=float)`).
    ///
    /// # Errors
    ///
    /// [`PickleError::Unsupported`] for an array without a state that has elements:
    /// numpy leaves them as they are in memory.
    pub(crate) fn array_values(&self, array: &PickledArray<'a>) -> Result<Vec<f64>, PickleError> {
        let count = array.len();
        let Some(elements) = self.elements(array) else {
            if count == 0 {
                return Ok(Vec::new());
            }
            return unsupported(
                "an array without a state that has elements (numpy leaves them uninitialised)",
            );
        };
        let stored: Vec<f64> = elements
            .map(|element| element_to_f64(array.kind, &element))
            .collect();
        let shape = &array.shape;
        if !array.fortran || shape.len() < 2 || count == 0 {
            return Ok(stored);
        }
        // Column-major data: element `index` in row-major order lies at the position
        // whose first index runs fastest.
        let mut values = Vec::with_capacity(count);
        let mut index = vec![0_usize; shape.len()];
        for _ in 0..count {
            let mut position = 0;
            let mut stride = 1;
            for (&at, &length) in index.iter().zip(shape) {
                position += at * stride;
                stride *= length;
            }
            values.push(stored[position]);
            for dimension in (0..shape.len()).rev() {
                index[dimension] += 1;
                if index[dimension] < shape[dimension] {
                    break;
                }
                index[dimension] = 0;
            }
        }
        Ok(values)
    }

    /// Returns whether Python takes a value for true (`if value:`).
    ///
    /// # Errors
    ///
    /// The `ValueError` of numpy for an array that does not have one element.
    pub(crate) fn is_true(&self, id: Id) -> Result<bool, PickleError> {
        Ok(match &self.nodes[id] {
            Node::None => false,
            Node::Bool(value) => *value,
            Node::Int(value) => *value != 0,
            Node::Float(value) => *value != 0.0,
            Node::Str(value) | Node::Bytes(value) | Node::ByteArray(value) => !value.is_empty(),
            Node::Tuple(items) | Node::List(items) | Node::Set(items) | Node::FrozenSet(items) => {
                !items.is_empty()
            }
            Node::Dict(items) => !items.is_empty(),
            Node::Long(_) | Node::Global(_) | Node::Instance(_) | Node::Dtype(_) => true,
            Node::Array(array) => match array.len() {
                0 => {
                    return value_error(
                        "The truth value of an empty array is ambiguous. Use `array.size > 0` \
                         to check that an array is not empty.",
                    );
                }
                1 => {
                    let Some(mut elements) = self.elements(array) else {
                        return unsupported(
                            "an array without a state that has elements (numpy leaves them \
                             uninitialised)",
                        );
                    };
                    let element = elements.next().expect("one element");
                    element_is_true(array.kind, &element)
                }
                _ => {
                    return value_error(
                        "The truth value of an array with more than one element is \
                         ambiguous. Use a.any() or a.all()",
                    );
                }
            },
        })
    }
}

/// Returns the elements of an array in the order of its data, each in little-endian
/// order. `None` is an array without a state, whose elements numpy does not set.
fn elements<'b>(
    nodes: &[Node<'_>],
    array: &'b PickledArray<'_>,
) -> Option<impl Iterator<Item = Cow<'b, [u8]>>> {
    let data = array.data.as_ref()?.bytes();
    let size = array.kind.item_size();
    // A complex number is two numbers: each is swapped on its own.
    let part = if array.kind.is_complex() {
        size / 2
    } else {
        size
    };
    let big_endian = match array.order {
        ByteOrder::Big => true,
        ByteOrder::Of(dtype) => matches!(&nodes[dtype], Node::Dtype(dtype) if dtype.big_endian),
    } && part > 1;
    Some(data.chunks_exact(size).map(move |element| {
        if big_endian {
            let mut swapped = element.to_vec();
            for number in swapped.chunks_exact_mut(part) {
                number.reverse();
            }
            Cow::Owned(swapped)
        } else {
            Cow::Borrowed(element)
        }
    }))
}

/// Returns `tp_name` of the type of a value.
fn type_name(nodes: &[Node<'_>], id: Id) -> &'static str {
    match &nodes[id] {
        Node::None => "NoneType",
        Node::Bool(_) => "bool",
        Node::Int(_) | Node::Long(_) => "int",
        Node::Float(_) => "float",
        Node::Str(_) => "str",
        Node::Bytes(_) => "bytes",
        Node::ByteArray(_) => "bytearray",
        Node::Tuple(_) => "tuple",
        Node::List(_) => "list",
        Node::Dict(_) => "dict",
        Node::Set(_) => "set",
        Node::FrozenSet(_) => "frozenset",
        // `type(numpy.dtype)` is numpy's metaclass of the dtype classes.
        Node::Global(Global::Dtype) => "numpy._DTypeMeta",
        Node::Global(global) if global.is_type() => "type",
        Node::Global(_) => "builtin_function_or_method",
        Node::Instance(_) => "_PickledRegularGridInterpolator",
        Node::Array(_) => "numpy.ndarray",
        Node::Dtype(dtype) => dtype.kind.class_name(),
    }
}

/// Returns the `AttributeError` of a value without an attribute.
fn no_attribute(nodes: &[Node<'_>], id: Id, attribute: &str) -> PickleError {
    let message = match &nodes[id] {
        Node::Global(global) if global.is_type() => format!(
            "type object '{}' has no attribute '{attribute}'",
            global.class_name()
        ),
        _ => format!(
            "'{}' object has no attribute '{attribute}'",
            type_name(nodes, id)
        ),
    };
    PickleError::Raised {
        class_name: "AttributeError",
        message,
    }
}

/// The unpickler: the input as Python's unpickler buffers it, the arena, the stack with
/// its marks and the memo.
struct Unpickler<'a> {
    data: &'a [u8],
    /// The bytes of the last read from the file (`input_buffer`).
    buffer: &'a [u8],
    /// The next byte of the buffer (`next_read_idx`).
    index: usize,
    /// The position of the file: the next byte a read from the file returns.
    file: usize,
    /// Whether the input is a file opened by its path, not a `BytesIO` ([`load_file`]).
    from_path: bool,
    nodes: Vec<Node<'a>>,
    stack: Vec<Id>,
    marks: Vec<usize>,
    /// By index: a pickle may name any index, and a list up to it could take all memory.
    memo: HashMap<usize, Id>,
    /// The Latin-1 encoding of each string that was the data of an array state, `None` for
    /// a string beyond Latin-1: one copy however many arrays name the string.
    latin1: HashMap<Id, Option<Rc<[u8]>>>,
}

impl<'a> Unpickler<'a> {
    fn new(data: &'a [u8], from_path: bool) -> Self {
        Self {
            data,
            buffer: &[],
            index: 0,
            file: 0,
            from_path,
            nodes: vec![Node::None, Node::Bool(false), Node::Bool(true)],
            stack: Vec::new(),
            marks: Vec::new(),
            memo: HashMap::new(),
            latin1: HashMap::new(),
        }
    }

    /// Returns the next bytes of an argument: `_Unpickler_Read`. What the buffer does not
    /// hold in full is read from the file, and the rest of the buffer is dropped.
    fn read(&mut self, count: usize) -> Result<&'a [u8], PickleError> {
        if count <= self.buffer.len() - self.index {
            let bytes = &self.buffer[self.index..self.index + count];
            self.index += count;
            return Ok(bytes);
        }
        let rest = &self.data[self.file..];
        if self.from_path {
            if self.index < self.buffer.len() {
                return unsupported(
                    "a read across the end of a frame of a file (Python's outcome depends on \
                     the size of the file's buffer)",
                );
            }
            self.refuse_long_read(count, rest.len(), "")?;
        }
        if self.index as u64 > SSIZE_MAX - count as u64 {
            return unpickling_error("read would overflow (invalid bytecode)");
        }
        if count > rest.len() {
            return Err(PickleError::Truncated);
        }
        self.buffer = &rest[..count];
        self.index = count;
        self.file += count;
        Ok(self.buffer)
    }

    /// Returns the next bytes of a bytes object: `_Unpickler_ReadInto`, which takes what
    /// the buffer still holds and the rest from the file.
    fn read_into(&mut self, count: usize) -> Result<&'a [u8], PickleError> {
        let buffered = self.buffer.len() - self.index;
        if count <= buffered {
            let bytes = &self.buffer[self.index..self.index + count];
            self.index += count;
            return Ok(bytes);
        }
        // The buffer ends where the file goes on, unless an earlier call of this
        // function read past it; then the buffer is used up.
        let start = self.file - buffered;
        let rest = &self.data[start..];
        self.refuse_long_read(count, rest.len(), " into a bytes object")?;
        if count > rest.len() {
            return Err(PickleError::Truncated);
        }
        self.index = self.buffer.len();
        self.file = start + count;
        Ok(&rest[..count])
    }

    /// The refusal of [`load_file`] for a read of `count` bytes where `available` are
    /// left: at least `PREFETCH` bytes and more than are left. Python allocates them
    /// first (`BufferedReader.read`, or the bytes object `readinto` fills), so it raises
    /// `MemoryError` or `OverflowError` where the allocation fails and reads short where
    /// it succeeds, depending on the machine.
    fn refuse_long_read(
        &self,
        count: usize,
        available: usize,
        into: &str,
    ) -> Result<(), PickleError> {
        if self.from_path && count >= PREFETCH && count > available {
            return unsupported(format!(
                "a read of {count} bytes{into} beyond the end of a file (Python allocates \
                 them first)"
            ));
        }
        Ok(())
    }

    /// Returns a line of a text argument without its newline: `_Unpickler_Readline`.
    fn read_line(&mut self) -> Result<&'a [u8], PickleError> {
        let buffered = &self.buffer[self.index..];
        if let Some(length) = buffered.iter().position(|&byte| byte == b'\n') {
            self.index += length + 1;
            return Ok(&buffered[..length]);
        }
        if self.from_path && !buffered.is_empty() {
            return unsupported(
                "a line across the end of a frame of a file (Python's outcome depends on the \
                 size of the file's buffer)",
            );
        }
        let rest = &self.data[self.file..];
        let length = rest
            .iter()
            .position(|&byte| byte == b'\n')
            .ok_or(PickleError::Truncated)?;
        self.buffer = &rest[..=length];
        self.index = length + 1;
        self.file += length + 1;
        Ok(&rest[..length])
    }

    /// Returns an unsigned little-endian integer of 1, 2 or 4 bytes.
    fn read_small(&mut self, bytes: usize) -> Result<usize, PickleError> {
        let mut value = 0_usize;
        for (index, &byte) in self.read(bytes)?.iter().enumerate() {
            value |= usize::from(byte) << (8 * index);
        }
        Ok(value)
    }

    /// Returns a length of 8 bytes, with the `OverflowError` of an opcode for a length
    /// beyond the largest size of an object.
    fn read_size(&mut self, what: &str) -> Result<usize, PickleError> {
        let bytes = self.read(8)?;
        let value = u64::from_le_bytes(bytes.try_into().expect("8 bytes"));
        match usize::try_from(value) {
            Ok(size) if value <= SSIZE_MAX => Ok(size),
            _ => raised("OverflowError", format!("{what} of {SSIZE_MAX} bytes")),
        }
    }

    fn push(&mut self, node: Node<'a>) {
        self.nodes.push(node);
        self.stack.push(self.nodes.len() - 1);
    }

    /// Returns the length of the stack below which an opcode may not reach: the last
    /// mark (`fence`).
    fn fence(&self) -> usize {
        self.marks.last().copied().unwrap_or(0)
    }

    /// Returns the error of reaching below the fence: `Pdata_stack_underflow`.
    fn underflow(&self) -> PickleError {
        if self.marks.is_empty() {
            PickleError::StackUnderflow
        } else {
            PickleError::UnexpectedMark
        }
    }

    fn pop(&mut self) -> Result<Id, PickleError> {
        if self.stack.len() <= self.fence() {
            return Err(self.underflow());
        }
        Ok(self.stack.pop().expect("above the fence"))
    }

    /// Returns the object on top of the stack.
    fn top(&self) -> Result<Id, PickleError> {
        if self.stack.len() <= self.fence() {
            return Err(self.underflow());
        }
        Ok(self.stack[self.stack.len() - 1])
    }

    /// Removes the last mark and returns the length of the stack it stands for.
    fn marker(&mut self) -> Result<usize, PickleError> {
        self.marks.pop().ok_or(PickleError::NoMark)
    }

    /// Returns the objects from a position of the stack on: `Pdata_poptuple`.
    fn pop_from(&mut self, start: usize) -> Result<Vec<Id>, PickleError> {
        if start < self.fence() {
            return Err(self.underflow());
        }
        Ok(self.stack.split_off(start))
    }

    /// Returns the `TypeError` of an object that cannot be a key or an element of a set.
    /// A tuple is hashable if its items are; the search does not recurse and looks at a
    /// shared tuple once.
    fn check_hashable(&self, id: Id) -> Result<(), PickleError> {
        let mut pending = vec![id];
        let mut seen = HashSet::new();
        while let Some(id) = pending.pop() {
            let name = match &self.nodes[id] {
                Node::Tuple(items) => {
                    if seen.insert(id) {
                        pending.extend(items.iter().rev());
                    }
                    continue;
                }
                Node::List(_) => "list",
                Node::Dict(_) => "dict",
                Node::Set(_) => "set",
                Node::ByteArray(_) => "bytearray",
                Node::Array(_) => "numpy.ndarray",
                _ => continue,
            };
            return type_error(format!("unhashable type: '{name}'"));
        }
        Ok(())
    }

    /// Returns a C `int` of an object as `PyArg_ParseTuple` converts it with `i`, with
    /// its exceptions.
    fn c_int(&self, id: Id) -> Result<i32, PickleError> {
        match &self.nodes[id] {
            Node::Bool(value) => Ok(i32::from(*value)),
            Node::Int(value) => match i32::try_from(*value) {
                Ok(value) => Ok(value),
                Err(_) if *value > 0 => {
                    raised("OverflowError", "signed integer is greater than maximum")
                }
                Err(_) => raised("OverflowError", "signed integer is less than minimum"),
            },
            Node::Long(_) => raised("OverflowError", "Python int too large to convert to C long"),
            Node::Array(_) => unsupported("an array where numpy expects an integer"),
            _ => self.not_an_integer(id),
        }
    }

    fn not_an_integer<T>(&self, id: Id) -> Result<T, PickleError> {
        type_error(format!(
            "'{}' object cannot be interpreted as an integer",
            type_name(&self.nodes, id)
        ))
    }

    /// Returns a length of a shape: `PyArray_PyIntAsIntp` with the errors of
    /// `PyArray_IntpFromIndexSequence`.
    fn dimension(&self, id: Id) -> Result<i64, PickleError> {
        match &self.nodes[id] {
            Node::Bool(_) => type_error("an integer is required"),
            Node::Int(value) => Ok(*value),
            Node::Long(_) => value_error("Maximum allowed dimension exceeded"),
            Node::Array(_) => unsupported("an array as a length of a shape"),
            _ => self.not_an_integer(id),
        }
    }

    /// Returns the dtype of an argument of `numpy.dtype` or `_reconstruct`:
    /// `PyArray_DescrConverter`. The second value is the index of a dtype object that was
    /// passed itself.
    fn dtype_of(&self, id: Id) -> Result<(PickledDtype, Option<Id>), PickleError> {
        let own = |kind, big_endian| PickledDtype {
            kind,
            big_endian,
            copied: false,
        };
        match &self.nodes[id] {
            Node::None => Ok((own(Kind::F8, false), None)),
            Node::Dtype(dtype) => Ok((*dtype, Some(id))),
            Node::Str(code) | Node::Bytes(code) => match Kind::parse(code) {
                Some((kind, big_endian)) => Ok((own(kind, big_endian), None)),
                None => unsupported(format!(
                    "the dtype '{}' (only dtypes of numbers are read)",
                    String::from_utf8_lossy(code)
                )),
            },
            Node::Int(value) => type_error(format!("Cannot interpret '{value}' as a data type")),
            _ => unsupported(format!("a dtype given by a {}", type_name(&self.nodes, id))),
        }
    }

    /// Returns the items of the arguments of a call, which must be a tuple.
    fn arguments(&self, id: Id) -> Result<&[Id], PickleError> {
        match &self.nodes[id] {
            Node::Tuple(items) => Ok(items),
            _ => type_error("argument list must be a tuple"),
        }
    }

    /// `numpy.dtype(*arguments)`.
    fn new_dtype(&mut self, arguments: &[Id]) -> Result<Id, PickleError> {
        let (&spec, options) = match arguments {
            [] => return type_error("dtype() missing required argument 'dtype' (pos 1)"),
            [spec, options @ ..] if options.len() <= 2 => (spec, options),
            _ => return unsupported("numpy.dtype with more than three arguments"),
        };
        // `align` does nothing for a number; `copy` decides whose object gets a state.
        let mut flags = [false; 2];
        for (flag, &option) in flags.iter_mut().zip(options) {
            *flag = match &self.nodes[option] {
                Node::Bool(value) => *value,
                Node::Int(value) => *value != 0,
                _ => {
                    return unsupported(format!(
                        "numpy.dtype with a {} as align or copy",
                        type_name(&self.nodes, option)
                    ));
                }
            };
        }
        let (mut dtype, object) = self.dtype_of(spec)?;
        if let Some(object) = object
            && !flags[1]
        {
            return Ok(object);
        }
        dtype.copied = flags[1];
        self.nodes.push(Node::Dtype(dtype));
        Ok(self.nodes.len() - 1)
    }

    /// `numpy._core.multiarray._reconstruct(*arguments)`: an array that `BUILD` fills.
    fn reconstruct(&mut self, arguments: &[Id]) -> Result<Id, PickleError> {
        let &[class, shape, dtype] = arguments else {
            return type_error(format!(
                "_reconstruct() takes exactly 3 arguments ({} given)",
                arguments.len()
            ));
        };
        let class = match &self.nodes[class] {
            Node::Global(global) if global.is_type() => *global,
            Node::None => {
                return type_error("_reconstruct() argument 1 must be type, not None");
            }
            _ => {
                return type_error(format!(
                    "_reconstruct() argument 1 must be type, not {}",
                    type_name(&self.nodes, class)
                ));
            }
        };
        // `PyArray_IntpConverter`
        let lengths: Vec<i64> = match &self.nodes[shape] {
            Node::None => return type_error("Use () not None as shape arguments"),
            Node::Int(length) => vec![*length],
            Node::Long(_) => return value_error("Maximum allowed dimension exceeded"),
            Node::Tuple(items) | Node::List(items) => {
                if items.len() > MAX_DIMENSIONS {
                    return value_error(format!(
                        "maximum supported dimension for an ndarray is currently \
                         {MAX_DIMENSIONS}, found {}",
                        items.len()
                    ));
                }
                items
                    .iter()
                    .map(|&item| self.dimension(item))
                    .collect::<Result<_, _>>()?
            }
            _ => {
                return unsupported(format!(
                    "_reconstruct with a {} as the shape",
                    type_name(&self.nodes, shape)
                ));
            }
        };
        let (dtype, _) = self.dtype_of(dtype)?;
        if class != Global::Ndarray {
            return type_error("_reconstruct: First argument must be a sub-type of ndarray");
        }
        // `PyArray_NewFromDescr`: a length of 0 is skipped, not multiplied.
        let mut bytes = i64::try_from(dtype.kind.item_size()).expect("at most 32");
        let mut shape = Vec::with_capacity(lengths.len());
        for length in lengths {
            let Ok(size) = usize::try_from(length) else {
                return value_error("negative dimensions are not allowed");
            };
            shape.push(size);
            if length == 0 {
                continue;
            }
            bytes = match bytes.checked_mul(length) {
                Some(bytes) => bytes,
                None => {
                    return value_error(
                        "array is too big; `arr.size * arr.dtype.itemsize` is larger than \
                         the maximum possible size.",
                    );
                }
            };
        }
        self.nodes.push(Node::Array(Box::new(PickledArray {
            shape,
            kind: dtype.kind,
            order: ByteOrder::Big,
            fortran: false,
            data: None,
        })));
        Ok(self.nodes.len() - 1)
    }

    /// Calls an object with arguments: `REDUCE`, and `NEWOBJ` of numpy's classes.
    fn call(&mut self, callable: Id, arguments: Id) -> Result<Id, PickleError> {
        let arguments = self.arguments(arguments)?.to_vec();
        let Node::Global(global) = self.nodes[callable] else {
            return type_error(format!(
                "'{}' object is not callable",
                type_name(&self.nodes, callable)
            ));
        };
        match global {
            Global::Interpolator => self.new_instance(&arguments, false),
            Global::Reconstruct => self.reconstruct(&arguments),
            Global::Dtype => self.new_dtype(&arguments),
            Global::Ndarray if arguments.is_empty() => {
                type_error("ndarray() missing required argument 'shape' (pos 1)")
            }
            Global::Ndarray => unsupported("a call of numpy.ndarray"),
            Global::Asarray => match arguments[..] {
                [] => type_error("asarray() missing required argument 'a' (pos 0)"),
                // An array is returned as it is.
                [array] if matches!(&self.nodes[array], Node::Array(_)) => Ok(array),
                _ => unsupported("a call of asarray with other arguments than one array"),
            },
        }
    }

    /// Creates an instance of the stand-in class, which takes no arguments.
    fn new_instance(&mut self, arguments: &[Id], keywords: bool) -> Result<Id, PickleError> {
        if !arguments.is_empty() || keywords {
            return type_error("_PickledRegularGridInterpolator() takes no arguments");
        }
        self.nodes.push(Node::Instance(None));
        Ok(self.nodes.len() - 1)
    }

    /// `NEWOBJ` and `NEWOBJ_EX`: `cls.__new__(cls, *args, **kwargs)`.
    fn new_object(&mut self, extended: bool) -> Result<(), PickleError> {
        let opcode = if extended { "NEWOBJ_EX" } else { "NEWOBJ" };
        let keywords = if extended { Some(self.pop()?) } else { None };
        let arguments = self.pop()?;
        let class = self.pop()?;
        let not_a = |nodes: &[Node<'_>], what: &str, id: Id| {
            unpickling_error(format!("{opcode} {what}, not {}", type_name(nodes, id)))
        };
        let global = match &self.nodes[class] {
            Node::Global(global) if global.is_type() => *global,
            _ => return not_a(&self.nodes, "class argument must be a type", class),
        };
        if !matches!(&self.nodes[arguments], Node::Tuple(_)) {
            return not_a(&self.nodes, "args argument must be a tuple", arguments);
        }
        let keywords = match keywords {
            None => false,
            Some(keywords) => match &self.nodes[keywords] {
                Node::Dict(items) => !items.is_empty(),
                _ => return not_a(&self.nodes, "kwargs argument must be a dict", keywords),
            },
        };
        let object = match global {
            Global::Interpolator => {
                let arguments = self.arguments(arguments)?.to_vec();
                self.new_instance(&arguments, keywords)?
            }
            _ if keywords => return unsupported(format!("{opcode} of numpy with keywords")),
            _ => self.call(class, arguments)?,
        };
        self.stack.push(object);
        Ok(())
    }

    /// `dtype.__setstate__(state)` for the state numpy writes for the dtype of a number:
    /// `(version, byte order, None, None, None, element size, alignment, flags)`, with or
    /// without the flags, and with metadata that is `None` or a dict (numpy writes the
    /// metadata of a dtype as the ninth item of a state of version 4; it does not change
    /// how the data is read).
    fn set_dtype_state(&mut self, dtype: Id, state: Id) -> Result<(), PickleError> {
        let Node::Tuple(items) = &self.nodes[state] else {
            return unsupported(format!(
                "a dtype state that is a {}",
                type_name(&self.nodes, state)
            ));
        };
        let (version, byte_order) = match items[..] {
            [version, byte_order, ref rest @ ..] if (5..=7).contains(&rest.len()) => {
                let version = self.c_int(version)?;
                let (fields, sizes) = rest.split_at(3);
                if fields
                    .iter()
                    .any(|&field| !matches!(&self.nodes[field], Node::None))
                {
                    return unsupported("a dtype state with a subarray, names or fields");
                }
                self.c_int(sizes[0])?;
                self.c_int(sizes[1])?;
                if let Some(&flags) = sizes.get(2)
                    && !matches!(&self.nodes[flags], Node::Int(0))
                {
                    return unsupported("a dtype state with flags");
                }
                // `__setstate__` keeps any object as the metadata, and numpy pickles it
                // again; the port reads only a dict, which is all `np.dtype(...,
                // metadata=...)` takes.
                if let Some(&metadata) = sizes.get(3)
                    && !matches!(&self.nodes[metadata], Node::None | Node::Dict(_))
                {
                    return unsupported(format!(
                        "a dtype state with metadata that is a {} (numpy.dtype takes only a \
                         dict, __setstate__ any object)",
                        type_name(&self.nodes, metadata)
                    ));
                }
                (version, byte_order)
            }
            // numpy takes the version of a state of fewer than five items for -1.
            _ if items.len() < 5 => (-1, NONE),
            _ => {
                return unsupported(format!("a dtype state of {} items", items.len()));
            }
        };
        if !(0..=4).contains(&version) {
            return value_error(format!(
                "can't handle version {version} of numpy.dtype pickle"
            ));
        }
        let character = match &self.nodes[byte_order] {
            Node::Str(text) if !text.is_ascii() => {
                return unsupported("a byte order that is not ASCII");
            }
            Node::Str(text) | Node::Bytes(text) => match text {
                [character] => *character,
                _ => {
                    return value_error("endian is not 1-char string in Numpy dtype unpickling");
                }
            },
            _ => return value_error("endian is not a string in Numpy dtype unpickling"),
        };
        let Node::Dtype(dtype) = &mut self.nodes[dtype] else {
            unreachable!("the caller passes a dtype");
        };
        // Every character but `>` is the byte order of this machine for numpy.
        let big_endian = character == b'>';
        if !dtype.copied && big_endian != dtype.big_endian {
            return unsupported(
                "a byte order set on a dtype that numpy.dtype did not copy (it changes \
                 numpy's own dtype for the whole process)",
            );
        }
        dtype.big_endian = big_endian;
        Ok(())
    }

    /// `ndarray.__setstate__(state)`: `(version, shape, dtype, is_fortran, data)`, or
    /// without the version.
    fn set_array_state(&mut self, array: Id, state: Id) -> Result<(), PickleError> {
        let items = match &self.nodes[state] {
            Node::Tuple(items) | Node::List(items) => items,
            Node::None | Node::Dict(_) | Node::Int(_) | Node::Long(_) | Node::Float(_) => {
                let name = match &self.nodes[state] {
                    Node::None => "None",
                    _ => type_name(&self.nodes, state),
                };
                return type_error(format!(
                    "__setstate__() argument 1 must be 4-item sequence, not {name}"
                ));
            }
            _ => {
                return unsupported(format!(
                    "an array state that is a {}",
                    type_name(&self.nodes, state)
                ));
            }
        };
        // `PyArg_ParseTuple` with `(iO!O!iO)`, and after a failure with `(O!O!iO)`, whose
        // message every state gets that is not one of the two.
        let strict_int = |id: Id| match &self.nodes[id] {
            Node::Bool(value) => Some(i32::from(*value)),
            Node::Int(value) => i32::try_from(*value).ok(),
            _ => None,
        };
        let parsed = match items[..] {
            [version, shape, dtype, fortran, data] => strict_int(version)
                .zip(strict_int(fortran))
                .map(|(version, fortran)| (version, shape, dtype, fortran, data)),
            [shape, dtype, fortran, data] => match strict_int(fortran) {
                Some(fortran) => Some((0, shape, dtype, fortran, data)),
                None => return unsupported("an array state of four items of other types"),
            },
            _ => None,
        };
        let parsed = parsed.and_then(|(version, shape, dtype, fortran, data)| {
            match (&self.nodes[shape], &self.nodes[dtype]) {
                (Node::Tuple(shape), Node::Dtype(dtype_value)) => {
                    Some((version, shape, dtype, *dtype_value, fortran != 0, data))
                }
                _ => None,
            }
        });
        let Some((version, shape, dtype, dtype_value, fortran, data)) = parsed else {
            if items.len() == 4 {
                return unsupported("an array state of four items of other types");
            }
            return type_error(format!(
                "__setstate__() argument 1 must be sequence of length 4, not {}",
                items.len()
            ));
        };
        if version != 0 && version != 1 {
            return value_error(format!(
                "can't handle version {version} of numpy.ndarray pickle"
            ));
        }
        if shape.len() > MAX_DIMENSIONS {
            return unsupported("an array state of more than 64 dimensions");
        }
        let lengths = shape
            .iter()
            .map(|&item| self.dimension(item))
            .collect::<Result<Vec<i64>, _>>()?;
        // The number of bytes: a length of 0 makes it 0 but an overflow before it counts.
        let mut bytes = 1_i64;
        let mut shape = Vec::with_capacity(lengths.len());
        for length in lengths {
            let Ok(size) = usize::try_from(length) else {
                return type_error("impossible dimension while unpickling array");
            };
            shape.push(size);
            bytes = match bytes.checked_mul(length) {
                Some(bytes) => bytes,
                None => return raised("MemoryError", ""),
            };
        }
        let item_size = i64::try_from(dtype_value.kind.item_size()).expect("at most 32");
        let Some(bytes) = bytes.checked_mul(item_size) else {
            return raised("MemoryError", "");
        };
        let data = match self.nodes[data] {
            Node::Bytes(bytes) => ArrayData::Borrowed(bytes),
            // A string is taken for the latin-1 text of a Python 2 pickle.
            Node::Str(_) => match self.latin1(data) {
                Some(encoded) => ArrayData::Latin1(encoded),
                None => {
                    return value_error(
                        "Failed to encode latin1 string when unpickling a Numpy array. \
                         pickle.load(a, encoding='latin1') is assumed.",
                    );
                }
            },
            _ => return type_error("pickle not returning string"),
        };
        if i64::try_from(data.bytes().len()).ok() != Some(bytes) {
            return Err(PickleError::BufferSize);
        }
        let order = if dtype_value.big_endian && dtype_value.kind.item_size() > 1 {
            ByteOrder::Big
        } else {
            ByteOrder::Of(dtype)
        };
        self.nodes[array] = Node::Array(Box::new(PickledArray {
            shape,
            kind: dtype_value.kind,
            order,
            fortran,
            data: Some(data),
        }));
        Ok(())
    }

    /// Returns the Latin-1 encoding of a string, `None` for one with a code point beyond
    /// Latin-1. Each string is encoded once: a pickle can name one string in the state of
    /// many arrays.
    fn latin1(&mut self, text: Id) -> Option<Rc<[u8]>> {
        if let Some(encoded) = self.latin1.get(&text) {
            return encoded.clone();
        }
        let Node::Str(bytes) = self.nodes[text] else {
            unreachable!("the caller passes a string");
        };
        let encoded: Option<Rc<[u8]>> = code_points(bytes)
            .map(|character| u8::try_from(character).ok())
            .collect::<Option<Vec<u8>>>()
            .map(Rc::from);
        self.latin1.insert(text, encoded.clone());
        encoded
    }

    /// Sets the state of the object on the stack: `BUILD`.
    fn build(&mut self) -> Result<(), PickleError> {
        if self.stack.len() < self.fence() + 2 {
            return Err(self.underflow());
        }
        let state = self.pop()?;
        let instance = self.top()?;
        match &mut self.nodes[instance] {
            Node::Instance(slot) => {
                *slot = Some(state);
                Ok(())
            }
            Node::Dtype(_) => self.set_dtype_state(instance, state),
            Node::Array(_) => self.set_array_state(instance, state),
            _ => unsupported(format!("BUILD of a {}", type_name(&self.nodes, instance))),
        }
    }

    /// Appends the objects from a position of the stack on to the one below: `APPEND`
    /// and `APPENDS` (`do_append`).
    fn append(&mut self, start: usize) -> Result<(), PickleError> {
        if start > self.stack.len() || start <= self.fence() {
            return Err(self.underflow());
        }
        if start == self.stack.len() {
            return Ok(());
        }
        let target = self.stack[start - 1];
        match &self.nodes[target] {
            Node::List(_) => {}
            Node::ByteArray(_) => return unsupported("APPEND to a bytearray"),
            _ => return Err(no_attribute(&self.nodes, target, "append")),
        }
        let items = self.stack.split_off(start);
        let Node::List(list) = &mut self.nodes[target] else {
            unreachable!("checked above");
        };
        list.extend(items);
        Ok(())
    }

    /// Sets the pairs from a position of the stack on in the object below: `SETITEM` and
    /// `SETITEMS` (`do_setitems`).
    fn set_items(&mut self, start: Option<usize>) -> Result<(), PickleError> {
        let Some(start) = start.filter(|&start| start > self.fence()) else {
            return Err(self.underflow());
        };
        if start == self.stack.len() {
            return Ok(());
        }
        if !(self.stack.len() - start).is_multiple_of(2) {
            return unpickling_error("odd number of items for SETITEMS");
        }
        let target = self.stack[start - 1];
        let items = self.stack.split_off(start);
        let (pairs, _) = items.as_chunks::<2>();
        for &[key, value] in pairs {
            self.set_item(target, key, value)?;
        }
        Ok(())
    }

    /// `PyObject_SetItem(target, key, value)` for the objects a pickle holds.
    fn set_item(&mut self, target: Id, key: Id, value: Id) -> Result<(), PickleError> {
        match &self.nodes[target] {
            Node::Dict(_) => {
                self.check_hashable(key)?;
                let Node::Dict(dict) = &mut self.nodes[target] else {
                    unreachable!("matched above");
                };
                dict.push((key, value));
                Ok(())
            }
            // `list_ass_subscript`: an index, or the `TypeError` of other keys (a pickle
            // holds no slice).
            Node::List(_) => {
                let Some(index) = self.index_of(key)? else {
                    return type_error(format!(
                        "list indices must be integers or slices, not {}",
                        type_name(&self.nodes, key)
                    ));
                };
                let Node::List(list) = &mut self.nodes[target] else {
                    unreachable!("matched above");
                };
                let length = i64::try_from(list.len()).expect("a list in memory");
                let position = if index < 0 { index + length } else { index };
                match usize::try_from(position) {
                    Ok(position) if position < list.len() => {
                        list[position] = value;
                        Ok(())
                    }
                    _ => raised("IndexError", "list assignment index out of range"),
                }
            }
            Node::ByteArray(_) | Node::Array(_) => {
                unsupported(format!("SETITEM of a {}", type_name(&self.nodes, target)))
            }
            // Types with sequence methods but no item assignment: `PyObject_SetItem`
            // converts an index first, whose errors come before its own.
            Node::Str(_)
            | Node::Bytes(_)
            | Node::Tuple(_)
            | Node::Set(_)
            | Node::FrozenSet(_)
            | Node::Dtype(_) => {
                self.index_of(key)?;
                type_error(format!(
                    "'{}' object does not support item assignment",
                    type_name(&self.nodes, target)
                ))
            }
            _ => type_error(format!(
                "'{}' object does not support item assignment",
                type_name(&self.nodes, target)
            )),
        }
    }

    /// Returns `PyNumber_AsSsize_t(key, IndexError)` of a key that has `__index__`, `None`
    /// for one that has not.
    fn index_of(&self, key: Id) -> Result<Option<i64>, PickleError> {
        let cannot_fit = |name: &str| {
            raised(
                "IndexError",
                format!("cannot fit '{name}' into an index-sized integer"),
            )
        };
        match &self.nodes[key] {
            Node::Bool(value) => Ok(Some(i64::from(*value))),
            Node::Int(value) => Ok(Some(*value)),
            Node::Long(_) => cannot_fit("int"),
            // `array_index`: an array of integers without dimensions.
            Node::Array(array) => {
                if !array.kind.is_integer() || !array.shape.is_empty() {
                    return type_error(
                        "only integer scalar arrays can be converted to a scalar index",
                    );
                }
                let Some(mut elements) = elements(&self.nodes, array) else {
                    return unsupported(
                        "an array without a state that has elements (numpy leaves them \
                         uninitialised)",
                    );
                };
                let element = elements.next().expect("an array without dimensions");
                match i64::try_from(element_to_i128(array.kind, &element)) {
                    Ok(index) => Ok(Some(index)),
                    Err(_) => cannot_fit("numpy.ndarray"),
                }
            }
            _ => Ok(None),
        }
    }

    /// `ADDITEMS`: adds the objects above the last mark to the set below.
    fn add_items(&mut self) -> Result<(), PickleError> {
        let start = self.marker()?;
        if start > self.stack.len() || start <= self.fence() {
            return Err(self.underflow());
        }
        if start == self.stack.len() {
            return Ok(());
        }
        let target = self.stack[start - 1];
        if !matches!(&self.nodes[target], Node::Set(_)) {
            return Err(no_attribute(&self.nodes, target, "add"));
        }
        let items = self.stack.split_off(start);
        for &item in &items {
            self.check_hashable(item)?;
        }
        let Node::Set(set) = &mut self.nodes[target] else {
            unreachable!("checked above");
        };
        set.extend(items);
        Ok(())
    }

    fn memoize(&mut self, index: usize) -> Result<(), PickleError> {
        let object = self.top()?;
        self.memo.insert(index, object);
        Ok(())
    }

    fn get(&mut self, index: usize) -> Result<(), PickleError> {
        let object = *self
            .memo
            .get(&index)
            .ok_or(PickleError::MemoMissing(index))?;
        self.stack.push(object);
        Ok(())
    }

    /// Pushes an integer of two's complement: `LONG1` and `LONG4`.
    fn push_long(&mut self, bytes: &'a [u8]) {
        let bytes = canonical_long(bytes);
        if bytes.len() <= 8 {
            let negative = bytes.last().is_some_and(|byte| byte & 0x80 != 0);
            let mut buffer = [if negative { 0xff } else { 0 }; 8];
            buffer[..bytes.len()].copy_from_slice(bytes);
            self.push(Node::Int(i64::from_le_bytes(buffer)));
        } else {
            self.push(Node::Long(bytes));
        }
    }

    /// Pushes a string of a length: the `BINUNICODE` opcodes.
    fn push_str(&mut self, length: usize) -> Result<(), PickleError> {
        let text = self.read(length)?;
        check_utf8(text, true)?;
        self.push(Node::Str(text));
        Ok(())
    }

    /// Pushes bytes of a length: the `BINBYTES` opcodes.
    fn push_bytes(&mut self, length: usize) -> Result<(), PickleError> {
        // `PyBytes_FromStringAndSize`: the object has a header of 33 bytes.
        if length as u64 > SSIZE_MAX - 33 {
            return raised("OverflowError", "byte string is too large");
        }
        let bytes = self.read_into(length)?;
        self.push(Node::Bytes(bytes));
        Ok(())
    }

    /// Pushes the name of two lines or of two strings: `GLOBAL` and `STACK_GLOBAL`.
    fn push_global(&mut self, module: &[u8], name: &[u8]) -> Result<(), PickleError> {
        let global = find_class(module, name)?;
        self.push(Node::Global(global));
        Ok(())
    }

    /// Runs the opcodes up to `STOP` and returns the object it leaves.
    #[allow(clippy::too_many_lines)]
    fn load(&mut self) -> Result<Id, PickleError> {
        loop {
            let opcode = match self.read(1) {
                Ok(opcode) => opcode[0],
                Err(_) => return Err(PickleError::RanOutOfInput),
            };
            match opcode {
                // PROTO
                0x80 => {
                    let protocol = self.read(1)?[0];
                    if protocol > 5 {
                        return Err(PickleError::Protocol(protocol));
                    }
                }
                // FRAME: read whole into the buffer and rewound. Nothing checks later
                // that an opcode stays inside it.
                0x95 => {
                    let bytes = self.read(8)?;
                    let length = u64::from_le_bytes(bytes.try_into().expect("8 bytes"));
                    let Some(length) = usize::try_from(length).ok().filter(|_| length <= SSIZE_MAX)
                    else {
                        return raised(
                            "OverflowError",
                            format!("FRAME length exceeds system's maximum of {SSIZE_MAX} bytes"),
                        );
                    };
                    self.read(length)?;
                    self.index -= length;
                }
                b'.' => return self.pop(),
                b'(' => self.marks.push(self.stack.len()),
                b'N' => self.stack.push(NONE),
                0x88 => self.stack.push(TRUE),
                0x89 => self.stack.push(FALSE),
                // BININT, BININT1, BININT2
                b'J' => {
                    let bytes = self.read(4)?;
                    let value = i32::from_le_bytes(bytes.try_into().expect("4 bytes"));
                    self.push(Node::Int(i64::from(value)));
                }
                b'K' => {
                    let value = self.read(1)?[0];
                    self.push(Node::Int(i64::from(value)));
                }
                b'M' => {
                    let bytes = self.read(2)?;
                    let value = u16::from_le_bytes(bytes.try_into().expect("2 bytes"));
                    self.push(Node::Int(i64::from(value)));
                }
                // LONG1, LONG4: a little-endian two's complement integer
                0x8a => {
                    let length = self.read_small(1)?;
                    let bytes = self.read(length)?;
                    self.push_long(bytes);
                }
                0x8b => {
                    let bytes = self.read(4)?;
                    let length = i32::from_le_bytes(bytes.try_into().expect("4 bytes"));
                    let Ok(length) = usize::try_from(length) else {
                        return unpickling_error("LONG pickle has negative byte count");
                    };
                    let bytes = self.read(length)?;
                    self.push_long(bytes);
                }
                // BINFLOAT: big-endian
                b'G' => {
                    let bytes = self.read(8)?;
                    let value = f64::from_be_bytes(bytes.try_into().expect("8 bytes"));
                    self.push(Node::Float(value));
                }
                // SHORT_BINUNICODE, BINUNICODE, BINUNICODE8
                0x8c => {
                    let length = self.read_small(1)?;
                    self.push_str(length)?;
                }
                b'X' => {
                    let length = self.read_small(4)?;
                    self.push_str(length)?;
                }
                0x8d => {
                    let length = self.read_size("BINUNICODE exceeds system's maximum size")?;
                    self.push_str(length)?;
                }
                // SHORT_BINBYTES, BINBYTES, BINBYTES8
                b'C' => {
                    let length = self.read_small(1)?;
                    self.push_bytes(length)?;
                }
                b'B' => {
                    let length = self.read_small(4)?;
                    self.push_bytes(length)?;
                }
                0x8e => {
                    let length = self.read_size("BINBYTES exceeds system's maximum size")?;
                    self.push_bytes(length)?;
                }
                // BYTEARRAY8
                0x96 => {
                    let length = self.read_size("BYTEARRAY8 exceeds system's maximum size")?;
                    // `PyByteArray_FromStringAndSize` has no room for the final zero.
                    if length as u64 == SSIZE_MAX {
                        return raised("MemoryError", "");
                    }
                    let bytes = self.read_into(length)?;
                    self.push(Node::ByteArray(bytes));
                }
                // EMPTY_TUPLE, TUPLE1, TUPLE2, TUPLE3, TUPLE
                b')' => self.push(Node::Tuple(Vec::new())),
                0x85..=0x87 => {
                    let count = usize::from(opcode - 0x84);
                    let Some(start) = self.stack.len().checked_sub(count) else {
                        return Err(self.underflow());
                    };
                    let items = self.pop_from(start)?;
                    self.push(Node::Tuple(items));
                }
                b't' => {
                    let start = self.marker()?;
                    let items = self.pop_from(start)?;
                    self.push(Node::Tuple(items));
                }
                // EMPTY_LIST, APPEND, APPENDS
                b']' => self.push(Node::List(Vec::new())),
                b'a' => {
                    let Some(start) = self.stack.len().checked_sub(1) else {
                        return Err(self.underflow());
                    };
                    self.append(start)?;
                }
                b'e' => {
                    let start = self.marker()?;
                    self.append(start)?;
                }
                // EMPTY_DICT, SETITEM, SETITEMS
                b'}' => self.push(Node::Dict(Vec::new())),
                b's' => self.set_items(self.stack.len().checked_sub(2))?,
                b'u' => {
                    let start = self.marker()?;
                    self.set_items(Some(start).filter(|&start| start <= self.stack.len()))?;
                }
                // EMPTY_SET, ADDITEMS, FROZENSET
                0x8f => self.push(Node::Set(Vec::new())),
                0x90 => self.add_items()?,
                0x91 => {
                    let start = self.marker()?;
                    let items = self.pop_from(start)?;
                    for &item in &items {
                        self.check_hashable(item)?;
                    }
                    self.push(Node::FrozenSet(items));
                }
                // MEMOIZE, BINPUT, LONG_BINPUT, BINGET, LONG_BINGET
                0x94 => {
                    // The number of memoized objects, as `memo_len` of the C unpickler:
                    // not the index after the largest one.
                    let index = self.memo.len();
                    self.memoize(index)?;
                }
                b'q' => {
                    let index = self.read_small(1)?;
                    self.memoize(index)?;
                }
                b'r' => {
                    let index = self.read_small(4)?;
                    self.memoize(index)?;
                }
                b'h' => {
                    let index = self.read_small(1)?;
                    self.get(index)?;
                }
                b'j' => {
                    let index = self.read_small(4)?;
                    self.get(index)?;
                }
                // GLOBAL (two lines, neither empty), STACK_GLOBAL
                b'c' => {
                    let module = self.read_line()?;
                    if module.is_empty() {
                        return Err(PickleError::Truncated);
                    }
                    check_utf8(module, false)?;
                    let name = self.read_line()?;
                    if name.is_empty() {
                        return Err(PickleError::Truncated);
                    }
                    check_utf8(name, false)?;
                    self.push_global(module, name)?;
                }
                0x93 => {
                    let name = self.pop()?;
                    let module = self.pop()?;
                    let (Node::Str(module), Node::Str(name)) =
                        (&self.nodes[module], &self.nodes[name])
                    else {
                        return unpickling_error("STACK_GLOBAL requires str");
                    };
                    let (module, name) = (*module, *name);
                    self.push_global(module, name)?;
                }
                // REDUCE
                b'R' => {
                    let arguments = self.pop()?;
                    let callable = self.pop()?;
                    let object = self.call(callable, arguments)?;
                    self.stack.push(object);
                }
                // NEWOBJ, NEWOBJ_EX
                0x81 => self.new_object(false)?,
                0x92 => self.new_object(true)?,
                // BUILD
                b'b' => self.build()?,
                // POP: of a mark if the stack ends at one
                b'0' => {
                    if self.marks.last() == Some(&self.stack.len()) {
                        self.marks.pop();
                    } else {
                        self.pop()?;
                    }
                }
                // POP_MARK
                b'1' => {
                    let start = self.marker()?;
                    self.stack.truncate(start);
                }
                // DUP
                b'2' => {
                    let object = self.top()?;
                    self.stack.push(object);
                }
                // PERSID, BINPERSID: the unpickler of the reference has the
                // `persistent_load` of `pickle.Unpickler`, which raises.
                b'P' | b'Q' => {
                    if opcode == b'P' {
                        if !self.read_line()?.is_ascii() {
                            return unpickling_error(
                                "persistent IDs in protocol 0 must be ASCII strings",
                            );
                        }
                    } else {
                        self.pop()?;
                    }
                    return unpickling_error(
                        "A load persistent id instruction was encountered, but no \
                         persistent_load function was specified.",
                    );
                }
                // EXT1, EXT2, EXT4: no extension code is registered
                0x82..=0x84 => {
                    let code = match opcode {
                        0x82 => i64::from(self.read(1)?[0]),
                        0x83 => {
                            let bytes = self.read(2)?;
                            i64::from(u16::from_le_bytes(bytes.try_into().expect("2 bytes")))
                        }
                        _ => {
                            let bytes = self.read(4)?;
                            i64::from(i32::from_le_bytes(bytes.try_into().expect("4 bytes")))
                        }
                    };
                    if code <= 0 {
                        return unpickling_error("EXT specifies code <= 0");
                    }
                    return value_error(format!("unregistered extension code {code}"));
                }
                // NEXT_BUFFER
                0x97 => {
                    return unpickling_error(
                        "pickle stream refers to out-of-band data but no *buffers* argument \
                         was given",
                    );
                }
                // FLOAT, INT, LONG, STRING, BINSTRING, SHORT_BINSTRING, UNICODE, DICT,
                // GET, INST, LIST, OBJ, PUT and READONLY_BUFFER, which the pickles in
                // question do not hold.
                b'F' | b'I' | b'L' | b'S' | b'T' | b'U' | b'V' | b'd' | b'g' | b'i' | b'l'
                | b'o' | b'p' | 0x98 => {
                    return unsupported(format!("the pickle opcode 0x{opcode:02x}"));
                }
                _ => return Err(PickleError::InvalidLoadKey(opcode)),
            }
        }
    }
}

/// Returns the object a pickle holds, as the unpickler of the reference loads it from
/// `io.BytesIO(data)`.
pub(crate) fn load(data: &[u8]) -> Result<Pickle<'_>, PickleError> {
    load_from(data, false)
}

/// Returns the object a pickle holds, as the unpickler of the reference loads it from a
/// file of these bytes opened by its path; see the module for the reads it refuses.
pub(crate) fn load_file(data: &[u8]) -> Result<Pickle<'_>, PickleError> {
    load_from(data, true)
}

fn load_from(data: &[u8], from_path: bool) -> Result<Pickle<'_>, PickleError> {
    let mut unpickler = Unpickler::new(data, from_path);
    let root = unpickler.load()?;
    Ok(Pickle {
        nodes: unpickler.nodes,
        root,
    })
}
