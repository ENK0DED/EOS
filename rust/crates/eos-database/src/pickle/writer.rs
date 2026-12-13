//! `pickle.dumps(value, protocol)` of CPython 3.13 (`Modules/_pickle.c`, the C pickler)
//! for protocols 4 and 5.
//!
//! The opcodes are those the C pickler chooses, which differ from `Lib/pickle.py` in
//! one place: a list or dict of more than one item is written in batches of 1000 with
//! `MARK ... APPENDS` (`SETITEMS`) also where the last batch holds one item, and a dict
//! of exactly a multiple of 1000 items ends with an empty batch `MARK SETITEMS`.
//! A frame is closed before an object is written once it holds 65536 bytes or more; a
//! `str` or `bytes` payload of 65536 bytes or more is written outside a frame; a frame of
//! fewer than 4 bytes gets no `FRAME` opcode.

use std::collections::HashMap;
use std::rc::Rc;

use num_bigint::{BigInt, Sign};

use super::PickleError;
use super::value::{DateTimeForm, DeltaObj, Global, PyInt, PyStr, Value, ZoneObj};

/// `FRAME_SIZE_TARGET`.
const FRAME_SIZE_TARGET: usize = 64 * 1024;
/// `FRAME_SIZE_MIN`.
const FRAME_SIZE_MIN: usize = 4;
/// `FRAME_HEADER_SIZE`.
const FRAME_HEADER_SIZE: usize = 9;
/// `BATCHSIZE`.
const BATCHSIZE: usize = 1000;
/// The deepest nesting the writer takes. CPython raises `RecursionError: maximum recursion
/// depth exceeded while pickling an object` at a depth that depends on the C stack its
/// caller already uses (4999 levels of lists from a plain call, 4997 inside
/// `asyncio.run`); the port refuses from here on with a typed error.
pub const MAX_DEPTH: usize = 1000;

/// What the memo knows an object by.
#[derive(Hash, PartialEq, Eq, Clone)]
enum MemoKey {
    /// An object, by address.
    Object(usize),
    /// An interned `str`, one object per text.
    Text(String),
    /// A class or function.
    Global(String, String),
    /// The `float64` dtype.
    DtypeF8,
    /// An object the writer makes for one use (a bound method).
    Fresh(usize),
    /// A zone of the IANA database, by class and key.
    Zone(String, String),
}

/// Writes one pickle.
struct Pickler {
    out: Vec<u8>,
    framing: bool,
    frame_start: Option<usize>,
    memo: HashMap<MemoKey, usize>,
    proto: u8,
    depth: usize,
    /// The objects the writer made, kept alive so that no address is reused while the
    /// memo names it (CPython's memo holds a reference to each object).
    keep: Vec<Value>,
    fresh: usize,
    /// The `__module__` strings that are not interned, one object per module (the name
    /// of the module object).
    module_names: HashMap<String, Value>,
}

/// Returns `pickle.dumps(value, protocol=protocol)` of CPython 3.13.
///
/// # Errors
///
/// [`PickleError::Unsupported`] for a protocol other than 4 or 5 and for a value nested
/// deeper than [`MAX_DEPTH`].
pub fn dumps(value: &Value, protocol: u8) -> Result<Vec<u8>, PickleError> {
    if protocol != 4 && protocol != 5 {
        return Err(PickleError::Unsupported(format!(
            "pickle protocol {protocol} (only 4 and 5 are ported)"
        )));
    }
    let mut pickler = Pickler {
        out: Vec::new(),
        framing: false,
        frame_start: None,
        memo: HashMap::new(),
        proto: protocol,
        depth: 0,
        keep: Vec::new(),
        fresh: 0,
        module_names: HashMap::new(),
    };
    pickler.out.extend_from_slice(&[0x80, protocol]);
    pickler.framing = true;
    pickler.save(value)?;
    pickler.write(b".");
    pickler.commit_frame();
    Ok(pickler.out)
}

impl Pickler {
    /// `_Pickler_Write`: opens a frame (reserves its header) if none is open.
    fn write(&mut self, data: &[u8]) {
        if self.framing && self.frame_start.is_none() {
            self.frame_start = Some(self.out.len());
            self.out.extend_from_slice(&[0; FRAME_HEADER_SIZE]);
        }
        self.out.extend_from_slice(data);
    }

    /// `_Pickler_CommitFrame`.
    fn commit_frame(&mut self) {
        let Some(start) = self.frame_start.take() else {
            return;
        };
        if !self.framing {
            return;
        }
        let length = self.out.len() - start - FRAME_HEADER_SIZE;
        if length >= FRAME_SIZE_MIN {
            self.out[start] = 0x95;
            self.out[start + 1..start + FRAME_HEADER_SIZE]
                .copy_from_slice(&(length as u64).to_le_bytes());
        } else {
            self.out.drain(start..start + FRAME_HEADER_SIZE);
        }
    }

    /// `_Pickler_OpcodeBoundary`.
    fn opcode_boundary(&mut self) {
        if let Some(start) = self.frame_start
            && self.out.len() - start - FRAME_HEADER_SIZE >= FRAME_SIZE_TARGET
        {
            self.commit_frame();
        }
    }

    /// `_Pickler_write_bytes`: a payload of `FRAME_SIZE_TARGET` bytes or more goes
    /// outside a frame.
    fn write_bytes(&mut self, header: &[u8], payload: &[u8]) {
        if payload.len() >= FRAME_SIZE_TARGET {
            self.commit_frame();
            let framing = self.framing;
            self.framing = false;
            self.write(header);
            self.write(payload);
            self.framing = framing;
        } else {
            self.write(header);
            self.write(payload);
        }
    }

    fn memo_put(&mut self, key: MemoKey) {
        let index = self.memo.len();
        self.memo.insert(key, index);
        self.write(&[0x94]);
    }

    fn memo_get(&mut self, index: usize) {
        if index < 256 {
            self.write(&[b'h', index as u8]);
        } else {
            let mut op = vec![b'j'];
            op.extend_from_slice(&(index as u32).to_le_bytes());
            self.write(&op);
        }
    }

    /// Returns the memo key of a value, `None` for values the memo does not hold.
    fn key_of(value: &Value) -> Option<MemoKey> {
        let address = |p: *const ()| p as usize;
        Some(match value {
            Value::None | Value::Bool(_) | Value::Int(_) | Value::Float(_) => return None,
            // An interned string is one object per text. A string of one character is
            // the singleton of CPython where it came from indexing or decoding, a new
            // object where `str.join` made it: the caller says which (`interned`).
            Value::Str(s) => {
                if s.interned {
                    MemoKey::Text(s.text.clone())
                } else {
                    MemoKey::Object(address(Rc::as_ptr(s).cast()))
                }
            }
            Value::Bytes(b) => MemoKey::Object(address(Rc::as_ptr(b).cast())),
            Value::Tuple(t) => {
                if t.items.is_empty() {
                    return None;
                }
                MemoKey::Object(address(Rc::as_ptr(t).cast()))
            }
            Value::List(l) => MemoKey::Object(address(Rc::as_ptr(l).cast())),
            Value::Dict(d) => MemoKey::Object(address(Rc::as_ptr(d).cast())),
            Value::Global(g) => MemoKey::Global(g.module.clone(), g.name.clone()),
            Value::DateTime(d) => MemoKey::Object(address(Rc::as_ptr(d).cast())),
            Value::Delta(d) => MemoKey::Object(address(Rc::as_ptr(d).cast())),
            Value::Zone(z) => match z.as_ref() {
                // A zone made through the cache of its class is one object per key.
                ZoneObj::Key {
                    class,
                    key: Value::Str(k),
                    from_cache: Value::Bool(true) | Value::Int(PyInt::Small(1)),
                } => MemoKey::Zone(class.name.clone(), k.text.clone()),
                _ => MemoKey::Object(address(Rc::as_ptr(z).cast())),
            },
            Value::Float64(x) => MemoKey::Object(address(Rc::as_ptr(x).cast())),
            Value::Enum(e) => MemoKey::Object(address(Rc::as_ptr(e).cast())),
            Value::Method(m) => MemoKey::Object(address(Rc::as_ptr(m).cast())),
            Value::Dtype(_) => MemoKey::DtypeF8,
        })
    }

    /// The start of `save`: the opcode boundary and the depth.
    fn enter(&mut self) -> Result<(), PickleError> {
        self.opcode_boundary();
        if self.depth >= MAX_DEPTH {
            return Err(PickleError::Unsupported(format!(
                "a value nested deeper than {MAX_DEPTH} levels (Python's limit depends on \
                 the C stack its caller uses)"
            )));
        }
        self.depth += 1;
        Ok(())
    }

    /// `save`.
    fn save(&mut self, value: &Value) -> Result<(), PickleError> {
        self.enter()?;
        let result = self.save_inner(value);
        self.depth -= 1;
        result
    }

    /// Keeps an object the writer made alive until the end and returns it.
    fn keep(&mut self, value: Value) -> Value {
        self.keep.push(value.clone());
        value
    }

    fn fresh_key(&mut self) -> MemoKey {
        self.fresh += 1;
        MemoKey::Fresh(self.fresh)
    }

    fn save_inner(&mut self, value: &Value) -> Result<(), PickleError> {
        let key = Self::key_of(value);
        if let Some(key) = &key
            && let Some(&index) = self.memo.get(key)
        {
            self.memo_get(index);
            return Ok(());
        }
        match value {
            Value::None => self.write(b"N"),
            Value::Bool(true) => self.write(&[0x88]),
            Value::Bool(false) => self.write(&[0x89]),
            Value::Int(i) => self.save_int(i),
            Value::Float(x) => {
                let mut op = vec![b'G'];
                op.extend_from_slice(&x.to_bits().to_be_bytes());
                self.write(&op);
            }
            Value::Str(s) => self.save_str(s, key),
            Value::Bytes(b) => {
                let header = Self::sized_header(b.len(), 0x43, b'B', 0x8e);
                self.write_bytes(&header, b);
                self.memo_put_some(key);
            }
            Value::Tuple(t) => self.save_tuple(&t.items, key)?,
            Value::List(l) => {
                self.write(b"]");
                self.memo_put_some(key);
                let items = l.items.borrow().clone();
                self.batch_list(&items)?;
            }
            Value::Dict(d) => {
                self.write(b"}");
                self.memo_put_some(key);
                let items = d.items.borrow().clone();
                self.batch_dict(&items)?;
            }
            Value::Global(g) => self.save_global(g)?,
            Value::DateTime(d) => {
                let callable = Value::Global(Rc::clone(&d.class));
                let args = match d.form {
                    DateTimeForm::Pendulum => {
                        let mut items: Vec<Value> =
                            d.fields.iter().map(|&f| Value::int(f)).collect();
                        items.push(d.tz.clone());
                        self.keep(Value::tuple(items))
                    }
                    DateTimeForm::Stdlib => {
                        let state = datetime_state(&d.fields, d.fold, self.proto);
                        let mut items = vec![Value::bytes(&state)];
                        if !matches!(d.tz, Value::None) {
                            items.push(d.tz.clone());
                        }
                        self.keep(Value::tuple(items))
                    }
                };
                self.save_reduce(&callable, &args, None, key)?;
            }
            Value::Delta(d) => {
                let (callable, args) = delta_reduce(d);
                let args = self.keep(args);
                self.save_reduce(&callable, &args, None, key)?;
            }
            Value::Zone(z) => self.save_zone(z, key)?,
            Value::Float64(x) => self.save_float64(**x, key)?,
            Value::Method(m) => {
                let getattr = Value::Global(Global::new("builtins", "getattr"));
                let args = self.keep(Value::tuple(vec![
                    Value::Global(Rc::clone(&m.class)),
                    Value::str(&m.name),
                ]));
                self.save_reduce(&getattr, &args, None, key)?;
            }
            Value::Dtype(d) => {
                if d.code != "f8" {
                    return Err(PickleError::Unsupported(format!("the dtype {}", d.code)));
                }
                // `save` was entered for this value already: the dtype itself.
                self.depth -= 1;
                let result = self.save_dtype_f8();
                self.depth += 1;
                result?;
            }
            Value::Enum(e) => {
                let callable = Value::Global(Rc::clone(&e.class));
                let args = self.keep(Value::tuple(vec![e.value.clone()]));
                self.save_reduce(&callable, &args, None, key)?;
            }
        }
        Ok(())
    }

    fn memo_put_some(&mut self, key: Option<MemoKey>) {
        if let Some(key) = key {
            self.memo_put(key);
        }
    }

    /// The header of a sized payload: a 1-byte, 4-byte or 8-byte length.
    fn sized_header(length: usize, short: u8, long: u8, huge: u8) -> Vec<u8> {
        if length < 256 {
            vec![short, length as u8]
        } else if u32::try_from(length).is_ok() {
            let mut header = vec![long];
            header.extend_from_slice(&(length as u32).to_le_bytes());
            header
        } else {
            let mut header = vec![huge];
            header.extend_from_slice(&(length as u64).to_le_bytes());
            header
        }
    }

    /// `save_long`.
    fn save_int(&mut self, value: &PyInt) {
        if let PyInt::Small(v) = value {
            let v = *v;
            if (0..=0xff).contains(&v) {
                self.write(&[b'K', v as u8]);
                return;
            }
            if (0..=0xffff).contains(&v) {
                let mut op = vec![b'M'];
                op.extend_from_slice(&(v as u16).to_le_bytes());
                self.write(&op);
                return;
            }
            if let Ok(small) = i32::try_from(v) {
                let mut op = vec![b'J'];
                op.extend_from_slice(&small.to_le_bytes());
                self.write(&op);
                return;
            }
        }
        let big = match value {
            PyInt::Small(v) => BigInt::from(*v),
            PyInt::Big(b) => b.clone(),
        };
        let data = encode_long(&big);
        if data.len() < 256 {
            let mut op = vec![0x8a, data.len() as u8];
            op.extend_from_slice(&data);
            self.write(&op);
        } else {
            let mut op = vec![0x8b];
            op.extend_from_slice(&(data.len() as u32).to_le_bytes());
            op.extend_from_slice(&data);
            self.write(&op);
        }
    }

    /// `save_unicode` of protocol 4 and up.
    fn save_str(&mut self, s: &PyStr, key: Option<MemoKey>) {
        let data = s.text.as_bytes();
        let header = Self::sized_header(data.len(), 0x8c, b'X', 0x8d);
        self.write_bytes(&header, data);
        self.memo_put_some(key);
    }

    /// `save_tuple`.
    fn save_tuple(&mut self, items: &[Value], key: Option<MemoKey>) -> Result<(), PickleError> {
        if items.is_empty() {
            self.write(b")");
            return Ok(());
        }
        let Some(key) = key else {
            return Err(PickleError::Unsupported(
                "a tuple with items and without a memo key".to_owned(),
            ));
        };
        if items.len() <= 3 {
            for item in items {
                self.save(item)?;
            }
            if let Some(&index) = self.memo.get(&key) {
                for _ in items {
                    self.write(b"0");
                }
                self.memo_get(index);
                return Ok(());
            }
            self.write(&[[0x85, 0x86, 0x87][items.len() - 1]]);
        } else {
            self.write(b"(");
            for item in items {
                self.save(item)?;
            }
            if let Some(&index) = self.memo.get(&key) {
                self.write(b"1");
                self.memo_get(index);
                return Ok(());
            }
            self.write(b"t");
        }
        self.memo_put(key);
        Ok(())
    }

    /// `batch_list_exact`.
    fn batch_list(&mut self, items: &[Value]) -> Result<(), PickleError> {
        if items.is_empty() {
            return Ok(());
        }
        if items.len() == 1 {
            self.save(&items[0])?;
            self.write(b"a");
            return Ok(());
        }
        for batch in items.chunks(BATCHSIZE) {
            self.write(b"(");
            for item in batch {
                self.save(item)?;
            }
            self.write(b"e");
        }
        Ok(())
    }

    /// `batch_dict_exact`.
    fn batch_dict(&mut self, items: &[(Value, Value)]) -> Result<(), PickleError> {
        if items.is_empty() {
            return Ok(());
        }
        if items.len() == 1 {
            self.save(&items[0].0)?;
            self.save(&items[0].1)?;
            self.write(b"s");
            return Ok(());
        }
        let mut position = 0;
        loop {
            self.write(b"(");
            let mut count = 0;
            while position < items.len() {
                self.save(&items[position].0)?;
                self.save(&items[position].1)?;
                position += 1;
                count += 1;
                if count == BATCHSIZE {
                    break;
                }
            }
            self.write(b"u");
            if count != BATCHSIZE {
                break;
            }
        }
        Ok(())
    }

    /// `save_global` of protocol 4 and up: `__module__` and `__qualname__` through `save`.
    ///
    /// Which objects these strings are decides whether they are written again: see
    /// [`global_strings`].
    ///
    /// # Errors
    ///
    /// The depth limit for the two strings: a global at the limit is refused, never
    /// written without its module and name.
    fn save_global(&mut self, global: &Global) -> Result<(), PickleError> {
        let (module_interned, name_interned) = global_strings(&global.module, &global.name);
        let module = if module_interned {
            Value::interned(&global.module)
        } else {
            self.module_names
                .entry(global.module.clone())
                .or_insert_with(|| Value::str(&global.module))
                .clone()
        };
        let name = if name_interned {
            Value::interned(&global.name)
        } else {
            self.keep(Value::str(&global.name))
        };
        self.save(&module)?;
        self.save(&name)?;
        self.write(&[0x93]);
        self.memo_put(MemoKey::Global(global.module.clone(), global.name.clone()));
        Ok(())
    }

    /// `save_reduce` without `__newobj__`, list and dict items.
    fn save_reduce(
        &mut self,
        callable: &Value,
        args: &Value,
        state: Option<&Value>,
        key: Option<MemoKey>,
    ) -> Result<(), PickleError> {
        self.save(callable)?;
        self.save(args)?;
        self.write(b"R");
        if let Some(key) = key {
            if let Some(&index) = self.memo.get(&key) {
                self.write(b"0");
                self.memo_get(index);
            } else {
                self.memo_put(key);
            }
        }
        if let Some(state) = state {
            self.save(state)?;
            self.write(b"b");
        }
        Ok(())
    }

    /// `numpy.float64`: `scalar(dtype("f8", False, True), data)`, the dtype one object
    /// with its state `(3, "<", None, None, None, -1, -1, 0)`.
    fn save_float64(&mut self, x: f64, key: Option<MemoKey>) -> Result<(), PickleError> {
        let scalar = Value::Global(Global::new("numpy._core.multiarray", "scalar"));
        self.save(&scalar)?;
        // `save` of the argument tuple `(dtype, data)`, a new tuple.
        self.enter()?;
        let saved = self.save_dtype_f8().and_then(|()| {
            let data = self.keep(Value::bytes(&x.to_le_bytes()));
            self.save(&data)
        });
        self.depth -= 1;
        saved?;
        self.write(&[0x86]);
        let tuple = self.fresh_key();
        self.memo_put(tuple);
        self.write(b"R");
        self.memo_put_some(key);
        Ok(())
    }

    /// `save` of the `float64` dtype.
    fn save_dtype_f8(&mut self) -> Result<(), PickleError> {
        self.enter()?;
        let result = if let Some(&index) = self.memo.get(&MemoKey::DtypeF8) {
            self.memo_get(index);
            Ok(())
        } else {
            let dtype = Value::Global(Global::new("numpy", "dtype"));
            let args = self.keep(Value::tuple(vec![
                Value::str("f8"),
                Value::Bool(false),
                Value::Bool(true),
            ]));
            let state = self.keep(Value::tuple(vec![
                Value::int(3),
                Value::str("<"),
                Value::None,
                Value::None,
                Value::None,
                Value::int(-1),
                Value::int(-1),
                Value::int(0),
            ]));
            self.save_reduce(&dtype, &args, Some(&state), Some(MemoKey::DtypeF8))
        };
        self.depth -= 1;
        result
    }

    fn save_zone(&mut self, zone: &ZoneObj, key: Option<MemoKey>) -> Result<(), PickleError> {
        match zone {
            ZoneObj::Key {
                class,
                key: zone_key,
                from_cache,
            } => {
                // The callable `cls._unpickle` is a new bound method object each time,
                // reduced to `getattr(cls, "_unpickle")` and memoized as that object.
                self.enter()?;
                let getattr = Value::Global(Global::new("builtins", "getattr"));
                let method_args = self.keep(Value::tuple(vec![
                    Value::Global(Rc::clone(class)),
                    // `__name__` of a method of C: a new `str` at each access.
                    Value::str("_unpickle"),
                ]));
                let saved = self.save(&getattr).and_then(|()| self.save(&method_args));
                self.depth -= 1;
                saved?;
                self.write(b"R");
                let method = self.fresh_key();
                self.memo_put(method);
                // The key of a zone counts as interned: which `str` object a zone holds is
                // that of the instance the zone cache of the process made first (see
                // `rust/PORTING.md`).
                let key_value = match zone_key {
                    Value::Str(text) => Value::interned(&text.text),
                    other => other.clone(),
                };
                let args = self.keep(Value::tuple(vec![key_value, from_cache.clone()]));
                self.save(&args)?;
                self.write(b"R");
                if let Some(key) = key {
                    if let Some(&index) = self.memo.get(&key) {
                        self.write(b"0");
                        self.memo_get(index);
                    } else {
                        self.memo_put(key);
                    }
                }
            }
            ZoneObj::Fixed {
                offset,
                name,
                utcoffset,
            } => {
                let callable = Value::Global(Global::new("pendulum.tz.timezone", "FixedTimezone"));
                let args = self.keep(Value::tuple(vec![offset.clone(), name.clone()]));
                let state = self.keep(Value::dict(vec![
                    (Value::interned("_name"), name.clone()),
                    (Value::interned("_offset"), offset.clone()),
                    (Value::interned("_utcoffset"), utcoffset.clone()),
                ]));
                self.save_reduce(&callable, &args, Some(&state), key)?;
            }
            ZoneObj::Std { offset, name } => {
                let callable = Value::Global(Global::new("datetime", "timezone"));
                let mut items = vec![offset.clone()];
                if let Some(name) = name {
                    items.push(name.clone());
                }
                let args = self.keep(Value::tuple(items));
                self.save_reduce(&callable, &args, None, key)?;
            }
        }
        Ok(())
    }
}

/// Whether `__module__` and `__qualname__` of a global are interned strings in the
/// process of the reference (`sys._is_interned`).
///
/// A static type of C (`datetime.datetime`, `numpy.dtype`) and a builtin function return
/// a new `str` for `__qualname__` at each access, a class of Python its interned name.
/// `__module__` is one object per module, interned for most modules, not for the names
/// of modules the import system joined from parts (`zoneinfo`, `builtins`,
/// `numpy._core.multiarray`, `pydantic_extra_types.pendulum_dt` in the reference). The
/// difference shows only where a value holds an interned string of the same text.
fn global_strings(module: &str, name: &str) -> (bool, bool) {
    let module_interned = !matches!(
        module,
        "zoneinfo" | "builtins" | "numpy._core.multiarray" | "pydantic_extra_types.pendulum_dt"
    );
    let name_interned = !matches!(
        (module, name),
        (
            "datetime",
            "datetime" | "timedelta" | "timezone" | "date" | "time" | "tzinfo"
        ) | ("zoneinfo", "ZoneInfo")
            | ("numpy", "dtype")
            | ("numpy._core.multiarray", "scalar")
            | ("builtins", _)
    );
    (module_interned, name_interned)
}

/// `encode_long`: little-endian two's complement in the fewest bytes.
pub(crate) fn encode_long(value: &BigInt) -> Vec<u8> {
    if value.sign() == Sign::NoSign {
        return Vec::new();
    }
    let bits = value.magnitude().bits() as usize;
    let nbytes = (bits >> 3) + 1;
    let mut data = value.to_signed_bytes_le();
    let fill = if value.sign() == Sign::Minus { 0xff } else { 0 };
    data.resize(nbytes, fill);
    if value.sign() == Sign::Minus
        && nbytes > 1
        && data[nbytes - 1] == 0xff
        && (data[nbytes - 2] & 0x80) != 0
    {
        data.truncate(nbytes - 1);
    }
    data
}

/// The 10 state bytes of `datetime.datetime.__reduce_ex__`.
fn datetime_state(fields: &[i64; 7], fold: u8, proto: u8) -> Vec<u8> {
    let [year, month, day, hour, minute, second, us] = *fields;
    let mut month_byte = month as u8;
    if proto > 3 && fold != 0 {
        month_byte |= 128;
    }
    vec![
        (year >> 8) as u8,
        year as u8,
        month_byte,
        day as u8,
        hour as u8,
        minute as u8,
        second as u8,
        (us >> 16) as u8,
        (us >> 8) as u8,
        us as u8,
    ]
}

/// `(cls, (days, seconds, microseconds))` of a `timedelta` or `Duration`.
fn delta_reduce(delta: &DeltaObj) -> (Value, Value) {
    (
        Value::Global(Rc::clone(&delta.class)),
        Value::tuple(vec![
            Value::int(delta.days),
            Value::int(delta.seconds),
            Value::int(delta.microseconds),
        ]),
    )
}
