//! `akkudoktoreos/core/emplan.py`: the energy management plan after the S2 standard.
//!
//! Every class of the module is a [`ModelClass`] built once and shared: a function of the
//! class's name in snake case returns it (`power_value()` for `PowerValue`), and its fields,
//! validators and computed fields follow the Python class line by line. Instances are
//! `eos_pydantic::value::Value::Model`s, validated with `eos_pydantic::model`. A model of the
//! module derives from `PydanticBaseModel` (`eos_coremodel::pydantic::pydantic_base_model`:
//! `arbitrary_types_allowed`, `use_enum_values`, `validate_assignment` and the private `_uuid`).
//!
//! - [`enums`]: the ten `StrEnum` classes.
//! - [`values`]: the S2 basic values, `ResourceManagerDetails` and the power forecast.
//! - [`instruction`]: `BaseInstruction`, the abstract base of the instructions, and
//!   `duration()`.
//! - [`pebc`], [`ppbc`], [`ombc`], [`frbc`], [`ddbc`]: the classes of the five control
//!   types of S2.
//! - [`plan`]: the unions `ResourceStatus` and `EnergyManagementInstruction` and
//!   `EnergyManagementPlan` with its methods.
//! - [`ids`]: the random source of the instruction ids (`uuid.uuid4()`), an input.
//! - [`pystr`]: `str()` of Python for the `resource_id` of an instruction id.

pub mod ddbc;
pub mod enums;
pub mod frbc;
pub mod ids;
pub mod instruction;
pub mod ombc;
pub mod pebc;
pub mod plan;
pub mod ppbc;
pub mod pystr;
pub mod values;

use std::sync::Arc;

use eos_coremodel::hint::{self, ClassInfo, ClassRef, Hint};
use eos_pydantic::schema::{Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time as pt;

/// `__module__` of the classes of the module.
pub const MODULE: &str = "akkudoktoreos.core.emplan";

/// `json_schema_extra={"description": text}`, the form every field of the module uses.
pub(crate) fn described(field: Field, text: &str) -> Field {
    field.json_schema_extra(schema_extra(vec![("description", Value::from(text))]))
}

/// `Field(..., json_schema_extra={"description": text})`.
pub(crate) fn required(text: &str) -> Field {
    described(Field::required(), text)
}

/// `Field(None, json_schema_extra={"description": text})`.
pub(crate) fn none(text: &str) -> Field {
    described(Field::default(Value::None), text)
}

/// A `json_schema_extra` dict of the given entries.
pub(crate) fn schema_extra(entries: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

/// `Literal["<tag>"]`.
pub(crate) fn literal(tag: &str) -> Type {
    Type::Literal(vec![Value::from(tag)])
}

/// `DateTime` of `utils/datetimeutil.py` (`pydantic_extra_types.pendulum_dt.DateTime`).
pub(crate) fn date_time() -> Type {
    pt::pendulum_datetime()
}

/// `Duration` of `utils/datetimeutil.py` (`pydantic_extra_types.pendulum_dt.Duration`).
pub(crate) fn duration() -> Type {
    pt::pendulum_duration()
}

/// The qualified name of a date type of `eos-pydantic-time` as `repr` of a hint shows it.
fn ext_class(name: &str) -> Option<Hint> {
    let qualified = match name {
        "DateTime" => "pydantic_extra_types.pendulum_dt.DateTime",
        "Duration" => "pydantic_extra_types.pendulum_dt.Duration",
        _ => return None,
    };
    Some(Hint::Class(ClassRef::Ext(qualified.to_owned())))
}

/// The hint of a date field (`DateTime`, `Optional[DateTime]`, the same for `Duration`) as
/// pydantic holds it, `None` for a field whose hint `eos-coremodel` reads from its type.
fn date_hint(annotation: &Type) -> Option<Hint> {
    match annotation {
        Type::Ext(ext) => ext_class(ext.name()),
        Type::Optional(inner) => match inner.as_ref() {
            Type::Ext(ext) => Some(Hint::Union(vec![ext_class(ext.name())?, hint::none_type()])),
            _ => None,
        },
        _ => None,
    }
}

/// Builds a class of the module and registers its module and the hints of its date fields
/// (and the `extra` hints given) with `eos-coremodel`.
pub(crate) fn register(builder: ModelBuilder, extra: Vec<(String, Hint)>) -> Arc<ModelClass> {
    let class = builder.build();
    let mut hints: Vec<(String, Hint)> = class
        .fields
        .iter()
        .filter_map(|field| Some((field.name.clone(), date_hint(&field.annotation)?)))
        .collect();
    hints.extend(extra);
    hint::register_model(
        &class,
        ClassInfo {
            module: MODULE.to_owned(),
            hints,
            mixin: false,
        },
    );
    class
}

/// `pub fn <name>() -> &'static Arc<ModelClass>`: the class built once by `$build` (a
/// `ModelBuilder`), registered by [`register`].
macro_rules! model_class {
    ($(#[$doc:meta])* $name:ident, $build:expr) => {
        $(#[$doc])*
        #[must_use]
        pub fn $name() -> &'static std::sync::Arc<eos_pydantic::schema::ModelClass> {
            static CLASS: std::sync::OnceLock<std::sync::Arc<eos_pydantic::schema::ModelClass>> =
                std::sync::OnceLock::new();
            CLASS.get_or_init(|| $crate::emplan::register($build, Vec::new()))
        }
    };
}
pub(crate) use model_class;
