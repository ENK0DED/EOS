//! The Python operations of `validate_topology` and `MeasurementCommonSettings` on values
//! that the golden codec cannot carry (tuples nested past the depth of its JSON), built at
//! run time. Each expected outcome was measured with the reference
//! (`HouseholdSettings.model_validate(h)` and
//! `MeasurementCommonSettings(household=h, load_emr_keys=["site"])` after the assignment).

#[path = "../../eos-pydantic/tests/common/mod.rs"]
mod common;
mod support;

use eos_providersettings::measurement::household::UNFORMATTED_ARGUMENT;
use eos_pydantic::model::Error as ModelError;
use eos_pydantic::value::Value;

/// The stack of a thread the tests run the validation on: 2 MiB, Rust's default.
const STACK: usize = 2 << 20;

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
    let household = support::household_with(field, value);
    (
        outcome(&support::validate_household(
            "HouseholdSettings",
            household.clone(),
        )),
        outcome(&support::validate_household(
            "MeasurementCommonSettings",
            household,
        )),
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
const REPR_DEPTH_ERROR: &str =
    "RecursionError: maximum recursion depth exceeded while getting the repr of an object";

/// Keys, branches, roles and topologies of 15,000 and 30,000 nested tuples are hashed
/// without the stack of the thread: the reference accepts the key and the branch, finds no
/// allowed role, and fails the lookup of the topology with a `KeyError` whose `str()`
/// raises. `MeasurementCommonSettings` writes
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
            // `KeyError(topology)`, whose `str()` (the `repr` of the tuple) raises.
            let lookup = format!("KeyError {UNFORMATTED_ARGUMENT}{REPR_DEPTH_ERROR}");
            assert_eq!(
                outcomes("topology", nested(depth)),
                (lookup.clone(), lookup),
                "topology at {depth}"
            );
        }
    });
}
