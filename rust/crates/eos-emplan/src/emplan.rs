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

use eos_coremodel::error::{PyError, PyResult};
use eos_coremodel::hint::{self, ClassInfo, ClassRef, Hint};
use eos_pydantic::schema::{ExtSerializer, ExtType, Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::validate::CoreSchema;
use eos_pydantic::value::{Dict, EnumKind, Value};
use eos_pydantic_time as pt;

/// `__module__` of the classes of the module.
pub const MODULE: &str = "akkudoktoreos.core.emplan";

/// `for item in value` of Python: the items of a list, tuple, set or frozenset, the keys of
/// a dict, the characters of a str (and of a member of a str enum), the ints of bytes, and
/// the `(name, value)` tuples of a model instance (`BaseModel.__iter__`: the entries of its
/// `__dict__` whose names do not start with "_", then its extra). A field that
/// `model_construct` filled holds any of them.
///
/// # Errors
///
/// `TypeError` for a value that is not iterable.
pub(crate) fn python_iter(value: &Value) -> PyResult<Vec<Value>> {
    let chars = |text: &str| text.chars().map(|c| Value::from(c.to_string())).collect();
    match value {
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            Ok(items.clone())
        }
        Value::Dict(dict) => Ok(dict.iter().map(|(key, _)| key.clone()).collect()),
        Value::Str(text) => Ok(chars(text)),
        Value::Bytes(bytes) => Ok(bytes
            .iter()
            .map(|byte| Value::from(i64::from(*byte)))
            .collect()),
        Value::Enum(member)
            if matches!(member.class.kind, EnumKind::StrEnum | EnumKind::StrMixin) =>
        {
            Ok(chars(member.value().as_str_like().unwrap_or_default()))
        }
        // `pydantic/main.py` `BaseModel.__iter__`: the names of `__dict__` that do not start
        // with "_" (`model_copy(update=...)` can put any name there), then all the extra.
        Value::Model(instance) => Ok(instance
            .dict
            .iter()
            .filter(|(name, _)| !name.starts_with('_'))
            .chain(instance.extra.iter().flatten())
            .map(|(name, item)| Value::Tuple(vec![Value::from(name.as_str()), item.clone()]))
            .collect()),
        other => Err(PyError::type_error(format!(
            "'{}' object is not iterable",
            py_type_name(other)
        ))),
    }
}

/// The name of the type of a value as Python's exception texts write it (`tp_name`): with
/// the module for the date types of the standard library, `zoneinfo` and `pydantic_core`,
/// which are written in C (`'datetime.date' object is not iterable`), without it for the
/// classes written in Python (pendulum's `'Date'`) and for the other values
/// (`pt::objects::tp_name`).
pub(crate) fn py_type_name(value: &Value) -> String {
    match value {
        Value::Ext(ext) => pt::objects::tp_name(ext.0.as_ref()),
        other => other.type_name(),
    }
}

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

// WAITING: eos-pydantic-time: `ExtType::class_repr` of `pendulum_datetime()` and
// `pendulum_duration()`. Their type writes the default `<class 'DateTime'>`; pydantic's
// annotation is `<class 'pydantic_extra_types.pendulum_dt.DateTime'>` (`describe`).

/// A date type of `eos-pydantic-time` with the class `repr` pydantic writes for it: the
/// type itself in every other respect.
struct QualifiedExt {
    inner: Arc<dyn ExtType>,
    qualified: &'static str,
}

impl ExtType for QualifiedExt {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn class_repr(&self) -> String {
        format!("<class '{}'>", self.qualified)
    }

    fn core_schema(&self) -> CoreSchema {
        self.inner.core_schema()
    }

    fn serializer(&self) -> Option<ExtSerializer> {
        self.inner.serializer()
    }
}

/// The hint of a date type of `eos-pydantic-time`, with its qualified class name.
fn ext_class(ext: &Arc<dyn ExtType>) -> Option<Hint> {
    let qualified = match ext.name() {
        "DateTime" => "pydantic_extra_types.pendulum_dt.DateTime",
        "Duration" => "pydantic_extra_types.pendulum_dt.Duration",
        _ => return None,
    };
    let ext: Arc<dyn ExtType> = Arc::new(QualifiedExt {
        inner: Arc::clone(ext),
        qualified,
    });
    Some(Hint::Class(ClassRef::Ext(ext)))
}

/// The hint of a date field (`DateTime`, `Optional[DateTime]`, the same for `Duration`) as
/// pydantic holds it, `None` for a field whose hint `eos-coremodel` reads from its type.
fn date_hint(annotation: &Type) -> Option<Hint> {
    match annotation {
        Type::Ext(ext) => ext_class(ext),
        Type::Optional(inner) => match inner.as_ref() {
            Type::Ext(ext) => Some(Hint::Union(vec![ext_class(ext)?, hint::none_type()])),
            _ => None,
        },
        _ => None,
    }
}

/// Builds a class of the module (`__module__` [`MODULE`]) and registers the hints of its
/// date fields with `eos-coremodel`.
pub(crate) fn register(builder: ModelBuilder) -> Arc<ModelClass> {
    let class = builder.module(MODULE).build();
    let hints: Vec<(String, Hint)> = class
        .fields
        .iter()
        .filter_map(|field| Some((field.name.clone(), date_hint(&field.annotation)?)))
        .collect();
    hint::register_model(
        &class,
        ClassInfo {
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
            CLASS.get_or_init(|| $crate::emplan::register($build))
        }
    };
}
pub(crate) use model_class;

#[cfg(test)]
mod tests {
    use eos_pydantic::model::model_construct;
    use eos_pydantic::value::ModelInstance;

    use super::*;

    fn iterated(value: &Value) -> PyResult<String> {
        python_iter(value).map(|items| Value::List(items).repr())
    }

    #[test]
    fn a_model_iterates_as_name_value_tuples_in_the_order_of_its_dict() {
        // `list(PowerValue.model_construct(value=5, commodity_quantity="x")
        // .model_copy(update={"_hidden": 5}))` in Python 3.13 with pydantic 2.
        let mut constructed = model_construct(
            values::power_value(),
            vec![
                ("value".to_owned(), Value::from(5)),
                ("commodity_quantity".to_owned(), Value::from("x")),
            ],
        )
        .expect("no factory raises");
        let add = |value: &mut Value, change: fn(&mut ModelInstance)| match value {
            Value::Model(instance) => change(instance),
            _ => panic!("an instance"),
        };
        add(&mut constructed, |instance| {
            instance.dict.push(("_hidden".to_owned(), Value::from(5)));
        });
        assert_eq!(
            iterated(&constructed).map_err(|e| e.message),
            Ok("[('commodity_quantity', 'x'), ('value', 5)]".to_owned())
        );
        // The extra follows the fields, names starting with "_" included.
        add(&mut constructed, |instance| {
            instance.extra = Some(vec![("_more".to_owned(), Value::from(1))]);
        });
        assert_eq!(
            iterated(&constructed).map_err(|e| e.message),
            Ok("[('commodity_quantity', 'x'), ('value', 5), ('_more', 1)]".to_owned())
        );
    }

    #[test]
    fn containers_iterate_their_items_in_order() {
        let items = || vec![Value::from(1), Value::from("a"), Value::None];
        for container in [Value::Tuple(items()), Value::List(items())] {
            assert_eq!(
                iterated(&container).map_err(|e| e.message),
                Ok("[1, 'a', None]".to_owned())
            );
        }
        assert_eq!(
            iterated(&Value::from(1)).map_err(|e| e.message),
            Err("'int' object is not iterable".to_owned())
        );
    }
}
