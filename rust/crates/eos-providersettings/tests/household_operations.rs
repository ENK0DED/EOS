//! The Python operations of `validate_topology` and `MeasurementCommonSettings` on values
//! that the golden codec cannot carry (tuples nested past the depth of its JSON), built at
//! run time. Each expected outcome was measured with the reference
//! (`HouseholdSettings.model_validate(h)` and
//! `MeasurementCommonSettings(household=h, load_emr_keys=["site"])` after the assignment).

#[path = "../../eos-pydantic/tests/common/mod.rs"]
mod common;
mod support;

use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::value::{Dict, Value};

/// The stack of a thread the tests run the validation on: 2 MiB, Rust's default.
const STACK: usize = 2 << 20;

/// A dict of str keys.
fn dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

/// `model.model_validate(data)` of a class of the registry.
fn validate(name: &str, data: &Value) -> Result<Value, ModelError> {
    model::model_validate(support::registry().model(name), data, None)
}

/// `HouseholdSettings(topology="direct", inputs=[HouseholdInput(key="site", branch="main",
/// role="site")])` with `value` assigned to `field` of the household (`topology`, `inputs`)
/// or of its input.
fn household_with(field: &str, value: Value) -> Value {
    let mut item = validate(
        "HouseholdInput",
        &dict(vec![
            ("key", Value::from("site")),
            ("branch", Value::from("main")),
            ("role", Value::from("site")),
        ]),
    )
    .expect("a valid input");
    let mut household = validate(
        "HouseholdSettings",
        &dict(vec![
            ("topology", Value::from("direct")),
            ("inputs", Value::List(vec![item.clone()])),
        ]),
    )
    .expect("a valid household");
    if matches!(field, "topology" | "inputs") {
        model::setattr(&mut household, field, value).expect("no validate_assignment");
    } else {
        model::setattr(&mut item, field, value).expect("no validate_assignment");
        model::setattr(&mut household, "inputs", Value::List(vec![item]))
            .expect("no validate_assignment");
    }
    household
}

/// The outcome as the probes of the reference print it: `ok`, `ValidationError <first
/// message>` or `<class> <message>`.
fn outcome(result: &Result<Value, ModelError>) -> String {
    match result {
        Ok(_) => "ok".to_owned(),
        Err(ModelError::Validation(error)) => format!(
            "ValidationError {}",
            error.errors[0].kind.message(error.input_type)
        ),
        Err(ModelError::Raised(error)) => format!("{} {}", error.class, error.message),
    }
}

/// `H` and `M` of the household with `value` assigned to `field`.
fn outcomes(field: &str, value: Value) -> (String, String) {
    let household = household_with(field, value);
    let measurement = validate(
        "MeasurementCommonSettings",
        &dict(vec![
            ("household", household.clone()),
            ("load_emr_keys", Value::List(vec![Value::from("site")])),
        ]),
    );
    (
        outcome(&validate("HouseholdSettings", &household)),
        outcome(&measurement),
    )
}

/// `1` in `depth` one-tuples.
fn nested(depth: usize) -> Value {
    let mut value = Value::from(1_i64);
    for _ in 0..depth {
        value = Value::Tuple(vec![value]);
    }
    value
}

/// Runs `body` on a thread with [`STACK`] bytes of stack.
fn on_small_stack(body: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(body)
        .expect("a thread")
        .join()
        .expect("no panic");
}

const MISMATCH: &str = "ValidationError Value error, Inputs do not match the selected AC topology.";
const REPR_DEPTH: &str =
    "RecursionError maximum recursion depth exceeded while getting the repr of an object";

/// Keys, branches, roles and topologies of 15,000 and 30,000 nested tuples are hashed
/// without the stack of the thread: the reference accepts the key and the branch, finds no
/// allowed role, and fails the lookup of the topology. `MeasurementCommonSettings` writes
/// the unknown key with `repr`, which raises `RecursionError`.
#[test]
fn nested_tuples_as_household_values() {
    on_small_stack(|| {
        for depth in [15_000, 30_000] {
            assert_eq!(
                outcomes("key", nested(depth)),
                ("ok".to_owned(), REPR_DEPTH.to_owned()),
                "key at {depth}"
            );
            assert_eq!(
                outcomes("branch", nested(depth)),
                ("ok".to_owned(), "ok".to_owned()),
                "branch at {depth}"
            );
            assert_eq!(
                outcomes("role", nested(depth)),
                (MISMATCH.to_owned(), MISMATCH.to_owned()),
                "role at {depth}"
            );
            let (direct, measurement) = outcomes("topology", nested(depth));
            assert!(direct.starts_with("KeyError") || direct.starts_with("RecursionError"));
            assert!(
                measurement.starts_with("KeyError") || measurement.starts_with("RecursionError")
            );
        }
    });
}
