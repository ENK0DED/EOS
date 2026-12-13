//! Values nested as deep as `json.loads` nests them, on a thread with a 2 MiB stack.
//!
//! CPython 3.13 loads, compares and prints a `list` nested 9,000 levels deep; the crate builds,
//! clones, compares, prints and drops one on a 2 MiB stack (see `eos_pydantic::stack`), and
//! writes the `Debug` text of one 30,000 levels deep.

use eos_pydantic::value::{Dict, Value, py_eq};

/// A depth `json.loads` of CPython 3.13 accepts.
const LEVELS: usize = 9_000;

/// Returns `[[...[1]...]]` with `levels` lists, a dict or a tuple every third level.
fn nested(levels: usize) -> Value {
    nested_around(levels, Value::from(1))
}

/// Returns `leaf` inside `levels` lists, a dict or a tuple every third level.
fn nested_around(levels: usize, leaf: Value) -> Value {
    let mut value = leaf;
    for level in 0..levels {
        value = match level % 3 {
            0 => Value::List(vec![value]),
            1 => Value::Tuple(vec![value]),
            _ => Value::Dict(Dict::from_str_pairs(vec![("k".to_owned(), value)])),
        };
    }
    value
}

/// Runs `f` on a new thread with a 2 MiB stack and returns its result.
fn on_small_stack<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(f)
        .expect("a thread")
        .join()
        .expect("no stack overflow")
}

#[test]
fn a_deep_value_drops() {
    on_small_stack(|| drop(nested(LEVELS)));
}

#[test]
fn a_deep_value_clones() {
    assert!(on_small_stack(|| {
        let value = nested(LEVELS);
        let copy = value.clone();
        py_eq(&value, &copy)
    }));
}

#[test]
fn deep_values_compare() {
    let (same, different, different_leaf) = on_small_stack(|| {
        let value = nested(LEVELS);
        let other = nested(LEVELS);
        let shorter = nested(LEVELS - 1);
        let other_leaf = nested_around(LEVELS, Value::from(2));
        (
            py_eq(&value, &other),
            py_eq(&value, &shorter),
            py_eq(&value, &other_leaf),
        )
    });
    assert!(same);
    assert!(!different);
    assert!(
        !different_leaf,
        "trees of the same depth that differ at the leaf"
    );
}

#[test]
fn a_deep_value_has_a_repr() {
    let length = on_small_stack(|| nested(LEVELS).repr().len());
    // "[" and "]" per list level, "(" and ",)" per tuple level, "{'k': " and "}" per dict
    // level, and "1".
    assert_eq!(length, 3_000 * 2 + 3_000 * 3 + 3_000 * 7 + 1);
}

/// A depth past Python's: `Debug` has no Python counterpart, and a value this deep still
/// drops on a 2 MiB stack.
const DEBUG_LEVELS: usize = 30_000;

#[test]
fn a_deep_value_has_a_debug_text() {
    let length = on_small_stack(|| format!("{:?}", nested(DEBUG_LEVELS)).len());
    // "List([" and "])" per list level, "Tuple([" and "])" per tuple level,
    // `Dict(Dict([(Str("k"), ` and ")]))" per dict level, and "Int(Small(1))".
    assert_eq!(length, 10_000 * 8 + 10_000 * 9 + 10_000 * 26 + 13);
}

#[test]
fn the_debug_text_names_each_variant() {
    let value = Value::List(vec![
        Value::from(1),
        Value::Tuple(vec![Value::Float(0.5), Value::None]),
        Value::Dict(Dict::from_str_pairs(vec![(
            "k".to_owned(),
            Value::from("v"),
        )])),
        Value::Set(vec![Value::Bool(true)]),
        Value::FrozenSet(vec![]),
        Value::Bytes(vec![1]),
    ]);
    assert_eq!(
        format!("{value:?}"),
        "List([Int(Small(1)), Tuple([Float(0.5), None]), \
         Dict(Dict([(Str(\"k\"), Str(\"v\"))])), Set([Bool(true)]), FrozenSet([]), Bytes([1])])"
    );
}

/// Returns `1` inside `levels` containers of one shape, built without recursion.
fn one_shape(levels: usize, shape: &str) -> Value {
    let class = eos_pydantic::schema::ModelBuilder::new("Node")
        .field(
            "a",
            eos_pydantic::schema::Type::Any,
            eos_pydantic::schema::Field::required(),
        )
        .build();
    let mut value = Value::from(1);
    for _ in 0..levels {
        value = match shape {
            "list" => Value::List(vec![value]),
            "tuple" => Value::Tuple(vec![value]),
            "set" => Value::Set(vec![value]),
            "frozenset" => Value::FrozenSet(vec![value]),
            "dict" => Value::Dict(Dict::from_str_pairs(vec![("a".to_owned(), value)])),
            _ => Value::Model(Box::new(eos_pydantic::value::ModelInstance {
                class: std::sync::Arc::clone(&class),
                dict: vec![("a".to_owned(), value)],
                fields_set: vec!["a".to_owned()],
                extra: None,
                private: None,
            })),
        };
    }
    value
}

/// Past the depths the drop glue releases on a 2 MiB stack (a dict 21,785 levels, the
/// sequences 43,573), `drop_deep` releases every shape.
#[test]
fn drop_deep_releases_50000_levels_of_each_shape() {
    for shape in ["list", "tuple", "set", "frozenset", "dict", "model"] {
        on_small_stack(move || eos_pydantic::stack::drop_deep(one_shape(50_000, shape)));
    }
}

/// The values the crate drops itself are released without recursion: the field value an
/// assignment replaces, the value a frozen model refuses, a union choice it does not keep and
/// the errors of the choices before. The test releases what it holds with `drop_deep`.
#[test]
fn the_crate_releases_what_it_drops_at_50000_levels() {
    use eos_pydantic::schema::{Config, Field, ModelBuilder, Type};
    use eos_pydantic::stack::drop_deep;
    on_small_stack(|| {
        let open = ModelBuilder::new("Open")
            .field("a", Type::Any, Field::default(Value::None))
            .build();
        let mut instance =
            eos_pydantic::model::model_construct(&open, Vec::new()).expect("an instance");
        for _ in 0..2 {
            eos_pydantic::model::setattr(&mut instance, "a", one_shape(50_000, "dict"))
                .expect("an assignment");
        }
        drop_deep(instance);
        let frozen = ModelBuilder::new("Shut")
            .config(Config {
                frozen: true,
                ..Config::default()
            })
            .field("a", Type::Any, Field::default(Value::None))
            .build();
        let mut instance =
            eos_pydantic::model::model_construct(&frozen, Vec::new()).expect("an instance");
        let Err(eos_pydantic::model::Error::Validation(error)) =
            eos_pydantic::model::setattr(&mut instance, "a", one_shape(50_000, "dict"))
        else {
            panic!("a frozen instance took an assignment");
        };
        for line in error.errors {
            drop_deep(line.input);
        }
        let union = ModelBuilder::new("Either")
            .field(
                "a",
                Type::Union(vec![Type::Int, Type::list(Type::Any)]),
                Field::required(),
            )
            .build();
        let data = Value::Dict(Dict::from_str_pairs(vec![(
            "a".to_owned(),
            one_shape(50_000, "list"),
        )]));
        let validated =
            eos_pydantic::model::model_validate(&union, &data, None).expect("a valid list");
        drop_deep(validated);
        drop_deep(data);
    });
}

/// `ValidationInfo.data` is lent to the validators without a copy, and the fields of a
/// failed validation are released without recursion: a dict 30,000 levels deep (past the
/// 21,785 the drop glue releases) in the first field of a model on a 2 MiB stack.
#[test]
fn validation_lends_its_fields_at_30000_levels() {
    use eos_pydantic::schema::{Field, FieldValidatorFn, ModelBuilder, Type};
    use eos_pydantic::stack::drop_deep;
    use eos_pydantic::validate::{FnError, Info};
    on_small_stack(|| {
        let earlier = |value: &Value, info: &Info| -> Result<Value, FnError> {
            let names: Vec<&str> = info
                .data
                .as_deref()
                .map(|data| data.iter().map(|(name, _)| name.as_str()).collect())
                .unwrap_or_default();
            if names == ["a"] {
                Ok(value.clone())
            } else {
                Err(FnError::Value(format!("data held {names:?}")))
            }
        };
        let class = ModelBuilder::new("Deep")
            .field("a", Type::Any, Field::required())
            .field("b", Type::Int, Field::required())
            .field("c", Type::Int, Field::required())
            .field_validator(
                &["b"],
                "earlier",
                FieldValidatorFn::After(std::sync::Arc::new(earlier)),
            )
            .build();
        for c in [Value::from(2), Value::Str("x".into())] {
            let data = Value::Dict(Dict::from_str_pairs(vec![
                ("a".to_owned(), one_shape(30_000, "dict")),
                ("b".to_owned(), Value::from(1)),
                ("c".to_owned(), c),
            ]));
            match eos_pydantic::model::model_validate(&class, &data, None) {
                Ok(validated) => drop_deep(validated),
                Err(eos_pydantic::model::Error::Validation(error)) => {
                    assert_eq!(error.errors.len(), 1, "only c fails");
                    for line in error.errors {
                        drop_deep(line.input);
                    }
                }
                Err(other) => panic!("{other:?}"),
            }
            drop_deep(data);
        }
    });
}

/// A tuple nested 15,000 and 30,000 levels deep is a dict key and a set member on a 2 MiB
/// stack: the hash check walks it with a stack of its own (`unhashable_type`, `py_hash`),
/// and finds the list at the bottom of the same tuple. The test releases what it holds with
/// `drop_deep`.
#[test]
fn a_deep_tuple_is_a_key_and_a_set_member() {
    use eos_pydantic::stack::drop_deep;
    use eos_pydantic::value::{py_hash, try_py_set, unhashable_type};
    on_small_stack(|| {
        for levels in [15_000, 30_000] {
            for (leaf, unhashable) in [
                (Value::from(1), None),
                (Value::List(Vec::new()), Some("list")),
            ] {
                let mut key = leaf;
                for _ in 0..levels {
                    key = Value::Tuple(vec![key]);
                }
                assert_eq!(unhashable_type(&key).as_deref(), unhashable, "{levels}");
                assert_eq!(py_hash(&key).is_some(), unhashable.is_none(), "{levels}");
                let mut dict = Dict::new();
                let inserted = dict.try_insert(key.clone(), Value::from(1));
                let set = try_py_set(vec![key.clone(), Value::from(2)]);
                match unhashable {
                    None => {
                        assert!(inserted.is_ok(), "{levels}");
                        assert_eq!(dict.len(), 1);
                        let set = set.expect("a set");
                        assert_eq!(set.len(), 2);
                        for member in set {
                            drop_deep(member);
                        }
                    }
                    Some(type_name) => {
                        let message = format!("unhashable type: '{type_name}'");
                        let error = inserted.expect_err("an unhashable key");
                        assert_eq!(
                            (error.class.as_str(), error.message.as_str()),
                            ("TypeError", message.as_str())
                        );
                        let error = set.expect_err("an unhashable member");
                        assert_eq!(
                            (error.class.as_str(), error.message.as_str()),
                            ("TypeError", message.as_str())
                        );
                    }
                }
                drop_deep(Value::Dict(dict));
                drop_deep(key);
            }
        }
    });
}
