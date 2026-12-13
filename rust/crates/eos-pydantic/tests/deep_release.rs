//! The values the crate releases itself, 30,000 levels deep, on a 2 MiB stack.
//!
//! Each test runs one path on a thread named after it, so an abort names the path. A dict
//! 30,000 levels deep is past the 21,785 levels its drop glue releases on 2 MiB; the crate
//! releases what it creates or takes and lets go of through `eos_pydantic::stack::drop_deep`.
//! The test releases what it gets back the same way.

use std::sync::Arc;

use eos_pydantic::model::{self, Error};
use eos_pydantic::schema::{Config, Field, ModelBuilder, ModelClass, ModelValidatorFn, Type};
use eos_pydantic::serialize::{self, DumpOptions};
use eos_pydantic::stack::drop_deep;
use eos_pydantic::value::{Dict, PyErrorValue, Value, try_py_set};

const LEVELS: usize = 30_000;

/// `{"k": {"k": ... 1 ...}}`, `levels` dicts deep.
fn deep() -> Value {
    let mut value = Value::from(1);
    for _ in 0..LEVELS {
        value = Value::Dict(Dict::from_str_pairs(vec![("k".to_owned(), value)]));
    }
    value
}

/// Runs `f` on a thread named `path` with a 2 MiB stack.
fn on_small_stack(path: &str, f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name(path.to_owned())
        .stack_size(2 << 20)
        .spawn(f)
        .expect("a thread")
        .join()
        .expect("no stack overflow");
}

/// Releases what a call returned.
fn release(result: Result<Value, Error>) {
    match result {
        Ok(value) => drop_deep(value),
        Err(error) => release_error(error),
    }
}

fn release_error(error: Error) {
    if let Error::Validation(error) = error {
        for line in error.errors {
            drop_deep(line.input);
        }
    }
}

/// `x: Any`, `y: int = 1`, with `validate_assignment`.
fn assigned() -> Arc<ModelClass> {
    ModelBuilder::new("M")
        .config(Config {
            validate_assignment: true,
            ..Config::default()
        })
        .field("x", Type::Any, Field::required())
        .field("y", Type::Int, Field::default(1))
        .build()
}

fn instance(class: &Arc<ModelClass>, x: Value) -> Value {
    let data = Value::Dict(Dict::from_str_pairs(vec![("x".to_owned(), x)]));
    let instance = model::model_validate(class, &data, None).expect("an instance");
    drop_deep(data);
    instance
}

#[test]
fn assignment_replaces_a_deep_value() {
    on_small_stack("assignment replaces a deep value", || {
        let class = assigned();
        let mut target = instance(&class, deep());
        model::setattr(&mut target, "x", Value::from(2)).expect("an assignment");
        drop_deep(target);
    });
}

#[test]
fn assignment_of_another_field_beside_a_deep_value() {
    on_small_stack("assignment beside a deep value", || {
        let class = assigned();
        let mut target = instance(&class, deep());
        model::setattr(&mut target, "y", Value::from(2)).expect("an assignment");
        drop_deep(target);
    });
}

#[test]
fn a_refused_assignment_beside_a_deep_value() {
    on_small_stack("refused assignment beside a deep value", || {
        let class = assigned();
        let mut target = instance(&class, deep());
        if let Err(error) = model::setattr(&mut target, "y", Value::from("bad")) {
            release_error(error);
        }
        drop_deep(target);
    });
}

#[test]
fn a_refused_deep_assignment() {
    on_small_stack("refused deep assignment", || {
        let class = assigned();
        let mut target = instance(&class, Value::from(1));
        if let Err(error) = model::setattr(&mut target, "y", deep()) {
            release_error(error);
        }
        drop_deep(target);
    });
}

#[test]
fn core_assignment_beside_a_deep_value() {
    on_small_stack("core assignment beside a deep value", || {
        let class = assigned();
        let mut target = instance(&class, deep());
        release(model::validate_assignment(&mut target, "y", Value::from(2)));
        release(model::validate_assignment(
            &mut target,
            "y",
            Value::from("bad"),
        ));
        drop_deep(target);
    });
}

#[test]
fn a_root_before_validator_on_a_deep_value() {
    on_small_stack("root before validator", || {
        let class = ModelBuilder::root("R", Type::Any, Field::required())
            .model_validator(
                "same",
                ModelValidatorFn::Before(Arc::new(|value: &Value, _| Ok(value.clone()))),
            )
            .build();
        let data = deep();
        release(model::model_validate(&class, &data, None));
        drop_deep(data);
    });
}

#[test]
fn a_private_factory_fails_after_a_deep_field() {
    on_small_stack("private factory fails", || {
        let class = ModelBuilder::new("P")
            .field("x", Type::Any, Field::required())
            .try_private_attr("_p", || {
                Err(PyErrorValue {
                    class: "OSError".into(),
                    message: "bad".into(),
                })
            })
            .build();
        let data = Value::Dict(Dict::from_str_pairs(vec![("x".to_owned(), deep())]));
        release(model::model_validate(&class, &data, None));
        drop_deep(data);
    });
}

#[test]
fn construct_ignores_a_deep_value() {
    on_small_stack("construct ignores a value", || {
        let class = assigned();
        release(
            model::model_construct(
                &class,
                vec![("x".to_owned(), Value::from(1)), ("z".to_owned(), deep())],
            )
            .map_err(Error::Raised),
        );
    });
}

#[test]
fn dumps_of_a_deep_value() {
    on_small_stack("dumps", || {
        let class = assigned();
        let target = instance(&class, deep());
        let options = DumpOptions::default();
        if let Ok(dumped) = serialize::model_dump(&target, &options) {
            drop_deep(dumped);
        }
        if let Ok(dumped) = serialize::model_dump_json_mode(&target, &options) {
            drop_deep(dumped);
        }
        let _ = serialize::model_dump_json(&target, &options, None);
        drop_deep(target);
    });
}

#[test]
fn a_dump_fails_after_a_deep_value() {
    on_small_stack("dump fails after a deep value", || {
        let class = ModelBuilder::new("Late")
            .field("x", Type::Any, Field::required())
            .try_computed_field("late", Type::Int, None, |_| {
                Err(PyErrorValue {
                    class: "ValueError".into(),
                    message: "late".into(),
                })
            })
            .build();
        let target = instance(&class, deep());
        let options = DumpOptions::default();
        assert!(serialize::model_dump(&target, &options).is_err());
        assert!(serialize::model_dump_json_mode(&target, &options).is_err());
        assert!(serialize::model_dump_json(&target, &options, None).is_err());
        drop_deep(target);
    });
}

#[test]
fn a_set_refuses_a_deep_dict() {
    on_small_stack("set refuses an item", || {
        if let Ok(items) = try_py_set(vec![deep()]) {
            items.into_iter().for_each(drop_deep);
        }
    });
}

#[test]
fn a_dict_replaces_a_deep_value() {
    on_small_stack("dict replaces a value", || {
        let mut dict = Dict::new();
        dict.try_insert(Value::from("k"), deep())
            .expect("an insertion");
        dict.try_insert(Value::from("k"), Value::from(2))
            .expect("a replacement");
        drop_deep(Value::Dict(dict));
    });
}

#[test]
fn control_validation_of_a_deep_value() {
    on_small_stack("control validation", || {
        let class = assigned();
        drop_deep(instance(&class, deep()));
    });
}
