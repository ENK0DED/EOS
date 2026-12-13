//! `Samples` of `parity/targets/pydanticfeatures.py`: an iterable with a length that
//! pydantic-core knows as no sequence, as a numpy array.

use std::any::Any;
use std::sync::Arc;

use eos_pydantic::value::{ExtObject, ExtValue, Value};

/// A `Samples` object.
#[derive(Debug)]
pub struct SamplesObject(pub Vec<Value>);

impl SamplesObject {
    /// The object as a value.
    #[must_use]
    pub fn value(items: Vec<Value>) -> Value {
        Value::Ext(ExtValue(Arc::new(Self(items))))
    }
}

impl ExtObject for SamplesObject {
    fn type_name(&self) -> &str {
        "Samples"
    }

    fn repr(&self) -> String {
        format!("Samples({})", Value::List(self.0.clone()).repr())
    }

    fn str(&self) -> String {
        self.repr()
    }

    /// `object.__eq__`: identity, and the port has none.
    fn equals(&self, _other: &dyn ExtObject) -> bool {
        false
    }

    fn is_instance_of(&self, class: &str) -> bool {
        class == "Samples"
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn json_str(&self) -> Option<String> {
        None
    }

    fn sequence_items(&self) -> Option<Vec<Value>> {
        Some(self.0.clone())
    }
}

/// A `Shelf.Rows` object: a `Samples` of a class defined in the body of `Shelf`.
#[derive(Debug)]
pub struct RowsObject(pub Vec<Value>);

impl RowsObject {
    /// The object as a value.
    #[must_use]
    pub fn value(items: Vec<Value>) -> Value {
        Value::Ext(ExtValue(Arc::new(Self(items))))
    }
}

impl ExtObject for RowsObject {
    fn type_name(&self) -> &str {
        "Rows"
    }

    fn qualified_name(&self) -> &str {
        "Shelf.Rows"
    }

    fn repr(&self) -> String {
        format!("Rows({})", Value::List(self.0.clone()).repr())
    }

    fn str(&self) -> String {
        self.repr()
    }

    /// `object.__eq__`: identity, and the port has none.
    fn equals(&self, _other: &dyn ExtObject) -> bool {
        false
    }

    fn is_instance_of(&self, class: &str) -> bool {
        class == "Rows" || class == "Samples"
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn json_str(&self) -> Option<String> {
        None
    }

    fn sequence_items(&self) -> Option<Vec<Value>> {
        Some(self.0.clone())
    }
}
