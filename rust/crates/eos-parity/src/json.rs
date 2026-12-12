//! A JSON reader that keeps the entries of an object in the order of the file.
//!
//! The order of a Python dict is part of the behavior of the reference, so a case file is
//! not read into a sorted map. An object that holds a key twice is rejected.

use std::fmt;

use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};

/// A JSON value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Json {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number that is a 64 bit signed int.
    Int(i64),
    /// Any other number, as text. A case holds none: floats are `$f64` objects.
    Number(String),
    /// A string.
    Str(String),
    /// An array.
    Array(Vec<Json>),
    /// An object, its entries in the order of the file.
    Object(Vec<(String, Json)>),
}

impl Json {
    /// Returns the entry of an object, `None` if this is no object or has no such entry.
    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        self.as_object()?
            .iter()
            .find_map(|(name, value)| (name == key).then_some(value))
    }

    /// Returns the string, `None` for another value.
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Returns the items of an array, `None` for another value.
    pub(crate) fn as_array(&self) -> Option<&[Json]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    /// Returns the entries of an object, `None` for another value.
    pub(crate) fn as_object(&self) -> Option<&[(String, Json)]> {
        match self {
            Self::Object(entries) => Some(entries),
            _ => None,
        }
    }

    /// Returns the int as a length or a count, `None` for another value.
    pub(crate) fn as_usize(&self) -> Option<usize> {
        match self {
            Self::Int(number) => usize::try_from(*number).ok(),
            _ => None,
        }
    }
}

struct JsonVisitor;

impl<'de> Visitor<'de> for JsonVisitor {
    type Value = Json;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_unit<E: Error>(self) -> Result<Json, E> {
        Ok(Json::Null)
    }

    fn visit_bool<E: Error>(self, value: bool) -> Result<Json, E> {
        Ok(Json::Bool(value))
    }

    fn visit_i64<E: Error>(self, value: i64) -> Result<Json, E> {
        Ok(Json::Int(value))
    }

    fn visit_u64<E: Error>(self, value: u64) -> Result<Json, E> {
        Ok(i64::try_from(value).map_or_else(|_| Json::Number(value.to_string()), Json::Int))
    }

    fn visit_f64<E: Error>(self, value: f64) -> Result<Json, E> {
        Ok(Json::Number(format!("{value:?}")))
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<Json, E> {
        Ok(Json::Str(value.to_owned()))
    }

    fn visit_string<E: Error>(self, value: String) -> Result<Json, E> {
        Ok(Json::Str(value))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut access: A) -> Result<Json, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = access.next_element()? {
            items.push(item);
        }
        Ok(Json::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Json, A::Error> {
        let mut entries: Vec<(String, Json)> = Vec::new();
        while let Some((key, value)) = access.next_entry::<String, Json>()? {
            if entries.iter().any(|(name, _)| *name == key) {
                return Err(A::Error::custom(format!(
                    "an object holds the key {key:?} twice"
                )));
            }
            entries.push((key, value));
        }
        Ok(Json::Object(entries))
    }
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(JsonVisitor)
    }
}

/// Returns the JSON value of a text, or what is wrong with the text.
pub(crate) fn parse(text: &str) -> Result<Json, String> {
    serde_json::from_str(text).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn objects_keep_the_order_of_the_file() {
        let json = parse(r#"{"b": 1, "a": [true, null, "x"], "c": {"z": -2, "y": 3}}"#).unwrap();
        let keys = |json: &Json| -> Vec<String> {
            let entries = json.as_object().unwrap();
            entries.iter().map(|(key, _)| key.clone()).collect()
        };
        assert_eq!(keys(&json), ["b", "a", "c"]);
        assert_eq!(keys(json.get("c").unwrap()), ["z", "y"]);
        assert_eq!(json.get("b"), Some(&Json::Int(1)));
        assert_eq!(json.get("a").unwrap().as_array().unwrap().len(), 3);
        assert_eq!(json.get("b").unwrap().as_usize(), Some(1));
        assert_eq!(json.get("c").unwrap().get("z").unwrap().as_usize(), None);
        assert_eq!(json.get("missing"), None);
    }

    #[test]
    fn numbers_that_are_no_64_bit_ints_stay_text() {
        let json = parse("[0.5, 18446744073709551615, -9223372036854775808]").unwrap();
        let items = json.as_array().unwrap();
        assert_eq!(items[0], Json::Number("0.5".to_owned()));
        assert_eq!(items[1], Json::Number("18446744073709551615".to_owned()));
        assert_eq!(items[2], Json::Int(i64::MIN));
    }

    #[test]
    fn a_repeated_key_is_rejected() {
        let error = parse(r#"{"a": 1, "a": 2}"#).unwrap_err();
        assert!(error.contains("holds the key \"a\" twice"), "{error}");
        assert!(parse("{").is_err());
    }
}
