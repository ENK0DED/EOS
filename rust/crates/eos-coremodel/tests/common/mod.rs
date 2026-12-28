//! The models of `parity/coremodelmodels.py`, declared as their Python classes declare
//! them, and the golden form of their values (`parity/pydanticcodec.py` with
//! `["undefined"]` for `PydanticUndefined`).

#![allow(dead_code)] // each test file uses some of them

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use eos_coremodel::error::PyError;
use eos_coremodel::hint::{
    self, Builtin, ClassInfo, ClassRef, Hint, generic, none_type, typing_generic,
};
use eos_coremodel::pydantic::{
    self as core, is_undefined, pydantic_base_config, pydantic_base_model,
};
use eos_parity::{Map, Value as Golden};
use eos_pydantic::errors::ValidationError;
use eos_pydantic::model;
use eos_pydantic::schema::{
    Config, Extra, Field, FieldValidatorFn, Meta, ModelBuilder, ModelClass, ModelValidatorFn,
    StringConstraints, Type, TypeVar,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{
    Dict, EnumClass, EnumKind, Int, ModelInstance, PyErrorValue, Value, py_set,
};
use num_bigint::BigInt;

// --------------------------------------------------------------------------------------
// The classes
// --------------------------------------------------------------------------------------

/// The reads of the computed fields of `Counted` since the last reset
/// (`COUNTED_READS` of `parity/coremodelmodels.py`).
pub static COUNTED_READS: AtomicUsize = AtomicUsize::new(0);
/// The classes a case names.
pub struct Registry {
    /// The model classes by name.
    pub models: HashMap<String, Arc<ModelClass>>,
    /// The enum classes by name.
    pub enums: HashMap<String, Arc<EnumClass>>,
}

impl Registry {
    /// Returns the model class of the given name.
    pub fn model(&self, name: &str) -> &Arc<ModelClass> {
        self.models
            .get(name)
            .unwrap_or_else(|| panic!("no model {name}"))
    }
}

/// The classes of `parity/coremodelmodels.py`, registered with their modules and hints.
pub fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(build_registry)
}

fn after(
    func: impl Fn(&Value) -> Result<Value, FnError> + Send + Sync + 'static,
) -> FieldValidatorFn {
    FieldValidatorFn::After(Arc::new(move |value, _| func(value)))
}

fn before(
    func: impl Fn(&Value) -> Result<Value, FnError> + Send + Sync + 'static,
) -> FieldValidatorFn {
    FieldValidatorFn::Before(Arc::new(move |value, _| func(value)))
}

fn model_after(
    func: impl Fn(&ModelInstance) -> Result<(), FnError> + Send + Sync + 'static,
) -> ModelValidatorFn {
    ModelValidatorFn::After(Arc::new(move |model, _| match model {
        Value::Model(instance) => func(instance).map(|()| model.clone()),
        other => Ok(other.clone()),
    }))
}

fn str_dict(pairs: &[(&str, Value)]) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect(),
    ))
}

/// `json_schema_extra={"description": ...}`.
fn described(description: &str) -> Value {
    str_dict(&[("description", Value::from(description))])
}

fn literal(values: &[&str]) -> Type {
    Type::Literal(values.iter().map(|v| Value::from(*v)).collect())
}

fn model_type(class: &Arc<ModelClass>) -> Type {
    Type::Model(Arc::clone(class))
}

fn class_hint(class: &Arc<ModelClass>) -> Hint {
    Hint::Class(ClassRef::Model(Arc::clone(class)))
}

fn builtin(builtin: Builtin) -> Hint {
    Hint::Class(ClassRef::Builtin(builtin))
}

fn empty_list() -> Value {
    Value::List(Vec::new())
}

fn empty_dict() -> Value {
    Value::Dict(Dict::new())
}

/// Registers the hints of a class declared in `module` (which the class states).
fn register(class: &Arc<ModelClass>, module: &str, hints: Vec<(&str, Hint)>) {
    assert_eq!(class.module.as_deref(), Some(module), "{}", class.name);
    hint::register_model(
        class,
        ClassInfo {
            hints: hints
                .into_iter()
                .map(|(name, hint)| (name.to_owned(), hint))
                .collect(),
            mixin: false,
        },
    );
}

/// [`register`] of a class with `PydanticModelNestedValueMixin` among its bases.
fn register_mixin(class: &Arc<ModelClass>, module: &str) {
    assert_eq!(class.module.as_deref(), Some(module), "{}", class.name);
    hint::register_model(
        class,
        ClassInfo {
            hints: Vec::new(),
            mixin: true,
        },
    );
}

/// Python's `sum()` of ints, bools and floats.
fn py_sum(items: &[Value]) -> Value {
    let mut int = BigInt::from(0);
    let mut float: Option<f64> = None;
    for item in items {
        match item {
            Value::Int(value) => match &mut float {
                Some(total) => *total += value.to_f64().unwrap_or(f64::NAN),
                None => int += value.to_big(),
            },
            Value::Bool(flag) => match &mut float {
                Some(total) => *total += f64::from(u8::from(*flag)),
                None => int += u8::from(*flag),
            },
            Value::Float(value) => {
                let start =
                    float.unwrap_or_else(|| Int::from_big(int.clone()).to_f64().unwrap_or(0.0));
                float = Some(start + value);
            }
            _ => return Value::None,
        }
    }
    float.map_or_else(|| Value::Int(Int::from_big(int)), Value::Float)
}

const SMALL: &str = "parity.coremodelmodels";
const TIBBER: &str = "akkudoktoreos.prediction.elecpricetibber";
const EMPLAN: &str = "akkudoktoreos.core.emplan";
const FORECAST: &str = "akkudoktoreos.prediction.pvforecastakkudoktor";
const SOLUTION: &str = "akkudoktoreos.optimization.solutionmodel";
const DASH: &str = "akkudoktoreos.server.dash.dashsettings";

#[allow(clippy::too_many_lines)] // one declaration per class of the Python module
fn build_registry() -> Registry {
    let mut models: HashMap<String, Arc<ModelClass>> = HashMap::new();
    let mut enums: HashMap<String, Arc<EnumClass>> = HashMap::new();
    let mut add = |class: &Arc<ModelClass>| {
        models.insert(class.name.clone(), Arc::clone(class));
    };

    // -- enums ------------------------------------------------------------------------
    let color = EnumClass::new(
        "Color",
        EnumKind::StrEnum,
        vec![("RED", Value::from("red")), ("GREEN", Value::from("green"))],
    );
    let level = EnumClass::new(
        "Level",
        EnumKind::Plain,
        vec![("LOW", Value::from(1)), ("HIGH", Value::from(2))],
    );
    let commodity = EnumClass::new(
        "CommodityQuantity",
        EnumKind::StrEnum,
        [
            ("ELECTRIC_POWER_L1", "ELECTRIC.POWER.L1"),
            ("ELECTRIC_POWER_L2", "ELECTRIC.POWER.L2"),
            ("ELECTRIC_POWER_L3", "ELECTRIC.POWER.L3"),
            ("ELECTRIC_POWER_3_PHASE_SYM", "ELECTRIC.POWER.3_PHASE_SYM"),
            ("NATURAL_GAS_FLOW_RATE", "NATURAL_GAS.FLOW_RATE"),
            ("HYDROGEN_FLOW_RATE", "HYDROGEN.FLOW_RATE"),
            ("HEAT_TEMPERATURE", "HEAT.TEMPERATURE"),
            ("HEAT_FLOW_RATE", "HEAT.FLOW_RATE"),
            ("HEAT_THERMAL_POWER", "HEAT.THERMAL_POWER"),
            ("OIL_FLOW_RATE", "OIL.FLOW_RATE"),
            ("CURRENCY", "CURRENCY"),
        ]
        .into_iter()
        .map(|(name, value)| (name, Value::from(value)))
        .collect(),
    );
    hint::register_enum(&color, SMALL);
    hint::register_enum(&level, SMALL);
    hint::register_enum(&commodity, EMPLAN);
    for class in [&color, &level, &commodity] {
        enums.insert(class.name.clone(), Arc::clone(class));
    }

    // -- the small models ---------------------------------------------------------------
    let address = pydantic_base_model("Address")
        .module(SMALL)
        .field("city", Type::Str, Field::required())
        .field(
            "zip_code",
            Type::optional(Type::Str),
            Field::default(Value::None),
        )
        .build();
    register(&address, SMALL, vec![]);
    add(&address);

    let item = pydantic_base_model("Item")
        .module(SMALL)
        .field("name", Type::Str, Field::default("item"))
        .field("value", Type::Int, Field::default(0))
        .field(
            "tags",
            Type::list(Type::Str),
            Field::factory("list", empty_list),
        )
        .build();
    register(&item, SMALL, vec![]);
    add(&item);

    let frozen = pydantic_base_model("Frozen")
        .module(SMALL)
        .config(Config {
            frozen: true,
            ..pydantic_base_config()
        })
        .field("level", Type::Int, Field::default(1))
        .build();
    register(&frozen, SMALL, vec![]);
    add(&frozen);

    let plain = ModelBuilder::new("Plain")
        .module(SMALL)
        .field("x", Type::Int, Field::default(0))
        .field(
            "y",
            Type::optional(Type::Float),
            Field::default(Value::None),
        )
        .build();
    register(&plain, SMALL, vec![]);
    add(&plain);

    let plain_mixin = ModelBuilder::new("PlainMixin")
        .module(SMALL)
        .field("x", Type::Int, Field::default(0))
        .field(
            "items",
            Type::list(Type::Int),
            Field::factory("list", empty_list),
        )
        .field(
            "prices",
            Type::dict(
                Type::Str,
                Type::Union(vec![Type::Float, Type::Int, Type::Str]),
            ),
            Field::factory("dict", empty_dict),
        )
        .field(
            "groups",
            Type::dict(Type::Str, Type::dict(Type::Str, Type::Int)),
            Field::factory("dict", empty_dict),
        )
        .field(
            "rows",
            Type::list(Type::dict(Type::Str, Type::Int)),
            Field::factory("list", empty_list),
        )
        .build();
    register_mixin(&plain_mixin, SMALL);
    add(&plain_mixin);

    let open = pydantic_base_model("Open")
        .module(SMALL)
        .config(Config {
            extra: Extra::Allow,
            ..pydantic_base_config()
        })
        .field("a", Type::Int, Field::default(1))
        .build();
    register(&open, SMALL, vec![]);
    add(&open);

    let tags = ModelBuilder::root("Tags", Type::list(Type::Str), Field::required())
        .module(SMALL)
        .build();
    register(&tags, SMALL, vec![]);
    add(&tags);

    let settings = pydantic_base_model("Settings")
        .module(SMALL)
        .field(
            "name",
            Type::Str,
            Field::required().json_schema_extra(str_dict(&[
                ("description", Value::from("The name.")),
                ("examples", Value::List(vec![Value::from("x")])),
                ("deprecated", Value::from("old")),
            ])),
        )
        .field(
            "count",
            Type::Int,
            Field::default(0).ge(0).description("How many."),
        )
        .field("ratio", Type::Float, Field::default(0.5))
        .field(
            "address",
            Type::optional(model_type(&address)),
            Field::default(Value::None),
        )
        .field(
            "home",
            Type::optional(model_type(&address)),
            Field::default(Value::None),
        )
        .field(
            "items",
            Type::list(model_type(&item)),
            Field::factory("list", empty_list),
        )
        .field(
            "opt_items",
            Type::optional(Type::list(model_type(&item))),
            Field::default(Value::None),
        )
        .field(
            "typing_items",
            Type::optional(Type::list(model_type(&item))),
            Field::default(Value::None),
        )
        .field(
            "numbers",
            Type::list(Type::Int),
            Field::factory("list", empty_list),
        )
        .field(
            "nested_numbers",
            Type::list(Type::list(Type::Float)),
            Field::factory("list", empty_list),
        )
        .field(
            "mapping",
            Type::dict(Type::Str, Type::Int),
            Field::factory("dict", empty_dict),
        )
        .field(
            "models",
            Type::dict(Type::Str, model_type(&address)),
            Field::factory("dict", empty_dict),
        )
        .field(
            "opt_models",
            Type::optional(Type::dict(Type::Str, model_type(&item))),
            Field::default(Value::None),
        )
        .field(
            "pep_map",
            Type::optional(Type::dict(Type::Str, Type::Int)),
            Field::default(Value::None),
        )
        .field(
            "deep",
            Type::dict(Type::Str, Type::list(model_type(&item))),
            Field::factory("dict", empty_dict),
        )
        .field("choice", literal(&["a", "b"]), Field::default("a"))
        .field(
            "color",
            Type::Enum(Arc::clone(&color)),
            Field::default(color.member("RED")),
        )
        .field(
            "level",
            Type::Enum(Arc::clone(&level)),
            Field::default(level.member("LOW")),
        )
        .field("anything", Type::Any, Field::default(Value::None))
        .field(
            "plain",
            Type::optional(model_type(&plain)),
            Field::default(Value::None),
        )
        .field(
            "frozen",
            Type::optional(model_type(&frozen)),
            Field::default(Value::None),
        )
        .field(
            "open",
            Type::optional(model_type(&open)),
            Field::default(Value::None),
        )
        .field(
            "flag",
            Type::optional(Type::Bool),
            Field::default(Value::None),
        )
        .field(
            "either",
            Type::Union(vec![Type::Int, Type::Str]),
            Field::default(0),
        )
        .field(
            "union_list",
            Type::Union(vec![
                Type::list(Type::Int),
                Type::dict(Type::Str, model_type(&item)),
                Type::None,
            ]),
            Field::default(Value::None),
        )
        .field(
            "tup",
            Type::tuple_of(Type::Int),
            Field::default(Value::Tuple(Vec::new())),
        )
        .field(
            "nonempty",
            Type::optional(Type::annotated(
                Type::list(Type::Int),
                vec![Meta::field_info(&Field::required().min_length(1))],
            )),
            Field::default(Value::None),
        )
        .field(
            "bare_list",
            Type::bare_list(),
            Field::factory("list", empty_list),
        )
        .field(
            "bare_dict",
            Type::bare_dict(),
            Field::factory("dict", empty_dict),
        )
        .field(
            "tags",
            Type::optional(model_type(&tags)),
            Field::default(Value::None),
        )
        .field(
            "literal_map",
            Type::dict(Type::Str, literal(&["x", "y"])),
            Field::factory("dict", empty_dict),
        )
        .field(
            "level_list",
            Type::list(Type::Enum(Arc::clone(&level))),
            Field::factory("list", empty_list),
        )
        .field(
            "text_list",
            Type::optional(Type::list(Type::Str)),
            Field::default(Value::None),
        )
        .field(
            "any_map",
            Type::dict(Type::Str, Type::Any),
            Field::factory("dict", empty_dict),
        )
        .field_validator(
            &["name"],
            "name_not_blank",
            after(|value| {
                if value.as_str_like().is_some_and(str::is_empty) {
                    return Err(FnError::Value("name must not be empty".to_owned()));
                }
                Ok(value.clone())
            }),
        )
        .model_validator(
            "count_bound",
            model_after(|model| {
                let large = match model.get("count") {
                    Some(Value::Int(count)) => count.to_big() > BigInt::from(100),
                    _ => false,
                };
                if large {
                    return Err(FnError::Value("count too large".to_owned()));
                }
                Ok(())
            }),
        )
        .computed_field(
            "total",
            Type::Int,
            Some("Sum of the numbers."),
            |model| match model.get("numbers") {
                Some(Value::List(items)) => py_sum(items),
                _ => Value::None,
            },
        )
        .computed_field(
            "item_count",
            Type::Int,
            Some("Number of items."),
            |model| match model.get("items") {
                Some(Value::List(items)) => Value::from(i64::try_from(items.len()).unwrap_or(0)),
                _ => Value::None,
            },
        )
        .computed_json_schema_extra(described("unused"))
        .computed_field("undocumented", Type::Int, None, |_| Value::from(1))
        .computed_json_schema_extra(described("From the extra."))
        .computed_field("bare", Type::Int, None, |_| Value::from(2))
        .build();
    let item_hint = class_hint(&item);
    register(
        &settings,
        SMALL,
        vec![
            (
                "home",
                Hint::Pep604(vec![class_hint(&address), none_type()]),
            ),
            (
                "typing_items",
                Hint::Union(vec![
                    typing_generic(Builtin::List, vec![item_hint]),
                    none_type(),
                ]),
            ),
            (
                "pep_map",
                Hint::Pep604(vec![
                    generic(
                        Builtin::Dict,
                        vec![builtin(Builtin::Str), builtin(Builtin::Int)],
                    ),
                    none_type(),
                ]),
            ),
        ],
    );
    add(&settings);

    let defaults = pydantic_base_model("Defaults")
        .module(SMALL)
        .field("required", Type::Int, Field::required())
        .field("required_any", Type::Any, Field::required())
        .field("with_default", Type::Int, Field::default(5))
        .field(
            "with_factory",
            Type::list(Type::Int),
            Field::factory("<lambda>", || {
                Value::List(vec![Value::from(1), Value::from(2)])
            }),
        )
        .field("invalid_default", Type::Int, Field::default(Value::None))
        .field("frozen_field", Type::Int, Field::default(3).frozen())
        .field(
            "nested",
            model_type(&address),
            Field::default(
                model::model_validate(
                    &address,
                    &str_dict(&[("city", Value::from("Berlin"))]),
                    None,
                )
                .unwrap_or(Value::None),
            ),
        )
        .field("validated", Type::Str, Field::default("ok").min_length(2))
        .field_validator(
            &["validated"],
            "no_x",
            after(|value| {
                if value.as_str_like().is_some_and(|text| text.contains('x')) {
                    return Err(FnError::Value("no x".to_owned()));
                }
                Ok(value.clone())
            }),
        )
        .computed_field(
            "doubled",
            Type::Int,
            Some("Twice the default."),
            |model| match model.get("with_default") {
                Some(Value::Int(value)) => Value::Int(Int::from_big(value.to_big() * 2)),
                _ => Value::None,
            },
        )
        .build();
    register(&defaults, SMALL, vec![]);
    add(&defaults);

    let frozen_defaults = pydantic_base_model("FrozenDefaults")
        .module(SMALL)
        .config(Config {
            frozen: true,
            ..pydantic_base_config()
        })
        .field("a", Type::Int, Field::default(1))
        .field(
            "b",
            Type::list(Type::Int),
            Field::factory("list", empty_list),
        )
        .build();
    register(&frozen_defaults, SMALL, vec![]);
    add(&frozen_defaults);

    let raise_for_one = |class: &str, message: &str| {
        let class = class.to_owned();
        let message = message.to_owned();
        after(move |value| {
            if matches!(value, Value::Int(Int::Small(1))) {
                return Err(FnError::Other(PyErrorValue {
                    class: class.clone(),
                    message: message.clone(),
                }));
            }
            Ok(value.clone())
        })
    };
    let type_error_defaults = pydantic_base_model("TypeErrorDefaults")
        .module(SMALL)
        .field("a", Type::Int, Field::default(1))
        .field("b", Type::Int, Field::default(2))
        .field_validator(
            &["a"],
            "refuse_one",
            raise_for_one("TypeError", "one is not allowed"),
        )
        .build();
    register(&type_error_defaults, SMALL, vec![]);
    add(&type_error_defaults);

    let key_error_defaults = pydantic_base_model("KeyErrorDefaults")
        .module(SMALL)
        .field("a", Type::Int, Field::default(1))
        .field_validator(&["a"], "refuse_one", raise_for_one("KeyError", "'one'"))
        .build();
    register(&key_error_defaults, SMALL, vec![]);
    add(&key_error_defaults);

    let dumped = pydantic_base_model("Dumped")
        .module(SMALL)
        .field("number", Type::Int, Field::default(1))
        .field("ratio", Type::Float, Field::default(0.25))
        .field(
            "tags",
            Type::set(Type::Int),
            Field::factory("set", || Value::Set(Vec::new())),
        )
        .field(
            "pair",
            Type::Tuple(vec![Type::Int, Type::Str]),
            Field::default(Value::Tuple(vec![Value::from(1), Value::from("a")])),
        )
        .field(
            "blob",
            Type::Bytes,
            Field::default(Value::Bytes(b"ab".to_vec())),
        )
        .field(
            "keyed",
            Type::dict(Type::Int, Type::Str),
            Field::factory("dict", empty_dict),
        )
        .field(
            "float_keyed",
            Type::dict(Type::Float, Type::Int),
            Field::factory("dict", empty_dict),
        )
        .field(
            "tuple_keyed",
            Type::dict(Type::Tuple(vec![Type::Int, Type::Int]), Type::Int),
            Field::factory("dict", empty_dict),
        )
        .field(
            "color",
            Type::Enum(Arc::clone(&color)),
            Field::default(color.member("GREEN")),
        )
        .field("anything", Type::Any, Field::default(Value::None))
        .field(
            "address",
            Type::optional(model_type(&address)),
            Field::default(Value::None),
        )
        .computed_field(
            "doubled",
            Type::Float,
            Some("Twice the ratio."),
            |model| match model.get("ratio") {
                Some(Value::Float(ratio)) => Value::Float(ratio * 2.0),
                _ => Value::None,
            },
        )
        .build();
    register(&dumped, SMALL, vec![]);
    add(&dumped);

    let blocked = pydantic_base_model("Blocked")
        .module(SMALL)
        .field("x", Type::Int, Field::default(1))
        .field_validator(
            &["x"],
            "blocked",
            after(|_| {
                Err(FnError::Other(PyErrorValue {
                    class: "LookupError".to_owned(),
                    message: "blocked".to_owned(),
                }))
            }),
        )
        .build();
    register(&blocked, SMALL, vec![]);
    add(&blocked);

    let aliased = pydantic_base_model("Aliased")
        .module(SMALL)
        .config(Config {
            populate_by_name: true,
            ..pydantic_base_config()
        })
        .field("long_name", Type::Int, Field::default(1).alias("longName"))
        .field("plain", Type::Str, Field::default("p"))
        .build();
    register(&aliased, SMALL, vec![]);
    add(&aliased);

    let any_items = pydantic_base_model("AnyItems")
        .module(SMALL)
        .field(
            "a",
            Type::list(Type::Any),
            Field::factory("list", empty_list),
        )
        .field(
            "b",
            Type::list(Type::annotated(Type::Int, vec![Meta::Ge(Value::from(0))])),
            Field::factory("list", empty_list),
        )
        .build();
    register(
        &any_items,
        SMALL,
        vec![(
            "b",
            generic(
                Builtin::List,
                vec![Hint::Annotated(
                    Box::new(builtin(Builtin::Int)),
                    "FieldInfo(annotation=NoneType, required=True, metadata=[Ge(ge=0)])".to_owned(),
                )],
            ),
        )],
    );
    add(&any_items);

    let counted = pydantic_base_model("Counted")
        .module(SMALL)
        .field("flag", Type::Int, Field::default(0))
        .computed_field("total", Type::Int, None, |_| {
            COUNTED_READS.fetch_add(1, Ordering::SeqCst);
            Value::from(2)
        })
        .computed_field(
            "pair",
            Type::dict(Type::Str, Type::list(Type::Int)),
            None,
            |_| {
                COUNTED_READS.fetch_add(1, Ordering::SeqCst);
                Value::Dict(Dict::from_str_pairs(vec![(
                    "a".to_owned(),
                    Value::List(vec![Value::from(1), Value::from(2)]),
                )]))
            },
        )
        .build();
    register(&counted, SMALL, vec![]);
    add(&counted);

    let open_t = TypeVar::unbound("Open_T");
    let item_t = TypeVar::bound("Item_T", model_type(&item));
    let boxed = pydantic_base_model("Boxed")
        .module(SMALL)
        .field(
            "item",
            Type::optional(open_t.clone()),
            Field::default(Value::None),
        )
        .field(
            "items",
            Type::list(open_t),
            Field::factory("list", empty_list),
        )
        .field(
            "bound",
            Type::optional(item_t.clone()),
            Field::default(Value::None),
        )
        .field(
            "bounds",
            Type::dict(Type::Str, item_t),
            Field::factory("dict", empty_dict),
        )
        .field(
            "tags",
            Type::frozenset(Type::Str),
            Field::default(Value::FrozenSet(Vec::new())),
        )
        .build();
    register(&boxed, SMALL, vec![]);
    add(&boxed);

    // -- prediction/elecpricetibber.py ---------------------------------------------------
    let price_point = pydantic_base_model("TibberPricePoint")
        .module(TIBBER)
        .field("startsAt", Type::Str, Field::required())
        .field("total", Type::Float, Field::required())
        .field(
            "energy",
            Type::optional(Type::Float),
            Field::default(Value::None),
        )
        .build();
    let price_connection = pydantic_base_model("TibberPriceConnection")
        .module(TIBBER)
        .field(
            "nodes",
            Type::list(model_type(&price_point)),
            Field::factory("list", empty_list),
        )
        .build();
    let price_info = pydantic_base_model("TibberPriceInfo")
        .module(TIBBER)
        .field(
            "today",
            Type::list(model_type(&price_point)),
            Field::factory("list", empty_list),
        )
        .field(
            "tomorrow",
            Type::list(model_type(&price_point)),
            Field::factory("list", empty_list),
        )
        .build();
    let subscription = pydantic_base_model("TibberSubscription")
        .module(TIBBER)
        .field(
            "priceInfo",
            Type::optional(model_type(&price_info)),
            Field::default(Value::None),
        )
        .field(
            "priceInfoRange",
            Type::optional(model_type(&price_connection)),
            Field::default(Value::None),
        )
        .build();
    let home = pydantic_base_model("TibberHome")
        .module(TIBBER)
        .field("id", Type::Str, Field::required())
        .field(
            "currentSubscription",
            Type::optional(model_type(&subscription)),
            Field::default(Value::None),
        )
        .build();
    let viewer = pydantic_base_model("TibberViewer")
        .module(TIBBER)
        .field(
            "homes",
            Type::list(model_type(&home)),
            Field::factory("list", empty_list),
        )
        .build();
    let data = pydantic_base_model("TibberData")
        .module(TIBBER)
        .field("viewer", model_type(&viewer), Field::required())
        .build();
    let graphql_error = pydantic_base_model("TibberGraphQLError")
        .module(TIBBER)
        .field("message", Type::Str, Field::required())
        .build();
    let response = pydantic_base_model("TibberGraphQLResponse")
        .module(TIBBER)
        .field(
            "data",
            Type::optional(model_type(&data)),
            Field::default(Value::None),
        )
        .field(
            "errors",
            Type::optional(Type::list(model_type(&graphql_error))),
            Field::default(Value::None),
        )
        .build();
    let typing_list =
        |class: &Arc<ModelClass>| typing_generic(Builtin::List, vec![class_hint(class)]);
    register(&price_point, TIBBER, vec![]);
    register(
        &price_connection,
        TIBBER,
        vec![("nodes", typing_list(&price_point))],
    );
    register(
        &price_info,
        TIBBER,
        vec![
            ("today", typing_list(&price_point)),
            ("tomorrow", typing_list(&price_point)),
        ],
    );
    register(&subscription, TIBBER, vec![]);
    register(&home, TIBBER, vec![]);
    register(&viewer, TIBBER, vec![("homes", typing_list(&home))]);
    register(&data, TIBBER, vec![]);
    register(&graphql_error, TIBBER, vec![]);
    register(
        &response,
        TIBBER,
        vec![(
            "errors",
            Hint::Union(vec![typing_list(&graphql_error), none_type()]),
        )],
    );
    for class in [
        &price_point,
        &price_connection,
        &price_info,
        &subscription,
        &home,
        &viewer,
        &data,
        &graphql_error,
        &response,
    ] {
        add(class);
    }

    // -- core/emplan.py ---------------------------------------------------------------------
    let required = |description: &str| Field::required().json_schema_extra(described(description));
    let number_range = pydantic_base_model("NumberRange")
        .module(EMPLAN)
        .field(
            "start_of_range",
            Type::Float,
            required("Number that defines the start of the range."),
        )
        .field(
            "end_of_range",
            Type::Float,
            required("Number that defines the end of the range."),
        )
        .build();
    let power_range = pydantic_base_model("PowerRange")
        .module(EMPLAN)
        .field(
            "start_of_range",
            Type::Float,
            required("Power value that defines the start of the range."),
        )
        .field(
            "end_of_range",
            Type::Float,
            required("Power value that defines the end of the range."),
        )
        .field(
            "commodity_quantity",
            Type::Enum(Arc::clone(&commodity)),
            required("The power quantity the values refer to."),
        )
        .build();
    let element = pydantic_base_model("FRBCOperationModeElement")
        .module(EMPLAN)
        .field(
            "fill_level_range",
            model_type(&number_range),
            required("Fill level range for this element."),
        )
        .field(
            "fill_rate",
            model_type(&number_range),
            required("Change in fill level per second for this mode."),
        )
        .field(
            "power_ranges",
            Type::list(model_type(&power_range)),
            required("Power produced/consumed per commodity."),
        )
        .field(
            "running_costs",
            Type::optional(model_type(&number_range)),
            Field::default(Value::None).json_schema_extra(described(
                "Additional costs per second (excluding commodity cost).",
            )),
        )
        .build();
    let operation_mode = pydantic_base_model("FRBCOperationMode")
        .module(EMPLAN)
        .field(
            "id",
            Type::Str,
            required("Unique ID of the operation mode within the actuator."),
        )
        .field(
            "diagnostic_label",
            Type::optional(Type::Str),
            Field::default(Value::None)
                .json_schema_extra(described("Human-readable label for diagnostics.")),
        )
        .field(
            "elements",
            Type::list(model_type(&element)),
            required("Properties of the mode depending on fill level."),
        )
        .field(
            "abnormal_condition_only",
            Type::Bool,
            required("True if mode is for abnormal conditions only."),
        )
        .build();
    for class in [&number_range, &power_range, &element, &operation_mode] {
        register(class, EMPLAN, vec![]);
        add(class);
    }

    // -- prediction/pvforecastakkudoktor.py ------------------------------------------------
    let horizon = pydantic_base_model("AkkudoktorForecastHorizon")
        .module(FORECAST)
        .field("altitude", Type::Int, Field::required())
        .field("azimuthFrom", Type::Float, Field::required())
        .field("azimuthTo", Type::Float, Field::required())
        .build();
    let ints = || Type::list(Type::Int);
    let meta = pydantic_base_model("AkkudoktorForecastMeta")
        .module(FORECAST)
        .field("lat", Type::Float, Field::required())
        .field("lon", Type::Float, Field::required())
        .field("power", ints(), Field::required())
        .field("azimuth", ints(), Field::required())
        .field("tilt", ints(), Field::required())
        .field("timezone", Type::Str, Field::required())
        .field("albedo", Type::Float, Field::required())
        .field("past_days", Type::Int, Field::required())
        .field("inverterEfficiency", Type::Float, Field::required())
        .field("powerInverter", ints(), Field::required())
        .field("cellCoEff", Type::Float, Field::required())
        .field("range", Type::Bool, Field::required())
        .field(
            "horizont",
            Type::list(Type::list(model_type(&horizon))),
            Field::required(),
        )
        .field("horizontString", Type::list(Type::Str), Field::required())
        .field_validator(
            &["power", "azimuth", "tilt", "powerInverter"],
            "ensure_list",
            before(|value| {
                Ok(match value {
                    Value::List(_) => value.clone(),
                    other => Value::List(vec![other.clone()]),
                })
            }),
        )
        .field_validator(
            &["horizont"],
            "normalize_horizont",
            before(|value| {
                if let Value::List(items) = value {
                    match items.first() {
                        Some(Value::Dict(_)) => return Ok(Value::List(vec![value.clone()])),
                        Some(Value::List(_)) => return Ok(value.clone()),
                        _ => {}
                    }
                }
                Ok(value.clone())
            }),
        )
        .field_validator(
            &["horizontString"],
            "parse_horizont_string",
            before(|value| {
                Ok(match value {
                    Value::Str(text) => Value::List(
                        text.split(',')
                            .map(|part| Value::from(eos_time::pystr::strip(part)))
                            .collect(),
                    ),
                    other => other.clone(),
                })
            }),
        )
        .build();
    let floats_optional = || Type::optional(Type::Float);
    let forecast_value = pydantic_base_model("AkkudoktorForecastValue")
        .module(FORECAST)
        .field("datetime", Type::Str, Field::required())
        .field("dcPower", Type::Float, Field::required())
        .field("power", Type::Float, Field::required())
        .field("sunTilt", floats_optional(), Field::required())
        .field("sunAzimuth", floats_optional(), Field::required())
        .field("temperature", floats_optional(), Field::required())
        .field("relativehumidity_2m", floats_optional(), Field::required())
        .field("windspeed_10m", floats_optional(), Field::required())
        .build();
    let forecast = pydantic_base_model("AkkudoktorForecast")
        .module(FORECAST)
        .field("meta", model_type(&meta), Field::required())
        .field(
            "values",
            Type::list(Type::list(model_type(&forecast_value))),
            Field::required(),
        )
        .build();
    let typing_ints = || typing_generic(Builtin::List, vec![builtin(Builtin::Int)]);
    register(&horizon, FORECAST, vec![]);
    register(
        &meta,
        FORECAST,
        vec![
            ("power", typing_ints()),
            ("azimuth", typing_ints()),
            ("tilt", typing_ints()),
            ("powerInverter", typing_ints()),
            (
                "horizont",
                typing_generic(
                    Builtin::List,
                    vec![typing_generic(Builtin::List, vec![class_hint(&horizon)])],
                ),
            ),
            (
                "horizontString",
                typing_generic(Builtin::List, vec![builtin(Builtin::Str)]),
            ),
        ],
    );
    register(&forecast_value, FORECAST, vec![]);
    register(
        &forecast,
        FORECAST,
        vec![(
            "values",
            typing_generic(
                Builtin::List,
                vec![typing_generic(
                    Builtin::List,
                    vec![class_hint(&forecast_value)],
                )],
            ),
        )],
    );
    for class in [&horizon, &meta, &forecast_value, &forecast] {
        add(class);
    }

    // -- optimization/solutionmodel.py -----------------------------------------------------
    let mut slot = pydantic_base_model("TailPlanSlot")
        .module(SOLUTION)
        .field("slot", Type::Int, Field::required())
        .field("hour_from_start", Type::Float, Field::required())
        .field("action", Type::Str, Field::required())
        .field("alternative_action", Type::Str, Field::default(""))
        .field("decision_margin_euro", Type::Float, Field::default(0.0));
    for name in [
        "soc_start_percentage",
        "soc_end_percentage",
        "pv_wh",
        "load_wh",
        "grid_import_wh",
        "grid_export_wh",
        "battery_charge_wh",
        "battery_discharge_wh",
        "import_price_euro_per_kwh",
        "feed_in_tariff_euro_per_kwh",
        "slot_value_euro",
        "remaining_value_euro",
        "ac_charge_factor",
    ] {
        slot = slot.field(name, Type::Float, Field::required());
    }
    let slot = slot
        .field("dc_charge_allowed", Type::Int, Field::required())
        .field("discharge_allowed", Type::Int, Field::required())
        .field("battery_grid_export_factor", Type::Float, Field::required())
        .build();
    let diagnostics = pydantic_base_model("TailDiagnostics")
        .module(SOLUTION)
        .field("slots", Type::Int, Field::default(0))
        .field("slot_hours", Type::Float, Field::default(0.0))
        .field("soc_grid_points", Type::Int, Field::default(0))
        .field(
            "min_import_price_euro_per_kwh",
            Type::Float,
            Field::default(0.0),
        )
        .field(
            "max_import_price_euro_per_kwh",
            Type::Float,
            Field::default(0.0),
        )
        .field(
            "min_feed_in_tariff_euro_per_kwh",
            Type::Float,
            Field::default(0.0),
        )
        .field(
            "max_feed_in_tariff_euro_per_kwh",
            Type::Float,
            Field::default(0.0),
        )
        .field("negative_import_price_slots", Type::Int, Field::default(0))
        .field(
            "positive_battery_export_slots",
            Type::Int,
            Field::default(0),
        )
        .build();
    let floats = || Type::list(Type::Float);
    let curve = pydantic_base_model("TerminalValueCurveReport")
        .module(SOLUTION)
        .field("energy_wh", floats(), Field::required())
        .field("value_euro", floats(), Field::required())
        .field("operating_value_euro", floats(), Field::required())
        .field("continuation_value_euro", floats(), Field::required())
        .field("marginal_euro_per_kwh", floats(), Field::required())
        .field("residual_energy_wh", Type::Float, Field::required())
        .field("window_slots", Type::Int, Field::required())
        .build();
    let mut report = pydantic_base_model("TerminalValueReport").module(SOLUTION);
    for name in [
        "control_horizon_hours",
        "requested_tail_hours",
        "effective_tail_hours",
        "tail_end_hour",
    ] {
        report = report.field(name, Type::Float, Field::required());
    }
    let report = report
        .field("continuation_mode", Type::Str, Field::required())
        .field("mode", Type::Str, Field::required())
        .field("battery_energy_wh", Type::Float, Field::required())
        .field("credited_euro", Type::Float, Field::required())
        .field("tail_operating_euro", Type::Float, Field::default(0.0))
        .field("continuation_value_euro", Type::Float, Field::default(0.0))
        .field(
            "curve",
            Type::optional(model_type(&curve)),
            Field::default(Value::None),
        )
        .field(
            "continuation_curve",
            Type::optional(model_type(&curve)),
            Field::default(Value::None),
        )
        .field(
            "tail_diagnostics",
            Type::optional(model_type(&diagnostics)),
            Field::default(Value::None),
        )
        .field(
            "tail_plan",
            Type::list(model_type(&slot)),
            Field::factory("list", empty_list),
        )
        .field("reason", Type::Str, Field::default(""))
        .build();
    for class in [&slot, &diagnostics, &curve, &report] {
        register(class, SOLUTION, vec![]);
        add(class);
    }

    // -- server/dash/dashsettings.py -------------------------------------------------------
    let dash = eosdash_plan_settings();
    register(&dash, DASH, vec![]);
    add(&dash);

    Registry { models, enums }
}

/// `server/dash/dashsettings.py:EOSdashPlanSettings`.
fn eosdash_plan_settings() -> Arc<ModelClass> {
    let hex_color = || {
        Type::annotated(
            Type::Str,
            vec![Meta::StringConstraints(StringConstraints {
                pattern: Some("^#[0-9A-Fa-f]{6}$".to_owned()),
                ..StringConstraints::default()
            })],
        )
    };
    let alias = || {
        Type::annotated(
            Type::Str,
            vec![Meta::StringConstraints(StringConstraints {
                strip_whitespace: Some(true),
                min_length: Some(1),
                max_length: Some(32),
                ..StringConstraints::default()
            })],
        )
    };
    let line_width = Type::annotated(
        Type::Int,
        vec![Meta::field_info(&Field::required().ge(1).le(5))],
    );
    let extra = |description: &str, example: Option<Value>| {
        let mut pairs = vec![("description".to_owned(), Value::from(description))];
        if let Some(example) = example {
            pairs.push(("examples".to_owned(), Value::List(vec![example])));
        }
        Value::Dict(Dict::from_str_pairs(pairs))
    };
    let dict_field = |description: &str, example: Value| {
        Field::factory("dict", empty_dict).json_schema_extra(extra(description, Some(example)))
    };
    pydantic_base_model("EOSdashPlanSettings")
        .module(DASH)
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
            Type::dict(Type::Str, line_width),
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
}

// --------------------------------------------------------------------------------------
// The golden form
// --------------------------------------------------------------------------------------

/// The private attributes a decoded instance has: `model_post_init` gives a
/// `PydanticBaseModel` its `_uuid`, any other model has none.
fn new_private(class: &ModelClass) -> Option<Vec<(String, Value)>> {
    if class.private.is_empty() {
        None
    } else {
        Some(
            class
                .private
                .iter()
                .map(|(name, factory)| {
                    (
                        name.clone(),
                        factory().expect("the private factories do not raise"),
                    )
                })
                .collect(),
        )
    }
}

/// Returns the value of an encoded input (`parity/pydanticcodec.py:decode`).
pub fn decode(golden: &Golden) -> Value {
    let registry = registry();
    match golden {
        Golden::Null => Value::None,
        Golden::Bool(b) => Value::Bool(*b),
        Golden::Int(int) => Value::from(*int),
        Golden::Float(float) => Value::Float(*float),
        Golden::Str(text) => Value::Str(text.clone()),
        Golden::Bytes(bytes) => Value::Bytes(bytes.clone()),
        Golden::Map(map) => Value::Dict(Dict::from_str_pairs(
            map.iter().map(|(k, v)| (k.clone(), decode(v))).collect(),
        )),
        Golden::List(items) => {
            let Some((Golden::Str(tag), items)) = items.split_first() else {
                panic!("an untagged list in a golden value");
            };
            let all = |items: &[Golden]| items.iter().map(decode).collect::<Vec<_>>();
            match tag.as_str() {
                "int" => Value::Int(Int::from_big(
                    items[0]
                        .as_str()
                        .expect("decimal")
                        .parse::<BigInt>()
                        .expect("an int"),
                )),
                "list" => Value::List(all(items)),
                "tuple" => Value::Tuple(all(items)),
                "set" => Value::Set(py_set(all(items))),
                "frozenset" => Value::FrozenSet(py_set(all(items))),
                "undefined" => core::undefined(),
                "dict" => {
                    let mut dict = Dict::new();
                    for pair in items {
                        let pair = pair.as_list().expect("a pair");
                        dict.insert(decode(&pair[0]), decode(&pair[1]));
                    }
                    Value::Dict(dict)
                }
                "enum" => {
                    let class = &registry.enums[items[0].as_str().expect("class")];
                    class.member(items[1].as_str().expect("member"))
                }
                "model" => {
                    let class = registry.model(items[0].as_str().expect("class"));
                    let dict = items[1]
                        .as_map()
                        .expect("a dict")
                        .iter()
                        .map(|(k, v)| (k.clone(), decode(v)))
                        .collect();
                    let fields_set = items[2]
                        .as_list()
                        .expect("the fields set")
                        .iter()
                        .map(|f| f.as_str().expect("a name").to_owned())
                        .collect();
                    let extra = match &items[3] {
                        Golden::Null => None,
                        Golden::Map(map) => {
                            Some(map.iter().map(|(k, v)| (k.clone(), decode(v))).collect())
                        }
                        other => panic!("extra {other:?}"),
                    };
                    Value::Model(Box::new(ModelInstance {
                        class: Arc::clone(class),
                        dict,
                        fields_set,
                        extra,
                        private: new_private(class),
                    }))
                }
                other => panic!("unknown tag {other}"),
            }
        }
        other => panic!("no pydantic value for {other:?}"),
    }
}

const RESERVED_KEYS: [&str; 5] = ["$f64", "$np", "$nd", "$bytes", "$shared"];

fn tagged(tag: &str, items: impl IntoIterator<Item = Golden>) -> Golden {
    let mut list = vec![Golden::Str(tag.to_owned())];
    list.extend(items);
    Golden::List(list)
}

fn str_map(pairs: &[(String, Value)]) -> Golden {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.clone(), encode(value));
    }
    Golden::Map(map)
}

/// Returns a value in its golden form (`parity/coremodelmodels.py:encode`).
pub fn encode(value: &Value) -> Golden {
    if is_undefined(value) {
        return Golden::List(vec![Golden::Str("undefined".to_owned())]);
    }
    match value {
        Value::None => Golden::Null,
        Value::Bool(b) => Golden::Bool(*b),
        Value::Int(Int::Small(int)) => Golden::Int(*int),
        Value::Int(int) => tagged("int", [Golden::Str(int.to_string())]),
        Value::Float(float) => Golden::Float(*float),
        Value::Str(text) => Golden::Str(text.clone()),
        Value::Bytes(bytes) => Golden::Bytes(bytes.clone()),
        Value::List(items) => tagged("list", items.iter().map(encode)),
        Value::Tuple(items) => tagged("tuple", items.iter().map(encode)),
        Value::Set(items) => tagged("set", items.iter().map(encode)),
        Value::FrozenSet(items) => tagged("frozenset", items.iter().map(encode)),
        Value::Dict(dict) => {
            if dict
                .iter()
                .all(|(k, _)| matches!(k, Value::Str(s) if !RESERVED_KEYS.contains(&s.as_str())))
            {
                let mut map = Map::new();
                for (key, item) in dict.iter() {
                    if let Value::Str(key) = key {
                        map.insert(key.clone(), encode(item));
                    }
                }
                Golden::Map(map)
            } else {
                tagged(
                    "dict",
                    dict.iter()
                        .map(|(k, v)| Golden::List(vec![encode(k), encode(v)])),
                )
            }
        }
        Value::Enum(member) => tagged(
            "enum",
            [
                Golden::Str(member.class.name.clone()),
                Golden::Str(member.name().to_owned()),
            ],
        ),
        Value::Model(model) => tagged(
            "model",
            [
                Golden::Str(model.class.name.clone()),
                str_map(&model.dict),
                Golden::List(
                    model
                        .fields_set_sorted()
                        .into_iter()
                        .map(Golden::Str)
                        .collect(),
                ),
                model
                    .extra
                    .as_ref()
                    .map_or(Golden::Null, |extra| str_map(extra)),
            ],
        ),
        Value::Exception(error) => tagged(
            "exception",
            [
                Golden::Str(error.class.clone()),
                Golden::Str(error.message.clone()),
            ],
        ),
        Value::Ext(ext) => panic!("no golden form for {}", ext.0.type_name()),
    }
}

/// `parity/coremodelmodels.py:build`: an encoded instance as it is, else
/// `Model.model_validate(data)`.
///
/// # Errors
///
/// The `ValidationError` of data the model refuses.
pub fn try_build(model_name: &str, data: &Golden) -> Result<Value, model::Error> {
    if let Golden::List(items) = data
        && items.first() == Some(&Golden::Str("model".to_owned()))
    {
        return Ok(decode(data));
    }
    model::model_validate(registry().model(model_name), &decode(data), None)
}

/// [`try_build`] of data the model accepts.
pub fn build(model_name: &str, data: &Golden) -> Value {
    try_build(model_name, data)
        .unwrap_or_else(|error| panic!("invalid data for {model_name}: {error:?}"))
}

/// `parity/coremodelmodels.py:exception`: the class, `str` and causes of an exception.
pub fn exception(error: &PyError) -> Golden {
    let mut map = Map::new();
    map.insert("type", Golden::Str(error.class.to_owned()));
    map.insert("message", Golden::Str(error.message.clone()));
    if let Some(cause) = &error.cause {
        map.insert("cause", exception(cause));
    }
    Golden::Map(map)
}

/// `parity/pydanticcodec.py:error_outcome`: what a caller sees of a `ValidationError`;
/// `json` is `{"ok": text}` or `{"raised": [class, message]}` (`attempt`).
pub fn error_outcome(error: &ValidationError) -> Golden {
    let json = match error.json() {
        Ok(text) => Golden::map([("ok", Golden::Str(text))]),
        Err(raised) => Golden::map([(
            "raised",
            Golden::List(vec![
                Golden::Str(eos_numeric::PyException::class_name(&raised).to_owned()),
                Golden::Str(raised.to_string()),
            ]),
        )]),
    };
    Golden::map([
        ("title", Golden::Str(error.title.clone())),
        (
            "count",
            Golden::Int(i64::try_from(error.error_count()).expect("few errors")),
        ),
        ("errors", encode(&error.errors())),
        ("str", Golden::Str(error.to_string())),
        ("json", json),
    ])
}

/// The string argument of a call.
pub fn str_arg<'a>(call: &'a eos_parity::Call, name: &str) -> &'a str {
    call.arg(name)
        .and_then(Golden::as_str)
        .unwrap_or_else(|error| panic!("{}: {error}", call.place()))
}
