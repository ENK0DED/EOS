//! `Celsius` of `parity/targets/pydanticfeatures.py`: a type of another package with a plain
//! validator, a serializer function that sees the dump mode, a JSON Schema and an `__eq__`
//! that raises; `Stamp`, whose comparisons raise; `Left`, `Right` and `Partial`, objects
//! with the order comparisons of the target.

use std::any::Any;
use std::cmp::Ordering;
use std::sync::Arc;

use eos_pydantic::schema::{ExtSerializer, ExtType, JsonSchemaMode, SerMode};
use eos_pydantic::validate::{CoreSchema, FnError};
use eos_pydantic::value::{CompareOp, Dict, ExtObject, ExtValue, PyErrorValue, Value, py_hash};

/// A `Celsius` object.
#[derive(Debug)]
pub struct CelsiusObject(pub f64);

impl CelsiusObject {
    /// The object as a value.
    #[must_use]
    pub fn value(degrees: f64) -> Value {
        Value::Ext(ExtValue(Arc::new(Self(degrees))))
    }
}

impl ExtObject for CelsiusObject {
    fn type_name(&self) -> &str {
        "Celsius"
    }

    fn repr(&self) -> String {
        format!("Celsius({})", Value::Float(self.0).repr())
    }

    fn str(&self) -> String {
        self.repr()
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        self.try_equals(other).unwrap_or(false)
    }

    fn try_equals(&self, other: &dyn ExtObject) -> Result<bool, PyErrorValue> {
        let Some(other) = other.as_any().downcast_ref::<Self>() else {
            return Ok(false);
        };
        if self.0.is_nan() || other.0.is_nan() {
            return Err(PyErrorValue {
                class: "ValueError".into(),
                message: "NaN degrees".into(),
            });
        }
        Ok(self.0 == other.0)
    }

    fn is_instance_of(&self, class: &str) -> bool {
        class == "Celsius"
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn py_hash(&self) -> Option<i64> {
        py_hash(&Value::Float(self.0))
    }

    fn json_str(&self) -> Option<String> {
        None
    }

    fn class_repr(&self) -> String {
        "<class 'parity.targets.pydanticfeatures.Celsius'>".into()
    }
}

/// The annotation `Celsius`.
pub struct CelsiusType;

/// `Celsius._validate`.
fn validate(value: &Value) -> Result<Value, FnError> {
    match value {
        Value::Ext(ext) if ext.0.as_any().is::<CelsiusObject>() => Ok(value.clone()),
        Value::Int(int) => Ok(CelsiusObject::value(int.to_f64().unwrap_or(f64::INFINITY))),
        Value::Float(float) => Ok(CelsiusObject::value(*float)),
        Value::Str(text) => match text.strip_suffix(" °C").map(str::parse::<f64>) {
            Some(Ok(degrees)) => Ok(CelsiusObject::value(degrees)),
            _ => Err(FnError::Value("not a temperature".into())),
        },
        _ => Err(FnError::Value("not a temperature".into())),
    }
}

/// `Celsius._serialize`: a value of another type is written `"raw <repr>"`.
fn serialize(value: &Value, mode: SerMode) -> Result<Value, PyErrorValue> {
    let celsius = match value {
        Value::Ext(ext) => ext.0.as_any().downcast_ref::<CelsiusObject>(),
        _ => None,
    };
    let Some(celsius) = celsius else {
        return Ok(Value::Str(format!("raw {}", value.repr())));
    };
    if celsius.0 > 1000.0 {
        return Err(PyErrorValue {
            class: "ValueError".into(),
            message: "too hot".into(),
        });
    }
    Ok(match mode {
        SerMode::Json => Value::Str(format!("{} °C", Value::Float(celsius.0).repr())),
        SerMode::Python => Value::Float(celsius.0),
    })
}

fn dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
}

impl ExtType for CelsiusType {
    fn name(&self) -> &str {
        "Celsius"
    }

    fn core_schema(&self) -> CoreSchema {
        CoreSchema::Plain {
            func: Arc::new(|value, _| validate(value)),
            name: "_validate".into(),
        }
    }

    fn serializer(&self) -> Option<ExtSerializer> {
        Some(ExtSerializer::new("_serialize", serialize))
    }

    fn json_schema(&self, _mode: JsonSchemaMode) -> Option<Value> {
        Some(dict(vec![
            ("pattern", Value::from("^-?[0-9.]+ °C$")),
            ("type", Value::from("string")),
        ]))
    }

    fn core_schema_description(&self) -> Option<Value> {
        Some(dict(vec![
            ("type", Value::from("function-plain")),
            (
                "function",
                dict(vec![
                    ("type", Value::from("no-info")),
                    ("function", Value::from("_validate")),
                ]),
            ),
            (
                "serialization",
                dict(vec![
                    ("type", Value::from("function-plain")),
                    ("function", Value::from("_serialize")),
                    ("info_arg", Value::Bool(true)),
                ]),
            ),
        ]))
    }
}

/// `Stamp` of the target: a `datetime` whose zone raises in `utcoffset`, so inference and
/// `==` raise `ValueError("no offset")`.
#[derive(Debug)]
pub struct StampObject;

impl StampObject {
    /// The object as a value.
    #[must_use]
    pub fn value() -> Value {
        Value::Ext(ExtValue(Arc::new(Self)))
    }
}

/// `ValueError("no offset")` of `BadZone.utcoffset`.
fn no_offset() -> PyErrorValue {
    PyErrorValue {
        class: "ValueError".into(),
        message: "no offset".into(),
    }
}

impl ExtObject for StampObject {
    fn type_name(&self) -> &str {
        "Stamp"
    }

    fn repr(&self) -> String {
        "Stamp()".into()
    }

    fn str(&self) -> String {
        self.repr()
    }

    fn try_str(&self) -> Result<String, PyErrorValue> {
        Err(no_offset())
    }

    fn equals(&self, _other: &dyn ExtObject) -> bool {
        false
    }

    fn try_equals(&self, _other: &dyn ExtObject) -> Result<bool, PyErrorValue> {
        Err(no_offset())
    }

    fn is_instance_of(&self, class: &str) -> bool {
        matches!(class, "Stamp" | "datetime")
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn try_json_str(&self) -> Result<Option<String>, PyErrorValue> {
        Err(no_offset())
    }

    fn py_hash(&self) -> Option<i64> {
        Some(0)
    }

    fn try_order(&self, other: &dyn ExtObject) -> Option<Result<Ordering, PyErrorValue>> {
        // Two stamps of distinct zones compare their offsets, which `BadZone` refuses.
        other.as_any().is::<Self>().then(|| Err(no_offset()))
    }
}

/// An object of the target without comparisons of its own.
macro_rules! plain_object {
    ($object:ident, $name:literal) => {
        #[doc = concat!("`", $name, "` of the target.")]
        #[derive(Debug)]
        pub struct $object;

        impl $object {
            /// The object as a value.
            #[must_use]
            pub fn value() -> Value {
                Value::Ext(ExtValue(Arc::new(Self)))
            }
        }
    };
}

plain_object!(LeftObject, "Left");
plain_object!(RightObject, "Right");
plain_object!(PartialObject, "Partial");

/// The methods of `Left`, `Right` and `Partial` besides their order: `repr` `Name()`,
/// `==` by identity (two objects are distinct), no hash of the crate.
macro_rules! plain_methods {
    ($name:literal) => {
        fn type_name(&self) -> &str {
            $name
        }

        fn repr(&self) -> String {
            concat!($name, "()").into()
        }

        fn str(&self) -> String {
            self.repr()
        }

        fn equals(&self, _other: &dyn ExtObject) -> bool {
            false
        }

        fn is_instance_of(&self, class: &str) -> bool {
            class == $name
        }

        fn as_any(&self) -> &dyn Any {
            self
        }
    };
}

impl ExtObject for LeftObject {
    plain_methods!("Left");
}

impl ExtObject for RightObject {
    plain_methods!("Right");

    fn try_compare(
        &self,
        other: &dyn ExtObject,
        op: CompareOp,
    ) -> Option<Result<bool, PyErrorValue>> {
        // Greater than a `Left`, `NotImplemented` for anything else.
        other
            .as_any()
            .is::<LeftObject>()
            .then_some(Ok(matches!(op, CompareOp::Gt | CompareOp::Ge)))
    }
}

impl ExtObject for PartialObject {
    plain_methods!("Partial");

    fn try_compare(
        &self,
        other: &dyn ExtObject,
        _op: CompareOp,
    ) -> Option<Result<bool, PyErrorValue>> {
        // All four comparisons with a `Partial` are false.
        other.as_any().is::<Self>().then_some(Ok(false))
    }
}
