//! `devices/settings/gridsettings.py`: the limits of the grid connection point.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::common::{settings_base, str_dict, x_scope};

/// `gridsettings.py:GridConnectionSettings`.
#[must_use]
pub fn grid_connection_settings() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_grid_connection_settings))
}

/// Declares the class of [`grid_connection_settings`], once per process.
fn build_grid_connection_settings() -> Arc<ModelClass> {
    let extra = |description: &str, examples: Value| {
        str_dict(vec![
            ("x-scope", x_scope()),
            ("description", Value::from(description)),
            ("examples", examples),
        ])
    };
    settings_base("GridConnectionSettings")
        .field(
            "import_limit_w",
            Type::optional(Type::Float),
            Field::default(Value::None)
                .gt(0)
                .allow_inf_nan(false)
                .json_schema_extra(extra(
                    "Maximum power drawn from the grid [W], for example a fuse or a peak limit. \
                     The optimizer prices every kWh above it with \
                     'import_limit_penalty_eur_per_kwh'. The limit is not hard: a missed \
                     vehicle target or another penalty that weighs more per kWh can outweigh \
                     this price; raise it to keep the limit. None means no limit.",
                    Value::List(vec![Value::None, Value::from(11000)]),
                )),
        )
        .field(
            "export_limit_w",
            Type::optional(Type::Float),
            Field::default(Value::None)
                .gt(0)
                .allow_inf_nan(false)
                .json_schema_extra(extra(
                    "Maximum power fed into the grid [W], for example a network operator limit. \
                     Surplus above it is curtailed and counts as a loss. None means no limit.",
                    Value::List(vec![Value::None, Value::from(7000)]),
                )),
        )
        .field(
            "import_limit_penalty_eur_per_kwh",
            Type::Float,
            Field::default(10.0)
                .ge(0)
                .allow_inf_nan(false)
                .json_schema_extra(extra(
                    "Price of exceeding the import limit [EUR/kWh]. The default of 10 EUR/kWh \
                     lies above the highest price of the European intraday markets (9.99 \
                     EUR/kWh), so no price difference can pay for an excess. Penalties such \
                     as a missed vehicle target can still outweigh it.",
                    Value::List(vec![Value::from(10.0)]),
                )),
        )
        .build()
}
