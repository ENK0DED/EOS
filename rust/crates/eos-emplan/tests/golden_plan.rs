//! Replays the golden cases of `parity/targets/emplanplan.py`: `EnergyManagementPlan`, its
//! methods and the union `ResourceStatus` of `core/emplan.py`.

mod common;

use std::sync::{Arc, OnceLock};

use common::{Registry, Skip};
use eos_coremodel::error::PyError;
use eos_coremodel::pydantic::{getattr, pydantic_base_model};
use eos_emplan::emplan::{ddbc, frbc, ombc, pebc, plan, ppbc, values};
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::model;
use eos_pydantic::schema::{Field, ModelClass};
use eos_pydantic::value::{Dict, Value, py_set};
use eos_pydantic_time::objects;

/// The model classes the inputs hold, in the order of the module.
fn model_classes() -> [&'static Arc<ModelClass>; 61] {
    [
        values::power_value(),
        values::power_forecast_value(),
        values::power_range(),
        values::number_range(),
        values::power_measurement(),
        values::energy_measurement(),
        values::role(),
        values::reception_status(),
        values::transition(),
        values::timer(),
        values::instruction_status_update(),
        values::resource_manager_details(),
        values::power_forecast_element(),
        values::power_forecast(),
        pebc::pebc_allowed_limit_range(),
        pebc::pebc_power_constraints(),
        pebc::pebc_energy_constraints(),
        pebc::pebc_power_envelope_element(),
        pebc::pebc_power_envelope(),
        pebc::pebc_instruction(),
        ppbc::ppbc_power_sequence_element(),
        ppbc::ppbc_power_sequence(),
        ppbc::ppbc_power_sequence_container(),
        ppbc::ppbc_power_profile_definition(),
        ppbc::ppbc_power_sequence_container_status(),
        ppbc::ppbc_power_profile_status(),
        ppbc::ppbc_schedule_instruction(),
        ppbc::ppbc_start_interruption_instruction(),
        ppbc::ppbc_end_interruption_instruction(),
        ombc::ombc_operation_mode(),
        ombc::ombc_status(),
        ombc::ombc_timer_status(),
        ombc::ombc_system_definition(),
        ombc::ombc_system_description(),
        ombc::ombc_instruction(),
        frbc::frbc_operation_mode_element(),
        frbc::frbc_operation_mode(),
        frbc::frbc_actuator_status(),
        frbc::frbc_actuator_definition(),
        frbc::frbc_actuator_description(),
        frbc::frbc_energy_status(),
        frbc::frbc_storage_status(),
        frbc::frbc_timer_status(),
        frbc::frbc_leakage_behaviour_element(),
        frbc::frbc_leakage_behaviour(),
        frbc::frbc_usage_forecast_element(),
        frbc::frbc_usage_forecast(),
        frbc::frbc_fill_level_target_profile_element(),
        frbc::frbc_fill_level_target_profile(),
        frbc::frbc_storage_definition(),
        frbc::frbc_storage_description(),
        frbc::frbc_instruction(),
        frbc::frbc_system_description(),
        ddbc::ddbc_operation_mode(),
        ddbc::ddbc_actuator_status(),
        ddbc::ddbc_actuator_definition(),
        ddbc::ddbc_actuator_description(),
        ddbc::ddbc_system_description(),
        ddbc::ddbc_instruction(),
        ddbc::ddbc_average_demand_rate_forecast_element(),
        ddbc::ddbc_average_demand_rate_forecast(),
    ]
}

/// `StatusHolder` of the target: one field of the union `ResourceStatus`.
fn status_holder() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        pydantic_base_model("StatusHolder")
            .field("status", plan::resource_status(), Field::required())
            .build()
    })
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut all: Vec<&Arc<ModelClass>> = model_classes().to_vec();
        all.push(plan::energy_management_plan());
        all.push(status_holder());
        Registry::new(&all)
    })
}

/// The calls of the cases of this file that the replay does not compare: the strict JSON
/// calls with a `PEBCInstruction`, and errors whose input holds the instruction dicts that
/// `accept_resource_id` changed in Python.
const SKIPS: &[Skip] = &[
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "full UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "full Berlin json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "id None UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "id int UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "id bool UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "generated_at None UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "generated_at timestamp UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "valid_from None UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "valid_from timestamp UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "valid_until None UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "valid_until timestamp UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "comment None UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "comment int UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "comment bool UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "id missing UTC python",
        reason: common::INPUT_CHANGED,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "generated_at missing UTC python",
        reason: common::INPUT_CHANGED,
    },
    Skip {
        case: "emplan/plan/energy_management_plan/validate",
        label: "generated_at missing Berlin python",
        reason: common::INPUT_CHANGED,
    },
];

#[test]
fn energy_management_plan_validate() -> Result<(), Error> {
    common::replay_validate(
        "emplan/plan/energy_management_plan/validate",
        registry(),
        SKIPS,
    )
}

#[test]
fn dump() -> Result<(), Error> {
    common::replay_dump("emplan/plan/dump", registry(), SKIPS)
}

#[test]
fn describe() -> Result<(), Error> {
    common::replay_describe("emplan/plan/describe", registry(), &|_| &[], &[])
}

#[test]
fn validate_status() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("emplan/plan/validate_status")?.calls {
        let data = call.arg("data")?;
        let kind = call.arg("kind")?.as_str()?;
        let result = common::in_process(call, || {
            if kind == "json" {
                return model::model_validate_json(
                    status_holder(),
                    data.as_str().unwrap_or_default(),
                    None,
                );
            }
            let status = common::decode(data, &registry().0).expect("a Rust form");
            let input = Value::Dict(Dict::from_str_pairs(vec![("status".to_owned(), status)]));
            model::model_validate(status_holder(), &input, (kind == "strict").then_some(true))
        })?;
        let outcome = common::in_process(call, || common::validation_outcome(result))?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// What `plan_method` of the target records of a result or an exception.
fn result_entry(result: Result<Value, PyError>) -> (&'static str, Golden) {
    match result {
        Ok(value) => ("result", common::encode(&value)),
        Err(error) => (
            "raised",
            Golden::List(vec![
                Golden::Str(error.class.to_owned()),
                Golden::Str(error.message),
            ]),
        ),
    }
}

/// `now` of a method: `None` or a date-time.
fn now_arg(value: &Value) -> Option<&eos_time::datetime::DateTime> {
    objects::as_datetime(value)
}

/// Calls `method` of the plan with `args`, as the target does.
fn call_method(plan_value: &mut Value, method: &str, args: Vec<Value>) -> Result<Value, PyError> {
    let mut args = args.into_iter();
    let mut arg = || args.next().unwrap_or(Value::None);
    match method {
        "add_instruction" => plan::add_instruction(plan_value, arg()).map(|()| Value::None),
        "clear" => plan::clear(plan_value).map(|()| Value::None),
        "_update_time_range" => plan::update_time_range(plan_value).map(|()| Value::None),
        "get_resources" => plan::get_resources(plan_value).map(Value::List),
        "get_active_instructions" => {
            let now = arg();
            plan::get_active_instructions(plan_value, now_arg(&now)).map(Value::List)
        }
        "get_next_instruction" => {
            let now = arg();
            plan::get_next_instruction(plan_value, now_arg(&now))
                .map(|next| next.unwrap_or(Value::None))
        }
        "get_instructions_for_resource" => {
            plan::get_instructions_for_resource(plan_value, &arg()).map(Value::List)
        }
        other => panic!("no method {other}"),
    }
}

fn state(plan_value: &Value) -> Golden {
    let Value::Model(instance) = plan_value else {
        panic!("no plan");
    };
    let field = |name: &str| common::encode(&getattr(instance, name).expect("a field"));
    Golden::map([
        ("valid_from", field("valid_from")),
        ("valid_until", field("valid_until")),
        ("instructions", field("instructions")),
    ])
}

/// The plan of a call of `constructed_plan_method`: `model_construct(**data)`.
fn constructed(data: Value) -> Value {
    let Value::Dict(dict) = data else {
        panic!("a dict");
    };
    let values = dict
        .into_pairs()
        .into_iter()
        .map(|(key, value)| (key.str(), value))
        .collect();
    model::model_construct(plan::energy_management_plan(), values)
}

/// `plan_method` (on the validated plan) or `constructed_plan_method` (on
/// `model_construct`) of a call.
fn plan_method_outcome(call: &Call, construct: bool) -> Result<Golden, Error> {
    let data = common::decode(call.arg("data")?, &registry().0).expect("a Rust form");
    let method = call.arg("method")?.as_str()?;
    let args = call
        .arg("args")?
        .as_list()?
        .iter()
        .map(|arg| common::decode(arg, &registry().0).expect("a Rust form"))
        .collect::<Vec<_>>();
    common::in_process(call, || {
        let mut plan_value = if construct {
            constructed(data)
        } else {
            model::model_validate(plan::energy_management_plan(), &data, None)
                .unwrap_or_else(|e| panic!("{:?}: {e}", call.label))
        };
        let (key, value) = result_entry(call_method(&mut plan_value, method, args));
        Golden::map([(key, value), ("state", state(&plan_value))])
    })
}

#[test]
fn plan_method() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("emplan/plan/plan_method")?.calls {
        report.add(call.compare_result(plan_method_outcome(call, false)?));
    }
    report.finish();
    Ok(())
}

#[test]
fn constructed_plan_method() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("emplan/plan/constructed_plan_method")?.calls {
        report.add(call.compare_result(plan_method_outcome(call, true)?));
    }
    report.finish();
    Ok(())
}

/// Inputs deeper than the stack of a thread of 2 MiB end the replay with an error, not an
/// overflow of the stack: nested JSON arrays as an instruction of a plan and as the
/// `resource_id` of an instruction (the JSON parser refuses them).
#[test]
fn deep_inputs_do_not_end_the_process() {
    let worker = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let deep = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
            let plan_text = format!(
                r#"{{"id": "p", "generated_at": "2024-06-15T00:00:00Z", "instructions": [{}]}}"#,
                deep(100_000)
            );
            let plan_result =
                model::model_validate_json(plan::energy_management_plan(), &plan_text, None);
            let instruction_text = format!(
                r#"{{"resource_id": {}, "execution_time": "2024-06-15T00:00:00Z", "operation_mode_id": "heat", "operation_mode_factor": 0.5}}"#,
                deep(100_000)
            );
            let json_result = eos_emplan::emplan::ids::with_counted_uuids(|| {
                model::model_validate_json(ombc::ombc_instruction(), &instruction_text, None)
            });
            (plan_result.is_err(), json_result.is_err())
        })
        .expect("a thread");
    let outcome = worker.join().expect("no overflow of the stack");
    assert_eq!(outcome, (true, true));
}

/// Drops a value without recursion: `eos-pydantic` drops a `Value` recursively.
fn dismantle(value: Value) {
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Value::List(items) | Value::Tuple(items) => stack.extend(items),
            Value::Set(items) | Value::FrozenSet(items) => stack.extend(items),
            Value::Dict(dict) => {
                for (key, item) in dict.into_pairs() {
                    stack.push(key);
                    stack.push(item);
                }
            }
            _ => {}
        }
    }
}

/// `OMBCInstruction.model_validate` with `resource_id` nested `depth` times by `wrap`, on a
/// thread with a stack of `mib` MiB: the length of the id, or the class and message of the
/// exception.
fn deep_resource_id(
    depth: usize,
    wrap: fn(Value) -> Value,
    mib: usize,
) -> Result<usize, (String, String)> {
    let worker = std::thread::Builder::new()
        .stack_size(mib * 1024 * 1024)
        .spawn(move || {
            let mut nested = Value::from("x");
            for _ in 0..depth {
                nested = wrap(nested);
            }
            let input = Value::Dict(Dict::from_str_pairs(vec![
                ("resource_id".to_owned(), nested),
                (
                    "execution_time".to_owned(),
                    Value::from("2024-06-15T00:00:00Z"),
                ),
                ("operation_mode_id".to_owned(), Value::from("heat")),
                ("operation_mode_factor".to_owned(), Value::Float(0.5)),
            ]));
            let result = eos_emplan::emplan::ids::with_counted_uuids(|| {
                model::model_validate(ombc::ombc_instruction(), &input, None)
            });
            dismantle(input);
            match result {
                Ok(Value::Model(instance)) => match instance.get("id") {
                    Some(Value::Str(id)) => Ok(id.chars().count()),
                    other => panic!("an id: {other:?}"),
                },
                Ok(other) => panic!("an instance: {other:?}"),
                Err(model::Error::Raised(error)) => Err((error.class, error.message)),
                Err(error) => panic!("no ValidationError: {error}"),
            }
        })
        .expect("a thread");
    worker.join().expect("no overflow of the stack")
}

fn dict(value: Value) -> Value {
    Value::Dict(Dict::from_str_pairs(vec![("a".to_owned(), value)]))
}

fn frozenset(value: Value) -> Value {
    Value::FrozenSet(py_set(vec![value]))
}

/// A `resource_id` of 4,000 dicts on a thread of 2 MiB, as Python writes it. (The port
/// writes it without recursion, but `eos-pydantic` clones the input of a before validator
/// recursively (`Input::to_value`) and drops a `Value` recursively: 5,000 dicts overflow
/// the stack of 2 MiB there.)
#[test]
fn deep_resource_id_does_not_end_the_process() {
    assert_eq!(deep_resource_id(4_000, dict, 2), Ok(7 * 4_000 + 3 + 37));
}

/// `str()` of a deep `resource_id` raises Python's `RecursionError` where CPython 3.13.13
/// does, measured in `OMBCInstruction.model_validate`: 9,994 dicts are written, 9,995 are
/// not; 4,997 frozensets, which count twice, are written, 4,998 are not. Python's id of
/// 6,000 dicts has 42,040 characters. On a thread of 64 MiB, for the recursive clone and
/// drop of the input in `eos-pydantic`.
#[test]
fn deep_resource_id_raises_recursion_error_where_python_does() {
    let recursion = Err((
        "RecursionError".to_owned(),
        "maximum recursion depth exceeded while getting the repr of an object".to_owned(),
    ));
    assert_eq!(deep_resource_id(6_000, dict, 64), Ok(42_040));
    assert_eq!(deep_resource_id(9_994, dict, 64), Ok(7 * 9_994 + 3 + 37));
    assert_eq!(deep_resource_id(9_995, dict, 64), recursion);
    assert!(deep_resource_id(4_997, frozenset, 64).is_ok());
    assert_eq!(deep_resource_id(4_998, frozenset, 64), recursion);
}
