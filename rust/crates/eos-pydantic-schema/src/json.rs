//! The JSON values of a JSON Schema, as pydantic builds them from Python dicts and lists.
//!
//! An [`Object`] keeps its keys in insertion order, as a Python dict does; [`py_eq`]
//! compares as Python's `==` does (`1 == 1.0 == True`, dicts without regard to order) and
//! [`dumps`] writes the text of `json.dumps(value)` with its defaults.

use eos_pydantic::value::Int;
use num_bigint::BigInt;

/// A JSON value of a schema: what `dict`, `list`, `str`, `int`, `float`, `bool` and `None`
/// hold in pydantic's JSON Schema.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    /// `None`.
    Null,
    /// `True` or `False`.
    Bool(bool),
    /// An `int` of any size.
    Int(Int),
    /// A `float`, NaN and the infinities included (`json.dumps` writes `NaN`, `Infinity`).
    Float(f64),
    /// A `str`.
    Str(String),
    /// A `list`.
    Array(Vec<Json>),
    /// A `dict` with `str` keys, in insertion order.
    Object(Object),
}

impl Json {
    /// Returns a string value.
    #[must_use]
    pub fn str(text: &str) -> Self {
        Self::Str(text.to_owned())
    }

    /// Returns the name of the Python class of the value (`type(value).__name__`), as the
    /// text of an `AttributeError` on it shows it.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "NoneType",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Str(_) => "str",
            Self::Array(_) => "list",
            Self::Object(_) => "dict",
        }
    }

    /// Returns an int value.
    #[must_use]
    pub fn int(value: i64) -> Self {
        Self::Int(Int::Small(value))
    }

    /// Returns the int of a length or count, in the big form above `2**63 - 1`.
    #[must_use]
    pub fn length(value: usize) -> Self {
        i64::try_from(value)
            .map_or_else(|_| Self::Int(Int::from_big(BigInt::from(value))), Self::int)
    }

    /// Returns the object, `None` for another kind.
    #[must_use]
    pub fn as_object(&self) -> Option<&Object> {
        match self {
            Self::Object(object) => Some(object),
            _ => None,
        }
    }

    /// Returns the text of a string, `None` for another kind.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Returns `json.dumps(self)`.
    #[must_use]
    pub fn dumps(&self) -> String {
        let mut out = String::new();
        write(self, &mut out);
        out
    }
}

impl From<Object> for Json {
    fn from(object: Object) -> Self {
        Self::Object(object)
    }
}

impl From<&str> for Json {
    fn from(text: &str) -> Self {
        Self::str(text)
    }
}

impl From<bool> for Json {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

/// A JSON object: a Python dict with `str` keys, in insertion order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Object(Vec<(String, Json)>);

impl Object {
    /// Returns an empty object.
    #[must_use]
    pub fn new() -> Self {
        Self(Vec::new())
    }

    /// Returns an object of the entries, later ones replacing the values of earlier equal
    /// keys in their place (as a dict display does).
    #[must_use]
    pub fn of(entries: impl IntoIterator<Item = (impl Into<String>, Json)>) -> Self {
        let mut object = Self::new();
        for (key, value) in entries {
            object.insert(key.into(), value);
        }
        object
    }

    /// `d[key] = value`: replaces the value in its place, or appends the entry.
    pub fn insert(&mut self, key: impl Into<String>, value: Json) {
        let key = key.into();
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = value,
            None => self.0.push((key, value)),
        }
    }

    /// `d.setdefault(key, value)`.
    pub fn set_default(&mut self, key: &str, value: Json) {
        if !self.contains(key) {
            self.0.push((key.to_owned(), value));
        }
    }

    /// `d.get(key)`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// `d.get(key)`, for a change in place.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Json> {
        self.0.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// `key in d`.
    #[must_use]
    pub fn contains(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| k == key)
    }

    /// `d.pop(key, None)`.
    pub fn remove(&mut self, key: &str) -> Option<Json> {
        let position = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(position).1)
    }

    /// `d.update(other)`.
    pub fn update(&mut self, other: &Self) {
        for (key, value) in &other.0 {
            self.insert(key.clone(), value.clone());
        }
    }

    /// `len(d)`.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// `not d`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The entries in their order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&String, &Json)> {
        self.0.iter().map(|(k, v)| (k, v))
    }

    /// The entries in their order, for a change in place.
    pub fn iter_mut(&mut self) -> impl ExactSizeIterator<Item = (&String, &mut Json)> {
        self.0.iter_mut().map(|(k, v)| (&*k, v))
    }

    /// The keys in their order.
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &String> {
        self.0.iter().map(|(k, _)| k)
    }

    /// The values in their order.
    pub fn values(&self) -> impl ExactSizeIterator<Item = &Json> {
        self.0.iter().map(|(_, v)| v)
    }

    /// The entries, by value.
    #[must_use]
    pub fn into_entries(self) -> Vec<(String, Json)> {
        self.0
    }
}

/// Python's `a == b` of two JSON values: numbers by value across `bool`, `int` and `float`,
/// a NaN unequal to everything, dicts by their entries without regard to order.
///
/// Python's containers compare an item with itself by identity first, so `[nan] == [nan]`
/// holds for one float object; the port compares values and finds them unequal.
#[must_use]
pub fn py_eq(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Null, Json::Null) => true,
        (Json::Str(x), Json::Str(y)) => x == y,
        (Json::Array(x), Json::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q))
        }
        (Json::Object(x), Json::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(key, value)| y.get(key).is_some_and(|other| py_eq(value, other)))
        }
        _ => match (number(a), number(b)) {
            (Some(x), Some(y)) => numbers_equal(&x, &y),
            _ => false,
        },
    }
}

/// A number of a JSON value, for the comparisons across `bool`, `int` and `float`.
enum Number {
    Int(Int),
    Float(f64),
}

fn number(value: &Json) -> Option<Number> {
    match value {
        Json::Bool(b) => Some(Number::Int(Int::Small(i64::from(*b)))),
        Json::Int(int) => Some(Number::Int(int.clone())),
        Json::Float(float) => Some(Number::Float(*float)),
        _ => None,
    }
}

fn numbers_equal(a: &Number, b: &Number) -> bool {
    match (a, b) {
        (Number::Int(x), Number::Int(y)) => x == y,
        (Number::Float(x), Number::Float(y)) => x == y,
        (Number::Int(i), Number::Float(f)) | (Number::Float(f), Number::Int(i)) => {
            f.is_finite() && f.fract() == 0.0 && eos_pydantic::value::int_of_whole_float(*f) == *i
        }
    }
}

/// The value as `_make_json_hashable` of pydantic turns it into a key: a dict becomes the
/// tuple of its sorted `(key, value)` pairs, a list the tuple of its items.
#[derive(Debug, Clone)]
enum Hashable {
    Scalar(Json),
    Tuple(Vec<Hashable>),
}

fn hashable(value: &Json) -> Hashable {
    match value {
        Json::Object(object) => {
            let mut pairs: Vec<(&String, &Json)> = object.iter().collect();
            pairs.sort_by(|x, y| x.0.cmp(y.0));
            Hashable::Tuple(
                pairs
                    .into_iter()
                    .map(|(key, value)| {
                        Hashable::Tuple(vec![Hashable::Scalar(Json::str(key)), hashable(value)])
                    })
                    .collect(),
            )
        }
        Json::Array(items) => Hashable::Tuple(items.iter().map(hashable).collect()),
        scalar => Hashable::Scalar(scalar.clone()),
    }
}

fn hashable_eq(a: &Hashable, b: &Hashable) -> bool {
    match (a, b) {
        (Hashable::Scalar(x), Hashable::Scalar(y)) => py_eq(x, y),
        (Hashable::Tuple(x), Hashable::Tuple(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| hashable_eq(p, q))
        }
        _ => false,
    }
}

/// `_deduplicate_schemas` of pydantic: `list({_make_json_hashable(s): s for s in schemas}
/// .values())`. An item keeps the place of its first equal one and takes the value of its
/// last.
#[must_use]
pub fn deduplicate(schemas: Vec<Json>) -> Vec<Json> {
    let mut keys: Vec<Hashable> = Vec::new();
    let mut values: Vec<Json> = Vec::new();
    for schema in schemas {
        let key = hashable(&schema);
        match keys.iter().position(|k| hashable_eq(k, &key)) {
            Some(position) => values[position] = schema,
            None => {
                keys.push(key);
                values.push(schema);
            }
        }
    }
    values
}

fn write(value: &Json, out: &mut String) {
    match value {
        Json::Null => out.push_str("null"),
        Json::Bool(true) => out.push_str("true"),
        Json::Bool(false) => out.push_str("false"),
        Json::Int(int) => out.push_str(&int.to_string()),
        Json::Float(float) => out.push_str(&float_text(*float)),
        Json::Str(text) => write_str(text, out),
        Json::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                write(item, out);
            }
            out.push(']');
        }
        Json::Object(object) => {
            out.push('{');
            for (index, (key, item)) in object.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                write_str(key, out);
                out.push_str(": ");
                write(item, out);
            }
            out.push('}');
        }
    }
}

/// `float.__repr__`, with `json.dumps`'s `NaN`, `Infinity` and `-Infinity`.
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

/// A string as `json.dumps` writes it with `ensure_ascii=True`.
fn write_str(text: &str, out: &mut String) {
    use std::fmt::Write as _;
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(character),
            other => {
                let mut units = [0_u16; 2];
                for unit in other.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dumps_writes_python_json() {
        let value = Json::Object(Object::of([
            ("a", Json::Array(vec![Json::Float(1.0), Json::Float(1e16)])),
            ("é\u{1F600}\"\u{1}", Json::Float(f64::NEG_INFINITY)),
            ("n", Json::Null),
        ]));
        assert_eq!(
            value.dumps(),
            "{\"a\": [1.0, 1e+16], \"\\u00e9\\ud83d\\ude00\\\"\\u0001\": -Infinity, \"n\": null}"
        );
    }

    #[test]
    fn deduplicate_keeps_first_place_and_last_value() {
        let first = Json::Object(Object::of([("const", Json::int(1))]));
        let other = Json::Object(Object::of([("const", Json::str("x"))]));
        let last = Json::Object(Object::of([("const", Json::Bool(true))]));
        assert_eq!(
            deduplicate(vec![first, other.clone(), last.clone()]),
            vec![last, other]
        );
    }
}
