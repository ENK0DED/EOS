//! `server/dash/dashsettings.py`: the constants, the annotations `HexColor`, `Alias` and
//! `LineWidth`, `EOSdashPlanSettings` and `EOSdashCommonSettings`.

use std::sync::{Arc, OnceLock};

use eos_pydantic::model::{self, Error};
use eos_pydantic::schema::{Field, Meta, ModelClass, Type};
use eos_pydantic::value::{Dict, PyErrorValue, Value};

use crate::configabc::settings_model;
use crate::extra;

/// The module of the classes.
pub const MODULE: &str = "akkudoktoreos.server.dash.dashsettings";

/// `EOSDASH_MODE_KEY_PREFIX`: the prefix of the settings key of an EMS plan command
/// (`mode_SELF_CONSUMPTION`).
pub const EOSDASH_MODE_KEY_PREFIX: &str = "mode_";

/// `EOSDASH_ALIAS_MAX_LEN`.
pub const EOSDASH_ALIAS_MAX_LEN: usize = 32;

/// `EOSDASH_LINE_WIDTH_MAX`.
pub const EOSDASH_LINE_WIDTH_MAX: i64 = 5;

/// `HexColor = Annotated[str, StringConstraints(pattern=r"^#[0-9A-Fa-f]{6}$")]`.
#[must_use]
pub fn hex_color() -> Type {
    Type::annotated(
        Type::Str,
        Meta::string_constraints(None, None, None, Some("^#[0-9A-Fa-f]{6}$"), None),
    )
}

/// `Alias = Annotated[str, StringConstraints(strip_whitespace=True, min_length=1,
/// max_length=EOSDASH_ALIAS_MAX_LEN)]`.
#[must_use]
pub fn alias() -> Type {
    Type::annotated(
        Type::Str,
        Meta::string_constraints(None, Some(1), Some(EOSDASH_ALIAS_MAX_LEN), None, Some(true)),
    )
}

/// `LineWidth = Annotated[int, Field(ge=1, le=EOSDASH_LINE_WIDTH_MAX)]`.
#[must_use]
pub fn line_width() -> Type {
    Type::annotated(
        Type::Int,
        vec![
            Meta::Ge(Value::from(1)),
            Meta::Le(Value::from(EOSDASH_LINE_WIDTH_MAX)),
        ],
    )
}

/// `Literal[...]` of strs.
fn literal(values: &[&str]) -> Type {
    Type::Literal(values.iter().map(|value| Value::from(*value)).collect())
}

/// A dict of str keys.
fn str_dict(pairs: &[(&str, Value)]) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect(),
    ))
}

/// `Field(default_factory=dict, json_schema_extra={"description": ..., "examples":
/// [example]})`.
fn dict_field(description: &str, example: Value) -> Field {
    Field::factory("dict", || Value::Dict(Dict::new()))
        .json_schema_extra(extra(description, Some(vec![example])))
}

/// `class EOSdashPlanSettings(SettingsBaseModel)`.
#[must_use]
pub fn eosdash_plan_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        settings_model(
            "EOSdashPlanSettings",
            MODULE,
            "EOSdash plan page settings.\n\nKeys are the columns of the optimization solution \
             chart (e.g. ``battery1_soc_factor``)\nor EMS plan commands (operation modes) with \
             the prefix ``mode_``\n(e.g. ``mode_SELF_CONSUMPTION``). A command applies to the \
             plan timeline and to the\noperation mode factor columns of all devices. Only \
             choices of the user are stored,\neverything else uses the defaults of EOSdash.\n",
        )
        .field(
            "visible",
            Type::dict(Type::Str, Type::Bool),
            dict_field(
                "Visibility of solution chart columns and commands.",
                str_dict(&[("grid_feedin_energy_wh", Value::Bool(false))]),
            ),
        )
        .field(
            "alias",
            Type::dict(Type::Str, alias()),
            dict_field(
                "Display names of solution chart columns and commands.",
                str_dict(&[("mode_SELF_CONSUMPTION", Value::from("Self consumption"))]),
            ),
        )
        .field(
            "color",
            Type::dict(Type::Str, hex_color()),
            dict_field(
                "Colors of solution chart columns and commands (#RRGGBB).",
                str_dict(&[("battery1_soc_factor", Value::from("#DAA520"))]),
            ),
        )
        .field(
            "style",
            Type::dict(Type::Str, literal(&["line", "bar"])),
            dict_field(
                "Chart type of solution chart columns and commands.",
                str_dict(&[("pvforecast_ac_energy_wh", Value::from("bar"))]),
            ),
        )
        .field(
            "width",
            Type::dict(Type::Str, line_width()),
            dict_field(
                "Line width (1..5) of solution chart columns and commands.",
                str_dict(&[("loadforecast_energy_wh", Value::from(3))]),
            ),
        )
        .field(
            "line_dash",
            Type::dict(Type::Str, literal(&["solid", "dashed", "dotted"])),
            dict_field(
                "Line dash of solution chart columns and commands.",
                str_dict(&[("elec_price_amt_kwh", Value::from("dotted"))]),
            ),
        )
        .field(
            "device_alias",
            Type::dict(Type::Str, alias()),
            dict_field(
                "Display names of devices (device id -> name) on the plan page.",
                str_dict(&[("battery1", Value::from("House battery"))]),
            ),
        )
        .field(
            "plan_table_open",
            Type::Bool,
            Field::default(false).json_schema_extra(extra(
                "Energy management plan table open on page load. Defaults to False.",
                None,
            )),
        )
        .field(
            "energy_kwh",
            Type::Bool,
            Field::default(true).json_schema_extra(extra(
                "Energy in kWh instead of Wh in the solution chart. Defaults to True.",
                None,
            )),
        )
        .field(
            "factor_percent",
            Type::Bool,
            Field::default(true).json_schema_extra(extra(
                "Factors in % instead of 0.0..1.0 in the solution chart. Defaults to True.",
                None,
            )),
        )
        .field(
            "price_minor_unit",
            Type::Bool,
            Field::default(true).json_schema_extra(extra(
                "Electricity price in the minor unit of the currency per kWh (e.g. ct/kWh for \
                 EUR, Rp./kWh for CHF) instead of currency/kWh in the solution chart. Has no \
                 effect for currencies without a minor unit. Defaults to True.",
                None,
            )),
        )
        .build()
    })
}

/// `EOSdashPlanSettings()`.
fn default_plan() -> Result<Value, PyErrorValue> {
    model::model_validate(eosdash_plan_settings(), &Value::Dict(Dict::new()), None).map_err(
        |error| match error {
            Error::Raised(error) => error,
            Error::Validation(error) => PyErrorValue {
                class: "ValidationError".to_owned(),
                message: error.to_string(),
            },
        },
    )
}

/// `class EOSdashCommonSettings(SettingsBaseModel)`.
#[must_use]
pub fn eosdash_common_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        settings_model("EOSdashCommonSettings", MODULE, "EOS-Dash Configuration.")
            .field(
                "plan",
                Type::Model(Arc::clone(eosdash_plan_settings())),
                Field::try_factory("EOSdashPlanSettings", default_plan)
                    .json_schema_extra(extra("Plan page settings.", None)),
            )
            .build()
    })
}
