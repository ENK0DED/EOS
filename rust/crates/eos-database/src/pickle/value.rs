//! The Python values a record dump holds, with the identity of their objects.
//!
//! `pickle.dumps` writes an object a second time as a reference to the first (`BINGET`):
//! what counts is whether two places hold **one object** (`is`), not whether they hold
//! equal values. So every value that CPython's pickler memoizes is behind an `Rc`, and
//! two places hold one object exactly when they hold clones of one `Rc`. The exceptions
//! are the objects CPython shares by value, which the writer memoizes by value:
//! interned strings ([`PyStr::interned`], `sys.intern(s) is s`; the strings of length 0
//! and 1 below U+0100 that CPython keeps once are interned), classes and functions by
//! their qualified names, the `float64` dtype and zones of the IANA database by key
//! (pendulum and `zoneinfo` keep one object per key; see `rust/PORTING.md`).
//!
//! Nothing here recurses over the depth of a value: dropping a nested value walks it
//! with a stack of its own.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use num_bigint::BigInt;

/// A Python `str` (without lone surrogates, which a Rust `String` cannot hold).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyStr {
    /// The text.
    pub text: String,
    /// Whether the object is the interned one of its text (`sys.intern(s) is s`): names
    /// of fields, classes and modules, and literals of the source.
    pub interned: bool,
}

/// A Python `int`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PyInt {
    /// An int of 64 bits.
    Small(i64),
    /// An int beyond 64 bits.
    Big(BigInt),
}

/// A class or a function, named by module and qualified name (`save_global`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Global {
    /// `__module__`.
    pub module: String,
    /// `__qualname__`.
    pub name: String,
}

impl Global {
    /// A global of a module and a name.
    pub fn new(module: &str, name: &str) -> Rc<Self> {
        Rc::new(Self {
            module: module.to_owned(),
            name: name.to_owned(),
        })
    }
}

/// How a date-time class reduces itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateTimeForm {
    /// pendulum's `__reduce_ex__`: `(cls, (year, ..., microsecond, tzinfo))`, without
    /// the fold (pendulum and its pydantic subclass).
    Pendulum,
    /// `datetime.datetime.__reduce_ex__`: `(cls, (state_bytes[, tzinfo]))`, the fold in
    /// the month byte for protocol 4 and up.
    Stdlib,
}

/// A date-time object.
#[derive(Debug, Clone)]
pub struct DateTimeObj {
    /// The class (`pydantic_extra_types.pendulum_dt.DateTime` for EOS records).
    pub class: Rc<Global>,
    /// How the class reduces itself.
    pub form: DateTimeForm,
    /// Year, month, day, hour, minute, second, microsecond.
    pub fields: [i64; 7],
    /// PEP 495 fold.
    pub fold: u8,
    /// The tzinfo: [`Value::None`] or a [`Value::Zone`].
    pub tz: Value,
}

/// A `timedelta` or a pendulum `Duration`: `(cls, (days, seconds, microseconds))`.
#[derive(Debug, Clone)]
pub struct DeltaObj {
    /// The class.
    pub class: Rc<Global>,
    /// Normalized days.
    pub days: i64,
    /// Normalized seconds, `0..86400`.
    pub seconds: i64,
    /// Normalized microseconds, `0..1_000_000`.
    pub microseconds: i64,
}

/// A time zone object.
#[derive(Debug, Clone)]
pub enum ZoneObj {
    /// A zone of the IANA database, pendulum's `Timezone` or `zoneinfo.ZoneInfo`:
    /// `getattr(cls, "_unpickle")(key, from_cache)`.
    Key {
        /// The class.
        class: Rc<Global>,
        /// The key, a [`Value::Str`].
        key: Value,
        /// `_from_cache`, a [`Value::Bool`] or [`Value::Int`].
        from_cache: Value,
    },
    /// pendulum's `FixedTimezone`: `(cls, (offset, name), {"_name": name, "_offset":
    /// offset, "_utcoffset": utcoffset})`.
    Fixed {
        /// `_offset`, a [`Value::Int`].
        offset: Value,
        /// `_name`, a [`Value::Str`]: one object in the arguments and in the state.
        name: Value,
        /// `_utcoffset`, a [`Value::Delta`].
        utcoffset: Value,
    },
    /// `datetime.timezone`: `(timezone, (offset,))` or `(timezone, (offset, name))`.
    Std {
        /// The offset, a [`Value::Delta`].
        offset: Value,
        /// The name given at construction, a [`Value::Str`], or `None`.
        name: Option<Value>,
    },
}

/// A member of an `Enum`: `(cls, (value,))`.
#[derive(Debug, Clone)]
pub struct EnumObj {
    /// The enum class.
    pub class: Rc<Global>,
    /// `_value_`.
    pub value: Value,
}

/// A Python value.
#[derive(Clone)]
pub enum Value {
    /// `None`.
    None,
    /// `bool`.
    Bool(bool),
    /// `int`.
    Int(PyInt),
    /// `float`.
    Float(f64),
    /// `str`.
    Str(Rc<PyStr>),
    /// `bytes`.
    Bytes(Rc<Vec<u8>>),
    /// `tuple`.
    Tuple(Rc<Tuple>),
    /// `list`.
    List(Rc<List>),
    /// `dict`, in insertion order.
    Dict(Rc<Dict>),
    /// A class or function.
    Global(Rc<Global>),
    /// A date-time.
    DateTime(Rc<DateTimeObj>),
    /// A `timedelta` or `Duration`.
    Delta(Rc<DeltaObj>),
    /// A time zone.
    Zone(Rc<ZoneObj>),
    /// A `numpy.float64` scalar.
    Float64(Rc<f64>),
    /// A member of an `Enum`.
    Enum(Rc<EnumObj>),
    /// A method of a class reached by `getattr(cls, name)` (`Timezone._unpickle`): a new
    /// object at each attribute access.
    Method(Rc<MethodObj>),
    /// A numpy dtype (only `float64` is read and written).
    Dtype(Rc<DtypeObj>),
}

/// A method bound to a class: `getattr(cls, name)`.
#[derive(Debug, Clone)]
pub struct MethodObj {
    /// The class.
    pub class: Rc<Global>,
    /// The name of the method.
    pub name: String,
}

/// A numpy dtype.
#[derive(Debug)]
pub struct DtypeObj {
    /// The type code (`f8`).
    pub code: String,
    /// Whether `BUILD` gave it its state.
    pub built: std::cell::Cell<bool>,
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Bool(b) => write!(f, "{b:?}"),
            Self::Int(i) => write!(f, "{i:?}"),
            Self::Float(x) => write!(f, "{x:?}"),
            Self::Str(s) => write!(f, "{:?}", s.text),
            Self::Bytes(b) => write!(f, "bytes({})", b.len()),
            Self::Tuple(t) => write!(f, "tuple({})", t.items.len()),
            Self::List(l) => write!(f, "list({})", l.items.borrow().len()),
            Self::Dict(d) => write!(f, "dict({})", d.items.borrow().len()),
            Self::Global(g) => write!(f, "{}.{}", g.module, g.name),
            Self::DateTime(d) => write!(f, "{}.{}{:?}", d.class.module, d.class.name, d.fields),
            Self::Delta(d) => write!(
                f,
                "{}({}, {}, {})",
                d.class.name, d.days, d.seconds, d.microseconds
            ),
            Self::Zone(z) => write!(f, "{z:?}"),
            Self::Float64(x) => write!(f, "np.float64({x:?})"),
            Self::Enum(e) => write!(f, "{}.{}({:?})", e.class.module, e.class.name, e.value),
            Self::Method(m) => write!(f, "{}.{}.{}", m.class.module, m.class.name, m.name),
            Self::Dtype(d) => write!(f, "dtype({:?})", d.code),
        }
    }
}

/// The items of a `tuple`.
pub struct Tuple {
    /// The items.
    pub items: Vec<Value>,
}

/// The items of a `list`.
pub struct List {
    /// The items.
    pub items: RefCell<Vec<Value>>,
}

/// The items of a `dict` in insertion order.
pub struct Dict {
    /// Key and value pairs.
    pub items: RefCell<Vec<(Value, Value)>>,
}

/// Moves the children of a value that is dropped for the last time to `pending`.
fn take_children(value: Value, pending: &mut Vec<Value>) {
    match value {
        Value::Tuple(rc) => {
            if let Ok(mut tuple) = Rc::try_unwrap(rc) {
                pending.append(&mut tuple.items);
            }
        }
        Value::List(rc) => {
            if let Ok(list) = Rc::try_unwrap(rc) {
                pending.append(&mut list.items.take());
            }
        }
        Value::Dict(rc) => {
            if let Ok(dict) = Rc::try_unwrap(rc) {
                for (key, value) in dict.items.take() {
                    pending.push(key);
                    pending.push(value);
                }
            }
        }
        Value::DateTime(rc) => {
            if let Ok(mut dt) = Rc::try_unwrap(rc) {
                pending.push(std::mem::replace(&mut dt.tz, Value::None));
            }
        }
        Value::Enum(rc) => {
            if let Ok(mut member) = Rc::try_unwrap(rc) {
                pending.push(std::mem::replace(&mut member.value, Value::None));
            }
        }
        _ => {}
    }
}

/// Drops the children of a container without recursion.
fn drop_flat(first: Vec<Value>) {
    let mut pending = first;
    while let Some(value) = pending.pop() {
        take_children(value, &mut pending);
    }
}

impl Drop for Tuple {
    fn drop(&mut self) {
        drop_flat(std::mem::take(&mut self.items));
    }
}

impl Drop for List {
    fn drop(&mut self) {
        drop_flat(self.items.take());
    }
}

impl Drop for Dict {
    fn drop(&mut self) {
        let items = self.items.take();
        let mut flat = Vec::with_capacity(items.len() * 2);
        for (key, value) in items {
            flat.push(key);
            flat.push(value);
        }
        drop_flat(flat);
    }
}

impl Drop for DateTimeObj {
    fn drop(&mut self) {
        drop_flat(vec![std::mem::replace(&mut self.tz, Value::None)]);
    }
}

impl Drop for EnumObj {
    fn drop(&mut self) {
        drop_flat(vec![std::mem::replace(&mut self.value, Value::None)]);
    }
}

impl Value {
    /// A new `str` object that is not interned.
    pub fn str(text: &str) -> Self {
        Self::Str(Rc::new(PyStr {
            text: text.to_owned(),
            interned: false,
        }))
    }

    /// The interned `str` of a text (a name or a literal of the source).
    pub fn interned(text: &str) -> Self {
        Self::Str(Rc::new(PyStr {
            text: text.to_owned(),
            interned: true,
        }))
    }

    /// An `int`.
    pub fn int(value: i64) -> Self {
        Self::Int(PyInt::Small(value))
    }

    /// A new `bytes` object.
    pub fn bytes(data: &[u8]) -> Self {
        Self::Bytes(Rc::new(data.to_vec()))
    }

    /// A new `tuple`.
    pub fn tuple(items: Vec<Self>) -> Self {
        Self::Tuple(Rc::new(Tuple { items }))
    }

    /// A new `list`.
    pub fn list(items: Vec<Self>) -> Self {
        Self::List(Rc::new(List {
            items: RefCell::new(items),
        }))
    }

    /// A new `dict` of pairs in insertion order (the keys are taken as distinct).
    pub fn dict(items: Vec<(Self, Self)>) -> Self {
        Self::Dict(Rc::new(Dict {
            items: RefCell::new(items),
        }))
    }

    /// The name of the Python type, as `type(x).__name__` gives it.
    pub fn type_name(&self) -> String {
        match self {
            Self::None => "NoneType".to_owned(),
            Self::Bool(_) => "bool".to_owned(),
            Self::Int(_) => "int".to_owned(),
            Self::Float(_) => "float".to_owned(),
            Self::Str(_) => "str".to_owned(),
            Self::Bytes(_) => "bytes".to_owned(),
            Self::Tuple(_) => "tuple".to_owned(),
            Self::List(_) => "list".to_owned(),
            Self::Dict(_) => "dict".to_owned(),
            Self::Global(_) => "type".to_owned(),
            Self::DateTime(d) => d.class.name.clone(),
            Self::Delta(d) => d.class.name.clone(),
            Self::Zone(z) => match z.as_ref() {
                ZoneObj::Key { class, .. } => class.name.clone(),
                ZoneObj::Fixed { .. } => "FixedTimezone".to_owned(),
                ZoneObj::Std { .. } => "timezone".to_owned(),
            },
            Self::Float64(_) => "float64".to_owned(),
            Self::Enum(e) => e.class.name.clone(),
            Self::Method(_) => "method".to_owned(),
            Self::Dtype(_) => "dtype".to_owned(),
        }
    }

    /// `type(x).__name__` as an error message of CPython writes it (`tp_name`): the
    /// static types of C modules with their module (`datetime.datetime`,
    /// `zoneinfo.ZoneInfo`, `numpy.float64`), classes of Python by their name.
    pub fn tp_name(&self) -> String {
        let qualified = |class: &Global| {
            if matches!(class.module.as_str(), "datetime" | "zoneinfo") {
                format!("{}.{}", class.module, class.name)
            } else {
                class.name.clone()
            }
        };
        match self {
            Self::DateTime(d) => qualified(&d.class),
            Self::Delta(d) => qualified(&d.class),
            Self::Zone(z) => match z.as_ref() {
                ZoneObj::Key { class, .. } => qualified(class),
                ZoneObj::Fixed { .. } => "FixedTimezone".to_owned(),
                ZoneObj::Std { .. } => "datetime.timezone".to_owned(),
            },
            Self::Float64(_) => "numpy.float64".to_owned(),
            Self::Method(_) => "method".to_owned(),
            Self::Dtype(_) => "numpy.dtypes.Float64DType".to_owned(),
            other => other.type_name(),
        }
    }

    /// The text of a `str`.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(&s.text),
            _ => None,
        }
    }
}
