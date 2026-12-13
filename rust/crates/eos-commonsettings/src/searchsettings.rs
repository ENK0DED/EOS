//! `optimization/searchsettings.py`: `SearchEffort` and `SearchCommonSettings`.

use std::sync::{Arc, OnceLock};

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::{Dict, EnumClass, Value};

use crate::configabc::{config_scope, settings_model, str_enum};
use crate::emsettings::member_values;

/// The module of the classes.
pub const MODULE: &str = "akkudoktoreos.optimization.searchsettings";

/// `class SearchEffort(StrEnum)`.
#[must_use]
pub fn search_effort() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| str_enum("SearchEffort", &["LOW", "NORMAL", "HIGH"]))
}

/// `json_schema_extra` with `x-scope` `[str(ConfigScope.OHMRAKEL42)]`, a description and
/// examples.
fn scoped_extra(description: &str, examples: Vec<Value>) -> Value {
    let scope = config_scope().member("OHMRAKEL42");
    Value::Dict(Dict::from_str_pairs(vec![
        (
            "x-scope".to_owned(),
            Value::List(vec![Value::from(scope.str())]),
        ),
        ("description".to_owned(), Value::from(description)),
        ("examples".to_owned(), Value::List(examples)),
    ]))
}

/// `class SearchCommonSettings(SettingsBaseModel)`.
#[must_use]
pub fn search_common_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let efforts = member_values(search_effort());
        settings_model(
            "SearchCommonSettings",
            MODULE,
            "Effort limits of the device by device search.",
        )
        .field(
            "time_budget_seconds",
            Type::optional(Type::Float),
            Field::default(Value::None)
                .gt(0)
                .allow_inf_nan(false)
                .json_schema_extra(scoped_extra(
                    "Time after which the optimizer stops starting new search moves [s]. A move \
                     in progress finishes, and the planner may still try a bounded heat \
                     fallback for sources with no heat scheduled. The result is never worse \
                     than the start plan. None means no time limit.",
                    vec![Value::None, Value::Float(30.0)],
                )),
        )
        .field(
            "effort",
            Type::Enum(Arc::clone(search_effort())),
            Field::default(search_effort().member("NORMAL")).json_schema_extra(scoped_extra(
                &format!(
                    "Search effort [{}]. Sets the resolution of the state grid and the number \
                     of passes over the devices.",
                    efforts.join(" | ")
                ),
                vec![Value::from("NORMAL"), Value::from("LOW")],
            )),
        )
        .build()
    })
}
