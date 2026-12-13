//! Replays the golden cases of `parity/targets/emplancontrol.py`: `BaseInstruction` and the
//! classes of the five control types of `core/emplan.py`.

mod common;

use std::sync::{Arc, OnceLock};

use common::pt::Registry as PtRegistry;
use common::{Raised, Registry, Skip, TextDifference};
use eos_coremodel::pydantic::getattr;
use eos_emplan::emplan::{ddbc, frbc, instruction, ombc, pebc, ppbc, values};
use eos_parity::{Call, Case, Error, Report, Value as Golden, compare_identical};
use eos_pydantic::model;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::value::{Int, Value};
use eos_pydantic_time::objects;
use eos_time::context::with_context;
use eos_time::timedelta::Num;
use num_bigint::BigInt;

/// The classes of the control types in the order of the module, after `BaseInstruction`.
fn classes() -> [&'static Arc<ModelClass>; 48] {
    [
        instruction::base_instruction(),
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

/// The leaf models, which the instances of the inputs hold.
fn leaf_classes() -> [&'static Arc<ModelClass>; 14] {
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
    ]
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut all: Vec<&Arc<ModelClass>> = classes().to_vec();
        all.extend(leaf_classes());
        Registry::new(&all)
    })
}

// WAITING: eos-pydantic: an instance of a subclass where its base class is declared.
const SUBCLASS_INSTANCE: &str = "pydantic returns an instance of a subclass (the `...Description` \
     of a `...Definition`) as it is, eos-pydantic has no class inheritance and refuses it";

/// The calls of the cases of this file that the replay does not compare.
const SKIPS: &[Skip] = &[
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "minimal UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "minimal Berlin json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "full UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "full Berlin json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "id None UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "id int UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "id bool UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "execution_time None UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "execution_time timestamp UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "abnormal_condition None UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "type None UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "type int UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "power_constraints_id None UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "power_constraints_id int UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "power_constraints_id bool UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/pebc_instruction/validate",
        label: "power_envelopes None UTC json_strict",
        reason: common::STRICT_JSON_AFTER_BEFORE,
    },
    Skip {
        case: "emplan/control/ombc_system_definition/validate",
        label: "input description instance UTC python",
        reason: SUBCLASS_INSTANCE,
    },
    Skip {
        case: "emplan/control/frbc_actuator_definition/validate",
        label: "input description instance UTC python",
        reason: SUBCLASS_INSTANCE,
    },
    Skip {
        case: "emplan/control/frbc_storage_definition/validate",
        label: "input description instance UTC python",
        reason: SUBCLASS_INSTANCE,
    },
    Skip {
        case: "emplan/control/ddbc_actuator_definition/validate",
        label: "input description instance UTC python",
        reason: SUBCLASS_INSTANCE,
    },
    Skip {
        case: "emplan/control/base_instruction/validate",
        label: "subclass instance python",
        reason: SUBCLASS_INSTANCE_OF_BASE,
    },
];

// WAITING: eos-pydantic: an instance of a subclass where its base class is declared.
const SUBCLASS_INSTANCE_OF_BASE: &str = "pydantic returns a valid `OMBCInstruction` as it is from      `BaseInstruction.model_validate`, eos-pydantic does not know it for an instance of      `BaseInstruction` and runs `accept_resource_id` on it: AttributeError \"'OMBCInstruction'      object has no attribute 'pop'\"";

/// `Meta::text()` of `eos-pydantic` writes `allow_inf_nan` as pydantic's general metadata.
//
// WAITING: eos-pydantic: the `repr` of `AllowInfNan` in `FieldInfo.metadata`.
const DIFFERENCES: &[TextDifference] = &[TextDifference {
    model: "FRBCInstruction",
    field: "peak_shaving_threshold_w",
    rust: "_PydanticGeneralMetadata(allow_inf_nan=False)",
    python: "AllowInfNan(allow_inf_nan=False)",
}];

/// The validate case of every class of the control types.
const VALIDATE: [&str; 47] = [
    "emplan/control/pebc_allowed_limit_range/validate",
    "emplan/control/pebc_power_constraints/validate",
    "emplan/control/pebc_energy_constraints/validate",
    "emplan/control/pebc_power_envelope_element/validate",
    "emplan/control/pebc_power_envelope/validate",
    "emplan/control/pebc_instruction/validate",
    "emplan/control/ppbc_power_sequence_element/validate",
    "emplan/control/ppbc_power_sequence/validate",
    "emplan/control/ppbc_power_sequence_container/validate",
    "emplan/control/ppbc_power_profile_definition/validate",
    "emplan/control/ppbc_power_sequence_container_status/validate",
    "emplan/control/ppbc_power_profile_status/validate",
    "emplan/control/ppbc_schedule_instruction/validate",
    "emplan/control/ppbc_start_interruption_instruction/validate",
    "emplan/control/ppbc_end_interruption_instruction/validate",
    "emplan/control/ombc_operation_mode/validate",
    "emplan/control/ombc_status/validate",
    "emplan/control/ombc_timer_status/validate",
    "emplan/control/ombc_system_definition/validate",
    "emplan/control/ombc_system_description/validate",
    "emplan/control/ombc_instruction/validate",
    "emplan/control/frbc_operation_mode_element/validate",
    "emplan/control/frbc_operation_mode/validate",
    "emplan/control/frbc_actuator_status/validate",
    "emplan/control/frbc_actuator_definition/validate",
    "emplan/control/frbc_actuator_description/validate",
    "emplan/control/frbc_energy_status/validate",
    "emplan/control/frbc_storage_status/validate",
    "emplan/control/frbc_timer_status/validate",
    "emplan/control/frbc_leakage_behaviour_element/validate",
    "emplan/control/frbc_leakage_behaviour/validate",
    "emplan/control/frbc_usage_forecast_element/validate",
    "emplan/control/frbc_usage_forecast/validate",
    "emplan/control/frbc_fill_level_target_profile_element/validate",
    "emplan/control/frbc_fill_level_target_profile/validate",
    "emplan/control/frbc_storage_definition/validate",
    "emplan/control/frbc_storage_description/validate",
    "emplan/control/frbc_instruction/validate",
    "emplan/control/frbc_system_description/validate",
    "emplan/control/ddbc_operation_mode/validate",
    "emplan/control/ddbc_actuator_status/validate",
    "emplan/control/ddbc_actuator_definition/validate",
    "emplan/control/ddbc_actuator_description/validate",
    "emplan/control/ddbc_system_description/validate",
    "emplan/control/ddbc_instruction/validate",
    "emplan/control/ddbc_average_demand_rate_forecast_element/validate",
    "emplan/control/ddbc_average_demand_rate_forecast/validate",
];

macro_rules! validate_tests {
    ($($test:ident => $index:expr),* $(,)?) => {
        $(
            #[test]
            fn $test() -> Result<(), Error> {
                common::replay_validate(VALIDATE[$index], registry(), SKIPS)
            }
        )*
    };
}

validate_tests!(
    pebc_allowed_limit_range_validate => 0,
    pebc_power_constraints_validate => 1,
    pebc_energy_constraints_validate => 2,
    pebc_power_envelope_element_validate => 3,
    pebc_power_envelope_validate => 4,
    pebc_instruction_validate => 5,
    ppbc_power_sequence_element_validate => 6,
    ppbc_power_sequence_validate => 7,
    ppbc_power_sequence_container_validate => 8,
    ppbc_power_profile_definition_validate => 9,
    ppbc_power_sequence_container_status_validate => 10,
    ppbc_power_profile_status_validate => 11,
    ppbc_schedule_instruction_validate => 12,
    ppbc_start_interruption_instruction_validate => 13,
    ppbc_end_interruption_instruction_validate => 14,
    ombc_operation_mode_validate => 15,
    ombc_status_validate => 16,
    ombc_timer_status_validate => 17,
    ombc_system_definition_validate => 18,
    ombc_system_description_validate => 19,
    ombc_instruction_validate => 20,
    frbc_operation_mode_element_validate => 21,
    frbc_operation_mode_validate => 22,
    frbc_actuator_status_validate => 23,
    frbc_actuator_definition_validate => 24,
    frbc_actuator_description_validate => 25,
    frbc_energy_status_validate => 26,
    frbc_storage_status_validate => 27,
    frbc_timer_status_validate => 28,
    frbc_leakage_behaviour_element_validate => 29,
    frbc_leakage_behaviour_validate => 30,
    frbc_usage_forecast_element_validate => 31,
    frbc_usage_forecast_validate => 32,
    frbc_fill_level_target_profile_element_validate => 33,
    frbc_fill_level_target_profile_validate => 34,
    frbc_storage_definition_validate => 35,
    frbc_storage_description_validate => 36,
    frbc_instruction_validate => 37,
    frbc_system_description_validate => 38,
    ddbc_operation_mode_validate => 39,
    ddbc_actuator_status_validate => 40,
    ddbc_actuator_definition_validate => 41,
    ddbc_actuator_description_validate => 42,
    ddbc_system_description_validate => 43,
    ddbc_instruction_validate => 44,
    ddbc_average_demand_rate_forecast_element_validate => 45,
    ddbc_average_demand_rate_forecast_validate => 46,
);

#[test]
fn dump() -> Result<(), Error> {
    common::replay_dump("emplan/control/dump", registry(), SKIPS)
}

#[test]
fn describe() -> Result<(), Error> {
    common::replay_describe(
        "emplan/control/describe",
        registry(),
        &|model| {
            if model == "BaseInstruction" {
                &["duration"]
            } else {
                &[]
            }
        },
        DIFFERENCES,
    )
}

/// The validation of a case of `validate` on `BaseInstruction`: the abstract class refuses
/// the instance after a successful validation.
fn abstract_validate(
    class: &Arc<ModelClass>,
    data: &Golden,
    kind: &str,
    registry: &PtRegistry,
) -> common::ValidateResult {
    common::plain_validate(class, data, kind, registry).map(instruction::refuse_abstract)
}

#[test]
fn base_instruction_validate() -> Result<(), Error> {
    common::replay_validate_with(
        "emplan/control/base_instruction/validate",
        registry(),
        SKIPS,
        &abstract_validate,
    )
}

/// The model instance a call validates from its `data`, in the process of the call.
fn validated(call: &Call) -> Result<Value, Error> {
    let class = registry().model(call.arg("model")?.as_str()?);
    let data = common::decode(call.arg("data")?, &registry().0).expect("a Rust form");
    common::in_process(call, || model::model_validate(class, &data, None))?
        .map_err(|e| panic!("{:?}: {e}", call.label))
}

/// `_signature` of a pendulum `Duration` as a dict, else None.
fn signature(value: &Value) -> Golden {
    let num = |num: &Num| match num {
        Num::Int(int) => Golden::from(*int),
        Num::Float(float) => Golden::Float(*float),
    };
    match objects::as_duration(value).and_then(|duration| duration.signature.as_ref()) {
        Some(units) => Golden::map([
            ("years", Golden::from(units.years)),
            ("months", Golden::from(units.months)),
            ("weeks", num(&units.weeks)),
            ("days", num(&units.days)),
            ("hours", num(&units.hours)),
            ("minutes", num(&units.minutes)),
            ("seconds", num(&units.seconds)),
            ("microseconds", num(&units.microseconds)),
        ]),
        None => Golden::Null,
    }
}

#[test]
fn duration() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("emplan/control/instruction/duration")?.calls {
        let instance = validated(call)?;
        let outcome = instruction::duration(&instance)
            .map(|duration| {
                let duration = duration.unwrap_or(Value::None);
                Golden::map([
                    ("duration", common::encode(&duration)),
                    ("signature", signature(&duration)),
                ])
            })
            .map_err(Raised::from);
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn constructed_duration() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("emplan/control/instruction/constructed_duration")?.calls {
        let class = registry().model(call.arg("model")?.as_str()?);
        let Value::Dict(data) =
            common::decode(call.arg("data")?, &registry().0).expect("a Rust form")
        else {
            panic!("a dict");
        };
        let values = data
            .into_pairs()
            .into_iter()
            .map(|(key, value)| (key.str(), value))
            .collect();
        let instance = instruction::construct(class, values).expect("a concrete class");
        let outcome = instruction::duration(&instance)
            .map(|duration| common::encode(&duration.unwrap_or(Value::None)))
            .map_err(Raised::from);
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn validate_input_after() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("emplan/control/instruction/validate_input_after")?.calls {
        let class = registry().model(call.arg("model")?.as_str()?);
        let data = call.arg("data")?;
        let input = common::decode(data, &registry().0).expect("a Rust form");
        let result = common::in_process(call, || model::model_validate(class, &input, None))?;
        let outcome = common::in_process(call, || common::validation_outcome(result))?
            .unwrap_or_else(|e| panic!("{:?}: {e}", call.label));
        for (key, value) in outcome.as_map()?.iter() {
            report.add(call.compare_result_entry(key, value.clone()));
        }
        // The port leaves the input as it was: compared where Python did too.
        let after = call.result().expect("a result").get("input_after")?;
        if compare_identical("input", after, data).is_ok() {
            report.add(call.compare_result_entry("input_after", common::encode(&input)));
        } else {
            call.skip_result_entry("input_after", common::INPUT_CHANGED);
        }
    }
    report.finish();
    Ok(())
}

/// Whether `text` has the form of `str(uuid.uuid4())`.
fn is_uuid4(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            14 => *byte == b'4',
            19 => matches!(byte, b'8' | b'9' | b'a' | b'b'),
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(byte),
        })
}

#[test]
fn real_uuid() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("emplan/control/instruction/real_uuid")?.calls {
        let class = registry().model(call.arg("model")?.as_str()?);
        let data = common::decode(call.arg("data")?, &registry().0).expect("a Rust form");
        // Outside `with_counted_uuids`: the system `uuid4` of `eos-coremodel`.
        let context = common::pt::context(call)?;
        let instance = with_context(context, || model::model_validate(class, &data, None))
            .unwrap_or_else(|e| panic!("{:?}: {e}", call.label));
        let Value::Model(instance) = &instance else {
            panic!("{:?}: no model instance", call.label);
        };
        let id = instance.get("id").map(Value::str).unwrap_or_default();
        let (prefix, tail) = id.rsplit_once('@').unwrap_or(("", id.as_str()));
        let resource_id = getattr(instance, "resource_id").expect("the computed field");
        report.add(call.compare_result(Golden::map([
            ("prefix", Golden::Str(prefix.to_owned())),
            ("resource_id", common::encode(&resource_id)),
            ("uuid4", Golden::Bool(is_uuid4(tail))),
        ])));
    }
    report.finish();
    Ok(())
}

// WAITING: eos-pydantic: assigning a computed field raises the `AttributeError` of a
// property without a setter before any validator runs.
const COMPUTED_ASSIGNMENT: &str = "Python raises AttributeError \"property 'resource_id' of \
     'OMBCInstruction' object has no setter\" and asks for no UUID; eos-pydantic's setattr \
     runs the model validators (accept_resource_id asks for a UUID) and gives a \
     ValidationError (no_such_attribute), so the next id is the second UUID";

/// The entries of one step of `resource_id_steps`, in the process of its call.
fn resource_id_step(index: usize, step: &Golden) -> Result<Vec<(String, Golden)>, Error> {
    let step = step.as_list()?;
    let class = registry().model(step[1].as_str()?);
    let mut data = common::decode(&step[2], &registry().0).expect("a Rust form");
    let big = if step[0].as_str()? == "validate" {
        step.get(3)
    } else {
        None
    };
    if let (Some(big), Value::Dict(dict)) = (big, &mut data) {
        let big = big.as_list()?;
        let exponent = u32::try_from(big[1].as_i64()?).expect("an exponent");
        let int = Value::Int(Int::from_big(
            BigInt::from(big[0].as_i64()?) * BigInt::from(10).pow(exponent),
        ));
        let resource_id = if big[2].is_null() {
            int
        } else {
            let Value::List(mut before) =
                common::decode(&big[2], &registry().0).expect("a Rust form")
            else {
                panic!("a list");
            };
            before.insert(0, int);
            Value::List(before)
        };
        dict.insert(Value::from("resource_id"), resource_id);
    }
    let mut result = model::model_validate(class, &data, None);
    if step[0].as_str()? == "setattr"
        && let Ok(instance) = &mut result
    {
        let value = common::decode(&step[4], &registry().0).expect("a Rust form");
        if let Err(error) = model::setattr(instance, step[3].as_str()?, value) {
            result = Err(error);
        }
    }
    Ok(match common::validation_outcome(result) {
        Ok(Golden::Map(outcome)) => match (outcome.get("ok"), outcome.get("error")) {
            (Some(ok), _) => vec![(format!("{index} ok"), ok.clone())],
            (_, Some(error)) => vec![
                (format!("{index} error"), error.clone()),
                (format!("{index} lines"), without_inputs(error)?),
            ],
            _ => unreachable!("an outcome is ok or error"),
        },
        Ok(other) => panic!("no outcome: {other:?}"),
        Err(raised) => vec![(
            format!("{index} raised"),
            Golden::List(vec![
                Golden::from(raised.class),
                Golden::from(raised.message),
            ]),
        )],
    })
}

/// The line errors of an `error_outcome` without their `input`.
fn without_inputs(error: &Golden) -> Result<Golden, Error> {
    let lines = error.as_map()?.get("errors").expect("errors").as_list()?;
    let mut out = vec![lines[0].clone()];
    for line in &lines[1..] {
        out.push(Golden::map(
            line.as_map()?
                .iter()
                .filter(|(key, _)| key.as_str() != "input")
                .map(|(key, value)| (key.clone(), value.clone())),
        ));
    }
    Ok(Golden::List(out))
}

#[test]
fn resource_id_steps() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("emplan/control/instruction/resource_id_steps")?.calls {
        if call.label == "setattr resource_id" {
            call.skip(COMPUTED_ASSIGNMENT);
            continue;
        }
        let steps = call.arg("steps")?.as_list()?;
        let entries = common::in_process(call, || {
            let mut entries = Vec::new();
            for (index, step) in steps.iter().enumerate() {
                entries.extend(resource_id_step(index, step)?);
            }
            Ok::<_, Error>(entries)
        })??;
        for (key, value) in entries {
            if key.ends_with(" error") {
                // The input of Python's error is the dict without `resource_id`; its line
                // errors without the input are compared in `"i lines"`.
                call.skip_result_entry(&key, common::INPUT_CHANGED);
            } else {
                report.add(call.compare_result_entry(&key, value));
            }
        }
    }
    report.finish();
    Ok(())
}
