//! The positions of a [`Dict`]: a key that is not equal to itself (a NaN float) is not
//! found by a lookup, as in Python for two distinct NaN objects, and is reached by its
//! position.

use eos_pydantic::value::{Dict, Value, py_eq};

#[test]
fn a_key_that_is_not_equal_to_itself_is_reached_by_position() {
    let mut dict = Dict::new();
    dict.insert(Value::from("a"), Value::from(1));
    dict.insert(Value::Float(f64::NAN), Value::from(2));
    assert!(dict.get(&Value::Float(f64::NAN)).is_none());
    let (key, value) = dict.get_index_mut(1).expect("two entries");
    assert!(matches!(key, Value::Float(f) if f.is_nan()));
    *value = Value::from(3);
    assert!(py_eq(
        dict.get_index(1).expect("two entries").1,
        &Value::from(3)
    ));
    assert_eq!(dict.len(), 2);
}
