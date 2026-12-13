//! `pickle.dump(value, file)` and `pickle.load(file)` of Python 3.13 (the C pickler of
//! `_pickle.c`) for the values `cache_in_file` stores: `None`, `bool`, `int`, `float`,
//! `str`, `bytes`, `list`, `tuple`, `dict`, `set` and `frozenset`.
//!
//! [`dumps`] writes protocol 4 (`pickle.DEFAULT_PROTOCOL`) with the opcodes, batches of
//! 1000, frames of 64 KiB and the memo of the C pickler. The Rust values have no object
//! identity: an object that Python's value holds twice is written twice (Python writes a
//! `BINGET` the second time), except the objects CPython keeps once for the process (the
//! empty `str`, `str` of one character up to U+00FF, `bytes` of at most one byte), which
//! [`dumps`] memoizes by value as the C pickler does by identity. So the bytes are those
//! of Python for values whose other `str`, `bytes` and containers are distinct objects.
//!
//! [`loads`] reads the opcodes protocols 2 to 5 write for these types, with the messages of
//! the C unpickler for bad data. A value Python holds twice comes back as two equal values.
//! Opcodes of other objects (`GLOBAL`, `REDUCE`, `BUILD`, ...) and of protocol 0 and 1 text
//! raise `Unported`, as do recursive objects.

use std::collections::HashMap;

use eos_coremodel::error::PyError;
use eos_pydantic::value::{Dict, Int, Value, py_hash, py_set};

use crate::cachebox::unhashable_type;
use num_bigint::{BigInt, Sign};

/// `pickle.DEFAULT_PROTOCOL` of Python 3.13.
pub const DEFAULT_PROTOCOL: u8 = 4;

/// `pickle.HIGHEST_PROTOCOL`.
pub const HIGHEST_PROTOCOL: u8 = 5;

/// `_FRAME_SIZE_TARGET`: a frame is closed once it holds this many bytes, and a `str` or
/// `bytes` of at least this size is written outside of frames.
const FRAME_SIZE_TARGET: usize = 64 * 1024;

/// `_FRAME_SIZE_MIN`: a shorter frame is written without its `FRAME` opcode.
const FRAME_SIZE_MIN: usize = 4;

/// Items per `APPENDS`, `SETITEMS` and `ADDITEMS`.
const BATCHSIZE: usize = 1000;

/// `Py_C_RECURSION_LIMIT` of CPython 3.13: the levels of C recursion `pickle.dump` may
/// use when called from Python code (every object costs one, a list or dict two).
pub const C_RECURSION_LIMIT: usize = 10_000;

const MARK: u8 = b'(';
const STOP: u8 = b'.';
const POP: u8 = b'0';
const POP_MARK: u8 = b'1';
const DUP: u8 = b'2';
const BINFLOAT: u8 = b'G';
const BININT: u8 = b'J';
const BININT1: u8 = b'K';
const BININT2: u8 = b'M';
const NONE: u8 = b'N';
const BINUNICODE: u8 = b'X';
const APPEND: u8 = b'a';
const BINGET: u8 = b'h';
const LONG_BINGET: u8 = b'j';
const BINPUT: u8 = b'q';
const LONG_BINPUT: u8 = b'r';
const APPENDS: u8 = b'e';
const LIST: u8 = b'l';
const DICT: u8 = b'd';
const EMPTY_DICT: u8 = b'}';
const EMPTY_LIST: u8 = b']';
const SETITEM: u8 = b's';
const SETITEMS: u8 = b'u';
const TUPLE: u8 = b't';
const EMPTY_TUPLE: u8 = b')';
const SHORT_BINBYTES: u8 = b'C';
const BINBYTES: u8 = b'B';
const PROTO: u8 = 0x80;
const TUPLE1: u8 = 0x85;
const TUPLE2: u8 = 0x86;
const TUPLE3: u8 = 0x87;
const NEWTRUE: u8 = 0x88;
const NEWFALSE: u8 = 0x89;
const LONG1: u8 = 0x8a;
const LONG4: u8 = 0x8b;
const SHORT_BINUNICODE: u8 = 0x8c;
const BINUNICODE8: u8 = 0x8d;
const BINBYTES8: u8 = 0x8e;
const EMPTY_SET: u8 = 0x8f;
const ADDITEMS: u8 = 0x90;
const FROZENSET: u8 = 0x91;
const MEMOIZE: u8 = 0x94;
const FRAME: u8 = 0x95;

/// Opcodes Python knows that [`loads`] does not port, with their names.
const NOT_PORTED: [(u8, &str); 25] = [
    (b'c', "GLOBAL"),
    (0x93, "STACK_GLOBAL"),
    (b'R', "REDUCE"),
    (b'b', "BUILD"),
    (0x81, "NEWOBJ"),
    (0x92, "NEWOBJ_EX"),
    (b'i', "INST"),
    (b'o', "OBJ"),
    (b'P', "PERSID"),
    (b'Q', "BINPERSID"),
    (0x82, "EXT1"),
    (0x83, "EXT2"),
    (0x84, "EXT4"),
    (b'S', "STRING"),
    (b'T', "BINSTRING"),
    (b'U', "SHORT_BINSTRING"),
    (b'V', "UNICODE"),
    (b'I', "INT"),
    (b'L', "LONG"),
    (b'F', "FLOAT"),
    (b'p', "PUT"),
    (b'g', "GET"),
    (0x96, "BYTEARRAY8"),
    (0x97, "NEXT_BUFFER"),
    (0x98, "READONLY_BUFFER"),
];

fn unpickling_error(message: impl Into<String>) -> PyError {
    PyError::new("UnpicklingError", message)
}

// ------------------------------------------------------------------------------ dumps

/// The output of the pickler: what is written and the frame being filled.
struct Framer {
    out: Vec<u8>,
    frame: Vec<u8>,
}

impl Framer {
    /// `_Framer.commit_frame`: writes the frame once it is full (or always with `force`).
    fn commit(&mut self, force: bool) {
        if self.frame.len() >= FRAME_SIZE_TARGET || force {
            if self.frame.len() >= FRAME_SIZE_MIN {
                self.out.push(FRAME);
                self.out
                    .extend_from_slice(&(self.frame.len() as u64).to_le_bytes());
            }
            self.out.append(&mut self.frame);
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        self.frame.extend_from_slice(bytes);
    }

    /// A `str` or `bytes` of its header and data: outside of frames from 64 KiB on.
    fn write_data(&mut self, header: &[u8], data: &[u8]) {
        if data.len() >= FRAME_SIZE_TARGET {
            self.commit(true);
            self.out.extend_from_slice(header);
            self.out.extend_from_slice(data);
        } else {
            self.write(header);
            self.write(data);
        }
    }
}

/// A `str` or `bytes` that CPython keeps once for the process.
#[derive(PartialEq, Eq, Hash)]
enum Singleton {
    Str(String),
    Bytes(Vec<u8>),
}

fn singleton(value: &Value) -> Option<Singleton> {
    match value {
        Value::Str(text) => {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (None, _) => Some(Singleton::Str(String::new())),
                (Some(c), None) if u32::from(c) <= 0xff => Some(Singleton::Str(text.clone())),
                _ => None,
            }
        }
        Value::Bytes(bytes) if bytes.len() <= 1 => Some(Singleton::Bytes(bytes.clone())),
        _ => None,
    }
}

enum Task<'a> {
    Save(&'a Value),
    Op(u8),
    Memoize(Option<Singleton>),
}

struct Pickler {
    framer: Framer,
    memo_len: u32,
    singletons: HashMap<Singleton, u32>,
}

/// `encode_long`: the two's complement bytes of a nonzero int, little-endian, as few as
/// `(bit_length >> 3) + 1` with a redundant sign byte of a negative int dropped.
fn encode_long(int: &BigInt) -> Vec<u8> {
    let mut bytes = int.to_signed_bytes_le();
    let bits = usize::try_from(int.bits()).unwrap_or(usize::MAX);
    let nbytes = (bits >> 3) + 1;
    let fill = if int.sign() == Sign::Minus { 0xff } else { 0 };
    bytes.resize(nbytes.max(bytes.len()), fill);
    bytes.truncate(nbytes);
    if int.sign() == Sign::Minus
        && bytes.len() > 1
        && bytes[bytes.len() - 1] == 0xff
        && bytes[bytes.len() - 2] & 0x80 != 0
    {
        bytes.pop();
    }
    bytes
}

fn type_not_ported(value: &Value) -> PyError {
    PyError::unported(format!(
        "pickle of a '{}' object is not ported",
        value.type_name()
    ))
}

impl Pickler {
    fn memoize(&mut self, key: Option<Singleton>) {
        self.framer.write(&[MEMOIZE]);
        if let Some(key) = key {
            self.singletons.insert(key, self.memo_len);
        }
        self.memo_len += 1;
    }

    fn write_int(&mut self, int: &Int) {
        if let Some(small) = int.as_i64() {
            if let Ok(byte) = u8::try_from(small) {
                self.framer.write(&[BININT1, byte]);
                return;
            }
            if let Ok(word) = u16::try_from(small) {
                let [a, b] = word.to_le_bytes();
                self.framer.write(&[BININT2, a, b]);
                return;
            }
            if let Ok(long) = i32::try_from(small) {
                self.framer.write(&[BININT]);
                self.framer.write(&long.to_le_bytes());
                return;
            }
        }
        let bytes = encode_long(&int.to_big());
        match u8::try_from(bytes.len()) {
            Ok(n) => self.framer.write(&[LONG1, n]),
            Err(_) => {
                self.framer.write(&[LONG4]);
                let n = i32::try_from(bytes.len()).unwrap_or(i32::MAX);
                self.framer.write(&n.to_le_bytes());
            }
        }
        self.framer.write(&bytes);
    }

    fn write_data(&mut self, short: u8, long: u8, huge: u8, data: &[u8]) {
        let mut header = Vec::with_capacity(9);
        if let Ok(n) = u8::try_from(data.len()) {
            header.extend_from_slice(&[short, n]);
        } else if let Ok(n) = u32::try_from(data.len()) {
            header.push(long);
            header.extend_from_slice(&n.to_le_bytes());
        } else {
            header.push(huge);
            header.extend_from_slice(&(data.len() as u64).to_le_bytes());
        }
        self.framer.write_data(&header, data);
    }

    /// `save(obj)`: writes a leaf, or the opening of a container and its tasks.
    fn save<'a>(&mut self, value: &'a Value, tasks: &mut Vec<Task<'a>>) -> Result<(), PyError> {
        self.framer.commit(false);
        let key = singleton(value);
        if let Some(index) = key.as_ref().and_then(|key| self.singletons.get(key)) {
            match u8::try_from(*index) {
                Ok(index) => self.framer.write(&[BINGET, index]),
                Err(_) => {
                    self.framer.write(&[LONG_BINGET]);
                    self.framer.write(&index.to_le_bytes());
                }
            }
            return Ok(());
        }
        match value {
            Value::None => self.framer.write(&[NONE]),
            Value::Bool(true) => self.framer.write(&[NEWTRUE]),
            Value::Bool(false) => self.framer.write(&[NEWFALSE]),
            Value::Int(int) => self.write_int(int),
            Value::Float(float) => {
                self.framer.write(&[BINFLOAT]);
                self.framer.write(&float.to_be_bytes());
            }
            Value::Str(text) => {
                self.write_data(SHORT_BINUNICODE, BINUNICODE, BINUNICODE8, text.as_bytes());
                self.memoize(key);
            }
            Value::Bytes(bytes) => {
                self.write_data(SHORT_BINBYTES, BINBYTES, BINBYTES8, bytes);
                self.memoize(key);
            }
            Value::Tuple(items) if items.is_empty() => self.framer.write(&[EMPTY_TUPLE]),
            Value::Tuple(items) => {
                tasks.push(Task::Memoize(None));
                match items.len() {
                    1 => tasks.push(Task::Op(TUPLE1)),
                    2 => tasks.push(Task::Op(TUPLE2)),
                    3 => tasks.push(Task::Op(TUPLE3)),
                    _ => tasks.push(Task::Op(TUPLE)),
                }
                tasks.extend(items.iter().rev().map(Task::Save));
                if items.len() > 3 {
                    tasks.push(Task::Op(MARK));
                }
            }
            Value::List(items) => {
                self.framer.write(&[EMPTY_LIST]);
                self.memoize(None);
                if let [item] = items.as_slice() {
                    tasks.push(Task::Op(APPEND));
                    tasks.push(Task::Save(item));
                } else if !items.is_empty() {
                    // batch_list_exact: a last batch of one item is an APPENDS too.
                    for batch in items.chunks(BATCHSIZE).rev() {
                        tasks.push(Task::Op(APPENDS));
                        tasks.extend(batch.iter().rev().map(Task::Save));
                        tasks.push(Task::Op(MARK));
                    }
                }
            }
            Value::Dict(dict) => {
                self.framer.write(&[EMPTY_DICT]);
                self.memoize(None);
                let pairs: Vec<(&Value, &Value)> = dict.iter().collect();
                if let [(key, item)] = pairs.as_slice() {
                    tasks.push(Task::Op(SETITEM));
                    tasks.push(Task::Save(item));
                    tasks.push(Task::Save(key));
                } else if !pairs.is_empty() {
                    // batch_dict_exact: a full last batch is followed by an empty one.
                    let mut batches: Vec<&[(&Value, &Value)]> = pairs.chunks(BATCHSIZE).collect();
                    if pairs.len().is_multiple_of(BATCHSIZE) {
                        batches.push(&[]);
                    }
                    for batch in batches.into_iter().rev() {
                        tasks.push(Task::Op(SETITEMS));
                        for (key, item) in batch.iter().rev() {
                            tasks.push(Task::Save(item));
                            tasks.push(Task::Save(key));
                        }
                        tasks.push(Task::Op(MARK));
                    }
                }
            }
            Value::Set(items) => {
                self.framer.write(&[EMPTY_SET]);
                self.memoize(None);
                if !items.is_empty() {
                    let mut batches: Vec<&[Value]> = items.chunks(BATCHSIZE).collect();
                    if items.len().is_multiple_of(BATCHSIZE) {
                        batches.push(&[]);
                    }
                    for batch in batches.into_iter().rev() {
                        tasks.push(Task::Op(ADDITEMS));
                        tasks.extend(batch.iter().rev().map(Task::Save));
                        tasks.push(Task::Op(MARK));
                    }
                }
            }
            Value::FrozenSet(items) => {
                self.framer.write(&[MARK]);
                tasks.push(Task::Memoize(None));
                tasks.push(Task::Op(FROZENSET));
                tasks.extend(items.iter().rev().map(Task::Save));
            }
            Value::Enum(_) | Value::Model(_) | Value::Exception(_) | Value::Ext(_) => {
                return Err(type_not_ported(value));
            }
        }
        Ok(())
    }
}

/// The levels of C recursion `save` uses for `value`, or the error past the limit.
fn check_depth(value: &Value) -> Result<(), PyError> {
    let cost = |value: &Value| match value {
        Value::List(_) | Value::Dict(_) => 2,
        _ => 1,
    };
    let mut stack: Vec<(&Value, usize)> = vec![(value, cost(value))];
    while let Some((value, depth)) = stack.pop() {
        if depth > C_RECURSION_LIMIT {
            return Err(PyError::new(
                "RecursionError",
                "maximum recursion depth exceeded while pickling an object",
            ));
        }
        match value {
            Value::List(items)
            | Value::Tuple(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => {
                for item in items {
                    stack.push((item, depth + cost(item)));
                }
            }
            Value::Dict(dict) => {
                for (key, item) in dict.iter() {
                    stack.push((key, depth + cost(key)));
                    stack.push((item, depth + cost(item)));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// `pickle.dumps(value)`: protocol 4.
///
/// # Errors
///
/// `RecursionError` for a value nested deeper than the C pickler goes, `Unported` for
/// objects other than the types of the module documentation.
pub fn dumps(value: &Value) -> Result<Vec<u8>, PyError> {
    check_depth(value)?;
    let mut pickler = Pickler {
        framer: Framer {
            out: vec![PROTO, DEFAULT_PROTOCOL],
            frame: Vec::new(),
        },
        memo_len: 0,
        singletons: HashMap::new(),
    };
    let mut tasks = vec![Task::Save(value)];
    while let Some(task) = tasks.pop() {
        match task {
            Task::Save(value) => pickler.save(value, &mut tasks)?,
            Task::Op(op) => pickler.framer.write(&[op]),
            Task::Memoize(key) => pickler.memoize(key),
        }
    }
    pickler.framer.write(&[STOP]);
    pickler.framer.commit(true);
    Ok(pickler.framer.out)
}

// ------------------------------------------------------------------------------ loads

/// An object of the unpickler; containers hold the indexes of their items.
enum Node {
    Leaf(Value),
    List(Vec<usize>),
    Tuple(Vec<usize>),
    /// The keys (resolved when they are set) and the node of each value as `Value::Int`.
    Dict(Dict),
    Set(Vec<Value>),
    FrozenSet(Vec<Value>),
}

/// The most [`loads`] materializes, in bytes as [`weight`] counts them (1 GiB).
pub const MAX_LOAD_SIZE: u64 = 1 << 30;

/// The deepest value [`loads`] builds (a `Value` drops recursively, see `stack::deep` of
/// eos-pydantic); Python has no limit.
pub const MAX_LOAD_DEPTH: u64 = 20_000;

/// The budget of [`loads_with`]: what the port refuses where Python, which shares the
/// objects a pickle references more than once, builds them once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes (as [`weight`] counts them) the values built may take together:
    /// every copy of a shared object counts, and so do keys and set items.
    pub max_size: u64,
    /// The deepest value, keys and set items included.
    pub max_depth: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_size: MAX_LOAD_SIZE,
            max_depth: MAX_LOAD_DEPTH,
        }
    }
}

/// What a value of one object takes: the `Value` and the bytes of its str, bytes or int.
#[must_use]
pub fn weight(value: &Value) -> u64 {
    let payload = match value {
        Value::Str(text) => text.len() as u64,
        Value::Bytes(bytes) => bytes.len() as u64,
        Value::Int(Int::Big(big)) => big.bits().div_ceil(8),
        _ => 0,
    };
    (std::mem::size_of::<Value>() as u64).saturating_add(payload)
}

/// The size and depth of a built value (see [`Limits`]).
#[derive(Debug, Clone, Copy, Default)]
struct Extent {
    size: u64,
    depth: u64,
}

impl Extent {
    fn add(self, other: Extent) -> Extent {
        Extent {
            size: self.size.saturating_add(other.size),
            depth: self.depth.max(other.depth),
        }
    }
}

struct Unpickler<'a> {
    data: &'a [u8],
    pos: usize,
    nodes: Vec<Node>,
    stack: Vec<usize>,
    marks: Vec<usize>,
    memo: HashMap<u64, usize>,
    limits: Limits,
    /// The bytes built so far (never less: a moved value is counted once).
    spent: u64,
    /// The keys of a dict node, the items of a set node: their size and depth.
    held: HashMap<usize, Extent>,
    /// The bytes of parser state made so far (nodes, stack slots, memo entries) and of
    /// what was read from the file, counted before each is allocated and never less.
    parsed: u64,
    /// Per node: referenced more than once (memoized or duplicated), so never freed.
    pinned: Vec<bool>,
    /// Nodes nothing refers to any more, freed when they are the last of `nodes`.
    garbage: std::collections::HashSet<usize>,
}

/// What a node, its stack slot and its flag take while the pickle is parsed.
const NODE_STATE: u64 = (std::mem::size_of::<Node>() + std::mem::size_of::<usize>() + 1) as u64;

fn index_value(node: usize) -> Value {
    Value::Int(Int::from(i64::try_from(node).unwrap_or(i64::MAX)))
}

fn node_of(value: &Value) -> usize {
    match value {
        Value::Int(Int::Small(node)) => usize::try_from(*node).unwrap_or(usize::MAX),
        _ => usize::MAX,
    }
}

/// A parser state the allocator does not grant.
fn out_of_memory() -> PyError {
    PyError::new("MemoryError", "")
}

impl Unpickler<'_> {
    /// Adds `size` to the parser state, refusing past the budget (before it is allocated).
    fn charge(&mut self, size: u64) -> Result<(), PyError> {
        self.parsed = self.parsed.saturating_add(size);
        if self.parsed > self.limits.max_size {
            return Err(PyError::unported(format!(
                "a pickle whose parsing takes more than {} bytes is not ported",
                self.limits.max_size
            )));
        }
        Ok(())
    }

    /// A stack slot for one more item.
    fn reserve_slot(&mut self) -> Result<(), PyError> {
        self.charge(std::mem::size_of::<usize>() as u64)?;
        self.stack.try_reserve(1).map_err(|_| out_of_memory())
    }

    /// The node `node` is no longer on the stack nor in a container: freed with what
    /// only it refers to, as far as those are the last nodes made.
    fn discard(&mut self, node: usize) {
        if self.pinned.get(node).copied().unwrap_or(true) {
            return;
        }
        self.garbage.insert(node);
        while let Some(last) = self.nodes.len().checked_sub(1) {
            if !self.garbage.remove(&last) {
                break;
            }
            let kids = self.children(last);
            self.nodes.pop();
            self.pinned.pop();
            self.held.remove(&last);
            for kid in kids {
                if !self.pinned.get(kid).copied().unwrap_or(true) {
                    self.garbage.insert(kid);
                }
            }
        }
    }

    fn read(&mut self, n: usize) -> Result<&[u8], PyError> {
        self.charge(n as u64)?;
        let end = self
            .pos
            .checked_add(n)
            .filter(|end| *end <= self.data.len())
            .ok_or_else(|| unpickling_error("pickle data was truncated"))?;
        let bytes = &self.data[self.pos..end];
        self.pos = end;
        Ok(bytes)
    }

    fn read_array<const N: usize>(&mut self) -> Result<[u8; N], PyError> {
        let bytes = self.read(N)?;
        let mut array = [0u8; N];
        array.copy_from_slice(bytes);
        Ok(array)
    }

    fn read_u8(&mut self) -> Result<u8, PyError> {
        Ok(self.read_array::<1>()?[0])
    }

    fn read_u32(&mut self) -> Result<u32, PyError> {
        Ok(u32::from_le_bytes(self.read_array()?))
    }

    fn read_u64(&mut self) -> Result<u64, PyError> {
        Ok(u64::from_le_bytes(self.read_array()?))
    }

    fn fence(&self) -> usize {
        self.marks.last().copied().unwrap_or(0)
    }

    /// `Pdata_stack_underflow`.
    fn underflow(&self) -> PyError {
        unpickling_error(if self.marks.is_empty() {
            "unpickling stack underflow"
        } else {
            "unexpected MARK found"
        })
    }

    fn push(&mut self, node: Node) -> Result<(), PyError> {
        self.charge(NODE_STATE)?;
        self.nodes.try_reserve(1).map_err(|_| out_of_memory())?;
        self.pinned.try_reserve(1).map_err(|_| out_of_memory())?;
        self.stack.try_reserve(1).map_err(|_| out_of_memory())?;
        self.nodes.push(node);
        self.pinned.push(false);
        self.stack.push(self.nodes.len() - 1);
        Ok(())
    }

    fn push_leaf(&mut self, value: Value) -> Result<(), PyError> {
        self.push(Node::Leaf(value))
    }

    fn top(&self) -> Result<usize, PyError> {
        if self.stack.len() <= self.fence() {
            return Err(self.underflow());
        }
        Ok(self.stack[self.stack.len() - 1])
    }

    fn pop(&mut self) -> Result<usize, PyError> {
        let top = self.top()?;
        self.stack.pop();
        Ok(top)
    }

    /// `marker()`: the stack position of the last mark, which is removed.
    fn marker(&mut self) -> Result<usize, PyError> {
        self.marks
            .pop()
            .ok_or_else(|| unpickling_error("could not find MARK"))
    }

    fn put(&mut self, index: u64) -> Result<(), PyError> {
        let top = self.top()?;
        self.charge(2 * std::mem::size_of::<u64>() as u64)?;
        self.memo.try_reserve(1).map_err(|_| out_of_memory())?;
        if let Some(pinned) = self.pinned.get_mut(top) {
            *pinned = true;
        }
        self.memo.insert(index, top);
        Ok(())
    }

    fn get(&mut self, index: u64) -> Result<(), PyError> {
        let node = *self
            .memo
            .get(&index)
            .ok_or_else(|| unpickling_error(format!("Memo value not found at index {index}")))?;
        self.reserve_slot()?;
        self.stack.push(node);
        Ok(())
    }

    fn type_name(&self, node: usize) -> &'static str {
        match &self.nodes[node] {
            Node::Leaf(value) => match value {
                Value::None => "NoneType",
                Value::Bool(_) => "bool",
                Value::Int(_) => "int",
                Value::Float(_) => "float",
                Value::Str(_) => "str",
                _ => "bytes",
            },
            Node::List(_) => "list",
            Node::Tuple(_) => "tuple",
            Node::Dict(_) => "dict",
            Node::Set(_) => "set",
            Node::FrozenSet(_) => "frozenset",
        }
    }

    /// The items from `start` on, taken off the stack.
    fn take_from(&mut self, start: usize) -> Result<Vec<usize>, PyError> {
        if start < self.fence() || start > self.stack.len() {
            return Err(self.underflow());
        }
        Ok(self.stack.split_off(start))
    }

    /// `do_append(x)`.
    fn append_from(&mut self, x: usize) -> Result<(), PyError> {
        if x > self.stack.len() || x <= self.fence() {
            return Err(self.underflow());
        }
        if x == self.stack.len() {
            return Ok(());
        }
        let target = self.stack[x - 1];
        let items = self.stack.split_off(x);
        match &mut self.nodes[target] {
            Node::List(list) => list.extend(items),
            _ => {
                return Err(PyError::unported(format!(
                    "APPENDS to a '{}' object is not ported",
                    self.type_name(target)
                )));
            }
        }
        Ok(())
    }

    /// A key or a set item: its value, which must be hashable.
    fn hashable(&mut self, node: usize, for_set: bool) -> Result<(Value, Extent), PyError> {
        let (value, extent) = self.resolve(node)?;
        if let Some(type_name) = unhashable_type(&value) {
            return Err(PyError::type_error(format!(
                "unhashable type: '{type_name}'"
            )));
        }
        if for_set && py_hash(&value).is_none() {
            return Err(PyError::unported(format!(
                "the order of a set of '{}' objects is not ported",
                value.type_name()
            )));
        }
        Ok((value, extent))
    }

    /// Counts a key or set item `extent` into the container `target`.
    fn hold(&mut self, target: usize, extent: Extent) {
        let held = self.held.entry(target).or_default();
        *held = held.add(extent);
    }

    /// `do_setitems(x)`.
    fn setitems_from(&mut self, x: usize) -> Result<(), PyError> {
        if x > self.stack.len() || x <= self.fence() {
            return Err(self.underflow());
        }
        if x == self.stack.len() {
            return Ok(());
        }
        if !(self.stack.len() - x).is_multiple_of(2) {
            return Err(unpickling_error("odd number of items for SETITEMS"));
        }
        let target = self.stack[x - 1];
        if !matches!(self.nodes[target], Node::Dict(_)) {
            return Err(PyError::unported(format!(
                "SETITEMS to a '{}' object is not ported",
                self.type_name(target)
            )));
        }
        let items = self.stack.split_off(x);
        for pair in items.as_chunks::<2>().0 {
            let (key, extent) = self.hashable(pair[0], false)?;
            self.discard(pair[0]);
            self.hold(target, extent);
            if let Node::Dict(dict) = &mut self.nodes[target] {
                dict.insert(key, index_value(pair[1]));
            }
        }
        Ok(())
    }

    fn additems(&mut self) -> Result<(), PyError> {
        let mark = self.marker()?;
        if mark > self.stack.len() || mark <= self.fence() {
            return Err(self.underflow());
        }
        if mark == self.stack.len() {
            return Ok(());
        }
        let target = self.stack[mark - 1];
        if !matches!(self.nodes[target], Node::Set(_)) {
            return Err(PyError::unported(format!(
                "ADDITEMS to a '{}' object is not ported",
                self.type_name(target)
            )));
        }
        let items = self.stack.split_off(mark);
        let mut values = Vec::with_capacity(items.len());
        for item in items {
            let (value, extent) = self.hashable(item, true)?;
            self.discard(item);
            self.hold(target, extent);
            values.push(value);
        }
        if let Node::Set(set) = &mut self.nodes[target] {
            set.extend(values);
        }
        Ok(())
    }

    fn tuple(&mut self, count: usize) -> Result<(), PyError> {
        if self.stack.len() < count {
            return Err(self.underflow());
        }
        let items = self.take_from(self.stack.len() - count)?;
        self.push(Node::Tuple(items))
    }

    /// The items of a container node.
    fn children(&self, node: usize) -> Vec<usize> {
        match &self.nodes[node] {
            Node::List(items) | Node::Tuple(items) => items.clone(),
            Node::Dict(dict) => dict.iter().map(|(_, value)| node_of(value)).collect(),
            _ => Vec::new(),
        }
    }

    /// Adds `size` to the bytes built, refusing past the budget.
    fn spend(&mut self, size: u64) -> Result<(), PyError> {
        self.spent = self.spent.saturating_add(size);
        if self.spent > self.limits.max_size {
            return Err(PyError::unported(format!(
                "a pickle that builds more than {} bytes (shared objects are copied) is not \
                 ported",
                self.limits.max_size
            )));
        }
        Ok(())
    }

    /// The value of a node with its size and depth, its shared nodes copied, without
    /// recursion. Every copy is counted against the budget before it is made.
    fn resolve(&mut self, root: usize) -> Result<(Value, Extent), PyError> {
        if root >= self.nodes.len() {
            return Err(PyError::unported("a pickle the port cannot follow"));
        }
        if let Node::Leaf(value) = &self.nodes[root] {
            let extent = Extent {
                size: weight(value),
                depth: 1,
            };
            self.spend(extent.size)?;
            if let Node::Leaf(value) = &self.nodes[root] {
                return Ok((value.clone(), extent));
            }
        }
        let recursive = || PyError::unported("a pickle of a recursive object is not ported");
        // The references to each node below the root: a value moves into its last user.
        let mut refs: HashMap<usize, usize> = HashMap::new();
        let mut seen: std::collections::HashSet<usize> = std::collections::HashSet::new();
        let mut todo = vec![root];
        while let Some(node) = todo.pop() {
            if node >= self.nodes.len() {
                return Err(PyError::unported("a pickle the port cannot follow"));
            }
            if !seen.insert(node) {
                continue;
            }
            for kid in self.children(node) {
                *refs.entry(kid).or_insert(0) += 1;
                todo.push(kid);
            }
        }
        let mut done: HashMap<usize, (Value, Extent)> = HashMap::new();
        let mut on_path: std::collections::HashSet<usize> = std::collections::HashSet::new();
        let mut stack: Vec<(usize, bool)> = vec![(root, false)];
        while let Some((node, expanded)) = stack.pop() {
            if done.contains_key(&node) {
                continue;
            }
            let kids = self.children(node);
            if !expanded {
                if !on_path.insert(node) {
                    return Err(recursive());
                }
                stack.push((node, true));
                for kid in kids.iter().rev() {
                    if !done.contains_key(kid) {
                        if on_path.contains(kid) {
                            return Err(recursive());
                        }
                        stack.push((*kid, false));
                    }
                }
                continue;
            }
            on_path.remove(&node);
            let held = self.held.get(&node).copied().unwrap_or_default();
            // The node itself, its keys or set items (cloned out of the node), and a copy
            // of every kid that another user still needs.
            let own = match &self.nodes[node] {
                Node::Leaf(value) => weight(value),
                _ => std::mem::size_of::<Value>() as u64,
            };
            let mut cost = own.saturating_add(held.size);
            let mut extent = Extent {
                size: cost,
                depth: held.depth.saturating_add(1),
            };
            let mut last_use = Vec::with_capacity(kids.len());
            for kid in &kids {
                let kid_extent = done.get(kid).map(|(_, e)| *e).unwrap_or_default();
                extent = extent.add(Extent {
                    size: kid_extent.size,
                    depth: kid_extent.depth.saturating_add(1),
                });
                let left = refs.entry(*kid).or_insert(1);
                *left = left.saturating_sub(1);
                last_use.push(*left == 0);
                if *left > 0 {
                    cost = cost.saturating_add(kid_extent.size);
                }
            }
            if extent.depth > self.limits.max_depth {
                return Err(PyError::unported(format!(
                    "a pickle nested deeper than {} levels is not ported",
                    self.limits.max_depth
                )));
            }
            self.spend(cost)?;
            let mut last_use = last_use.into_iter();
            let mut take = |kid: usize| -> Value {
                if last_use.next().unwrap_or(false) {
                    done.remove(&kid).map(|(v, _)| v).unwrap_or(Value::None)
                } else {
                    done.get(&kid)
                        .map(|(v, _)| v.clone())
                        .unwrap_or(Value::None)
                }
            };
            let value = match &self.nodes[node] {
                Node::Leaf(value) => value.clone(),
                Node::List(items) => Value::List(items.iter().map(|kid| take(*kid)).collect()),
                Node::Tuple(items) => Value::Tuple(items.iter().map(|kid| take(*kid)).collect()),
                Node::Dict(dict) => {
                    let mut out = Dict::new();
                    for (key, value) in dict.iter() {
                        out.insert(key.clone(), take(node_of(value)));
                    }
                    Value::Dict(out)
                }
                Node::Set(items) => Value::Set(py_set(items.clone())),
                Node::FrozenSet(items) => Value::FrozenSet(py_set(items.clone())),
            };
            done.insert(node, (value, extent));
        }
        done.remove(&root)
            .ok_or_else(|| PyError::unported("a pickle the port cannot follow"))
    }

    fn decode_str(bytes: &[u8]) -> Result<String, PyError> {
        if let Err(error) = std::str::from_utf8(bytes) {
            let at = error.valid_up_to();
            if bytes.get(at) == Some(&0xed)
                && bytes.get(at + 1).is_some_and(|b| (0xa0..=0xbf).contains(b))
                && bytes.get(at + 2).is_some_and(|b| (0x80..=0xbf).contains(b))
            {
                return Err(PyError::unported(
                    "a pickled str with a lone surrogate is not ported",
                ));
            }
        }
        eos_time::pystr::decode_utf8(bytes).map_err(PyError::from)
    }

    fn load(&mut self) -> Result<Value, PyError> {
        loop {
            let Some(&op) = self.data.get(self.pos) else {
                return Err(PyError::new("EOFError", "Ran out of input"));
            };
            self.pos += 1;
            match op {
                PROTO => {
                    let proto = self.read_u8()?;
                    if proto > HIGHEST_PROTOCOL {
                        return Err(PyError::value(format!(
                            "unsupported pickle protocol: {proto}"
                        )));
                    }
                }
                FRAME => {
                    let size = self.read_u64()?;
                    if size > i64::MAX as u64 {
                        return Err(PyError::unported("a frame of more than sys.maxsize bytes"));
                    }
                    let available = (self.data.len() - self.pos) as u64;
                    if size > available {
                        return Err(unpickling_error("pickle data was truncated"));
                    }
                }
                STOP => {
                    let top = self.pop()?;
                    return self.resolve(top).map(|(value, _)| value);
                }
                NONE => self.push_leaf(Value::None)?,
                NEWTRUE => self.push_leaf(Value::Bool(true))?,
                NEWFALSE => self.push_leaf(Value::Bool(false))?,
                BININT => {
                    let value = i32::from_le_bytes(self.read_array()?);
                    self.push_leaf(Value::Int(Int::from(i64::from(value))))?;
                }
                BININT1 => {
                    let value = self.read_u8()?;
                    self.push_leaf(Value::Int(Int::from(i64::from(value))))?;
                }
                BININT2 => {
                    let value = u16::from_le_bytes(self.read_array()?);
                    self.push_leaf(Value::Int(Int::from(i64::from(value))))?;
                }
                LONG1 | LONG4 => {
                    let n = if op == LONG1 {
                        usize::from(self.read_u8()?)
                    } else {
                        let n = i32::from_le_bytes(self.read_array()?);
                        usize::try_from(n)
                            .map_err(|_| unpickling_error("LONG pickle has negative byte count"))?
                    };
                    let bytes = self.read(n)?;
                    let int = BigInt::from_signed_bytes_le(bytes);
                    self.push_leaf(Value::Int(Int::from_big(int)))?;
                }
                BINFLOAT => {
                    let value = f64::from_be_bytes(self.read_array()?);
                    self.push_leaf(Value::Float(value))?;
                }
                SHORT_BINUNICODE | BINUNICODE | BINUNICODE8 | SHORT_BINBYTES | BINBYTES
                | BINBYTES8 => {
                    let n = match op {
                        SHORT_BINUNICODE | SHORT_BINBYTES => u64::from(self.read_u8()?),
                        BINUNICODE | BINBYTES => u64::from(self.read_u32()?),
                        _ => self.read_u64()?,
                    };
                    if n > i64::MAX as u64 {
                        return Err(PyError::unported("data of more than sys.maxsize bytes"));
                    }
                    let n = usize::try_from(n).unwrap_or(usize::MAX);
                    let bytes = self.read(n)?.to_vec();
                    let value = if matches!(op, SHORT_BINBYTES | BINBYTES | BINBYTES8) {
                        Value::Bytes(bytes)
                    } else {
                        Value::Str(Self::decode_str(&bytes)?)
                    };
                    self.push_leaf(value)?;
                }
                EMPTY_LIST => self.push(Node::List(Vec::new()))?,
                EMPTY_TUPLE => self.push(Node::Tuple(Vec::new()))?,
                EMPTY_DICT => self.push(Node::Dict(Dict::new()))?,
                EMPTY_SET => self.push(Node::Set(Vec::new()))?,
                APPEND => {
                    if self.stack.len().saturating_sub(1) <= self.fence() {
                        return Err(self.underflow());
                    }
                    self.append_from(self.stack.len() - 1)?;
                }
                APPENDS => {
                    let mark = self.marker()?;
                    self.append_from(mark)?;
                }
                LIST => {
                    let mark = self.marker()?;
                    let items = self.take_from(mark)?;
                    self.push(Node::List(items))?;
                }
                TUPLE => {
                    let mark = self.marker()?;
                    let items = self.take_from(mark)?;
                    self.push(Node::Tuple(items))?;
                }
                TUPLE1 => self.tuple(1)?,
                TUPLE2 => self.tuple(2)?,
                TUPLE3 => self.tuple(3)?,
                DICT => {
                    let mark = self.marker()?;
                    if mark > self.stack.len() {
                        return Err(self.underflow());
                    }
                    if !(self.stack.len() - mark).is_multiple_of(2) {
                        return Err(unpickling_error("odd number of items for DICT"));
                    }
                    let items = self.take_from(mark)?;
                    let mut dict = Dict::new();
                    let mut held = Extent::default();
                    for pair in items.as_chunks::<2>().0 {
                        let (key, extent) = self.hashable(pair[0], false)?;
                        self.discard(pair[0]);
                        held = held.add(extent);
                        dict.insert(key, index_value(pair[1]));
                    }
                    self.push(Node::Dict(dict))?;
                    let node = self.nodes.len() - 1;
                    self.hold(node, held);
                }
                SETITEM => {
                    let x = self.stack.len().saturating_sub(2);
                    self.setitems_from(x)?;
                }
                SETITEMS => {
                    let mark = self.marker()?;
                    self.setitems_from(mark)?;
                }
                ADDITEMS => self.additems()?,
                FROZENSET => {
                    let mark = self.marker()?;
                    let items = self.take_from(mark)?;
                    let mut values = Vec::with_capacity(items.len());
                    let mut held = Extent::default();
                    for item in items {
                        let (value, extent) = self.hashable(item, true)?;
                        self.discard(item);
                        held = held.add(extent);
                        values.push(value);
                    }
                    self.push(Node::FrozenSet(values))?;
                    let node = self.nodes.len() - 1;
                    self.hold(node, held);
                }
                MARK => {
                    self.charge(std::mem::size_of::<usize>() as u64)?;
                    self.marks.try_reserve(1).map_err(|_| out_of_memory())?;
                    self.marks.push(self.stack.len());
                }
                POP => {
                    if self.marks.last() == Some(&self.stack.len()) {
                        self.marks.pop();
                    } else {
                        let popped = self.pop()?;
                        self.discard(popped);
                    }
                }
                POP_MARK => {
                    let mark = self.marker()?;
                    let popped = self.stack.split_off(mark.min(self.stack.len()));
                    for node in popped.into_iter().rev() {
                        self.discard(node);
                    }
                }
                DUP => {
                    let top = self.top()?;
                    self.reserve_slot()?;
                    if let Some(pinned) = self.pinned.get_mut(top) {
                        *pinned = true;
                    }
                    self.stack.push(top);
                }
                BINPUT => {
                    let index = self.read_u8()?;
                    self.put(u64::from(index))?;
                }
                LONG_BINPUT => {
                    let index = self.read_u32()?;
                    self.put(u64::from(index))?;
                }
                MEMOIZE => {
                    let index = self.memo.len() as u64;
                    self.put(index)?;
                }
                BINGET => {
                    let index = self.read_u8()?;
                    self.get(u64::from(index))?;
                }
                LONG_BINGET => {
                    let index = self.read_u32()?;
                    self.get(u64::from(index))?;
                }
                _ => {
                    if let Some((_, name)) = NOT_PORTED.iter().find(|(code, _)| *code == op) {
                        return Err(PyError::unported(format!(
                            "the pickle opcode {name} is not ported"
                        )));
                    }
                    let shown = if (0x20..=0x7e).contains(&op) && op != b'\'' && op != b'\\' {
                        char::from(op).to_string()
                    } else {
                        format!("\\x{op:02x}")
                    };
                    return Err(unpickling_error(format!("invalid load key, '{shown}'.")));
                }
            }
        }
    }
}

/// `pickle.loads(data)`, also `pickle.load(file)` of a file holding `data` from its
/// position on: the value of the first pickle in `data`.
///
/// # Errors
///
/// The errors of the C unpickler for bad data (`EOFError: Ran out of input`,
/// `UnpicklingError: pickle data was truncated`, ...), `TypeError` for an unhashable key
/// or set item, `UnicodeDecodeError`, and `Unported` for the opcodes of other objects and
/// recursive objects.
pub fn loads(data: &[u8]) -> Result<Value, PyError> {
    loads_with(data, Limits::default())
}

/// [`loads`] within `limits`.
///
/// # Errors
///
/// Those of [`loads`]; `Unported` for a value past `limits`.
pub fn loads_with(data: &[u8], limits: Limits) -> Result<Value, PyError> {
    Unpickler {
        data,
        pos: 0,
        nodes: Vec::new(),
        stack: Vec::new(),
        marks: Vec::new(),
        memo: HashMap::new(),
        limits,
        spent: 0,
        held: HashMap::new(),
        parsed: 0,
        pinned: Vec::new(),
        garbage: std::collections::HashSet::new(),
    }
    .load()
}
