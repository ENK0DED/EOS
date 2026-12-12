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
use eos_pydantic::value::{Dict, Value};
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

fn plan_method_outcome(call: &Call) -> Result<Golden, Error> {
    let data = common::decode(call.arg("data")?, &registry().0).expect("a Rust form");
    let method = call.arg("method")?.as_str()?;
    let args = call
        .arg("args")?
        .as_list()?
        .iter()
        .map(|arg| common::decode(arg, &registry().0).expect("a Rust form"))
        .collect::<Vec<_>>();
    common::in_process(call, || {
        let mut plan_value = model::model_validate(plan::energy_management_plan(), &data, None)
            .unwrap_or_else(|e| panic!("{:?}: {e}", call.label));
        let (key, value) = result_entry(call_method(&mut plan_value, method, args));
        Golden::map([(key, value), ("state", state(&plan_value))])
    })
}

#[test]
fn plan_method() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("emplan/plan/plan_method")?.calls {
        report.add(call.compare_result(plan_method_outcome(call)?));
    }
    report.finish();
    Ok(())
}

/// Deep inputs end in an error or a value on a thread with a stack of 2 MiB, not in an
/// overflow of the stack: nested JSON arrays as an instruction of a plan and as the
/// `resource_id` of an instruction (the JSON parser refuses them), and a nested list of
/// 2,000 levels as a `resource_id` given as Python value, whose `str()` makes the id.
/// (`eos-pydantic` drops a `Value` recursively, so a test cannot build a much deeper one.)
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
            let mut nested = Value::from("x");
            for _ in 0..2_000 {
                nested = Value::List(vec![nested]);
            }
            let input = Value::Dict(Dict::from_str_pairs(vec![
                ("resource_id".to_owned(), nested),
                ("execution_time".to_owned(), Value::from("2024-06-15T00:00:00Z")),
                ("operation_mode_id".to_owned(), Value::from("heat")),
                ("operation_mode_factor".to_owned(), Value::Float(0.5)),
            ]));
            let python_result = eos_emplan::emplan::ids::with_counted_uuids(|| {
                model::model_validate(ombc::ombc_instruction(), &input, None)
            });
            (plan_result.is_err(), json_result.is_err(), python_result.is_ok())
        })
        .expect("a thread");
    let outcome = worker.join().expect("no overflow of the stack");
    assert_eq!(outcome, (true, true, true));
}
