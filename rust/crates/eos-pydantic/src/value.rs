//! The values pydantic receives and returns: Python objects as far as EOS's models hold them.
//!
//! A [`Value`] is a Python object of one of the kinds a model of EOS validates or dumps:
//! `None`, `bool`, `int` of any size, `float`, `str`, `bytes`, `list`, `tuple`, `dict` (in
//! insertion order), `set`, `frozenset`, enum members, model instances, exceptions (the
//! `ctx` of a `value_error`) and an extension slot for the types of other crates
//! ([`ExtObject`]: `pathlib.Path` and `uuid.UUID` here, dates later).
//!
//! What Python decides by object identity (a list that holds itself, `x is y`) has no Rust
//! form: two values are equal when their contents are, with Python's `==` for the leaves
//! ([`py_eq`]), so `[nan] == [nan]` is false here where Python, comparing the same object,
//! says true.

use std::any::Any;
use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use crate::stack::{deep, enter};

use num_bigint::BigInt;
use num_traits::{ToPrimitive, Zero};

use crate::schema::ModelClass;

/// A Python `int`: 64 bits where it fits, a big int otherwise.
///
/// The two forms never overlap: [`Int::from_big`] turns a big int that fits into
/// [`Int::Small`], so equal ints have equal forms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Int {
    /// An int from `-2**63` to `2**63 - 1`.
    Small(i64),
    /// An int outside 64 bits.
    Big(BigInt),
}

impl Int {
    /// Returns the int of a big int, in the small form where it fits.
    #[must_use]
    pub fn from_big(big: BigInt) -> Self {
        match big.to_i64() {
            Some(small) => Self::Small(small),
            None => Self::Big(big),
        }
    }

    /// Returns the int as a big int.
    #[must_use]
    pub fn to_big(&self) -> BigInt {
        match self {
            Self::Small(small) => BigInt::from(*small),
            Self::Big(big) => big.clone(),
        }
    }

    /// Returns the int if it fits 64 bits.
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Small(small) => Some(*small),
            Self::Big(_) => None,
        }
    }

    /// Returns `float(int)` of Python: the nearest float, halves to even, or `None` where
    /// Python raises `OverflowError("int too large to convert to float")`.
    #[must_use]
    pub fn to_f64(&self) -> Option<f64> {
        match self {
            #[allow(clippy::cast_precision_loss, reason = "Python rounds the same way")]
            Self::Small(small) => Some(*small as f64),
            Self::Big(big) => big.to_f64().filter(|value| value.is_finite()),
        }
    }

    /// Returns the float of the int as num-bigint computes it, infinity above the largest
    /// float (`BigInt::to_f64` of pydantic-core, used for big ints from JSON).
    #[must_use]
    pub fn to_f64_saturating(&self) -> f64 {
        match self {
            #[allow(
                clippy::cast_precision_loss,
                reason = "pydantic-core casts the same way"
            )]
            Self::Small(small) => *small as f64,
            Self::Big(big) => big.to_f64().unwrap_or(f64::NAN),
        }
    }

    /// Returns whether the int is 0.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        match self {
            Self::Small(small) => *small == 0,
            Self::Big(big) => big.is_zero(),
        }
    }

    /// Returns the remainder of the division, with the sign of the dividend (Rust's `%`,
    /// as pydantic-core's `Rem for &Int`).
    #[must_use]
    pub fn rem(&self, divisor: &Self) -> Self {
        match (self, divisor) {
            (Self::Small(a), Self::Small(b)) => match a.checked_rem(*b) {
                Some(remainder) => Self::Small(remainder),
                None => Self::Small(0),
            },
            _ => Self::from_big(self.to_big() % divisor.to_big()),
        }
    }
}

impl PartialOrd for Int {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Int {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Small(a), Self::Small(b)) => a.cmp(b),
            _ => self.to_big().cmp(&other.to_big()),
        }
    }
}

impl fmt::Display for Int {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Small(small) => write!(f, "{small}"),
            Self::Big(big) => write!(f, "{big}"),
        }
    }
}

impl From<i64> for Int {
    fn from(value: i64) -> Self {
        Self::Small(value)
    }
}

/// How the members of an enum class compare and validate, by the type mixed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnumKind {
    /// `enum.Enum` without a mixed-in type.
    Plain,
    /// `enum.StrEnum` (`ReprEnum`: the `repr` of a member shows its value with `str`'s repr).
    StrEnum,
    /// `class X(str, Enum)`.
    StrMixin,
    /// `class X(int, Enum)`.
    IntMixin,
    /// `enum.IntEnum` (`ReprEnum`: the `str` of a member is its value's).
    IntEnum,
}

impl EnumKind {
    /// Whether the members are ints (`IntEnum` or `class X(int, Enum)`).
    #[must_use]
    pub fn is_int(self) -> bool {
        matches!(self, Self::IntMixin | Self::IntEnum)
    }

    /// Whether the members are strs (`StrEnum` or `class X(str, Enum)`).
    #[must_use]
    pub fn is_str(self) -> bool {
        matches!(self, Self::StrMixin | Self::StrEnum)
    }
}

/// An enum class: its name, kind and members in definition order.
#[derive(Debug)]
pub struct EnumClass {
    /// The class name (`__name__` and `__qualname__`).
    pub name: String,
    /// The mixed-in type.
    pub kind: EnumKind,
    /// The members: name and value.
    pub members: Vec<(String, Value)>,
    /// `__module__`, `None` where the declaration does not state it (see
    /// [`EnumClass::module_name`]).
    pub module: Option<String>,
    /// `__doc__`: the docstring as Python 3.13 stores it, `None` for a class without one.
    pub doc: Option<String>,
}

impl EnumClass {
    /// Returns a new enum class, without a module or a docstring.
    #[must_use]
    pub fn new(name: &str, kind: EnumKind, members: Vec<(&str, Value)>) -> Arc<Self> {
        Arc::new(Self::declared(name, kind, members, None, None))
    }

    /// Returns a new enum class of the module `module` (`__module__`) with the docstring
    /// `doc` (`None` for a class without one).
    #[must_use]
    pub fn new_in_module(
        module: &str,
        name: &str,
        kind: EnumKind,
        members: Vec<(&str, Value)>,
        doc: Option<&str>,
    ) -> Arc<Self> {
        Arc::new(Self::declared(
            name,
            kind,
            members,
            Some(module.to_owned()),
            doc.map(str::to_owned),
        ))
    }

    /// The class of the declaration.
    fn declared(
        name: &str,
        kind: EnumKind,
        members: Vec<(&str, Value)>,
        module: Option<String>,
        doc: Option<String>,
    ) -> Self {
        Self {
            name: name.to_owned(),
            kind,
            members: members
                .into_iter()
                .map(|(n, v)| (n.to_owned(), v))
                .collect(),
            module,
            doc,
        }
    }

    /// `__module__`: the module of the declaration, `__main__` where it states none (a class
    /// of the script that runs), as [`ModelClass::repr`](crate::schema::ModelClass::repr)
    /// takes it.
    #[must_use]
    pub fn module_name(&self) -> &str {
        self.module.as_deref().unwrap_or("__main__")
    }

    /// The class as `typing` writes it inside the repr of an annotation
    /// (`typing._type_repr`): `module.Color`, so `typing.Optional[module.Color]` and
    /// `list[module.Color]`. `repr` of the class itself names no module (`<enum 'Color'>`,
    /// [`Value::class_repr`] of a member).
    #[must_use]
    pub fn typing_repr(&self) -> String {
        format!("{}.{}", self.module_name(), self.name)
    }

    /// Returns the member of the given name.
    ///
    /// # Panics
    ///
    /// If the class has no such member: a declaration error.
    #[must_use]
    pub fn member(self: &Arc<Self>, name: &str) -> Value {
        let index = self
            .members
            .iter()
            .position(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("enum {} has no member {name}", self.name));
        Value::Enum(EnumMember {
            class: Arc::clone(self),
            index,
        })
    }

    /// Returns every member in definition order.
    #[must_use]
    pub fn all_members(self: &Arc<Self>) -> Vec<EnumMember> {
        (0..self.members.len())
            .map(|index| EnumMember {
                class: Arc::clone(self),
                index,
            })
            .collect()
    }
}

/// A member of an enum class.
#[derive(Debug, Clone)]
pub struct EnumMember {
    /// The class of the member.
    pub class: Arc<EnumClass>,
    /// The position of the member in its class.
    pub index: usize,
}

impl EnumMember {
    /// Returns the member's name.
    #[must_use]
    pub fn name(&self) -> &str {
        self.class
            .members
            .get(self.index)
            .map_or("", |(name, _)| name.as_str())
    }

    /// Returns the member's value (`member.value`).
    #[must_use]
    pub fn value(&self) -> &Value {
        const NONE: &Value = &Value::None;
        // `EnumClass::member` makes the index; a member built with another one reads as None.
        self.class
            .members
            .get(self.index)
            .map_or(NONE, |(_, value)| value)
    }

    /// Returns whether two members are the same object.
    #[must_use]
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.class, &other.class) && self.index == other.index
    }
}

/// An instance of a model: its `__dict__`, fields set, extra and private attributes.
#[derive(Clone)]
pub struct ModelInstance {
    /// The class.
    pub class: Arc<ModelClass>,
    /// `__dict__`: the fields in the order validation set them (a `RootModel` holds `root`).
    pub dict: Vec<(String, Value)>,
    /// `__pydantic_fields_set__`, in the order the names were added.
    pub fields_set: Vec<String>,
    /// `__pydantic_extra__`: `None` unless the model allows extra.
    pub extra: Option<Vec<(String, Value)>>,
    /// `__pydantic_private__`: the private attributes, `None` if the model has none.
    pub private: Option<Vec<(String, Value)>>,
}

impl ModelInstance {
    /// Returns the value of a field or extra attribute (`getattr`).
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.dict
            .iter()
            .chain(self.extra.iter().flatten())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }

    /// Returns `getattr(instance, name)` of a field or extra attribute.
    ///
    /// # Errors
    ///
    /// `AttributeError` of a name the instance does not hold (a required field that
    /// `model_construct` left out), as `BaseModel.__getattr__` raises it.
    pub fn getattr(&self, name: &str) -> Result<&Value, PyErrorValue> {
        self.get(name).ok_or_else(|| PyErrorValue {
            class: "AttributeError".into(),
            message: format!(
                "{} object has no attribute {}",
                eos_pvlib::pystr::repr(&self.class.name),
                eos_pvlib::pystr::repr(name)
            ),
        })
    }

    /// Returns `model_fields_set`, sorted.
    #[must_use]
    pub fn fields_set_sorted(&self) -> Vec<String> {
        let mut names = self.fields_set.clone();
        names.sort();
        names.dedup();
        names
    }

    /// Adds a name to the fields set.
    pub fn add_field_set(&mut self, name: &str) {
        if !self.fields_set.iter().any(|n| n == name) {
            self.fields_set.push(name.to_owned());
        }
    }

    /// Sets an entry of `__dict__`, at the end if it is new (`dict[key] = value`).
    /// The value it replaces is released without recursion ([`crate::stack::drop_deep`]).
    pub fn set_dict(&mut self, name: &str, value: Value) {
        match self.dict.iter_mut().find(|(key, _)| key == name) {
            Some(entry) => crate::stack::drop_deep(std::mem::replace(&mut entry.1, value)),
            None => self.dict.push((name.to_owned(), value)),
        }
    }
}

/// An exception object, as it stands in the `ctx` of a `value_error` or `assertion_error`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyErrorValue {
    /// The class name (`ValueError`).
    pub class: String,
    /// `str(exception)`.
    pub message: String,
}

/// An object of a type that another crate (or this one) adds: what pydantic does with a
/// type through `__get_pydantic_core_schema__`.
pub trait ExtObject: fmt::Debug + Send + Sync {
    /// `type(object).__name__`, as Python's messages name the type (`PosixPath`).
    fn type_name(&self) -> &str;
    /// `type(object).__qualname__`, as `input_type=` of an error shows it (`Shelf.Rows` for
    /// a class defined in the body of `Shelf`); [`ExtObject::type_name`] by default.
    fn qualified_name(&self) -> &str {
        self.type_name()
    }
    /// `repr(object)`.
    fn repr(&self) -> String;
    /// `str(object)`.
    fn str(&self) -> String;
    /// `str(object)`, or the exception `__str__` raises; [`ExtObject::str`] by default.
    ///
    /// # Errors
    ///
    /// What `__str__` of the class raises (`isoformat` of a date-time whose zone has no
    /// offset).
    fn try_str(&self) -> Result<String, PyErrorValue> {
        Ok(self.str())
    }
    /// `object == other` for an object of the same crate.
    fn equals(&self, other: &dyn ExtObject) -> bool;
    /// `object == other`, or the exception `__eq__` raises; [`ExtObject::equals`] by default.
    ///
    /// # Errors
    ///
    /// What `__eq__` of the class raises.
    fn try_equals(&self, other: &dyn ExtObject) -> Result<bool, PyErrorValue> {
        Ok(self.equals(other))
    }
    /// Whether the object is an instance of the class of the given name
    /// (`isinstance(object, cls)`).
    fn is_instance_of(&self, class: &str) -> bool;
    /// The object, for a downcast by its crate.
    fn as_any(&self) -> &dyn Any;
    /// `hash(object)`, where a set holds it. `None` if the crate does not compute it.
    fn py_hash(&self) -> Option<i64> {
        None
    }
    /// The JSON string that pydantic-core's inference writes for the object (`str` of a
    /// UUID or a `Path`), `None` for a type it does not know (`ObType::Unknown`).
    fn json_str(&self) -> Option<String> {
        Some(self.str())
    }
    /// [`ExtObject::json_str`], or the exception pydantic-core's inference raises when it
    /// writes the object (each dump raises it as an exception of a function: `ValueError`
    /// as it is in mode json, in "Error serializing to JSON" by `model_dump_json`).
    ///
    /// # Errors
    ///
    /// What writing the object raises.
    fn try_json_str(&self) -> Result<Option<String>, PyErrorValue> {
        Ok(self.json_str())
    }
    /// `repr(type(object))`, for the error on a type pydantic-core cannot serialize.
    fn class_repr(&self) -> String {
        format!("<class '{}'>", self.type_name())
    }
    /// How `object` orders with `other` (`<`, `==`, `>`), or the exception the comparison
    /// raises; `None` where the classes define no order between them (Python raises
    /// `TypeError`), the default.
    fn try_order(&self, other: &dyn ExtObject) -> Option<Result<Ordering, PyErrorValue>> {
        let _ = other;
        None
    }
    /// `object <op> other` as the rich comparison of the class returns it, or the exception it
    /// raises; `None` for `NotImplemented`. Python then asks `other` for the reflected
    /// operation (`>` for `<`, `>=` for `<=`), and raises `TypeError` where both decline. The
    /// default answers from [`ExtObject::try_order`]; a class whose four comparisons can all
    /// be false (a partial order) answers here.
    ///
    /// # Errors
    ///
    /// What the comparison of the class raises.
    fn try_compare(
        &self,
        other: &dyn ExtObject,
        op: CompareOp,
    ) -> Option<Result<bool, PyErrorValue>> {
        self.try_order(other)
            .map(|ordering| ordering.map(|ordering| op.holds(Some(ordering))))
    }
    /// The items `iter(object)` yields, for an object that pydantic-core's lax validation of
    /// a list, tuple, set or frozenset iterates (`extract_sequence_iterable`: an iterable that
    /// is no str, bytes or mapping, such as a numpy array); `None`, the default, for an
    /// object it refuses.
    fn sequence_items(&self) -> Option<Vec<Value>> {
        None
    }
}

/// A value of an extension type.
#[derive(Debug, Clone)]
pub struct ExtValue(pub Arc<dyn ExtObject>);

/// A Python object as pydantic receives and returns it.
pub enum Value {
    /// `None`.
    None,
    /// `True` or `False`.
    Bool(bool),
    /// An `int`.
    Int(Int),
    /// A `float`.
    Float(f64),
    /// A `str`.
    Str(String),
    /// A `bytes`.
    Bytes(Vec<u8>),
    /// A `list`.
    List(Vec<Value>),
    /// A `tuple`.
    Tuple(Vec<Value>),
    /// A `dict`, in insertion order.
    Dict(Dict),
    /// A `set`, in the order Python iterates it.
    Set(Vec<Value>),
    /// A `frozenset`, in the order Python iterates it.
    FrozenSet(Vec<Value>),
    /// An enum member.
    Enum(EnumMember),
    /// A model instance.
    Model(Box<ModelInstance>),
    /// An exception object.
    Exception(PyErrorValue),
    /// An object of an extension type.
    Ext(ExtValue),
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Self::Int(Int::Small(value))
    }
}

impl From<i32> for Value {
    fn from(value: i32) -> Self {
        Self::Int(Int::Small(i64::from(value)))
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::Str(value.to_owned())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::Str(value)
    }
}

impl From<Int> for Value {
    fn from(value: Int) -> Self {
        Self::Int(value)
    }
}

/// A Python `dict`: entries in insertion order, keys unique by Python's `==`.
///
/// A lookup compares the key with the keys of the same hash ([`py_hash`]), as CPython does,
/// and with the keys whose hash the crate does not compute; a key without such a hash is
/// compared with every key. Of the equal keys the first in order is found.
#[derive(Clone, Default)]
pub struct Dict {
    entries: Vec<(Value, Value)>,
    /// The positions of the entries whose key has a hash, by that hash, in order.
    hashed: HashMap<i64, Vec<usize>>,
    /// The positions of the entries whose key has no hash the crate computes, in order.
    unhashed: Vec<usize>,
}

impl fmt::Debug for Dict {
    /// The text `#[derive(Debug)]` writes, without recursion on this stack (see
    /// [`Value`]'s `Debug`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        debug_dict(self, &mut out);
        f.write_str(&out)
    }
}

impl fmt::Debug for Value {
    /// The text `#[derive(Debug)]` writes (`{:#?}` writes it on one line too), through
    /// [`deep`] at each value so that a deep value does not overflow the stack.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        self.debug_into(&mut out);
        f.write_str(&out)
    }
}

impl fmt::Debug for ModelInstance {
    /// The text `#[derive(Debug)]` writes, without recursion on this stack.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        debug_model(self, &mut out);
        f.write_str(&out)
    }
}

/// Appends `name(` the `Debug` text of `value` `)`.
fn debug_variant(out: &mut String, name: &str, value: &impl fmt::Debug) {
    use fmt::Write as _;
    out.push_str(name);
    out.push('(');
    // Writing to a `String` does not fail.
    let _ = write!(out, "{value:?}");
    out.push(')');
}

/// Appends `[` the `Debug` text of each value `]`.
fn debug_items(items: &[Value], out: &mut String) {
    out.push('[');
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        item.debug_into(out);
    }
    out.push(']');
}

/// Appends `[` each `(name, value)` `]` of named values.
fn debug_named(pairs: &[(String, Value)], out: &mut String) {
    use fmt::Write as _;
    out.push('[');
    for (index, (name, value)) in pairs.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "({name:?}, ");
        value.debug_into(out);
        out.push(')');
    }
    out.push(']');
}

/// Appends the `Debug` text of a dict: `Dict([(key, value), ...])`.
fn debug_dict(dict: &Dict, out: &mut String) {
    out.push_str("Dict([");
    for (index, (key, value)) in dict.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push('(');
        key.debug_into(out);
        out.push_str(", ");
        value.debug_into(out);
        out.push(')');
    }
    out.push_str("])");
}

/// Appends the `Debug` text of a model instance, its fields in declaration order.
fn debug_model(model: &ModelInstance, out: &mut String) {
    use fmt::Write as _;
    let _ = write!(out, "ModelInstance {{ class: {:?}, dict: ", model.class);
    debug_named(&model.dict, out);
    let _ = write!(out, ", fields_set: {:?}, extra: ", model.fields_set);
    let optional = |pairs: &Option<Vec<(String, Value)>>, out: &mut String| match pairs {
        None => out.push_str("None"),
        Some(pairs) => {
            out.push_str("Some(");
            debug_named(pairs, out);
            out.push(')');
        }
    };
    optional(&model.extra, out);
    out.push_str(", private: ");
    optional(&model.private, out);
    out.push_str(" }");
}

impl Value {
    /// Appends the `Debug` text of the value, on a fresh stack where this one is used up.
    fn debug_into(&self, out: &mut String) {
        deep(|| match self {
            Self::None => out.push_str("None"),
            Self::Bool(value) => debug_variant(out, "Bool", value),
            Self::Int(value) => debug_variant(out, "Int", value),
            Self::Float(value) => debug_variant(out, "Float", value),
            Self::Str(value) => debug_variant(out, "Str", value),
            Self::Bytes(value) => debug_variant(out, "Bytes", value),
            Self::List(items) | Self::Tuple(items) | Self::Set(items) | Self::FrozenSet(items) => {
                out.push_str(match self {
                    Self::List(_) => "List(",
                    Self::Tuple(_) => "Tuple(",
                    Self::Set(_) => "Set(",
                    _ => "FrozenSet(",
                });
                debug_items(items, out);
                out.push(')');
            }
            Self::Dict(dict) => {
                out.push_str("Dict(");
                debug_dict(dict, out);
                out.push(')');
            }
            Self::Enum(member) => debug_variant(out, "Enum", member),
            Self::Model(model) => {
                out.push_str("Model(");
                debug_model(model, out);
                out.push(')');
            }
            Self::Exception(error) => debug_variant(out, "Exception", error),
            Self::Ext(ext) => debug_variant(out, "Ext", ext),
        });
    }
}

impl Dict {
    /// Returns an empty dict.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a dict of string keys.
    #[must_use]
    pub fn from_str_pairs(pairs: Vec<(String, Value)>) -> Self {
        let mut dict = Self::new();
        for (key, value) in pairs {
            dict.insert(Value::Str(key), value);
        }
        dict
    }

    /// The position of the first key equal to `key`, given the hash of `key`.
    fn find(&self, key: &Value, hash: Option<i64>) -> Option<usize> {
        let Some(hash) = hash else {
            return self
                .entries
                .iter()
                .position(|(existing, _)| key_eq(existing, key));
        };
        let same_hash = self.hashed.get(&hash).map_or(&[][..], Vec::as_slice);
        let first = |positions: &[usize]| {
            positions
                .iter()
                .copied()
                .find(|&position| key_eq(&self.entries[position].0, key))
        };
        match (first(same_hash), first(&self.unhashed)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Returns the position of the key equal to `key`, in the order of the entries.
    #[must_use]
    pub fn position(&self, key: &Value) -> Option<usize> {
        self.find(key, py_hash(key))
    }

    /// Sets `dict[key] = value`: an equal key keeps its place and its key object.
    pub fn insert(&mut self, key: Value, value: Value) {
        let hash = py_hash(&key);
        if let Some(position) = self.find(&key, hash) {
            // The dict keeps its key: the value replaced and the key given are released
            // without recursion.
            crate::stack::drop_deep(std::mem::replace(&mut self.entries[position].1, value));
            crate::stack::drop_deep(key);
            return;
        }
        let position = self.entries.len();
        match hash {
            Some(hash) => self.hashed.entry(hash).or_default().push(position),
            None => self.unhashed.push(position),
        }
        self.entries.push((key, value));
    }

    /// Sets `dict[key] = value` as Python checks it: a key without a hash raises
    /// `TypeError` "unhashable type: '{type}'" ([`unhashable_type`]), a comparison with a
    /// key of the same hash may raise, and the dict then stays as it was; otherwise as
    /// [`Self::insert`]. A key whose hash the port does not compute ([`py_hash`]: a NaN, a
    /// path) is hashable in Python, and is compared with every key.
    ///
    /// # Errors
    ///
    /// `TypeError` of an unhashable key, and the exception of a comparison.
    pub fn try_insert(&mut self, key: Value, value: Value) -> Result<(), PyErrorValue> {
        // Released without recursion where the dict does not take them.
        let key = crate::stack::Releasing::new(key);
        let value = crate::stack::Releasing::new(value);
        check_hashable(key.get())?;
        let found = {
            let _forget = ForgetHashes::new();
            self.try_find(key.get())?
        };
        match found {
            Some(position) => {
                crate::stack::replace_released(&mut self.entries[position].1, value.take());
            }
            None => self.insert(key.take(), value.take()),
        }
        Ok(())
    }

    /// Returns `dict.get(key)`.
    #[must_use]
    pub fn get(&self, key: &Value) -> Option<&Value> {
        self.position(key).map(|position| &self.entries[position].1)
    }

    /// Returns `dict[key]` as Python looks it up, `None` for a key that is not there: an
    /// unhashable key raises `TypeError`, and a comparison with a key of the same hash that
    /// raises passes its exception up (`RecursionError` past Python's limit, the exception
    /// of [`ExtObject::try_equals`]). The keys are compared in their order; a key without a
    /// hash in the port (see [`py_hash`]) with every key.
    ///
    /// # Errors
    ///
    /// `TypeError` of an unhashable key, and the exception of a comparison.
    pub fn try_get(&self, key: &Value) -> Result<Option<&Value>, PyErrorValue> {
        check_hashable(key)?;
        let _forget = ForgetHashes::new();
        Ok(self
            .try_find(key)?
            .map(|position| &self.entries[position].1))
    }

    /// The position of the key equal to `key`, by the comparisons of a lookup that may
    /// raise (see [`Self::try_get`]).
    fn try_find(&self, key: &Value) -> Result<Option<usize>, PyErrorValue> {
        let mut positions: Vec<usize> = match py_hash(key) {
            Some(hash) => self
                .hashed
                .get(&hash)
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .chain(&self.unhashed)
                .copied()
                .collect(),
            None => (0..self.entries.len()).collect(),
        };
        positions.sort_unstable();
        for position in positions {
            let existing = &self.entries[position].0;
            let equal = match (existing, key) {
                (Value::Str(x), Value::Str(y)) => x == y,
                _ => item_eq(existing, key)?,
            };
            if equal {
                return Ok(Some(position));
            }
        }
        Ok(None)
    }

    /// Returns the value of `key` to change in place, `None` for a key that is not there.
    pub fn get_mut(&mut self, key: &Value) -> Option<&mut Value> {
        self.position(key)
            .map(|position| &mut self.entries[position].1)
    }

    /// Sets the value of an existing `key` in its place and returns the old value; does
    /// nothing and returns `None` for a key that is not there.
    pub fn replace(&mut self, key: &Value, value: Value) -> Option<Value> {
        self.get_mut(key).map(|slot| std::mem::replace(slot, value))
    }

    /// Returns the entry at `position` in order.
    #[must_use]
    pub fn get_index(&self, position: usize) -> Option<(&Value, &Value)> {
        self.entries.get(position).map(|(key, value)| (key, value))
    }

    /// Returns the entry at `position`, its value to change in place. Reaches every key,
    /// also one that is not equal to itself (a NaN), which Python finds again by identity.
    pub fn get_index_mut(&mut self, position: usize) -> Option<(&Value, &mut Value)> {
        self.entries
            .get_mut(position)
            .map(|(key, value)| (&*key, value))
    }

    /// Returns the value of a string key.
    #[must_use]
    pub fn get_str(&self, key: &str) -> Option<&Value> {
        let hash = str_hash(key);
        let first = |positions: &[usize]| {
            positions.iter().copied().find(|&position| {
                let existing = &self.entries[position].0;
                matches!(existing, Value::Str(s) if s == key) || str_eq(existing, key)
            })
        };
        let same_hash = self.hashed.get(&hash).map_or(&[][..], Vec::as_slice);
        let position = match (first(same_hash), first(&self.unhashed)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        position.map(|position| &self.entries[position].1)
    }

    /// Returns the entries in order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&Value, &Value)> {
        self.entries.iter().map(|(key, value)| (key, value))
    }

    /// Returns the number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether the dict is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the entries.
    #[must_use]
    pub fn into_pairs(self) -> Vec<(Value, Value)> {
        self.entries
    }

    /// Removes and returns the value of a key (`dict.pop(key)`).
    pub fn remove(&mut self, key: &Value) -> Option<Value> {
        let removed = self.position(key)?;
        let shift = |positions: &mut Vec<usize>| {
            positions.retain(|&position| position != removed);
            for position in positions.iter_mut() {
                if *position > removed {
                    *position -= 1;
                }
            }
        };
        self.hashed.retain(|_, positions| {
            shift(positions);
            !positions.is_empty()
        });
        shift(&mut self.unhashed);
        Some(self.entries.remove(removed).1)
    }
}

/// `TypeError` "unhashable type: '{type}'" of a key or item without a hash.
fn check_hashable(value: &Value) -> Result<(), PyErrorValue> {
    match unhashable_type(value) {
        Some(name) => Err(PyErrorValue {
            class: "TypeError".into(),
            message: format!("unhashable type: '{name}'"),
        }),
        None => Ok(()),
    }
}

/// Whether two keys of the same hash are the same key (the lookup of `dict`): one object,
/// two equal strs, or keys that compare equal; a comparison that raises is false.
fn key_eq(existing: &Value, key: &Value) -> bool {
    match (existing, key) {
        (Value::Str(x), Value::Str(y)) => x == y,
        _ => {
            let _forget = ForgetHashes::new();
            item_eq(existing, key).unwrap_or(false)
        }
    }
}

/// Returns whether a value is a `str` (or a `str` subclass, an enum member of a str kind)
/// equal to `text`.
fn str_eq(value: &Value, text: &str) -> bool {
    match value {
        Value::Str(s) => s == text,
        Value::Enum(member) if member.class.kind != EnumKind::Plain => {
            matches!(member.value(), Value::Str(s) if s == text)
        }
        _ => false,
    }
}

/// The number a value stands for in Python's numeric comparisons: bool, int and float, and
/// members of int enums.
enum Number<'a> {
    Int(Int),
    Float(f64),
    Ref(&'a Int),
}

fn as_number(value: &Value) -> Option<Number<'_>> {
    match value {
        Value::Bool(b) => Some(Number::Int(Int::Small(i64::from(*b)))),
        Value::Int(i) => Some(Number::Ref(i)),
        Value::Float(f) => Some(Number::Float(*f)),
        Value::Enum(member) if member.class.kind.is_int() => as_number(member.value()),
        _ => None,
    }
}

/// Compares an int with a float exactly, as Python does: `None` for NaN.
fn compare_int_float(int: &Int, float: f64) -> Option<Ordering> {
    if float.is_nan() {
        return None;
    }
    if float.is_infinite() {
        return Some(if float > 0.0 {
            Ordering::Less
        } else {
            Ordering::Greater
        });
    }
    let whole = float.trunc();
    let whole_int = BigInt::from_f64_exact(whole);
    match int.to_big().cmp(&whole_int) {
        Ordering::Equal => {
            if float == whole {
                Some(Ordering::Equal)
            } else if float > whole {
                Some(Ordering::Less)
            } else {
                Some(Ordering::Greater)
            }
        }
        other => Some(other),
    }
}

/// The exact big int of a whole float.
trait FromF64Exact {
    fn from_f64_exact(value: f64) -> Self;
}

impl FromF64Exact for BigInt {
    fn from_f64_exact(value: f64) -> Self {
        num_traits::FromPrimitive::from_f64(value).unwrap_or_default()
    }
}

/// Returns the exact big int of a whole, finite float (`int(x)` of Python).
#[must_use]
pub fn int_of_whole_float(value: f64) -> Int {
    Int::from_big(BigInt::from_f64_exact(value))
}

/// Compares two numbers as Python's `<`, `==`, `>` do: `None` when unordered (NaN).
fn compare_numbers(a: &Number<'_>, b: &Number<'_>) -> Option<Ordering> {
    let int_of = |n: &Number<'_>| -> Option<Int> {
        match n {
            Number::Int(i) => Some(i.clone()),
            Number::Ref(i) => Some((*i).clone()),
            Number::Float(_) => None,
        }
    };
    match (a, b) {
        (Number::Float(x), Number::Float(y)) => x.partial_cmp(y),
        (Number::Float(x), other) => int_of(other)
            .and_then(|i| compare_int_float(&i, *x))
            .map(Ordering::reverse),
        (other, Number::Float(y)) => int_of(other).and_then(|i| compare_int_float(&i, *y)),
        (x, y) => Some(int_of(x)?.cmp(&int_of(y)?)),
    }
}

/// Two values that Python does not order (`<` raises `TypeError`), or whose comparison
/// raises another exception.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unorderable;

/// Returns `a < b`, `a == b`, `a > b` of Python as an ordering, from [`try_py_compare`]:
/// `Less` where `a < b`, `Greater` where `a > b`, `Equal` where `a <= b` holds besides,
/// `Ok(None)` where none holds (NaN, sets of which neither holds the other).
///
/// # Errors
///
/// Values Python does not order, and a comparison that raises.
pub fn py_compare(a: &Value, b: &Value) -> Result<Option<Ordering>, Unorderable> {
    let holds = |op| try_py_compare(a, b, op).map_err(|_| Unorderable);
    Ok(if holds(CompareOp::Lt)? {
        Some(Ordering::Less)
    } else if holds(CompareOp::Gt)? {
        Some(Ordering::Greater)
    } else if holds(CompareOp::Le)? {
        Some(Ordering::Equal)
    } else {
        None
    })
}

/// An operator of Python's order comparisons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareOp {
    /// `<`.
    Lt,
    /// `<=`.
    Le,
    /// `>`.
    Gt,
    /// `>=`.
    Ge,
}

impl CompareOp {
    /// The operator as Python writes it (`<=`).
    #[must_use]
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }

    /// The operator of the reflected operation, `b <reflected> a` for `a <op> b` (`>` for
    /// `<`, `>=` for `<=`).
    #[must_use]
    pub fn reflected(self) -> Self {
        match self {
            Self::Lt => Self::Gt,
            Self::Le => Self::Ge,
            Self::Gt => Self::Lt,
            Self::Ge => Self::Le,
        }
    }

    /// Whether the operator holds for an ordering; never for `None` (NaN).
    #[must_use]
    pub fn holds(self, ordering: Option<Ordering>) -> bool {
        ordering.is_some_and(|ordering| match self {
            Self::Lt => ordering.is_lt(),
            Self::Le => ordering.is_le(),
            Self::Gt => ordering.is_gt(),
            Self::Ge => ordering.is_ge(),
        })
    }
}

/// Returns `a <op> b` of Python, called at the top of a script, or the exception it raises:
/// numbers with numbers, strs (and members of str enums) with strs, bytes with bytes,
/// tuples with tuples and lists with lists by their first items that are not equal (then by
/// their lengths), sets and frozensets by inclusion, extension objects by
/// [`ExtObject::try_compare`] of the left one, else of the right one with the reflected
/// operator.
///
/// # Errors
///
/// `TypeError` "'<' not supported between instances of 'int' and 'str'" for the first pair
/// of values Python does not order, what an `==` of items raises (an extension object),
/// and the `RecursionError` of values nested past Python's limit.
pub fn try_py_compare(a: &Value, b: &Value, op: CompareOp) -> Result<bool, PyErrorValue> {
    let _forget = ForgetHashes::new();
    rich_order(a, b, op)
}

/// [`try_py_compare`] with `open_levels` nested calls of Python already counted (see
/// [`try_py_eq_at_depth`]). [`try_py_compare`] is the count 0.
///
/// # Errors
///
/// As [`try_py_compare`].
pub fn try_py_compare_at_depth(
    a: &Value,
    b: &Value,
    op: CompareOp,
    open_levels: usize,
) -> Result<bool, PyErrorValue> {
    let _open = crate::stack::open_levels(open_levels);
    try_py_compare(a, b, op)
}

/// `PyObject_RichCompare(a, b, op)` for an order: one comparison CPython counts.
fn rich_order(a: &Value, b: &Value, op: CompareOp) -> Result<bool, PyErrorValue> {
    let _entered = enter(" in comparison")?;
    if let (Some(x), Some(y)) = (as_number(a), as_number(b)) {
        return Ok(op.holds(compare_numbers(&x, &y)));
    }
    if let (Some(x), Some(y)) = (a.as_str_like(), b.as_str_like()) {
        // UTF-8 orders as the code points do.
        return Ok(op.holds(Some(x.cmp(y))));
    }
    match (a, b) {
        (Value::Bytes(x), Value::Bytes(y)) => Ok(op.holds(Some(x.cmp(y)))),
        (Value::List(x), Value::List(y)) | (Value::Tuple(x), Value::Tuple(y)) => {
            deep(|| sequence_order(x, y, op))
        }
        (Value::Set(x) | Value::FrozenSet(x), Value::Set(y) | Value::FrozenSet(y)) => {
            deep(|| set_order(x, y, op))
        }
        (Value::Ext(x), Value::Ext(y)) => {
            // `do_richcompare`: the left operand, then the reflected operation of the right one.
            match x.0.try_compare(y.0.as_ref(), op) {
                Some(holds) => holds,
                None => match y.0.try_compare(x.0.as_ref(), op.reflected()) {
                    Some(holds) => holds,
                    None => Err(not_supported(a, b, op)),
                },
            }
        }
        _ => Err(not_supported(a, b, op)),
    }
}

/// The `TypeError` of an order comparison neither class defines.
fn not_supported(a: &Value, b: &Value, op: CompareOp) -> PyErrorValue {
    PyErrorValue {
        class: "TypeError".into(),
        message: format!(
            "'{}' not supported between instances of '{}' and '{}'",
            op.symbol(),
            a.type_name(),
            b.type_name()
        ),
    }
}

/// `list_richcompare` and `tuplerichcompare`: the first items that are not equal decide,
/// else the lengths.
fn sequence_order(x: &[Value], y: &[Value], op: CompareOp) -> Result<bool, PyErrorValue> {
    for (left, right) in x.iter().zip(y) {
        if !item_eq(left, right)? {
            return rich_order(left, right, op);
        }
    }
    Ok(op.holds(Some(x.len().cmp(&y.len()))))
}

/// `set_richcompare`: `<` and `>` a proper subset and superset, `<=` and `>=` a subset and
/// superset, the sizes compared first.
fn set_order(x: &[Value], y: &[Value], op: CompareOp) -> Result<bool, PyErrorValue> {
    match op {
        CompareOp::Lt if x.len() >= y.len() => Ok(false),
        CompareOp::Gt if x.len() <= y.len() => Ok(false),
        CompareOp::Lt | CompareOp::Le => is_subset(x, y),
        CompareOp::Gt | CompareOp::Ge => is_subset(y, x),
    }
}

/// `set_issubset`: every item of `x` is in `y`.
fn is_subset(x: &[Value], y: &[Value]) -> Result<bool, PyErrorValue> {
    if x.len() > y.len() {
        return Ok(false);
    }
    for item in x {
        let mut found = false;
        for other in y {
            if lookup_eq(item, other)? {
                found = true;
                break;
            }
        }
        if !found {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Returns `a == b` of Python for two values (see the module docs for identity); a
/// comparison that raises ([`try_py_eq`]) is false.
#[must_use]
pub fn py_eq(a: &Value, b: &Value) -> bool {
    try_py_eq(a, b).unwrap_or(false)
}

/// Returns `a == b` of Python, called at the top of a script, or the exception a
/// comparison inside raises ([`ExtObject::try_equals`]).
///
/// Each comparison CPython makes counts against its recursion limit
/// ([`crate::stack::C_RECURSION_REMAINING`]); the items of containers are compared as
/// `PyObject_RichCompareBool` compares them, an object being equal to itself without a
/// comparison. The port's only identity is the address: a value at one address is one
/// object (`py_eq(&n, &n)` takes a NaN in `n` as equal to itself, as `n == n` does). It
/// takes two values for one object where Python shares the object (None, bools, enum members, ints from -5 to 256, the empty str and the
/// strs of one character below U+0100, bytes of at most one byte, the empty tuple), and
/// two equal values of other kinds for two objects, as two values made by `json.loads` are.
///
/// # Errors
///
/// The exception of the first comparison of extension objects that raises, and the
/// `RecursionError` of values nested past Python's limit.
pub fn try_py_eq(a: &Value, b: &Value) -> Result<bool, PyErrorValue> {
    let _forget = ForgetHashes::new();
    rich_eq(a, b)
}

/// [`try_py_eq`] with `open_levels` nested calls of Python already counted: the comparison
/// as it runs inside other calls (a validator), which raise `RecursionError` that many
/// levels sooner. [`try_py_eq`] is the count 0.
///
/// # Errors
///
/// As [`try_py_eq`].
pub fn try_py_eq_at_depth(a: &Value, b: &Value, open_levels: usize) -> Result<bool, PyErrorValue> {
    let _open = crate::stack::open_levels(open_levels);
    try_py_eq(a, b)
}

thread_local! {
    /// The hashes the last [`lookup_eq`] on this thread computed after a comparison raised,
    /// by the address of the item: the exception passes up through nested sets, and each
    /// level hashes the sets that hold the items of the level below. [`try_py_eq`] forgets
    /// them when it starts and ends, so an address names a value of the running call.
    static LAST_HASHES: Cell<[Option<(usize, i64)>; 2]> = const { Cell::new([None, None]) };
}

/// Forgets [`LAST_HASHES`] when created and when dropped.
struct ForgetHashes;

impl ForgetHashes {
    fn new() -> Self {
        LAST_HASHES.with(|hashes| hashes.set([None, None]));
        Self
    }
}

impl Drop for ForgetHashes {
    fn drop(&mut self) {
        LAST_HASHES.with(|hashes| hashes.set([None, None]));
    }
}

/// [`py_hash`] of an item of a set, taking the hashes of its own items from
/// [`LAST_HASHES`] where they are there.
fn hash_after_raise(value: &Value) -> Option<i64> {
    let known = LAST_HASHES.with(Cell::get);
    let hash = |item: &Value| {
        let address = std::ptr::from_ref(item).addr();
        known
            .iter()
            .flatten()
            .find(|(known, _)| *known == address)
            .map_or_else(|| py_hash(item), |&(_, hash)| Some(hash))
    };
    match value {
        Value::FrozenSet(items) => frozenset_hash_by(items, hash),
        other => py_hash(other),
    }
}

/// Whether Python shares one object for the two values (see [`try_py_eq`]).
fn shared(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::None, Value::None) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => {
            x.as_i64().is_some_and(|v| (-5..=256).contains(&v)) && x.as_i64() == y.as_i64()
        }
        (Value::Str(x), Value::Str(y)) => {
            let mut chars = x.chars();
            x == y
                && match (chars.next(), chars.next()) {
                    (None, _) => true,
                    (Some(c), None) => c < '\u{100}',
                    _ => false,
                }
        }
        (Value::Bytes(x), Value::Bytes(y)) => x.len() <= 1 && x == y,
        (Value::Tuple(x), Value::Tuple(y)) => x.is_empty() && y.is_empty(),
        (Value::Enum(x), Value::Enum(y)) => x.is(y),
        _ => false,
    }
}

/// `PyObject_RichCompareBool(a, b, Py_EQ)`: one object is equal to itself. A value at one
/// address is one object (`n == n` compares the values of one `__dict__`), as are the
/// values Python shares ([`shared`]).
fn item_eq(a: &Value, b: &Value) -> Result<bool, PyErrorValue> {
    if std::ptr::eq(a, b) || shared(a, b) {
        return Ok(true);
    }
    rich_eq(a, b)
}

/// Whether an item of a set is an item of another: CPython compares only items of the same
/// hash, two strs without a comparison it counts. Two items of different hashes are not
/// equal, so the hashes decide only whether a comparison that raises happens in Python;
/// they are computed then (a deep frozenset takes time linear in its depth to hash).
fn lookup_eq(item: &Value, other: &Value) -> Result<bool, PyErrorValue> {
    match (item, other) {
        (Value::Str(x), Value::Str(y)) => Ok(x == y),
        _ => item_eq(item, other).or_else(|error| {
            let hashes = (hash_after_raise(item), hash_after_raise(other));
            let address = |value: &Value| std::ptr::from_ref(value).addr();
            LAST_HASHES.with(|last| {
                last.set([
                    hashes.0.map(|hash| (address(item), hash)),
                    hashes.1.map(|hash| (address(other), hash)),
                ]);
            });
            match hashes {
                (Some(x), Some(y)) if x != y => Ok(false),
                _ => Err(error),
            }
        }),
    }
}

/// `PyObject_RichCompare(a, b, Py_EQ)` as a bool: one comparison CPython counts.
fn rich_eq(a: &Value, b: &Value) -> Result<bool, PyErrorValue> {
    let _entered = enter(" in comparison")?;
    if let (Some(x), Some(y)) = (as_number(a), as_number(b)) {
        return Ok(compare_numbers(&x, &y) == Some(Ordering::Equal));
    }
    Ok(match (a, b) {
        (Value::None, Value::None) => true,
        (Value::Str(x), _) => str_eq(b, x),
        (_, Value::Str(y)) => str_eq(a, y),
        (Value::Bytes(x), Value::Bytes(y)) => x == y,
        // `list_richcompare` compares the lengths first, `tuplerichcompare` the items up to
        // the shorter length, then the lengths.
        (Value::List(x), Value::List(y)) => x.len() == y.len() && deep(|| all_eq(x.iter().zip(y)))?,
        (Value::Tuple(x), Value::Tuple(y)) => {
            deep(|| all_eq(x.iter().zip(y)))? && x.len() == y.len()
        }
        // `dict_equal`: the sizes, then each key looked up in the other dict (a comparison of
        // keys of one hash may raise), then the values.
        (Value::Dict(x), Value::Dict(y)) => {
            x.len() == y.len()
                && deep(|| {
                    for (key, value) in x.iter() {
                        match y.try_find(key)? {
                            Some(position) if item_eq(value, &y.entries[position].1)? => {}
                            _ => return Ok(false),
                        }
                    }
                    Ok(true)
                })?
        }
        (Value::Set(x) | Value::FrozenSet(x), Value::Set(y) | Value::FrozenSet(y)) => {
            x.len() == y.len()
                && deep(|| {
                    for item in x {
                        let mut found = false;
                        for other in y {
                            if lookup_eq(item, other)? {
                                found = true;
                                break;
                            }
                        }
                        if !found {
                            return Ok(false);
                        }
                    }
                    Ok(true)
                })?
        }
        (Value::Enum(x), Value::Enum(y)) => {
            if x.is(y) {
                return Ok(true);
            }
            // A str mix-in compares as its value with other strings (`str.__eq__`), not with
            // other members of a plain enum.
            matches!(x.class.kind, EnumKind::StrEnum | EnumKind::StrMixin)
                && matches!(y.class.kind, EnumKind::StrEnum | EnumKind::StrMixin)
                && matches!((x.value(), y.value()), (Value::Str(p), Value::Str(q)) if p == q)
        }
        (Value::Model(x), Value::Model(y)) => deep(|| try_model_eq(x, y))?,
        (Value::Exception(_), Value::Exception(_)) => false,
        (Value::Ext(x), Value::Ext(y)) => x.0.try_equals(y.0.as_ref())?,
        _ => false,
    })
}

/// Whether every pair compares equal, stopping at the first that does not or raises.
fn all_eq<'v>(pairs: impl Iterator<Item = (&'v Value, &'v Value)>) -> Result<bool, PyErrorValue> {
    for (p, q) in pairs {
        if !item_eq(p, q)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Returns `x == y` of two model instances ([`try_model_eq`]); a comparison that raises is
/// false.
#[must_use]
pub fn model_eq(x: &ModelInstance, y: &ModelInstance) -> bool {
    try_model_eq(x, y).unwrap_or(false)
}

/// Returns `x == y` of two model instances: `BaseModel.__eq__` of pydantic 2.14.4
/// (`main.py:1232`): the same class,
/// equal private attributes and extra (`None` and `{}` equal), and equal `__dict__`; where
/// the `__dict__` differ and one holds a key that is not a field (`model_copy(update=...)`
/// puts one there), equal fields, a field missing from both counting as equal.
///
/// # Errors
///
/// The exception of a comparison of values that raises.
pub fn try_model_eq(x: &ModelInstance, y: &ModelInstance) -> Result<bool, PyErrorValue> {
    fn pairs_eq(p: &[(String, Value)], q: &[(String, Value)]) -> Result<bool, PyErrorValue> {
        if p.len() != q.len() {
            return Ok(false);
        }
        for (key, value) in p {
            match q.iter().find(|(other, _)| other == key) {
                // `dict_equal` compares the values by `PyObject_RichCompareBool`: the
                // value at one address (`n == n`) is equal to itself without a comparison.
                Some((_, other)) if std::ptr::eq(value, other) || try_py_eq(value, other)? => {}
                _ => return Ok(false),
            }
        }
        Ok(true)
    }
    let empty: Vec<(String, Value)> = Vec::new();
    // `RootModel.__eq__` compares the annotations of the roots first (`RootModel[int](1) !=
    // RootModel[float](1)`).
    if x.class.root
        && y.class.root
        && let (Some(one), Some(other)) = (x.class.fields.first(), y.class.fields.first())
        && !crate::schema::same_annotation(&one.annotation, &other.annotation)
    {
        return Ok(false);
    }
    // `BaseModel.__eq__` compares the generic origin of a parametrized class.
    let origin = |class: &Arc<crate::schema::ModelClass>| {
        Arc::as_ptr(class.generic_origin.as_ref().unwrap_or(class))
    };
    if !std::ptr::eq(origin(&x.class), origin(&y.class)) {
        return Ok(false);
    }
    let private = match (&x.private, &y.private) {
        (None, None) => true,
        (Some(p), Some(q)) => pairs_eq(p, q)?,
        _ => false,
    };
    if !private
        || !pairs_eq(
            x.extra.as_ref().unwrap_or(&empty),
            y.extra.as_ref().unwrap_or(&empty),
        )?
    {
        return Ok(false);
    }
    if pairs_eq(&x.dict, &y.dict)? {
        return Ok(true);
    }
    fields_eq(x, y)
}

/// The fallback of `BaseModel.__eq__` after the `__dict__` differ: false where both hold
/// fields only, else the comparison of the fields (`itemgetter`, `SafeGetItemProxy`).
fn fields_eq(x: &ModelInstance, y: &ModelInstance) -> Result<bool, PyErrorValue> {
    let only_fields = |model: &ModelInstance| {
        model
            .dict
            .iter()
            .all(|(key, _)| model.class.field(key).is_some())
    };
    if only_fields(x) && only_fields(y) {
        return Ok(false);
    }
    fn field<'m>(model: &'m ModelInstance, name: &str) -> Option<&'m Value> {
        model
            .dict
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }
    for f in &x.class.fields {
        match (field(x, &f.name), field(y, &f.name)) {
            (None, None) => {}
            (Some(a), Some(b)) if try_py_eq(a, b)? => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// The `ValueError` of `str(int)` and `repr(int)` past 4300 digits, the sign not counted
/// (`sys.int_info.default_max_str_digits`).
pub(crate) fn int_digit_limit(int: &Int) -> Result<(), PyErrorValue> {
    let Int::Big(big) = int else {
        return Ok(());
    };
    if num_traits::Signed::abs(big) < num_traits::pow(num_bigint::BigInt::from(10u8), 4300) {
        return Ok(());
    }
    Err(PyErrorValue {
        class: "ValueError".into(),
        message: "Exceeds the limit (4300 digits) for integer string conversion; use \
                  sys.set_int_max_str_digits() to increase the limit"
            .into(),
    })
}

/// Returns the module of the exception class `class` with a trailing dot, as `repr` of the
/// class writes it: the exception classes pydantic and pydantic-core define (exported by
/// `pydantic`, `pydantic.errors`, `pydantic.warnings`, `pydantic.json_schema` and
/// `pydantic_core`), and `""` for any other name, which `repr` writes as a builtin.
fn exception_module(class: &str) -> &'static str {
    match class {
        "PydanticCustomError"
        | "PydanticKnownError"
        | "PydanticOmit"
        | "PydanticSerializationError"
        | "PydanticSerializationUnexpectedValue"
        | "PydanticUseDefault"
        | "SchemaError"
        | "ValidationError" => "pydantic_core._pydantic_core.",
        "PydanticForbiddenQualifier"
        | "PydanticImportError"
        | "PydanticInvalidForJsonSchema"
        | "PydanticSchemaGenerationError"
        | "PydanticUndefinedAnnotation"
        | "PydanticUserError" => "pydantic.errors.",
        "ArbitraryTypeWarning"
        | "CoreSchemaGenerationWarning"
        | "GenericBeforeBaseModelWarning"
        | "PydanticDeprecatedSince20"
        | "PydanticDeprecatedSince26"
        | "PydanticDeprecatedSince29"
        | "PydanticDeprecatedSince210"
        | "PydanticDeprecatedSince211"
        | "PydanticDeprecatedSince212"
        | "PydanticDeprecatedSince214"
        | "PydanticDeprecationWarning"
        | "PydanticExperimentalWarning"
        | "TypedDictExtraConfigWarning"
        | "UnsupportedFieldAttributeWarning" => "pydantic.warnings.",
        "PydanticJsonSchemaWarning" => "pydantic.json_schema.",
        _ => "",
    }
}

impl Value {
    /// Returns `repr(type(v))`: `<class 'int'>`, `<enum 'Color'>`, `<class 'module.Model'>`
    /// ([`ModelClass::repr`](crate::schema::ModelClass::repr)), the class of an exception in
    /// its module (the builtins, or `pydantic_core._pydantic_core`, `pydantic.errors`,
    /// `pydantic.warnings`, `pydantic.json_schema` for the classes pydantic defines), and of
    /// an extension value its [`ExtObject::class_repr`].
    #[must_use]
    pub fn class_repr(&self) -> String {
        match self {
            Self::Enum(member) => format!("<enum '{}'>", member.class.name),
            Self::Model(model) => model.class.repr(),
            Self::Ext(ext) => ext.0.class_repr(),
            Self::Exception(error) => {
                format!(
                    "<class '{}{}'>",
                    exception_module(&error.class),
                    error.class
                )
            }
            other => format!("<class '{}'>", other.type_name()),
        }
    }

    /// Returns `type(v).__qualname__`, as `input_type=` of an error shows it
    /// (`Holder.Nested` for a model declared inside a class).
    #[must_use]
    pub fn type_qualname(&self) -> String {
        match self {
            Self::Model(model) => model.class.qualified_name().to_owned(),
            Self::Ext(ext) => ext.0.qualified_name().to_owned(),
            _ => self.type_name(),
        }
    }

    /// Returns `type(v).__name__`, as Python's messages name the type of a value
    /// (`must be real number, not Nested`).
    #[must_use]
    pub fn type_name(&self) -> String {
        match self {
            Self::None => "NoneType".to_owned(),
            Self::Bool(_) => "bool".to_owned(),
            Self::Int(_) => "int".to_owned(),
            Self::Float(_) => "float".to_owned(),
            Self::Str(_) => "str".to_owned(),
            Self::Bytes(_) => "bytes".to_owned(),
            Self::List(_) => "list".to_owned(),
            Self::Tuple(_) => "tuple".to_owned(),
            Self::Dict(_) => "dict".to_owned(),
            Self::Set(_) => "set".to_owned(),
            Self::FrozenSet(_) => "frozenset".to_owned(),
            Self::Enum(member) => member.class.name.clone(),
            Self::Model(model) => model.class.name.clone(),
            Self::Exception(error) => error.class.clone(),
            Self::Ext(ext) => ext.0.type_name().to_owned(),
        }
    }

    /// Returns `repr(value)` of Python, or `<unprintable {type} object>` where the repr of a
    /// model raises (a computed field that fails): pydantic-core's `safe_repr`, as its error
    /// messages write an input. [`Value::try_repr`] returns the exception.
    #[must_use]
    pub fn repr(&self) -> String {
        self.try_repr()
            .unwrap_or_else(|_| format!("<unprintable {} object>", self.type_name()))
    }

    /// Returns `repr(value)` of Python, called at the top of a script: the call of the
    /// builtin and `PyObject_Repr` count against Python's recursion limit
    /// ([`crate::stack::C_RECURSION_REMAINING`]).
    ///
    /// # Errors
    ///
    /// What a computed field in the repr of a model raises, the `ValueError` of an int past
    /// 4300 digits, and the `RecursionError` of a value nested past Python's limit.
    pub fn try_repr(&self) -> Result<String, PyErrorValue> {
        self.try_repr_at_depth(0)
    }

    /// [`Value::try_repr`] with `open_levels` nested calls of Python already counted (see
    /// [`try_py_eq_at_depth`]). [`Value::try_repr`] is the count 0.
    ///
    /// # Errors
    ///
    /// As [`Value::try_repr`].
    pub fn try_repr_at_depth(&self, open_levels: usize) -> Result<String, PyErrorValue> {
        let _open = crate::stack::open_levels(open_levels);
        let _builtin = enter(" while calling a Python object")?;
        self.object_repr()
    }

    /// `PyObject_Repr(value)`: the repr as an f-string's `!r` or a container takes it.
    pub(crate) fn object_repr(&self) -> Result<String, PyErrorValue> {
        let mut out = String::new();
        self.repr_into(&mut out)?;
        Ok(out)
    }

    /// `PyObject_Repr(value)`, appended to `out`.
    fn repr_into(&self, out: &mut String) -> Result<(), PyErrorValue> {
        let _entered = enter(" while getting the repr of an object")?;
        deep(|| self.type_repr(out))
    }

    /// The `tp_repr` of the type of the value, appended to `out`; the items through
    /// `PyObject_Repr`.
    fn type_repr(&self, out: &mut String) -> Result<(), PyErrorValue> {
        match self {
            Self::None => out.push_str("None"),
            Self::Bool(true) => out.push_str("True"),
            Self::Bool(false) => out.push_str("False"),
            Self::Int(int) => {
                int_digit_limit(int)?;
                out.push_str(&int.to_string());
            }
            Self::Float(float) => out.push_str(&eos_numeric::pyfmt::float_repr(*float)),
            Self::Str(text) => out.push_str(&eos_pvlib::pystr::repr(text)),
            Self::Bytes(bytes) => out.push_str(&bytes_repr(bytes)),
            Self::List(items) => {
                out.push('[');
                items_repr(items, out)?;
                out.push(']');
            }
            Self::Tuple(items) => {
                out.push('(');
                items_repr(items, out)?;
                if items.len() == 1 {
                    out.push(',');
                }
                out.push(')');
            }
            Self::Dict(dict) => {
                out.push('{');
                for (index, (key, value)) in dict.iter().enumerate() {
                    if index > 0 {
                        out.push_str(", ");
                    }
                    key.repr_into(out)?;
                    out.push_str(": ");
                    value.repr_into(out)?;
                }
                out.push('}');
            }
            Self::Set(items) if items.is_empty() => out.push_str("set()"),
            Self::FrozenSet(items) if items.is_empty() => out.push_str("frozenset()"),
            Self::Set(items) | Self::FrozenSet(items) => {
                // `set_repr` takes `PyObject_Repr` of a list of the items and replaces its
                // brackets.
                let _list = enter(" while getting the repr of an object")?;
                let frozen = matches!(self, Self::FrozenSet(_));
                out.push_str(if frozen { "frozenset({" } else { "{" });
                items_repr(items, out)?;
                out.push_str(if frozen { "})" } else { "}" });
            }
            Self::Enum(member) => {
                out.push('<');
                out.push_str(&member.class.name);
                out.push('.');
                out.push_str(member.name());
                out.push_str(": ");
                member.value().repr_into(out)?;
                out.push('>');
            }
            Self::Model(model) => out.push_str(&crate::model::try_model_repr(model)?),
            Self::Exception(error) => {
                // `BaseException_repr` writes its one argument with `%R`, a `PyObject_Repr`
                // that counts a level of its own.
                let _argument = enter(" while getting the repr of an object")?;
                out.push_str(&error.class);
                out.push('(');
                out.push_str(&eos_pvlib::pystr::repr(&error.message));
                out.push(')');
            }
            Self::Ext(ext) => out.push_str(&ext.0.repr()),
        }
        Ok(())
    }

    /// Returns `str(value)` of Python, or `<unprintable {type} object>` where it raises.
    #[must_use]
    pub fn str(&self) -> String {
        self.try_str()
            .unwrap_or_else(|_| format!("<unprintable {} object>", self.type_name()))
    }

    /// Returns `str(value)` of Python, called at the top of a script: the call of `str`
    /// counts against Python's recursion limit, and a container's `str` is its `tp_repr`.
    ///
    /// # Errors
    ///
    /// What a computed field in the str of a model raises, the `ValueError` of an int past
    /// 4300 digits, what [`ExtObject::try_str`] raises and the `RecursionError` of a value
    /// nested past Python's limit.
    pub fn try_str(&self) -> Result<String, PyErrorValue> {
        self.try_str_at_depth(0)
    }

    /// [`Value::try_str`] with `open_levels` nested calls of Python already counted (see
    /// [`try_py_eq_at_depth`]). [`Value::try_str`] is the count 0.
    ///
    /// # Errors
    ///
    /// As [`Value::try_str`].
    pub fn try_str_at_depth(&self, open_levels: usize) -> Result<String, PyErrorValue> {
        let _open = crate::stack::open_levels(open_levels);
        let _call = enter(" while calling a Python object")?;
        Ok(match self {
            Self::Str(text) => text.clone(),
            Self::Enum(member) => match member.class.kind {
                EnumKind::StrEnum | EnumKind::IntEnum => member.value().try_str()?,
                EnumKind::IntMixin | EnumKind::StrMixin | EnumKind::Plain => {
                    format!("{}.{}", member.class.name, member.name())
                }
            },
            Self::Model(model) => crate::model::try_model_str(model)?,
            Self::Exception(error) => error.message.clone(),
            Self::Ext(ext) => ext.0.try_str()?,
            other => {
                let mut out = String::new();
                deep(|| other.type_repr(&mut out))?;
                out
            }
        })
    }

    /// Returns the text of a `str` or of a member of a str enum (a `str` subclass).
    #[must_use]
    pub fn as_str_like(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            Self::Enum(member)
                if matches!(member.class.kind, EnumKind::StrEnum | EnumKind::StrMixin) =>
            {
                member.value().as_str_like()
            }
            _ => None,
        }
    }
}

/// Appends `PyObject_Repr` of each item to `out`, separated by `", "`.
fn items_repr(items: &[Value], out: &mut String) -> Result<(), PyErrorValue> {
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        item.repr_into(out)?;
    }
    Ok(())
}

/// Returns `repr(bytes)` of Python.
#[must_use]
pub fn bytes_repr(bytes: &[u8]) -> String {
    let quote = if bytes.contains(&b'\'') && !bytes.contains(&b'"') {
        b'"'
    } else {
        b'\''
    };
    let mut text = String::with_capacity(bytes.len() + 3);
    text.push('b');
    text.push(char::from(quote));
    for &byte in bytes {
        match byte {
            b'\\' => text.push_str("\\\\"),
            b'\t' => text.push_str("\\t"),
            b'\n' => text.push_str("\\n"),
            b'\r' => text.push_str("\\r"),
            _ if byte == quote => {
                text.push('\\');
                text.push(char::from(byte));
            }
            0x20..0x7f => text.push(char::from(byte)),
            _ => text.push_str(&format!("\\x{byte:02x}")),
        }
    }
    text.push(char::from(quote));
    text
}

// --------------------------------------------------------------------------------------
// Python's hash and the iteration order of a set
// --------------------------------------------------------------------------------------

/// The modulus of Python's numeric hash, `2**61 - 1` (`sys.hash_info.modulus`).
const HASH_MODULUS: u64 = (1 << 61) - 1;

/// Returns `hash(value)` of Python 3.13 for the values whose hash this crate computes: ints,
/// floats, bools, `None`, strs and bytes (under `PYTHONHASHSEED=0`, see [`str_hash`]),
/// tuples of them and enum members (`Enum.__hash__` hashes the name of a plain member; a
/// str or int enum takes the hash of its mixed-in type, so of the value); `None` for the
/// others.
#[must_use]
pub fn py_hash(value: &Value) -> Option<i64> {
    match value {
        Value::None => Some(0xFCA8_6420),
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Int(int) => Some(int_hash(int)),
        Value::Float(float) => Some(float_hash(*float)),
        Value::Str(text) => Some(str_hash(text)),
        Value::Bytes(bytes) => Some(bytes_hash(bytes)),
        Value::Tuple(items) => deep(|| items_tuple_hash(items)),
        Value::Enum(member) if member.class.kind == EnumKind::Plain => {
            Some(str_hash(member.name()))
        }
        Value::Enum(member) => py_hash(member.value()),
        Value::FrozenSet(items) => deep(|| frozenset_hash(items)),
        Value::Ext(ext) => ext.0.py_hash(),
        _ => None,
    }
}

/// `frozenset_hash` of `Objects/setobject.c`: the shuffled hashes of the items, combined
/// by xor so that their order does not matter, then the size and a final dispersion. The
/// empty slots of the table drop out, and a frozenset has no deleted slots.
fn frozenset_hash(items: &[Value]) -> Option<i64> {
    frozenset_hash_by(items, py_hash)
}

/// [`frozenset_hash`] with the hashes of the items from `hash`.
fn frozenset_hash_by(items: &[Value], hash_of: impl Fn(&Value) -> Option<i64>) -> Option<i64> {
    let shuffle = |hash: u64| ((hash ^ 89_869_747) ^ (hash << 16)).wrapping_mul(3_644_798_167);
    let mut hash = 0u64;
    for item in items {
        hash ^= shuffle(hash_of(item)?.cast_unsigned());
    }
    hash ^= (items.len() as u64 + 1).wrapping_mul(1_927_868_237);
    hash ^= (hash >> 11) ^ (hash >> 25);
    hash = hash.wrapping_mul(69_069).wrapping_add(907_133_923);
    if hash == u64::MAX {
        hash = 590_923_713;
    }
    Some(hash.cast_signed())
}

/// One SipHash round (`HALF_ROUND` twice in `Python/pyhash.c`).
fn sip_round(v: &mut [u64; 4]) {
    fn half(a: &mut u64, b: &mut u64, c: &mut u64, d: &mut u64, s: u32, t: u32) {
        *a = a.wrapping_add(*b);
        *c = c.wrapping_add(*d);
        *b = b.rotate_left(s) ^ *a;
        *d = d.rotate_left(t) ^ *c;
        *a = a.rotate_left(32);
    }
    let [mut v0, mut v1, mut v2, mut v3] = *v;
    half(&mut v0, &mut v1, &mut v2, &mut v3, 13, 16);
    half(&mut v2, &mut v1, &mut v0, &mut v3, 17, 21);
    *v = [v0, v1, v2, v3];
}

/// `siphash13(k0, k1, src, src_sz)` of `Python/pyhash.c` with the key of
/// `PYTHONHASHSEED=0`, which is zero.
fn siphash13(bytes: &[u8]) -> u64 {
    let mut v = [
        0x736f_6d65_7073_6575_u64,
        0x646f_7261_6e64_6f6d,
        0x6c79_6765_6e65_7261,
        0x7465_6462_7974_6573,
    ];
    let (blocks, remainder) = bytes.as_chunks::<8>();
    for block in blocks {
        let m = u64::from_le_bytes(*block);
        v[3] ^= m;
        sip_round(&mut v);
        v[0] ^= m;
    }
    let mut tail = 0_u64;
    for (i, byte) in remainder.iter().enumerate() {
        tail |= u64::from(*byte) << (8 * i);
    }
    // `src_sz << 56`: the length modulo 256 in the top byte.
    let length = u64::try_from(bytes.len() % 256).unwrap_or_default();
    let b = (length << 56) | tail;
    v[3] ^= b;
    sip_round(&mut v);
    v[0] ^= b;
    v[2] ^= 0xff;
    sip_round(&mut v);
    sip_round(&mut v);
    sip_round(&mut v);
    v[0] ^ v[1] ^ v[2] ^ v[3]
}

/// `_Py_HashBytes`: 0 for no bytes, -1 becomes -2.
fn hash_bytes(bytes: &[u8]) -> i64 {
    if bytes.is_empty() {
        return 0;
    }
    let hash = i64::from_ne_bytes(siphash13(bytes).to_ne_bytes());
    if hash == -1 { -2 } else { hash }
}

/// Returns `hash(text)` of CPython 3.13 under `PYTHONHASHSEED=0`, the seed the recorder
/// pins: SipHash-1-3 (`Py_HASH_ALGORITHM` of 64-bit builds) with the key zero over the
/// string's internal form, one byte per character up to U+00FF, two little-endian bytes up
/// to U+FFFF, four above. Under another seed, or the random seed Python uses by default, the
/// hash and so the order of a set of strings differ from run to run.
#[must_use]
pub fn str_hash(text: &str) -> i64 {
    let widest = text.chars().map(u32::from).max().unwrap_or(0);
    let width = match widest {
        0..=0xff => 1,
        0x100..=0xffff => 2,
        _ => 4,
    };
    let mut bytes = Vec::with_capacity(text.chars().count() * width);
    for c in text.chars() {
        bytes.extend_from_slice(&u32::from(c).to_le_bytes()[..width]);
    }
    hash_bytes(&bytes)
}

/// Returns `hash(data)` of a `bytes` of CPython 3.13 under `PYTHONHASHSEED=0` (as
/// [`str_hash`], over the bytes themselves).
#[must_use]
pub fn bytes_hash(data: &[u8]) -> i64 {
    hash_bytes(data)
}

/// Returns whether `hash(value)` succeeds in Python: lists, dicts, sets and models that are
/// not frozen have no hash, nor has a tuple that holds one of them or a frozen model whose
/// fields do (pydantic's `hash_func` hashes the tuple of the field values).
#[must_use]
pub fn py_hashable(value: &Value) -> bool {
    unhashable_type(value).is_none()
}

/// The type in `TypeError: unhashable type: '{type}'` that `hash(value)` raises, `None` for a
/// hashable value: a list, a dict, a set, a model that is not frozen, or the first such value
/// in a tuple or among the field values of a frozen model. The walk keeps its own stack, so
/// a tuple nested at any depth is checked (Python hashes a tuple 30,000 levels deep).
#[must_use]
pub fn unhashable_type(value: &Value) -> Option<String> {
    // The values still to check, the next one last: a depth-first walk in Python's order.
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::List(_) | Value::Dict(_) | Value::Set(_) => return Some(value.type_name()),
            Value::Tuple(items) => pending.extend(items.iter().rev()),
            Value::Model(model) if !model.class.config.frozen => {
                return Some(model.class.name.clone());
            }
            Value::Model(model) => pending.extend(
                model
                    .dict
                    .iter()
                    .filter(|(key, _)| model.class.field(key).is_some())
                    .map(|(_, value)| value)
                    .rev(),
            ),
            _ => {}
        }
    }
    None
}

fn int_hash(int: &Int) -> i64 {
    let modulus = BigInt::from(HASH_MODULUS);
    let big = int.to_big();
    let magnitude = (num_traits::Signed::abs(&big) % &modulus)
        .to_i64()
        // The remainder is below the modulus 2**61 - 1, so it fits.
        .unwrap_or_default();
    let hash = if num_traits::Signed::is_negative(&big) {
        -magnitude
    } else {
        magnitude
    };
    if hash == -1 { -2 } else { hash }
}

/// `_Py_HashDouble` of CPython 3.13.
fn float_hash(value: f64) -> i64 {
    if !value.is_finite() {
        if value.is_infinite() {
            return if value > 0.0 { 314_159 } else { -314_159 };
        }
        // A NaN hashes by its address in CPython; sets of NaN have no fixed order.
        return 0;
    }
    let (mut mantissa, mut exponent) = frexp(value);
    let mut sign = 1i64;
    if mantissa < 0.0 {
        sign = -1;
        mantissa = -mantissa;
    }
    let mut hash: u64 = 0;
    while mantissa != 0.0 {
        hash = ((hash << 28) & HASH_MODULUS) | (hash >> (61 - 28));
        mantissa *= 268_435_456.0;
        exponent -= 28;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "CPython's cast"
        )]
        let y = mantissa as u64;
        #[allow(clippy::cast_precision_loss, reason = "y is below 2**28")]
        {
            mantissa -= y as f64;
        }
        hash += y;
        if hash >= HASH_MODULUS {
            hash -= HASH_MODULUS;
        }
    }
    let exponent = if exponent >= 0 {
        exponent % 61
    } else {
        60 - ((-1 - exponent) % 61)
    };
    #[allow(clippy::cast_sign_loss, reason = "0 to 60")]
    let shift = exponent as u32;
    hash = ((hash << shift) & HASH_MODULUS) | (hash >> (61 - shift));
    #[allow(clippy::cast_possible_wrap, reason = "below 2**61")]
    let result = (hash as i64) * sign;
    if result == -1 { -2 } else { result }
}

/// `frexp` of C: a mantissa in `[0.5, 1)` and an exponent.
fn frexp(value: f64) -> (f64, i32) {
    if value == 0.0 {
        return (value, 0);
    }
    let bits = value.to_bits();
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "11 bits"
    )]
    let raw_exponent = ((bits >> 52) & 0x7ff) as i32;
    if raw_exponent == 0 {
        // Subnormal: scale up first.
        let (mantissa, exponent) = frexp(value * 2f64.powi_exact(64));
        return (mantissa, exponent - 64);
    }
    let exponent = raw_exponent - 1022;
    let mantissa = f64::from_bits((bits & !(0x7ff << 52)) | (1022 << 52));
    (mantissa, exponent)
}

/// An exact power of two.
trait PowiExact {
    fn powi_exact(self, exponent: i32) -> f64;
}

impl PowiExact for f64 {
    fn powi_exact(self, exponent: i32) -> f64 {
        let mut result = 1.0;
        for _ in 0..exponent {
            result *= self;
        }
        result
    }
}

/// The primes of xxHash that `tuplehash` of CPython 3.13 uses.
const XXPRIME_1: u64 = 11_400_714_785_074_694_791;
const XXPRIME_2: u64 = 14_029_467_366_897_019_727;
const XXPRIME_5: u64 = 2_870_177_450_012_600_261;

/// One item of `tuplehash`: the accumulator after the item of hash `lane`.
fn tuple_lane(acc: u64, lane: i64) -> u64 {
    let acc = acc.wrapping_add(lane.cast_unsigned().wrapping_mul(XXPRIME_2));
    acc.rotate_left(31).wrapping_mul(XXPRIME_1)
}

/// The end of `tuplehash`: the length mixed in, and `-1` (an error in CPython) replaced.
fn tuple_finish(acc: u64, len: usize) -> i64 {
    let acc = acc.wrapping_add((len as u64) ^ (XXPRIME_5 ^ 3_527_539));
    if acc == u64::MAX {
        return 1_546_275_796;
    }
    acc.cast_signed()
}

/// Returns `hash(tuple)` of CPython 3.13 for a tuple whose items hash to `hashes`, in
/// order (`tuplehash` of `Objects/tupleobject.c`, xxHash-based): what [`py_hash`] gives
/// for a tuple of values of these hashes, for a caller that hashes the items itself.
#[must_use]
pub fn tuple_hash(hashes: &[i64]) -> i64 {
    tuple_finish(
        hashes
            .iter()
            .fold(XXPRIME_5, |acc, &lane| tuple_lane(acc, lane)),
        hashes.len(),
    )
}

/// `tuplehash` of the items, `None` where the crate does not compute the hash of an item.
fn items_tuple_hash(items: &[Value]) -> Option<i64> {
    let mut acc = XXPRIME_5;
    for item in items {
        acc = tuple_lane(acc, py_hash(item)?);
    }
    Some(tuple_finish(acc, items.len()))
}

/// Returns the items of a new Python `set` built by adding `items` in order: equal items
/// once, in the order CPython 3.13's hash table iterates them (`setobject.c`: a table of 8
/// slots, 9 linear probes then perturbation, growth when 3/5 full).
///
/// Items whose hash this crate does not compute ([`py_hash`]) keep the order they were
/// added in, after the hashed ones.
#[must_use]
pub fn py_set(items: Vec<Value>) -> Vec<Value> {
    let mut table = SetTable::new();
    let mut unhashed: Vec<Value> = Vec::new();
    for item in items {
        match py_hash(&item) {
            Some(hash) => table.add(item, hash),
            None => {
                if !unhashed.iter().any(|existing| py_eq(existing, &item)) {
                    unhashed.push(item);
                }
            }
        }
    }
    let mut ordered = table.into_items();
    ordered.extend(unhashed);
    ordered
}

/// Returns the items of a new Python `set` built by adding `items` in order, as
/// [`py_set`] does, with the errors `set.add` raises: `TypeError` "unhashable type:
/// '{type}'" for an item without a hash ([`unhashable_type`]) and the exception of a
/// comparison with an item of the same hash (`set_add_entry` compares with
/// `PyObject_RichCompare`, one object being equal to itself).
///
/// # Errors
///
/// The `TypeError` of an unhashable item and the exception of a comparison.
pub fn try_py_set(items: Vec<Value>) -> Result<Vec<Value>, PyErrorValue> {
    let mut set = TrySet::default();
    let mut items = items.into_iter();
    while let Some(item) = items.next() {
        if let Err(error) = set.add(item) {
            // The items not added and the set built are released without recursion.
            items.for_each(crate::stack::drop_deep);
            return Err(error);
        }
    }
    Ok(set.into_items())
}

/// A set built item by item with the errors of `set.add` (see [`try_py_set`]).
#[derive(Default)]
pub(crate) struct TrySet {
    table: Option<SetTable>,
    unhashed: Vec<Value>,
}

impl TrySet {
    /// `set.add(item)`.
    pub(crate) fn add(&mut self, item: Value) -> Result<(), PyErrorValue> {
        // An item the set refuses or already holds is released without recursion.
        let item = crate::stack::Releasing::new(item);
        check_hashable(item.get())?;
        match py_hash(item.get()) {
            Some(hash) => self
                .table
                .get_or_insert_with(SetTable::new)
                .try_add(item, hash),
            None => {
                for existing in &self.unhashed {
                    if lookup_eq(existing, item.get())? {
                        return Ok(());
                    }
                }
                self.unhashed.push(item.take());
                Ok(())
            }
        }
    }

    /// The number of distinct items.
    pub(crate) fn len(&self) -> usize {
        self.table.as_ref().map_or(0, |table| table.used) + self.unhashed.len()
    }

    /// The items in the order of the set.
    pub(crate) fn into_items(mut self) -> Vec<Value> {
        let mut ordered = self
            .table
            .take()
            .map(SetTable::into_items)
            .unwrap_or_default();
        ordered.append(&mut self.unhashed);
        ordered
    }
}

/// A set dropped before it is handed on (a validation that fails) releases its items
/// without recursion.
impl Drop for TrySet {
    fn drop(&mut self) {
        if let Some(table) = self.table.take() {
            table
                .into_items()
                .into_iter()
                .for_each(crate::stack::drop_deep);
        }
        std::mem::take(&mut self.unhashed)
            .into_iter()
            .for_each(crate::stack::drop_deep);
    }
}

struct SetTable {
    slots: Vec<Option<(Value, i64)>>,
    used: usize,
}

impl SetTable {
    const LINEAR_PROBES: usize = 9;
    const PERTURB_SHIFT: u32 = 5;

    fn new() -> Self {
        Self {
            slots: vec![None; 8],
            used: 0,
        }
    }

    fn add(&mut self, item: Value, hash: i64) {
        // `py_eq` does not raise, so neither does the insertion.
        let item = crate::stack::Releasing::new(item);
        if let Ok(true) = self.lookup_insert(item, hash, &|a, b| Ok(py_eq(a, b))) {
            self.grow();
        }
    }

    /// [`Self::add`] with `set_add_entry`'s comparison, which may raise; the table is
    /// unchanged where it does.
    fn try_add(&mut self, item: crate::stack::Releasing, hash: i64) -> Result<(), PyErrorValue> {
        if self.lookup_insert(item, hash, &lookup_eq)? {
            self.grow();
        }
        Ok(())
    }

    /// Counts an inserted item and grows the table as CPython does.
    fn grow(&mut self) {
        self.used += 1;
        let mask = self.slots.len() - 1;
        if self.used * 5 >= mask * 3 {
            let minused = if self.used > 50_000 {
                self.used * 2
            } else {
                self.used * 4
            };
            self.resize(minused);
        }
    }

    /// Inserts an item that is not in the table; returns false if an equal one is, and the
    /// exception of a comparison with an item of the same hash.
    fn lookup_insert(
        &mut self,
        item: crate::stack::Releasing,
        hash: i64,
        eq: &dyn Fn(&Value, &Value) -> Result<bool, PyErrorValue>,
    ) -> Result<bool, PyErrorValue> {
        let mask = self.slots.len() - 1;
        #[allow(clippy::cast_sign_loss, reason = "CPython's cast to size_t")]
        let mut perturb = hash as u64;
        #[allow(
            clippy::cast_sign_loss,
            clippy::cast_possible_truncation,
            reason = "masked"
        )]
        let mut i = (hash as u64 as usize) & mask;
        loop {
            let probes = if i + Self::LINEAR_PROBES <= mask {
                Self::LINEAR_PROBES
            } else {
                0
            };
            for j in 0..=probes {
                match &self.slots[i + j] {
                    None => {
                        self.slots[i + j] = Some((item.take(), hash));
                        return Ok(true);
                    }
                    Some((existing, existing_hash)) => {
                        if *existing_hash == hash && eq(existing, item.get())? {
                            return Ok(false);
                        }
                    }
                }
            }
            perturb >>= Self::PERTURB_SHIFT;
            #[allow(clippy::cast_possible_truncation, reason = "masked")]
            {
                i = (i * 5 + 1 + perturb as usize) & mask;
            }
        }
    }

    fn resize(&mut self, minused: usize) {
        let mut size = 8;
        while size <= minused {
            size <<= 1;
        }
        let old = std::mem::replace(&mut self.slots, vec![None; size]);
        for (item, hash) in old.into_iter().flatten() {
            self.insert_clean(item, hash);
        }
    }

    fn insert_clean(&mut self, item: Value, hash: i64) {
        let mask = self.slots.len() - 1;
        #[allow(clippy::cast_sign_loss, reason = "CPython's cast to size_t")]
        let mut perturb = hash as u64;
        #[allow(
            clippy::cast_sign_loss,
            clippy::cast_possible_truncation,
            reason = "masked"
        )]
        let mut i = (hash as u64 as usize) & mask;
        loop {
            let probes = if i + Self::LINEAR_PROBES <= mask {
                Self::LINEAR_PROBES
            } else {
                0
            };
            for j in 0..=probes {
                if self.slots[i + j].is_none() {
                    self.slots[i + j] = Some((item, hash));
                    return;
                }
            }
            perturb >>= Self::PERTURB_SHIFT;
            #[allow(clippy::cast_possible_truncation, reason = "masked")]
            {
                i = (i * 5 + 1 + perturb as usize) & mask;
            }
        }
    }

    fn into_items(self) -> Vec<Value> {
        self.slots
            .into_iter()
            .flatten()
            .map(|(item, _)| item)
            .collect()
    }
}

impl Clone for Value {
    /// Clones the value; nested containers clone through [`deep`].
    fn clone(&self) -> Self {
        match self {
            Self::None => Self::None,
            Self::Bool(value) => Self::Bool(*value),
            Self::Int(value) => Self::Int(value.clone()),
            Self::Float(value) => Self::Float(*value),
            Self::Str(value) => Self::Str(value.clone()),
            Self::Bytes(value) => Self::Bytes(value.clone()),
            Self::List(items) => Self::List(deep(|| items.clone())),
            Self::Tuple(items) => Self::Tuple(deep(|| items.clone())),
            Self::Dict(dict) => Self::Dict(deep(|| dict.clone())),
            Self::Set(items) => Self::Set(deep(|| items.clone())),
            Self::FrozenSet(items) => Self::FrozenSet(deep(|| items.clone())),
            Self::Enum(member) => Self::Enum(member.clone()),
            Self::Model(instance) => Self::Model(deep(|| instance.clone())),
            Self::Exception(error) => Self::Exception(error.clone()),
            Self::Ext(value) => Self::Ext(value.clone()),
        }
    }
}
