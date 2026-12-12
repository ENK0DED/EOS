//! The pickle reader of `gridinterpolator::load_grid_interpolator`.
//!
//! The reference reads the table with a `pickle.Unpickler` whose `find_class` only lets
//! through scipy's `RegularGridInterpolator` (replaced by a stand-in), scipy's `asarray`
//! and the three names numpy arrays are rebuilt with. This is that unpickler for the
//! opcodes of the binary protocols (2 to 5) such a pickle consists of. It builds no Python
//! objects: the values are the [`Object`]s below.
//!
//! What it does not read (the opcodes of the text protocols apart from `GLOBAL`,
//! persistent ids, extension codes, out-of-band buffers, and callables other than the
//! allowed ones) ends with [`PickleError::Unsupported`]. Python's unpickler would go on
//! there, but only into `find_class`, which rejects every other name.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

/// An error of reading a pickle: an exception of Python's unpickler or of `find_class` of
/// the reference, or [`PickleError::Unsupported`].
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
    /// Something Python's unpickler reads and this one does not. Not an exception of the
    /// reference.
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
            Self::Unsupported(what) => write!(f, "Not ported: {what}"),
        }
    }
}

impl PickleError {
    /// Returns the name of the Python exception class.
    pub(crate) fn class_name(&self) -> &'static str {
        match self {
            Self::RanOutOfInput => "EOFError",
            Self::Protocol(_) | Self::BufferSize => "ValueError",
            _ => "UnpicklingError",
        }
    }
}

/// A name `find_class` lets through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Global {
    /// `scipy.interpolate...RegularGridInterpolator`: the stand-in class.
    Interpolator,
    /// `scipy...asarray`, which scipy stores on the interpolator.
    Asarray,
    /// `numpy._core.multiarray._reconstruct` (or `numpy.core.multiarray`).
    Reconstruct,
    /// `numpy.ndarray`.
    Ndarray,
    /// `numpy.dtype`.
    Dtype,
}

/// A numpy array as it is pickled: the state of `ndarray.__setstate__`.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PickledArray {
    /// The shape, `None` until the state is set.
    pub(crate) shape: Option<Vec<usize>>,
    /// The elements as float64 in C order.
    pub(crate) values: Vec<f64>,
}

/// A numpy dtype as it is pickled: `numpy.dtype(code, False, True)` and its byte order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PickledDtype {
    code: String,
    big_endian: bool,
}

/// A value of the pickle.
#[derive(Debug, Clone)]
pub(crate) enum Object {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Rc<str>),
    Bytes(Rc<[u8]>),
    Tuple(Rc<[Object]>),
    List(Rc<RefCell<Vec<Object>>>),
    Dict(Rc<RefCell<Vec<(Object, Object)>>>),
    Global(Global),
    /// An instance of the stand-in class with the state `__setstate__` got, if any.
    Interpolator(Rc<RefCell<Option<Object>>>),
    Array(Rc<RefCell<PickledArray>>),
    Dtype(Rc<RefCell<PickledDtype>>),
}

impl Object {
    /// Returns the name of the Python type, as error messages show it.
    pub(crate) fn type_name(&self) -> &'static str {
        match self {
            Self::None => "NoneType",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Str(_) => "str",
            Self::Bytes(_) => "bytes",
            Self::Tuple(_) => "tuple",
            Self::List(_) => "list",
            Self::Dict(_) => "dict",
            Self::Global(Global::Asarray) => "function",
            Self::Global(Global::Reconstruct) => "builtin_function_or_method",
            Self::Global(_) => "type",
            Self::Interpolator(_) => "_PickledRegularGridInterpolator",
            Self::Array(_) => "ndarray",
            Self::Dtype(_) => "dtype",
        }
    }

    /// Returns the value of a key of a dict that is a string (`dict.get`).
    pub(crate) fn get(&self, key: &str) -> Option<Object> {
        let Self::Dict(items) = self else {
            return None;
        };
        // Later items replace earlier ones of the same key.
        items
            .borrow()
            .iter()
            .rev()
            .find(|(name, _)| matches!(name, Self::Str(name) if &**name == key))
            .map(|(_, value)| value.clone())
    }
}

/// Returns what `find_class` of the reference returns for a name.
fn find_class(module: &str, name: &str) -> Result<Global, PickleError> {
    if module.starts_with("scipy.interpolate") && name == "RegularGridInterpolator" {
        return Ok(Global::Interpolator);
    }
    if module.starts_with("scipy.") && name == "asarray" {
        return Ok(Global::Asarray);
    }
    match (module, name) {
        ("numpy._core.multiarray" | "numpy.core.multiarray", "_reconstruct") => {
            Ok(Global::Reconstruct)
        }
        ("numpy", "ndarray") => Ok(Global::Ndarray),
        ("numpy", "dtype") => Ok(Global::Dtype),
        _ => Err(PickleError::UnexpectedObject {
            module: module.to_owned(),
            name: name.to_owned(),
        }),
    }
}

/// Returns an error for something that is not ported.
fn unsupported<T>(what: impl Into<String>) -> Result<T, PickleError> {
    Err(PickleError::Unsupported(what.into()))
}

/// The unpickler: the data, the stack with its marks and the memo.
struct Unpickler<'a> {
    data: &'a [u8],
    position: usize,
    stack: Vec<Object>,
    marks: Vec<usize>,
    /// By index: a pickle may name any index, and a list up to it could take all memory.
    memo: HashMap<usize, Object>,
}

impl<'a> Unpickler<'a> {
    /// Returns the next bytes of an argument.
    fn read(&mut self, count: usize) -> Result<&'a [u8], PickleError> {
        let end = self
            .position
            .checked_add(count)
            .filter(|&end| end <= self.data.len())
            .ok_or(PickleError::Truncated)?;
        let bytes = &self.data[self.position..end];
        self.position = end;
        Ok(bytes)
    }

    /// Returns an unsigned little-endian integer of 1, 2, 4 or 8 bytes.
    fn read_size(&mut self, bytes: usize) -> Result<usize, PickleError> {
        let mut value = 0_u64;
        for (index, &byte) in self.read(bytes)?.iter().enumerate() {
            value |= u64::from(byte) << (8 * index);
        }
        usize::try_from(value).map_err(|_| PickleError::Truncated)
    }

    /// Returns a line of a text argument without its newline.
    fn read_line(&mut self) -> Result<&'a str, PickleError> {
        let rest = &self.data[self.position..];
        let length = rest
            .iter()
            .position(|&byte| byte == b'\n')
            .ok_or(PickleError::Truncated)?;
        self.position += length + 1;
        std::str::from_utf8(&rest[..length]).or_else(|_| unsupported("a name that is not UTF-8"))
    }

    /// Returns a string argument of a length.
    fn read_str(&mut self, length: usize) -> Result<Object, PickleError> {
        match std::str::from_utf8(self.read(length)?) {
            Ok(text) => Ok(Object::Str(text.into())),
            Err(_) => unsupported("a string that is not UTF-8"),
        }
    }

    fn pop(&mut self) -> Result<Object, PickleError> {
        // An object below a mark is out of reach of an opcode above it.
        if self
            .marks
            .last()
            .is_some_and(|&mark| mark >= self.stack.len())
        {
            return Err(PickleError::UnexpectedMark);
        }
        self.stack.pop().ok_or(PickleError::StackUnderflow)
    }

    fn top(&mut self) -> Result<&mut Object, PickleError> {
        self.stack.last_mut().ok_or(PickleError::StackUnderflow)
    }

    /// Returns the objects above the last mark and removes the mark.
    fn pop_mark(&mut self) -> Result<Vec<Object>, PickleError> {
        let mark = self.marks.pop().ok_or(PickleError::NoMark)?;
        Ok(self.stack.split_off(mark))
    }

    fn memoize(&mut self, index: usize) -> Result<(), PickleError> {
        let object = self
            .stack
            .last()
            .ok_or(PickleError::StackUnderflow)?
            .clone();
        self.memo.insert(index, object);
        Ok(())
    }

    fn get(&mut self, index: usize) -> Result<(), PickleError> {
        let object = self
            .memo
            .get(&index)
            .cloned()
            .ok_or(PickleError::MemoMissing(index))?;
        self.stack.push(object);
        Ok(())
    }

    /// Calls an allowed callable: `REDUCE`.
    fn reduce(callable: &Object, arguments: &Object) -> Result<Object, PickleError> {
        let Object::Tuple(arguments) = arguments else {
            return unsupported("REDUCE with arguments that are no tuple");
        };
        match callable {
            // _reconstruct(ndarray, (0,), b'b'): an empty array that BUILD fills.
            Object::Global(Global::Reconstruct) => match &**arguments {
                [Object::Global(Global::Ndarray), _, _] => Ok(Object::Array(Rc::new(
                    RefCell::new(PickledArray::default()),
                ))),
                _ => unsupported("_reconstruct of another class than numpy.ndarray"),
            },
            // dtype('f8', False, True)
            Object::Global(Global::Dtype) => match &**arguments {
                [Object::Str(code), ..] => Ok(Object::Dtype(Rc::new(RefCell::new(PickledDtype {
                    code: code.to_string(),
                    big_endian: false,
                })))),
                _ => unsupported("a dtype that is not given by its code"),
            },
            Object::Global(Global::Interpolator) if arguments.is_empty() => {
                Ok(Object::Interpolator(Rc::new(RefCell::new(None))))
            }
            _ => unsupported(format!("a call of a {}", callable.type_name())),
        }
    }

    /// Sets the state of an object: `BUILD`.
    fn build(instance: &Object, state: Object) -> Result<(), PickleError> {
        match instance {
            Object::Interpolator(slot) => {
                *slot.borrow_mut() = Some(state);
                Ok(())
            }
            Object::Dtype(dtype) => {
                // (3, '<', None, None, None, -1, -1, 0)
                let Object::Tuple(state) = &state else {
                    return unsupported("a dtype state that is no tuple");
                };
                match state.get(1) {
                    Some(Object::Str(order)) if matches!(&**order, "<" | "|" | "=") => Ok(()),
                    Some(Object::Str(order)) if &**order == ">" => {
                        dtype.borrow_mut().big_endian = true;
                        Ok(())
                    }
                    _ => unsupported("a dtype state without a byte order"),
                }
            }
            Object::Array(array) => {
                // (version, shape, dtype, is_fortran, data)
                let Object::Tuple(state) = &state else {
                    return unsupported("an array state that is no tuple");
                };
                let [
                    _,
                    Object::Tuple(shape),
                    Object::Dtype(dtype),
                    order,
                    Object::Bytes(data),
                ] = &**state
                else {
                    return unsupported("an array state of another form");
                };
                let fortran = match order {
                    Object::Bool(fortran) => *fortran,
                    Object::Int(fortran) => *fortran != 0,
                    _ => return unsupported("an array state without an order"),
                };
                let mut lengths = Vec::with_capacity(shape.len());
                for length in &**shape {
                    match length {
                        Object::Int(length) if *length >= 0 => {
                            lengths.push(usize::try_from(*length).expect("not negative"));
                        }
                        _ => return unsupported("an array shape that is no tuple of sizes"),
                    }
                }
                let values = decode(&dtype.borrow(), data, &lengths, fortran)?;
                *array.borrow_mut() = PickledArray {
                    shape: Some(lengths),
                    values,
                };
                Ok(())
            }
            _ => unsupported(format!("BUILD of a {}", instance.type_name())),
        }
    }

    /// Runs the opcodes up to `STOP` and returns the object it leaves.
    fn load(&mut self) -> Result<Object, PickleError> {
        loop {
            let Some(&opcode) = self.data.get(self.position) else {
                return Err(PickleError::RanOutOfInput);
            };
            self.position += 1;
            match opcode {
                // PROTO
                0x80 => {
                    let protocol = self.read(1)?[0];
                    if protocol > 5 {
                        return Err(PickleError::Protocol(protocol));
                    }
                }
                // FRAME: the frame must be there in full.
                0x95 => {
                    let length = self.read_size(8)?;
                    self.read(length)?;
                    self.position -= length;
                }
                b'.' => return self.pop(),
                b'(' => self.marks.push(self.stack.len()),
                b'N' => self.stack.push(Object::None),
                0x88 => self.stack.push(Object::Bool(true)),
                0x89 => self.stack.push(Object::Bool(false)),
                // BININT, BININT1, BININT2
                b'J' => {
                    let bytes = self.read(4)?;
                    let value = i32::from_le_bytes(bytes.try_into().expect("4 bytes"));
                    self.stack.push(Object::Int(i64::from(value)));
                }
                b'K' => {
                    let value = self.read(1)?[0];
                    self.stack.push(Object::Int(i64::from(value)));
                }
                b'M' => {
                    let bytes = self.read(2)?;
                    let value = u16::from_le_bytes(bytes.try_into().expect("2 bytes"));
                    self.stack.push(Object::Int(i64::from(value)));
                }
                // LONG1: a little-endian two's complement integer of up to 8 bytes here.
                0x8a => {
                    let length = usize::from(self.read(1)?[0]);
                    let bytes = self.read(length)?;
                    if length > 8 {
                        return unsupported("an integer of more than 64 bits");
                    }
                    let negative = bytes.last().is_some_and(|byte| byte & 0x80 != 0);
                    let mut buffer = [if negative { 0xff } else { 0 }; 8];
                    buffer[..length].copy_from_slice(bytes);
                    self.stack.push(Object::Int(i64::from_le_bytes(buffer)));
                }
                // BINFLOAT: big-endian
                b'G' => {
                    let bytes = self.read(8)?;
                    let value = f64::from_be_bytes(bytes.try_into().expect("8 bytes"));
                    self.stack.push(Object::Float(value));
                }
                // SHORT_BINUNICODE, BINUNICODE, BINUNICODE8
                0x8c => {
                    let length = self.read_size(1)?;
                    let text = self.read_str(length)?;
                    self.stack.push(text);
                }
                b'X' => {
                    let length = self.read_size(4)?;
                    let text = self.read_str(length)?;
                    self.stack.push(text);
                }
                0x8d => {
                    let length = self.read_size(8)?;
                    let text = self.read_str(length)?;
                    self.stack.push(text);
                }
                // SHORT_BINBYTES, BINBYTES, BINBYTES8
                b'C' => {
                    let length = self.read_size(1)?;
                    let bytes = self.read(length)?;
                    self.stack.push(Object::Bytes(bytes.into()));
                }
                b'B' => {
                    let length = self.read_size(4)?;
                    let bytes = self.read(length)?;
                    self.stack.push(Object::Bytes(bytes.into()));
                }
                0x8e => {
                    let length = self.read_size(8)?;
                    let bytes = self.read(length)?;
                    self.stack.push(Object::Bytes(bytes.into()));
                }
                // EMPTY_TUPLE, TUPLE1, TUPLE2, TUPLE3, TUPLE
                b')' => self.stack.push(Object::Tuple(Rc::new([]))),
                0x85..=0x87 => {
                    let count = usize::from(opcode - 0x84);
                    let mut items = Vec::with_capacity(count);
                    for _ in 0..count {
                        items.push(self.pop()?);
                    }
                    items.reverse();
                    self.stack.push(Object::Tuple(items.into()));
                }
                b't' => {
                    let items = self.pop_mark()?;
                    self.stack.push(Object::Tuple(items.into()));
                }
                // EMPTY_LIST, APPEND, APPENDS
                b']' => self.stack.push(Object::List(Rc::default())),
                b'a' => {
                    let item = self.pop()?;
                    match self.top()? {
                        Object::List(list) => list.borrow_mut().push(item),
                        other => return unsupported(format!("APPEND to a {}", other.type_name())),
                    }
                }
                b'e' => {
                    let items = self.pop_mark()?;
                    match self.top()? {
                        Object::List(list) => list.borrow_mut().extend(items),
                        other => {
                            return unsupported(format!("APPENDS to a {}", other.type_name()));
                        }
                    }
                }
                // EMPTY_DICT, SETITEM, SETITEMS
                b'}' => self.stack.push(Object::Dict(Rc::default())),
                b's' => {
                    let value = self.pop()?;
                    let key = self.pop()?;
                    match self.top()? {
                        Object::Dict(dict) => dict.borrow_mut().push((key, value)),
                        other => {
                            return unsupported(format!("SETITEM of a {}", other.type_name()));
                        }
                    }
                }
                b'u' => {
                    let items = self.pop_mark()?;
                    if items.len() % 2 != 0 {
                        return unsupported("SETITEMS with an odd number of objects");
                    }
                    match self.top()? {
                        Object::Dict(dict) => {
                            let (pairs, _) = items.as_chunks::<2>();
                            dict.borrow_mut().extend(
                                pairs
                                    .iter()
                                    .map(|[key, value]| (key.clone(), value.clone())),
                            );
                        }
                        other => {
                            return unsupported(format!("SETITEMS of a {}", other.type_name()));
                        }
                    }
                }
                // MEMOIZE, BINPUT, LONG_BINPUT, BINGET, LONG_BINGET
                0x94 => {
                    // The number of memoized objects, as `memo_len` of the C unpickler:
                    // not the index after the largest one.
                    let index = self.memo.len();
                    self.memoize(index)?;
                }
                b'q' => {
                    let index = self.read_size(1)?;
                    self.memoize(index)?;
                }
                b'r' => {
                    let index = self.read_size(4)?;
                    self.memoize(index)?;
                }
                b'h' => {
                    let index = self.read_size(1)?;
                    self.get(index)?;
                }
                b'j' => {
                    let index = self.read_size(4)?;
                    self.get(index)?;
                }
                // GLOBAL (two lines), STACK_GLOBAL
                b'c' => {
                    let module = self.read_line()?;
                    let name = self.read_line()?;
                    self.stack.push(Object::Global(find_class(module, name)?));
                }
                0x93 => {
                    let name = self.pop()?;
                    let module = self.pop()?;
                    let (Object::Str(module), Object::Str(name)) = (&module, &name) else {
                        // "STACK_GLOBAL requires str" of Python
                        return unsupported("STACK_GLOBAL of objects that are no strings");
                    };
                    self.stack.push(Object::Global(find_class(module, name)?));
                }
                // REDUCE
                b'R' => {
                    let arguments = self.pop()?;
                    let callable = self.pop()?;
                    self.stack.push(Self::reduce(&callable, &arguments)?);
                }
                // NEWOBJ: cls.__new__(cls, *args)
                0x81 => {
                    let arguments = self.pop()?;
                    let class = self.pop()?;
                    match (&class, &arguments) {
                        (Object::Global(Global::Interpolator), Object::Tuple(arguments))
                            if arguments.is_empty() =>
                        {
                            self.stack
                                .push(Object::Interpolator(Rc::new(RefCell::new(None))));
                        }
                        _ => return unsupported(format!("NEWOBJ of a {}", class.type_name())),
                    }
                }
                // BUILD
                b'b' => {
                    let state = self.pop()?;
                    let instance = self.top()?.clone();
                    Self::build(&instance, state)?;
                }
                // The other opcodes of pickle, which the pickles in question do not hold.
                b'0'..=b'2'
                | b'F'
                | b'I'
                | b'L'
                | b'P'
                | b'Q'
                | b'S'
                | b'T'
                | b'U'
                | b'V'
                | b'd'
                | b'g'
                | b'i'
                | b'l'
                | b'o'
                | b'p'
                | 0x82..=0x84
                | 0x8b
                | 0x8f..=0x92
                | 0x96..=0x98 => return unsupported(format!("the pickle opcode 0x{opcode:02x}")),
                _ => return Err(PickleError::InvalidLoadKey(opcode)),
            }
        }
    }
}

/// Returns the elements of an array state as float64 in C order (`np.asarray(array,
/// dtype=float)`).
fn decode(
    dtype: &PickledDtype,
    data: &[u8],
    shape: &[usize],
    fortran: bool,
) -> Result<Vec<f64>, PickleError> {
    // Integers above 2^53 round to the nearest double, as numpy converts them.
    #[allow(clippy::cast_precision_loss)]
    let (size, convert): (usize, fn(&[u8]) -> f64) = match dtype.code.as_str() {
        "f8" => (8, |b| f64::from_le_bytes(b.try_into().expect("8 bytes"))),
        "f4" => (4, |b| {
            f64::from(f32::from_le_bytes(b.try_into().expect("4 bytes")))
        }),
        "i8" => (8, |b| {
            i64::from_le_bytes(b.try_into().expect("8 bytes")) as f64
        }),
        "i4" => (4, |b| {
            f64::from(i32::from_le_bytes(b.try_into().expect("4 bytes")))
        }),
        "i2" => (2, |b| {
            f64::from(i16::from_le_bytes(b.try_into().expect("2 bytes")))
        }),
        "i1" => (1, |b| f64::from(i8::from_le_bytes([b[0]]))),
        "u8" => (8, |b| {
            u64::from_le_bytes(b.try_into().expect("8 bytes")) as f64
        }),
        "u4" => (4, |b| {
            f64::from(u32::from_le_bytes(b.try_into().expect("4 bytes")))
        }),
        "u2" => (2, |b| {
            f64::from(u16::from_le_bytes(b.try_into().expect("2 bytes")))
        }),
        "u1" => (1, |b| f64::from(b[0])),
        "b1" => (1, |b| f64::from(u8::from(b[0] != 0))),
        other => return unsupported(format!("an array of dtype {other}")),
    };
    let count = shape
        .iter()
        .try_fold(1_usize, |product, &length| product.checked_mul(length))
        .ok_or(PickleError::BufferSize)?;
    if count.checked_mul(size) != Some(data.len()) {
        return Err(PickleError::BufferSize);
    }
    let stored: Vec<f64> = data
        .chunks_exact(size)
        .map(|element| {
            if dtype.big_endian {
                let mut reversed = element.to_vec();
                reversed.reverse();
                convert(&reversed)
            } else {
                convert(element)
            }
        })
        .collect();
    if !fortran || shape.len() < 2 {
        return Ok(stored);
    }
    // Column-major data: element `index` in C order lies at the position whose first
    // index runs fastest.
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

/// Returns the object a pickle holds, as the unpickler of the reference loads it.
pub(crate) fn load(data: &[u8]) -> Result<Object, PickleError> {
    Unpickler {
        data,
        position: 0,
        stack: Vec::new(),
        marks: Vec::new(),
        memo: HashMap::new(),
    }
    .load()
}
