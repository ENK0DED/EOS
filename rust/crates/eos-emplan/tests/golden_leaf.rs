//! Replays the golden cases of `parity/targets/emplanleaf.py`: the enums and the leaf value
//! models of `core/emplan.py`.

mod common;

use std::sync::{Arc, OnceLock};

use common::{Registry, Skip};
use eos_emplan::emplan::values;
use eos_parity::Error;
use eos_pydantic::schema::ModelClass;

/// The leaf models, in the order of the module.
fn classes() -> [&'static Arc<ModelClass>; 14] {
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
    REGISTRY.get_or_init(|| Registry::new(&classes()))
}

// WAITING: eos-pydantic: in JSON a key of the field that lost to the alias is extra.
const BOTH_KEYS_JSON: &str = "eos-pydantic takes a JSON key that names a field but lost to a \
     key of higher priority (`from_` beside `from`, `populate_by_name`) as used, pydantic-core \
     reports it as `extra_forbidden` (model.rs, `json_found`)";

/// The calls of the cases of this file that the replay does not compare.
const SKIPS: &[Skip] = &[
    Skip {
        case: "emplan/leaf/transition/validate",
        label: "from_ None UTC json",
        reason: BOTH_KEYS_JSON,
    },
    Skip {
        case: "emplan/leaf/transition/validate",
        label: "from_ None UTC json_strict",
        reason: BOTH_KEYS_JSON,
    },
    Skip {
        case: "emplan/leaf/transition/validate",
        label: "from_ int UTC json",
        reason: BOTH_KEYS_JSON,
    },
    Skip {
        case: "emplan/leaf/transition/validate",
        label: "from_ int UTC json_strict",
        reason: BOTH_KEYS_JSON,
    },
    Skip {
        case: "emplan/leaf/transition/validate",
        label: "from_ bool UTC json",
        reason: BOTH_KEYS_JSON,
    },
    Skip {
        case: "emplan/leaf/transition/validate",
        label: "from_ bool UTC json_strict",
        reason: BOTH_KEYS_JSON,
    },
    Skip {
        case: "emplan/leaf/transition/validate",
        label: "input alias and field name UTC json",
        reason: BOTH_KEYS_JSON,
    },
];

/// The validate case of every leaf model.
const VALIDATE: [&str; 14] = [
    "emplan/leaf/power_value/validate",
    "emplan/leaf/power_forecast_value/validate",
    "emplan/leaf/power_range/validate",
    "emplan/leaf/number_range/validate",
    "emplan/leaf/power_measurement/validate",
    "emplan/leaf/energy_measurement/validate",
    "emplan/leaf/role/validate",
    "emplan/leaf/reception_status/validate",
    "emplan/leaf/transition/validate",
    "emplan/leaf/timer/validate",
    "emplan/leaf/instruction_status_update/validate",
    "emplan/leaf/resource_manager_details/validate",
    "emplan/leaf/power_forecast_element/validate",
    "emplan/leaf/power_forecast/validate",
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
    power_value_validate => 0,
    power_forecast_value_validate => 1,
    power_range_validate => 2,
    number_range_validate => 3,
    power_measurement_validate => 4,
    energy_measurement_validate => 5,
    role_validate => 6,
    reception_status_validate => 7,
    transition_validate => 8,
    timer_validate => 9,
    instruction_status_update_validate => 10,
    resource_manager_details_validate => 11,
    power_forecast_element_validate => 12,
    power_forecast_validate => 13,
);

#[test]
fn dump() -> Result<(), Error> {
    common::replay_dump("emplan/leaf/dump", registry(), SKIPS)
}

#[test]
fn describe() -> Result<(), Error> {
    common::replay_describe("emplan/leaf/describe", registry(), &|_| &[], &[])
}

#[test]
fn enum_members() -> Result<(), Error> {
    common::replay_enum_members("emplan/leaf/enum_members")
}
