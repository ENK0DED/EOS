//! Replays the golden cases of `parity/targets/pydanticfeatures.py`: one small model per
//! feature, declared here as the target declares it in Python.

mod common;

use std::sync::{Arc, OnceLock};

use common::Registry;
use common::celsius::{CelsiusObject, CelsiusType};
use eos_parity::{Error, Report, Value as Golden};
use eos_pydantic::adapter::TypeAdapter;
use eos_pydantic::ext::{PathObject, PathType, UuidType};
use eos_pydantic::model;
use eos_pydantic::schema::{
    AliasChoice, AliasPath, Config, ExtType, Extra, Field, FieldValidatorFn, InfNan,
    JsonSchemaMode, Meta, ModelBuilder, ModelClass, ModelValidatorFn, PathItem, Revalidate,
    SerMode, StringConstraints, Type, TypeVar, ValidationAlias,
};
use eos_pydantic::validate::{FnError, Handler, Info, ValidatorFn};
use eos_pydantic::value::{
    CompareOp, Dict, EnumClass, EnumKind, Int, ModelInstance, PyErrorValue, Value, py_eq, py_set,
    try_py_compare,
};
use num_bigint::BigInt;

/// `str.strip()` of Python: Unicode white space and the separators `\x1c` to `\x1f`.
fn py_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
}

fn int_of(value: &Value) -> BigInt {
    match value {
        Value::Int(int) => int.to_big(),
        Value::Bool(b) => BigInt::from(u8::from(*b)),
        other => panic!("not an int: {}", other.repr()),
    }
}

fn field<'a>(model: &'a Value, name: &str) -> &'a Value {
    match model {
        Value::Model(model) => model.get(name).expect("a field"),
        other => panic!("not a model: {}", other.repr()),
    }
}

fn after(
    func: impl Fn(&Value, &Info) -> Result<Value, FnError> + Send + Sync + 'static,
) -> FieldValidatorFn {
    FieldValidatorFn::After(Arc::new(func))
}

/// `1 / n` of Python for an int `n`: the quotient rounded once to the nearest float, halves
/// to even, subnormals and zero included; `ZeroDivisionError` for 0.
fn inverse(n: &BigInt) -> Result<f64, PyErrorValue> {
    use num_traits::{Signed, ToPrimitive, Zero};
    if n.is_zero() {
        return Err(PyErrorValue {
            class: "ZeroDivisionError".into(),
            message: "division by zero".into(),
        });
    }
    let magnitude = n.abs();
    // 1 / m lies in [2**-b, 2**(1 - b)) for b bits; the last place of the result is
    // 2**-k, 53 bits below the leading one or the last place of the subnormals.
    let bits = magnitude.bits();
    let k = (bits + 52).min(1074);
    let doubled = (BigInt::from(1) << (k + 1)) / &magnitude;
    let exact = (&doubled * &magnitude) == (BigInt::from(1) << (k + 1));
    let mut quotient = &doubled >> 1u8;
    let odd = |value: &BigInt| value.bit(0);
    if odd(&doubled) && (!exact || odd(&quotient)) {
        quotient += 1;
    }
    // At most 2**53: exact as a float, and each step below is exact until the last.
    let mut value = quotient.to_f64().expect("at most 2**53");
    // 2**-s for 0 <= s <= 1000, built from its exponent bits.
    let power = |s: u64| f64::from_bits((1023 - s) << 52);
    let mut scale = k;
    while scale > 1000 {
        value *= power(1000);
        scale -= 1000;
    }
    value *= power(scale);
    Ok(if n.is_negative() { -value } else { value })
}

#[allow(
    clippy::too_many_lines,
    reason = "one declaration per model of the target"
)]
/// The module of the classes of `parity/targets/pydanticfeatures.py`.
const FEATURES: &str = "parity.targets.pydanticfeatures";

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        let color = EnumClass::new_in_module(
            FEATURES,
            "Color",
            EnumKind::StrEnum,
            vec![("RED", Value::from("red")), ("GREEN", Value::from("green"))],
            Some("A ``StrEnum`` as most enums of EOS are."),
        );
        let mode = EnumClass::new_in_module(
            FEATURES,
            "Mode",
            EnumKind::StrMixin,
            vec![("AUTO", Value::from("auto")), ("OFF", Value::from("off"))],
            Some("A ``str, Enum`` as ``CurveInterpolation`` is."),
        );
        let level = EnumClass::new_in_module(
            FEATURES,
            "Level",
            EnumKind::Plain,
            vec![("LOW", Value::from(1)), ("HIGH", Value::from(2))],
            Some("An enum without a mixed-in type."),
        );
        let priority = EnumClass::new_in_module(
            FEATURES,
            "Priority",
            EnumKind::IntEnum,
            vec![("LOW", Value::from(1)), ("HIGH", Value::from(2))],
            Some("An ``IntEnum``."),
        );
        let extreme = EnumClass::new_in_module(
            FEATURES,
            "Extreme",
            EnumKind::Plain,
            vec![
                ("INF", Value::Float(f64::INFINITY)),
                ("NAN", Value::Float(f64::NAN)),
            ],
            Some("An enum without a mixed-in type whose values are floats that are not finite."),
        );
        let rank = EnumClass::new_in_module(
            FEATURES,
            "Rank",
            EnumKind::IntMixin,
            vec![("LOW", Value::from(1)), ("HIGH", Value::from(2))],
            Some("An ``int, Enum``."),
        );
        for class in [&color, &mode, &level, &priority, &extreme, &rank] {
            registry.enums.insert(class.name.clone(), Arc::clone(class));
        }

        // Scalars, lax and strict.
        let x = |name: &str, annotation: Type, field: Field| {
            ModelBuilder::new(name)
                .field("x", annotation, field)
                .build()
        };
        let int_field = x("IntField", Type::Int, Field::required());
        let int_strict = x("IntStrict", Type::Int, Field::required().strict(true));
        let float_field = x("FloatField", Type::Float, Field::required());
        let float_strict = x("FloatStrict", Type::Float, Field::required().strict(true));
        let float_finite = x(
            "FloatFinite",
            Type::Float,
            Field::required().allow_inf_nan(false),
        );
        let bool_field = x("BoolField", Type::Bool, Field::required());
        let bool_strict = x("BoolStrict", Type::StrictBool, Field::required());
        let str_field = x("StrField", Type::Str, Field::required());
        let str_strict = x("StrStrict", Type::Str, Field::required().strict(true));
        let bytes_field = x("BytesField", Type::Bytes, Field::required());
        let none_field = x("NoneField", Type::None, Field::required());
        let any_field = x("AnyField", Type::Any, Field::required());
        let optional_int = x("OptionalInt", Type::optional(Type::Int), Field::required());
        let uuid_field = x("UuidField", UuidType::annotation(), Field::required());
        let path_field = x("PathField", PathType::annotation(), Field::required());

        // Constraints.
        let int_bounds = ModelBuilder::new("IntBounds")
            .field("ge", Type::Int, Field::default(0).ge(0))
            .field("gt", Type::Int, Field::default(1).gt(0))
            .field("le", Type::Int, Field::default(0).le(10))
            .field("lt", Type::Int, Field::default(0).lt(10))
            .field("multiple", Type::Int, Field::default(0).multiple_of(900))
            .field("float_bound", Type::Int, Field::default(0).ge(0.0).le(1e3))
            .build();
        let float_bounds = ModelBuilder::new("FloatBounds")
            .field("ge", Type::Float, Field::default(0.0).ge(0))
            .field("gt", Type::Float, Field::default(1.0).gt(0.0))
            .field("le", Type::Float, Field::default(0.0).le(100.0))
            .field("lt", Type::Float, Field::default(0.0).lt(1))
            .field(
                "multiple",
                Type::Float,
                Field::default(0.0).multiple_of(0.5),
            )
            .field(
                "finite_ge",
                Type::Float,
                Field::default(0.0)
                    .ge(-1.5)
                    .allow_inf_nan(false)
                    .strict(true),
            )
            .build();
        let str_constraints = ModelBuilder::new("StrConstraints")
            .field(
                "short",
                Type::Str,
                Field::default("a").min_length(1).max_length(3),
            )
            .field(
                "hexcolor",
                Type::annotated(
                    Type::Str,
                    Meta::string_constraints(None, None, None, Some(r"^#[0-9A-Fa-f]{6}$"), None),
                ),
                Field::default("#000000"),
            )
            .field(
                "sha",
                Type::optional(Type::Str),
                Field::default(Value::None).pattern(r"^[a-f0-9]{4}$"),
            )
            .field(
                "stripped",
                Type::annotated(
                    Type::Str,
                    Meta::string_constraints(None, Some(1), Some(5), None, Some(true)),
                ),
                Field::default("x"),
            )
            .field(
                "ident",
                Type::annotated(
                    Type::Str,
                    Meta::string_constraints(Some(true), Some(1), None, None, None),
                ),
                Field::default("id"),
            )
            .build();
        let list_bounds = ModelBuilder::new("ListBounds")
            .field(
                "items",
                Type::list(Type::Int),
                Field::factory("<lambda>", || Value::List(vec![Value::from(1)]))
                    .min_length(1)
                    .max_length(3),
            )
            .build();
        let set_dict_bounds = ModelBuilder::new("SetDictBounds")
            .field(
                "numbers",
                Type::set(Type::Int),
                Field::factory("<lambda>", || Value::Set(vec![Value::from(1)]))
                    .min_length(1)
                    .max_length(2),
            )
            .field(
                "mapping",
                Type::dict(Type::Str, Type::Int),
                Field::factory("dict", || Value::Dict(Dict::new())).max_length(2),
            )
            .build();

        // Literals and enums.
        let literal_str = x(
            "LiteralStr",
            Type::Literal(vec!["a".into(), "b".into()]),
            Field::required(),
        );
        let literal_mixed = x(
            "LiteralMixed",
            Type::Literal(vec![Value::from(1), Value::Bool(true), Value::from("1")]),
            Field::required(),
        );
        let literal_int = x(
            "LiteralInt",
            Type::Literal(vec![Value::from(-1), Value::from(1)]),
            Field::default(1),
        );
        let enum_fields = |name: &str, config: Config| {
            ModelBuilder::new(name)
                .config(config)
                .field(
                    "color",
                    Type::Enum(Arc::clone(&color)),
                    Field::default(color.member("RED")),
                )
                .field(
                    "mode",
                    Type::Enum(Arc::clone(&mode)),
                    Field::default(mode.member("AUTO")),
                )
                .field(
                    "level",
                    Type::Enum(Arc::clone(&level)),
                    Field::default(level.member("LOW")),
                )
                .build()
        };
        let enum_plain = enum_fields("EnumFields", Config::default());
        let enum_values = enum_fields(
            "EnumValues",
            Config {
                use_enum_values: true,
                ..Config::default()
            },
        );

        // Unions.
        let cat = ModelBuilder::new("Cat")
            .field(
                "kind",
                Type::Literal(vec!["cat".into()]),
                Field::default("cat"),
            )
            .field("lives", Type::Int, Field::default(9))
            .build();
        let dog = ModelBuilder::new("Dog")
            .field(
                "kind",
                Type::Literal(vec!["dog".into()]),
                Field::default("dog"),
            )
            .field("name", Type::Str, Field::default("rex"))
            .build();
        let union = |members: Vec<Type>| Type::Union(members);
        let union_scalars = ModelBuilder::new("UnionScalars")
            .field(
                "int_str",
                union(vec![Type::Int, Type::Str]),
                Field::default(0),
            )
            .field(
                "str_int",
                union(vec![Type::Str, Type::Int]),
                Field::default(0),
            )
            .field(
                "float_int",
                union(vec![Type::Float, Type::Int]),
                Field::default(0.0),
            )
            .field(
                "int_float",
                union(vec![Type::Int, Type::Float]),
                Field::default(0),
            )
            .field(
                "bool_int",
                union(vec![Type::Bool, Type::Int]),
                Field::default(false),
            )
            .field(
                "none_mixed",
                union(vec![Type::Int, Type::Str, Type::None]),
                Field::default(Value::None),
            )
            .build();
        let new_cat = {
            let cat = Arc::clone(&cat);
            move || {
                eos_pydantic::model::model_validate(&cat, &Value::Dict(Dict::new()), None)
                    .expect("a cat")
            }
        };
        let pet = || {
            Type::Annotated(
                Box::new(union(vec![
                    Type::Model(Arc::clone(&cat)),
                    Type::Model(Arc::clone(&dog)),
                ])),
                vec![Meta::Discriminator("kind".into())],
            )
        };
        let tagged_items = ModelBuilder::new("TaggedItems")
            .field(
                "items",
                Type::list(pet()),
                Field::factory("list", || Value::List(Vec::new())),
            )
            .field(
                "by_key",
                Type::dict(Type::Str, pet()),
                Field::factory("dict", || Value::Dict(Dict::new())),
            )
            .field("maybe", Type::optional(pet()), Field::default(Value::None))
            .build();
        let score_a = ModelBuilder::new("ScoreA")
            .field("kind", Type::Literal(vec!["a".into()]), Field::default("a"))
            .field("n", Type::Int, Field::required())
            .build();
        let score_b = ModelBuilder::new("ScoreB")
            .field("kind", Type::Literal(vec!["b".into()]), Field::default("b"))
            .field("n", Type::Float, Field::required())
            .field("flag", Type::Bool, Field::default(false))
            .build();
        let score_first = ModelBuilder::new("ScoreFirst")
            .field("a", Type::Model(Arc::clone(&score_a)), Field::required())
            .field(
                "b",
                union(vec![
                    Type::Model(Arc::clone(&score_a)),
                    Type::Model(Arc::clone(&score_b)),
                ]),
                Field::required(),
            )
            .build();
        let score_other = ModelBuilder::new("ScoreOther")
            .field("a", Type::Model(Arc::clone(&score_a)), Field::required())
            .field("b", Type::Any, Field::required())
            .field("c", Type::Int, Field::default(0))
            .build();
        let scored_unions = ModelBuilder::new("ScoredUnions")
            .field(
                "pair",
                union(vec![
                    Type::Model(Arc::clone(&score_first)),
                    Type::Model(Arc::clone(&score_other)),
                    Type::None,
                ]),
                Field::default(Value::None),
            )
            .field(
                "lists",
                union(vec![
                    Type::list(union(vec![Type::Int, Type::Str])),
                    Type::list(Type::Float),
                    Type::None,
                ]),
                Field::default(Value::None),
            )
            .field(
                "path_or_str",
                union(vec![PathType::annotation(), Type::Str, Type::None]),
                Field::default(Value::None),
            )
            .build();
        let union_models = ModelBuilder::new("UnionModels")
            .field(
                "pet",
                union(vec![
                    Type::Model(Arc::clone(&cat)),
                    Type::Model(Arc::clone(&dog)),
                ]),
                Field::factory("Cat", new_cat),
            )
            .field(
                "shape",
                union(vec![
                    Type::list(Type::Int),
                    Type::dict(Type::Str, Type::Int),
                ]),
                Field::factory("list", || Value::List(Vec::new())),
            )
            .build();
        let tagged = ModelBuilder::new("Tagged")
            .field(
                "pet",
                union(vec![
                    Type::Model(Arc::clone(&cat)),
                    Type::Model(Arc::clone(&dog)),
                ]),
                Field::required().discriminator("kind"),
            )
            .build();

        // Containers and nested models.
        let containers = ModelBuilder::new("Containers")
            .field(
                "items",
                Type::list(Type::Int),
                Field::factory("list", || Value::List(Vec::new())),
            )
            .field(
                "variadic",
                Type::tuple_of(Type::Float),
                Field::default(Value::Tuple(Vec::new())),
            )
            .field(
                "pair",
                Type::Tuple(vec![Type::Int, Type::Str]),
                Field::default(Value::Tuple(vec![Value::from(0), Value::from("")])),
            )
            .field(
                "numbers",
                Type::set(Type::Int),
                Field::factory("set", || Value::Set(Vec::new())),
            )
            .field(
                "mapping",
                Type::dict(Type::Str, Type::Int),
                Field::factory("dict", || Value::Dict(Dict::new())),
            )
            .field(
                "by_int",
                Type::dict(Type::Int, Type::Float),
                Field::factory("dict", || Value::Dict(Dict::new())),
            )
            .build();
        let inner = ModelBuilder::new("Inner")
            .field("a", Type::Int, Field::required())
            .field("b", Type::Str, Field::default("b"))
            .build();
        let outer = ModelBuilder::new("Outer")
            .field("inner", Type::Model(Arc::clone(&inner)), Field::required())
            .field(
                "many",
                Type::list(Type::Model(Arc::clone(&inner))),
                Field::factory("list", || Value::List(Vec::new())),
            )
            .field(
                "maybe",
                Type::optional(Type::Model(Arc::clone(&inner))),
                Field::default(Value::None),
            )
            .build();
        let numbers =
            ModelBuilder::root("Numbers", Type::list(Type::Int), Field::required()).build();
        let numbers_one = {
            let numbers = Arc::clone(&numbers);
            move || {
                eos_pydantic::model::model_validate(
                    &numbers,
                    &Value::List(vec![Value::from(1)]),
                    None,
                )
                .expect("numbers")
            }
        };
        let series = ModelBuilder::root(
            "Series",
            Type::dict(
                Type::Str,
                Type::Union(vec![
                    Type::Str,
                    Type::list(Type::optional(Type::Union(vec![
                        Type::Float,
                        Type::Int,
                        Type::Str,
                    ]))),
                ]),
            ),
            Field::required(),
        )
        .field_validator(
            &["root"],
            "same_lengths",
            after(|value, _| {
                let Value::Dict(dict) = value else {
                    return Ok(value.clone());
                };
                let mut lengths = dict
                    .iter()
                    .filter_map(|(_, item)| match item {
                        Value::List(items) => Some(items.len()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                lengths.sort_unstable();
                lengths.dedup();
                if lengths.len() > 1 {
                    return Err(FnError::Value(
                        "All lists in the dictionary must have the same length.".into(),
                    ));
                }
                Ok(value.clone())
            }),
        )
        .build();
        let has_root = ModelBuilder::new("HasRoot")
            .field(
                "numbers",
                Type::Model(Arc::clone(&numbers)),
                Field::factory("<lambda>", numbers_one),
            )
            .build();

        // Fields.
        let defaults = ModelBuilder::new("Defaults")
            .field("required", Type::Int, Field::required())
            .field("plain", Type::Int, Field::default(5))
            .field(
                "none",
                Type::optional(Type::Str),
                Field::default(Value::None),
            )
            .field(
                "factory",
                Type::list(Type::Int),
                Field::factory("<lambda>", || {
                    Value::List(vec![Value::from(1), Value::from(2)])
                }),
            )
            .field(
                "checked",
                Type::Int,
                Field::default("7").validate_default(true),
            )
            .build();
        let aliases = |name: &str, config: Config| {
            ModelBuilder::new(name)
                .config(config)
                .field("from_", Type::Int, Field::default(0).alias("from"))
                .field(
                    "target",
                    Type::Int,
                    Field::default(0)
                        .validation_alias_name("to")
                        .serialization_alias("destination"),
                )
                .field(
                    "choice",
                    Type::Float,
                    Field::default(0.0).validation_alias(&["pv_wh", "pv_forecast_wh"]),
                )
                .build()
        };
        let aliases_plain = aliases("Aliases", Config::default());
        let aliases_by_name = aliases(
            "AliasesByName",
            Config {
                populate_by_name: true,
                ..Config::default()
            },
        );
        let aliases_forbid = aliases(
            "AliasesForbid",
            Config {
                extra: Extra::Forbid,
                ..Config::default()
            },
        );
        let aliases_allow = aliases(
            "AliasesAllow",
            Config {
                extra: Extra::Allow,
                populate_by_name: true,
                ..Config::default()
            },
        );
        let key = |name: &str| PathItem::Key(name.to_owned());
        let alias_forms = |name: &str, config: Config| {
            ModelBuilder::new(name)
                .config(config)
                .field("plain", Type::Int, Field::default(0).alias("p"))
                .field(
                    "named",
                    Type::Int,
                    Field::default(0).validation_alias_name("n"),
                )
                .field("one", Type::Int, Field::default(0).validation_alias(&["o"]))
                .field(
                    "path",
                    Type::Int,
                    Field::default(0).validation_alias_form(ValidationAlias::Path(AliasPath::new(
                        "a",
                        vec![PathItem::Index(1)],
                    ))),
                )
                .field(
                    "mixed",
                    Type::Int,
                    Field::default(0).validation_alias_form(ValidationAlias::Choices(vec![
                        AliasChoice::Path(AliasPath::new("b", vec![key("c")])),
                        AliasChoice::Name("m".into()),
                        AliasChoice::Path(AliasPath::new("d", vec![PathItem::Index(-1), key("e")])),
                    ])),
                )
                .field(
                    "required",
                    Type::Int,
                    Field::required().validation_alias_form(ValidationAlias::Path(AliasPath::new(
                        "r",
                        vec![PathItem::Index(0)],
                    ))),
                )
                .build()
        };
        let deep_alias = ModelBuilder::new("DeepAlias")
            .field(
                "v",
                Type::Int,
                Field::required().validation_alias_form(ValidationAlias::Path(AliasPath::new(
                    "x",
                    vec![PathItem::Index(0); 999],
                ))),
            )
            .build();
        let alias_forms_forbid = alias_forms(
            "AliasForms",
            Config {
                extra: Extra::Forbid,
                ..Config::default()
            },
        );
        let alias_forms_allow = alias_forms(
            "AliasFormsAllow",
            Config {
                extra: Extra::Allow,
                ..Config::default()
            },
        );
        let alias_forms_by_name = alias_forms(
            "AliasFormsByName",
            Config {
                extra: Extra::Forbid,
                populate_by_name: true,
                ..Config::default()
            },
        );
        let validate_by = |name: &str, config: Config| {
            ModelBuilder::new(name)
                .config(config)
                .field("x", Type::Int, Field::required().alias("xa"))
                .field(
                    "y",
                    Type::Int,
                    Field::default(0).validation_alias_form(ValidationAlias::Choices(vec![
                        AliasChoice::Name("y1".into()),
                        AliasChoice::Path(AliasPath::new("yp", vec![PathItem::Index(0)])),
                    ])),
                )
                .build()
        };
        let validate_by_name = validate_by(
            "ValidateByName",
            Config {
                validate_by_name: Some(true),
                validate_by_alias: Some(false),
                ..Config::default()
            },
        );
        let validate_by_both = validate_by(
            "ValidateByBoth",
            Config {
                validate_by_name: Some(true),
                ..Config::default()
            },
        );
        let validate_alias_off = validate_by(
            "ValidateAliasOff",
            Config {
                validate_by_alias: Some(false),
                ..Config::default()
            },
        );
        let populate_alias_off = validate_by(
            "PopulateAliasOff",
            Config {
                populate_by_name: true,
                validate_by_alias: Some(false),
                ..Config::default()
            },
        );
        let by_name_holder = ModelBuilder::new("ByNameHolder")
            .field(
                "inner",
                Type::optional(Type::Model(validate_by_both.clone())),
                Field::default(Value::None),
            )
            .build();
        // The order of `Field(...)` and `Annotated` metadata, `Field(...)` inside `Annotated`.
        let annotated =
            |inner: Type, metadata: Vec<Meta>| Type::Annotated(Box::new(inner), metadata);
        let metadata_order = ModelBuilder::new("MetadataOrder")
            .field(
                "union",
                annotated(
                    union(vec![Type::Str, Type::list(Type::Int)]),
                    vec![Meta::MaxLen(2)],
                ),
                Field::default("").min_length(5),
            )
            .field(
                "nullable",
                annotated(Type::optional(Type::Int), vec![Meta::Ge(10.into())]),
                Field::default(Value::None).le(3),
            )
            .field(
                "nested",
                annotated(
                    annotated(Type::optional(Type::Int), vec![Meta::Ge(10.into())]),
                    vec![Meta::Le(3.into())],
                ),
                Field::default(Value::None).multiple_of(7),
            )
            .build();
        let field_info = |field: Field| Meta::field_info(&field);
        let annotated_reprs = [
            (
                "field_bounds",
                annotated(Type::Int, vec![field_info(Field::required().ge(1).le(5))]),
            ),
            (
                "bare_bounds",
                annotated(Type::Int, vec![Meta::Ge(1.into()), Meta::Le(5.into())]),
            ),
            (
                "field_text",
                annotated(
                    Type::Str,
                    vec![field_info(Field::required().min_length(1).pattern("x"))],
                ),
            ),
            (
                "field_finite",
                annotated(
                    Type::Float,
                    vec![field_info(
                        Field::required().strict(true).allow_inf_nan(false),
                    )],
                ),
            ),
            ("strict", annotated(Type::Int, vec![Meta::Strict(true)])),
            (
                "field_strict",
                annotated(Type::Int, vec![field_info(Field::required().strict(true))]),
            ),
            (
                "field_numbers",
                annotated(
                    Type::Int,
                    vec![field_info(Field::required().gt(0).lt(9).multiple_of(2))],
                ),
            ),
            (
                "field_length",
                annotated(
                    Type::list(Type::Int),
                    vec![field_info(Field::required().max_length(3))],
                ),
            ),
            ("bare_length", annotated(Type::Str, vec![Meta::MinLen(1)])),
            (
                "mixed",
                annotated(
                    Type::Int,
                    vec![field_info(Field::required().ge(1)), Meta::Le(5.into())],
                ),
            ),
            (
                "grouped",
                annotated(
                    Type::Str,
                    vec![Meta::StringConstraints(StringConstraints {
                        strict: Some(true),
                        min_length: Some(1),
                        strip_whitespace: Some(false),
                        ..StringConstraints::default()
                    })],
                ),
            ),
            (
                "grouped_pattern",
                annotated(
                    Type::Str,
                    vec![Meta::StringConstraints(StringConstraints {
                        strip_whitespace: Some(true),
                        max_length: Some(4),
                        pattern: Some("^a".into()),
                        ..StringConstraints::default()
                    })],
                ),
            ),
            (
                "tagged",
                annotated(
                    union(vec![
                        Type::Model(Arc::clone(&cat)),
                        Type::Model(Arc::clone(&dog)),
                    ]),
                    vec![field_info(Field::required().discriminator("kind"))],
                ),
            ),
            (
                "field_lengths",
                annotated(
                    Type::Str,
                    vec![field_info(Field::required().max_length(5).min_length(1))],
                ),
            ),
            (
                "field_keywords",
                annotated(
                    Type::Float,
                    vec![field_info(
                        Field::required().gt(0).strict(true).allow_inf_nan(false),
                    )],
                ),
            ),
            (
                "field_general",
                annotated(
                    Type::Str,
                    vec![field_info(
                        Field::required().pattern("x").allow_inf_nan(false),
                    )],
                ),
            ),
            (
                "field_bounds_reversed",
                annotated(
                    Type::Int,
                    vec![field_info(
                        Field::required().le(9).ge(1).multiple_of(3).lt(8),
                    )],
                ),
            ),
            (
                "field_attributes",
                annotated(
                    Type::Int,
                    vec![field_info(
                        Field::default(3).alias("X").description("flag").ge(5),
                    )],
                ),
            ),
            (
                "field_more",
                annotated(
                    Type::Int,
                    vec![field_info(
                        Field::required()
                            .validation_alias_name("v")
                            .serialization_alias("s")
                            .title("t")
                            .examples(vec![Value::from(1)])
                            .exclude()
                            .frozen()
                            .no_repr()
                            .validate_default(true)
                            .json_schema_extra(Value::Dict(Dict::from_str_pairs(vec![(
                                "a".to_owned(),
                                Value::from(1),
                            )])))
                            .deprecated("old"),
                    )],
                ),
            ),
            (
                "field_factory",
                annotated(
                    Type::list(Type::Int),
                    vec![field_info(Field::factory("list", || {
                        Value::List(Vec::new())
                    }))],
                ),
            ),
        ]
        .into_iter()
        .fold(
            ModelBuilder::new("AnnotatedReprs"),
            |builder, (name, annotation)| {
                builder.field(
                    name,
                    Type::optional(annotation),
                    Field::default(Value::None),
                )
            },
        )
        .build();
        let extra =
            |key: &str| Value::Dict(Dict::from_str_pairs(vec![(key.to_owned(), Value::from(1))]));
        let grouped_after = |constraints: StringConstraints| {
            annotated(
                Type::Str,
                vec![
                    Meta::after("_same_text", |value| Ok(value.clone())),
                    Meta::StringConstraints(constraints),
                ],
            )
        };
        let grouped_after_validator = ModelBuilder::new("GroupedAfterValidator")
            .field(
                "x",
                grouped_after(StringConstraints {
                    strip_whitespace: Some(true),
                    pattern: Some("^a".into()),
                    ..StringConstraints::default()
                }),
                Field::default(""),
            )
            .field(
                "y",
                grouped_after(StringConstraints {
                    strip_whitespace: Some(true),
                    pattern: Some("^a".into()),
                    min_length: Some(3),
                    max_length: Some(4),
                    ..StringConstraints::default()
                }),
                Field::default(""),
            )
            .build();
        let pets = || {
            union(vec![
                Type::Model(Arc::clone(&cat)),
                Type::Model(Arc::clone(&dog)),
            ])
        };
        let same_pet = || Meta::after("_same_pet", |value| Ok(value.clone()));
        let tagged_after_metadata = ModelBuilder::new("TaggedAfterMetadata")
            .field(
                "after_assigned",
                annotated(pets(), vec![same_pet()]),
                Field::default(Value::None).discriminator("kind"),
            )
            .field(
                "after_inner",
                annotated(
                    pets(),
                    vec![
                        same_pet(),
                        field_info(Field::default(Value::None).discriminator("kind")),
                    ],
                ),
                Field::required(),
            )
            .field(
                "max_len",
                annotated(pets(), vec![Meta::MaxLen(1)]),
                Field::default(Value::None).discriminator("kind"),
            )
            .field(
                "optional_after",
                annotated(Type::optional(pets()), vec![same_pet()]),
                Field::default(Value::None).discriminator("kind"),
            )
            .field(
                "before",
                annotated(
                    pets(),
                    vec![Meta::Before(
                        Arc::new(|value: &Value, _| {
                            Ok(if py_eq(value, &Value::from("c")) {
                                Value::Dict(Dict::from_str_pairs(vec![(
                                    "kind".to_owned(),
                                    Value::from("cat"),
                                )]))
                            } else {
                                value.clone()
                            })
                        }),
                        "_cat_from_c".into(),
                    )],
                ),
                Field::default(Value::None).discriminator("kind"),
            )
            .build();
        let member = |class: &Arc<EnumClass>, name: &str| class.member(name);
        let enum_bounds = ModelBuilder::new("EnumBounds")
            .field(
                "gt_int_enum",
                Type::Float,
                Field::default(5.0).gt(member(&priority, "LOW")),
            )
            .field(
                "gt_int_mixin",
                Type::Float,
                Field::default(5.0).gt(member(&rank, "LOW")),
            )
            .field(
                "multiple_int_enum",
                Type::Float,
                Field::default(4.0).multiple_of(member(&priority, "HIGH")),
            )
            .field(
                "multiple_int_mixin",
                Type::Float,
                Field::default(4.0).multiple_of(member(&rank, "HIGH")),
            )
            .field(
                "le_int_enum",
                Type::optional(Type::Float),
                Field::default(Value::None).le(member(&priority, "HIGH")),
            )
            .build();
        let int_tag = |name: &str, tag: i64| {
            ModelBuilder::new(name)
                .field(
                    "kind",
                    Type::Literal(vec![Value::from(tag)]),
                    Field::required(),
                )
                .field("v", Type::Int, Field::required())
                .build()
        };
        let int_tag_one = int_tag("IntTagOne", 1);
        let int_tag_two = int_tag("IntTagTwo", 2);
        let int_tags = ModelBuilder::new("IntTags")
            .field(
                "x",
                union(vec![
                    Type::Model(Arc::clone(&int_tag_one)),
                    Type::Model(Arc::clone(&int_tag_two)),
                ]),
                Field::default(Value::None).discriminator("kind"),
            )
            .field(
                "level",
                Type::optional(Type::Enum(Arc::clone(&priority))),
                Field::default(Value::None),
            )
            .field(
                "rank",
                Type::optional(Type::Enum(Arc::clone(&rank))),
                Field::default(Value::None),
            )
            .build();
        let annotated_field_info = ModelBuilder::new("AnnotatedFieldInfo")
            .field(
                "x",
                annotated(
                    Type::Int,
                    vec![field_info(
                        Field::default(3).alias("X").description("flag").ge(5),
                    )],
                ),
                Field::required(),
            )
            .field(
                "y",
                annotated(Type::Int, vec![field_info(Field::default(3))]),
                Field::required().alias("Y"),
            )
            .field(
                "z",
                annotated(
                    Type::Int,
                    vec![
                        field_info(Field::required().alias("a")),
                        field_info(Field::default(0).alias("b")),
                    ],
                ),
                Field::required(),
            )
            .field(
                "w",
                annotated(
                    Type::Int,
                    vec![field_info(Field::required().validation_alias_name("v"))],
                ),
                Field::default(1).alias("wa"),
            )
            .field(
                "d",
                annotated(
                    Type::Int,
                    vec![field_info(
                        Field::required().description("d").alias("da").ge(1),
                    )],
                ),
                Field::default(2).le(9).title("t"),
            )
            .field(
                "f",
                annotated(
                    Type::Bool,
                    vec![field_info(Field::required().no_repr().exclude().frozen())],
                ),
                Field::default(false),
            )
            .field(
                "e",
                annotated(
                    Type::Int,
                    vec![field_info(
                        Field::required()
                            .json_schema_extra(extra("a"))
                            .examples(vec![Value::from(1)]),
                    )],
                ),
                Field::default(0).json_schema_extra(Value::Dict(Dict::from_str_pairs(vec![(
                    "b".to_owned(),
                    Value::from(2),
                )]))),
            )
            .field(
                "s",
                annotated(
                    Type::Int,
                    vec![field_info(Field::required().serialization_alias("ss"))],
                ),
                Field::default(4).alias("sa"),
            )
            .field(
                "t",
                annotated(Type::Int, vec![field_info(Field::required().alias("ta"))]),
                Field::default(5).validation_alias_name("tv"),
            )
            .field(
                "n",
                annotated(
                    Type::optional(Type::Int),
                    vec![
                        field_info(Field::default(Value::None).ge(1)),
                        field_info(Field::required().title("n")),
                    ],
                ),
                Field::default(7),
            )
            .field(
                "pet",
                annotated(
                    union(vec![
                        Type::Model(Arc::clone(&cat)),
                        Type::Model(Arc::clone(&dog)),
                    ]),
                    vec![field_info(
                        Field::default(Value::None).discriminator("kind"),
                    )],
                ),
                Field::required(),
            )
            .build();
        // Bounds that only `_validators.py` checks, by Python's order comparisons.
        let bounded = |inner: Type, field: Field| {
            Type::optional(Type::Annotated(
                Box::new(inner),
                vec![Meta::field_info(&field)],
            ))
        };
        let ordered_bounds = [
            (
                "pair",
                bounded(
                    Type::TupleOf(Box::new(Type::Int)),
                    Field::required().gt(Value::Tuple(vec![1.into(), 2.into()])),
                ),
            ),
            (
                "data",
                bounded(
                    Type::Bytes,
                    Field::required().ge(Value::Bytes(b"b".to_vec())),
                ),
            ),
            (
                "items",
                bounded(
                    Type::list(Type::Any),
                    Field::required().lt(Value::List(vec![1.into(), "a".into()])),
                ),
            ),
            (
                "tags",
                bounded(
                    Type::frozenset(Type::Int),
                    Field::required().le(Value::FrozenSet(vec![1.into(), 2.into()])),
                ),
            ),
        ]
        .into_iter()
        .fold(
            ModelBuilder::new("OrderedBounds"),
            |builder, (name, annotation)| {
                builder.field(name, annotation, Field::default(Value::None))
            },
        )
        .build();
        // An iterable that is no sequence of pydantic-core, as a numpy array.
        let as_samples: ValidatorFn = Arc::new(|value, _| {
            Ok(common::samples::SamplesObject::value(match value {
                Value::List(items) => items.clone(),
                _ => vec![Value::Float(0.0), Value::Float(0.5)],
            }))
        });
        let transition_shaped = ModelBuilder::new("TransitionShaped")
            .field("from_", Type::Str, Field::required().alias("from"))
            .field(
                "transition_costs",
                Type::optional(Type::Float),
                Field::default(Value::None),
            )
            .field(
                "transition_duration",
                Type::optional(Type::Int),
                Field::default(Value::None),
            )
            .build();
        let aliased_computed = ModelBuilder::new("AliasedComputed")
            .field("x", Type::Int, Field::default(1).alias("X"))
            .computed_field("y", Type::Int, None, |_| Value::from(2))
            .computed_alias("Y")
            .build();
        let sampled_rates = ModelBuilder::new("SampledRates")
            .field(
                "rates",
                Type::list(Type::Float),
                Field::factory("list", || Value::List(Vec::new())),
            )
            .field(
                "pair",
                Type::tuple_of(Type::Float),
                Field::default(Value::Tuple(Vec::new())),
            )
            .field(
                "unique",
                Type::set(Type::Float),
                Field::factory("set", || Value::Set(Vec::new())),
            )
            .field(
                "short",
                Type::Annotated(
                    Box::new(Type::list(Type::Float)),
                    vec![Meta::field_info(&Field::required().max_length(1))],
                ),
                Field::factory("list", || Value::List(Vec::new())),
            )
            .field(
                "marked",
                Type::list(Type::Float),
                Field::factory("list", || Value::List(Vec::new())),
            )
            .field_validator(
                &["marked"],
                "as_samples",
                FieldValidatorFn::Before(as_samples),
            )
            .build();
        let excluded = ModelBuilder::new("Excluded")
            .config(Config {
                validate_assignment: true,
                ..Config::default()
            })
            .field("shown", Type::Int, Field::default(1))
            .field("hidden", Type::Bool, Field::default(false).exclude())
            .field("fixed", Type::Str, Field::default("f").frozen())
            .build();
        let extra = |name: &str, extra: Extra| {
            ModelBuilder::new(name)
                .config(Config {
                    extra,
                    ..Config::default()
                })
                .field("a", Type::Int, Field::default(0))
                .field("b", Type::Str, Field::default(""))
                .build()
        };
        let extra_forbid = extra("ExtraForbid", Extra::Forbid);
        let extra_ignore = extra("ExtraIgnore", Extra::Ignore);
        let extra_allow = extra("ExtraAllow", Extra::Allow);
        let forbid_inner = extra_forbid.clone();
        let extra_nested = ModelBuilder::new("ExtraNested")
            .config(Config {
                extra: Extra::Forbid,
                ..Config::default()
            })
            .field(
                "inner",
                Type::Model(extra_forbid.clone()),
                Field::try_factory("ExtraForbid", move || {
                    model::model_construct(&forbid_inner, Vec::new())
                }),
            )
            .build();
        let excluded_if = ModelBuilder::new("ExcludedIf")
            .field(
                "threshold",
                Type::optional(Type::Float),
                Field::default(Value::None)
                    .ge(0)
                    .exclude_if(|value| Ok(matches!(value, Value::None))),
            )
            .field(
                "missing",
                Type::dict(Type::Str, Type::list(Type::Int)),
                Field::factory("dict", || Value::Dict(Dict::new()))
                    .exclude_if(|value| Ok(matches!(value, Value::Dict(d) if d.is_empty()))),
            )
            .field(
                "ratio",
                Type::Int,
                Field::default(1).exclude_if(|value| match value {
                    Value::Int(Int::Small(0)) => Err(PyErrorValue {
                        class: "ZeroDivisionError".into(),
                        message: "division by zero".into(),
                    }),
                    // `1 / value > 1` is false for every other int.
                    _ => Ok(false),
                }),
            )
            .field("raw", Type::Bytes, Field::default(Value::Bytes(Vec::new())))
            .computed_field("count", Type::Int, None, |model| {
                match model.get("missing") {
                    Some(Value::Dict(missing)) => {
                        Value::from(i64::try_from(missing.len()).expect("few keys"))
                    }
                    _ => Value::from(0),
                }
            })
            .build();
        let excluded_if_late = ModelBuilder::new("ExcludedIfLate")
            .field("raw", Type::Bytes, Field::default(Value::Bytes(Vec::new())))
            .field(
                "ratio",
                Type::Int,
                Field::default(1).exclude_if(|value| match value {
                    Value::Int(Int::Small(0)) => Err(PyErrorValue {
                        class: "ZeroDivisionError".into(),
                        message: "division by zero".into(),
                    }),
                    // `1 / value > 1` is false for every other int.
                    _ => Ok(false),
                }),
            )
            .build();
        let raising = ModelBuilder::new("Raising")
            .field("n", Type::Int, Field::default(1))
            .field("tag", Type::Str, Field::default(""))
            .try_computed_field("inverse", Type::Float, None, |model| {
                match model.getattr("n")? {
                    Value::Int(n) => inverse(&n.to_big()).map(Value::Float),
                    other => Err(PyErrorValue {
                        class: "TypeError".into(),
                        message: format!(
                            "unsupported operand type(s) for /: 'int' and '{}'",
                            other.type_name()
                        ),
                    }),
                }
            })
            .try_field_serializer(&["tag"], "check_tag", |_, tag| {
                if py_eq(tag, &Value::from("bad")) {
                    return Err(PyErrorValue {
                        class: "TypeError".into(),
                        message: "bad tag".into(),
                    });
                }
                Ok(tag.clone())
            })
            .build();
        let repr_order = ModelBuilder::new("ReprOrder")
            .field("x", Type::Any, Field::default(Value::None))
            .try_computed_field("boom", Type::Int, None, |model| {
                if matches!(model.getattr("x")?, Value::None) {
                    return Ok(Value::from(0));
                }
                Err(PyErrorValue {
                    class: "ValueError".into(),
                    message: "outer".into(),
                })
            })
            .build();
        let needs_field = ModelBuilder::new("NeedsField")
            .field("required", Type::Int, Field::required())
            .try_computed_field("doubled", Type::Int, None, |model| {
                match model.getattr("required")? {
                    Value::Int(n) => Ok(Value::Int(Int::from_big(n.to_big() * 2))),
                    other => Err(PyErrorValue {
                        class: "TypeError".into(),
                        message: format!(
                            "unsupported operand type(s) for *: '{}' and 'int'",
                            other.type_name()
                        ),
                    }),
                }
            })
            .build();
        let tuple_set = ModelBuilder::new("TupleSet")
            .field(
                "x",
                Type::set(Type::Tuple(vec![Type::Int, Type::Int])),
                Field::factory("set", || Value::Set(Vec::new())),
            )
            .build();
        let inf_nan_leaf = |name: &str, inf_nan: InfNan| {
            ModelBuilder::new(name)
                .config(Config {
                    ser_json_inf_nan: inf_nan,
                    ..Config::default()
                })
                .field("f", Type::Float, Field::default(0.0))
                .field("a", Type::Any, Field::default(Value::None))
                .build()
        };
        let inf_nan_leaf_constants = inf_nan_leaf("InfNanLeafConstants", InfNan::Constants);
        let inf_nan_leaf_strings = inf_nan_leaf("InfNanLeafStrings", InfNan::Strings);
        let inf_nan = |name: &str, inf_nan: InfNan| {
            ModelBuilder::new(name)
                .config(Config {
                    ser_json_inf_nan: inf_nan,
                    ..Config::default()
                })
                .field("f", Type::Float, Field::default(0.0))
                .field(
                    "o",
                    Type::optional(Type::Float),
                    Field::default(Value::None),
                )
                .field(
                    "l",
                    Type::list(Type::Float),
                    Field::factory("list", || Value::List(Vec::new())),
                )
                .field(
                    "d",
                    Type::dict(Type::Str, Type::Float),
                    Field::factory("dict", || Value::Dict(Dict::new())),
                )
                .field("a", Type::Any, Field::default(Value::None))
                .field(
                    "al",
                    Type::list(Type::Any),
                    Field::factory("list", || Value::List(Vec::new())),
                )
                .field(
                    "constants_leaf",
                    Type::optional(Type::Model(Arc::clone(&inf_nan_leaf_constants))),
                    Field::default(Value::None),
                )
                .field(
                    "strings_leaf",
                    Type::optional(Type::Model(Arc::clone(&inf_nan_leaf_strings))),
                    Field::default(Value::None),
                )
                .field("any_leaf", Type::Any, Field::default(Value::None))
                .build()
        };
        let keys = |name: &str, inf_nan: InfNan| {
            let dict = || Field::factory("dict", || Value::Dict(Dict::new()));
            ModelBuilder::new(name)
                .config(Config {
                    ser_json_inf_nan: inf_nan,
                    ..Config::default()
                })
                .field("x", Type::Any, Field::default(Value::None))
                .field("t", Type::dict(Type::Float, Type::Int), dict())
                .field(
                    "o",
                    Type::dict(Type::optional(Type::Float), Type::Int),
                    dict(),
                )
                .field(
                    "tup",
                    Type::dict(Type::Tuple(vec![Type::Float, Type::Int]), Type::Int),
                    dict(),
                )
                .field(
                    "ta",
                    Type::dict(Type::TupleOf(Box::new(Type::Any)), Type::Int),
                    dict(),
                )
                .field("a", Type::dict(Type::Any, Type::Int), dict())
                .field(
                    "e",
                    Type::dict(Type::Enum(Arc::clone(&extreme)), Type::Int),
                    dict(),
                )
                .build()
        };
        let keys_null = keys("KeysNull", InfNan::Null);
        let keys_constants = keys("KeysConstants", InfNan::Constants);
        let keys_strings = keys("KeysStrings", InfNan::Strings);
        let inf_nan_null = inf_nan("InfNanNull", InfNan::Null);
        let inf_nan_constants = inf_nan("InfNanConstants", InfNan::Constants);
        let inf_nan_strings = inf_nan("InfNanStrings", InfNan::Strings);
        let passed: eos_pydantic::validate::ValidatorFn =
            Arc::new(|value: &Value, _| Ok(value.clone()));
        let before_model_enum = ModelBuilder::new("BeforeModelEnum")
            .field("level", Type::Enum(Arc::clone(&level)), Field::required())
            .model_validator(
                "copy_input",
                ModelValidatorFn::Before(Arc::new(|data: &Value, _| Ok(data.clone()))),
            )
            .build();
        let enum_kinds = ModelBuilder::new("EnumKinds")
            .field(
                "plain",
                Type::optional(Type::Enum(Arc::clone(&level))),
                Field::default(Value::None),
            )
            .field(
                "str_mixin",
                Type::optional(Type::Enum(Arc::clone(&mode))),
                Field::default(Value::None),
            )
            .field(
                "str_enum",
                Type::optional(Type::Enum(Arc::clone(&color))),
                Field::default(Value::None),
            )
            .field(
                "int_enum",
                Type::optional(Type::Enum(Arc::clone(&priority))),
                Field::default(Value::None),
            )
            .field(
                "passed",
                Type::Annotated(
                    Box::new(Type::optional(Type::Enum(Arc::clone(&color)))),
                    vec![Meta::Before(Arc::clone(&passed), "_passed".into())],
                ),
                Field::default(Value::None),
            )
            .field(
                "passed_path",
                Type::Annotated(
                    Box::new(Type::optional(PathType::annotation())),
                    vec![Meta::Before(Arc::clone(&passed), "_passed".into())],
                ),
                Field::default(Value::None),
            )
            .field(
                "passed_uuid",
                Type::Annotated(
                    Box::new(Type::optional(UuidType::annotation())),
                    vec![Meta::Before(passed, "_passed".into())],
                ),
                Field::default(Value::None),
            )
            .build();
        let any_containers = ModelBuilder::new("AnyContainers")
            .field(
                "anyset",
                Type::set(Type::Any),
                Field::factory("set", || Value::Set(Vec::new())),
            )
            .field(
                "anylist",
                Type::list(Type::Any),
                Field::factory("list", || Value::List(Vec::new())),
            )
            .field(
                "anytuple",
                Type::tuple_of(Type::Any),
                Field::default(Value::Tuple(Vec::new())),
            )
            .build();
        let bare_containers = ModelBuilder::new("BareContainers")
            .field(
                "frozen",
                Type::frozenset(Type::Int),
                Field::default(Value::FrozenSet(Vec::new())),
            )
            .field(
                "bounded",
                Type::frozenset(Type::Int),
                Field::default(Value::FrozenSet(vec![Value::from(1)]))
                    .min_length(1)
                    .max_length(2),
            )
            .field(
                "floats",
                Type::frozenset(Type::Float),
                Field::default(Value::FrozenSet(Vec::new())),
            )
            .field(
                "bare_frozenset",
                Type::bare_frozenset(),
                Field::default(Value::FrozenSet(Vec::new())),
            )
            .field(
                "bare_set",
                Type::bare_set(),
                Field::factory("set", || Value::Set(Vec::new())),
            )
            .field(
                "bare_list",
                Type::bare_list(),
                Field::factory("list", || Value::List(Vec::new())),
            )
            .field(
                "bare_dict",
                Type::bare_dict(),
                Field::factory("dict", || Value::Dict(Dict::new())),
            )
            .field(
                "bare_tuple",
                Type::bare_tuple(),
                Field::default(Value::Tuple(Vec::new())),
            )
            .field(
                "maybe",
                Type::optional(Type::frozenset(Type::Int)),
                Field::default(Value::None),
            )
            .build();
        let doubled = |model: &ModelInstance| match model.get("n") {
            Some(Value::Int(n)) => Value::Int(Int::from_big(n.to_big() * 2)),
            _ => Value::None,
        };
        let window = ModelBuilder::new("Window")
            .field("start", Type::Int, Field::default(0))
            .build();
        let value_window = ModelBuilder::new("ValueWindow")
            .subclass_of(&window)
            .field("start", Type::Int, Field::default(0))
            .field(
                "value",
                Type::optional(Type::Float),
                Field::default(Value::None),
            )
            .build();
        let empty_list = || Value::List(Vec::new());
        let windows = ModelBuilder::new("Windows")
            .field(
                "windows",
                Type::list(TypeVar::bound("WindowT", Type::Model(Arc::clone(&window)))),
                Field::factory("list", empty_list),
            )
            .build();
        let windows_of_values = ModelBuilder::new("Windows[ValueWindow]")
            .generic_of(&windows)
            .field(
                "windows",
                Type::list(Type::Model(Arc::clone(&value_window))),
                Field::factory("list", empty_list),
            )
            .build();
        let value_windows = ModelBuilder::new("ValueWindows")
            .subclass_of(&windows_of_values)
            .field(
                "windows",
                Type::list(Type::Model(Arc::clone(&value_window))),
                Field::factory("list", empty_list),
            )
            .build();
        let pair = ModelBuilder::new("Pair")
            .field(
                "item",
                TypeVar::unbound("AnyT"),
                Field::default(Value::None),
            )
            .field(
                "num",
                Type::optional(TypeVar::constrained("NumT", vec![Type::Int, Type::Str])),
                Field::default(Value::None),
            )
            .build();
        let pair_of_int_str = ModelBuilder::new("Pair[int, str]")
            .generic_of(&pair)
            .field("item", Type::Int, Field::default(Value::None))
            .field(
                "num",
                Type::optional(Type::Str),
                Field::default(Value::None),
            )
            .build();
        let record_t =
            || TypeVar::constrained("RecordT", vec![Type::Model(Arc::clone(&window)), Type::Str]);
        let constrained = ModelBuilder::new("Constrained")
            .field("x", Type::optional(record_t()), Field::default(Value::None))
            .field(
                "items",
                Type::list(record_t()),
                Field::default(empty_list()),
            )
            .field(
                "mixed",
                TypeVar::constrained(
                    "MixedT",
                    vec![Type::Model(Arc::clone(&window)), Type::Float],
                ),
                Field::default(1),
            )
            .field(
                "nested",
                Type::Union(vec![record_t(), Type::Float]),
                Field::default(1),
            )
            .build();
        let generic_fields = ModelBuilder::new("GenericFields")
            .field(
                "plain",
                Type::optional(Type::Model(Arc::clone(&windows))),
                Field::default(Value::None),
            )
            .field(
                "alias",
                Type::optional(Type::Model(Arc::clone(&windows_of_values))),
                Field::default(Value::None),
            )
            .field(
                "sub",
                Type::optional(Type::Model(Arc::clone(&value_windows))),
                Field::default(Value::None),
            )
            .build();
        let no_random_source = || {
            Err(PyErrorValue {
                class: "OSError".into(),
                message: "no random source".into(),
            })
        };
        let factory_raises = ModelBuilder::new("FactoryRaises")
            .field(
                "x",
                Type::Int,
                Field::try_factory("_no_random_source", no_random_source),
            )
            .build();
        // `exclude_defaults` keeps every field that has a field serializer.
        let serialized_defaults = ModelBuilder::new("SerializedDefaults")
            .field("start", Type::Str, Field::default("08:00"))
            .field("duration", Type::Int, Field::default(0))
            .field(
                "late",
                Type::Int,
                Field::try_factory("_no_random_source", no_random_source),
            )
            .field("plain", Type::Int, Field::default(0))
            .field(
                "nothing",
                Type::optional(Type::Int),
                Field::default(Value::None).alias("Nothing"),
            )
            .field_serializer(&["duration"], "duration_text", |_, value| {
                Value::Str(format!("PT{}S", value.str()))
            })
            .serializer_return_type(Type::Str)
            .field_serializer(&["late"], "late_text", |_, value| Value::Str(value.str()))
            .serializer_return_type(Type::Str)
            .field_serializer(&["nothing"], "keep_nothing", |_, value| value.clone())
            .serializer_return_type(Type::optional(Type::Int))
            .build();
        let raises = |class: &'static str| {
            move || -> Result<Value, PyErrorValue> {
                Err(PyErrorValue {
                    class: class.into(),
                    message: "private".into(),
                })
            }
        };
        let root_before = ModelBuilder::root("RootBefore", Type::Int, Field::required())
            .model_validator(
                "nine",
                ModelValidatorFn::Before(Arc::new(|data: &Value, _| {
                    Ok(if py_eq(data, &Value::from(1)) {
                        Value::from(9)
                    } else {
                        data.clone()
                    })
                })),
            )
            .build();
        let root_repr = ModelBuilder::root("RootRepr", Type::Int, Field::required().no_repr())
            .computed_field("extra", Type::Int, None, |_| Value::from(5))
            .build();
        let root_private = ModelBuilder::root("RootPrivate", Type::Int, Field::required())
            .private_attr("_x", || Value::from(5))
            .build();
        let root_private_raises =
            ModelBuilder::root("RootPrivateRaises", Type::Int, Field::required())
                .try_private_attr("_x", raises("ValueError"))
                .build();
        let private_value_error = ModelBuilder::new("PrivateValueError")
            .field("n", Type::Int, Field::default(0))
            .try_private_attr("_token", raises("ValueError"))
            .build();
        let private_assertion_error = ModelBuilder::new("PrivateAssertionError")
            .field("n", Type::Int, Field::default(0))
            .try_private_attr("_token", raises("AssertionError"))
            .build();
        let private_override = ModelBuilder::new("PrivateOverride")
            .config(Config {
                extra: Extra::Allow,
                ..Config::default()
            })
            .field("x", Type::Int, Field::default(1))
            .private_attr("_id", || Value::from(2))
            .build();
        let private_raises = ModelBuilder::new("PrivateRaises")
            .field("n", Type::Int, Field::default(0))
            .try_private_attr("_token", no_random_source)
            .build();
        let assign_computed = ModelBuilder::new("AssignComputed")
            .config(Config {
                validate_assignment: true,
                ..Config::default()
            })
            .field("n", Type::Int, Field::default(1))
            .model_validator(
                "refuse_strings",
                ModelValidatorFn::Before(Arc::new(|data: &Value, _| {
                    if let Value::Dict(dict) = data
                        && dict.iter().any(|(_, value)| matches!(value, Value::Str(_)))
                    {
                        return Err(FnError::Value("no strings".into()));
                    }
                    Ok(data.clone())
                })),
            )
            .computed_field("doubled", Type::Int, None, doubled)
            .build();
        let frozen_computed = ModelBuilder::new("FrozenComputed")
            .config(Config {
                frozen: true,
                ..Config::default()
            })
            .field("n", Type::Int, Field::default(1))
            .computed_field("doubled", Type::Int, None, doubled)
            .build();
        let frozen = ModelBuilder::new("Frozen")
            .config(Config {
                frozen: true,
                ..Config::default()
            })
            .field("a", Type::Int, Field::default(0))
            .build();
        let assigned = ModelBuilder::new("Assigned")
            .config(Config {
                validate_assignment: true,
                extra: Extra::Forbid,
                ..Config::default()
            })
            .field("low", Type::Int, Field::default(0))
            .field("high", Type::Int, Field::default(10))
            .model_validator(
                "ordered",
                ModelValidatorFn::After(Arc::new(|model, _| {
                    let (low, high) = (int_of(field(model, "low")), int_of(field(model, "high")));
                    if low > high {
                        return Err(FnError::Value(format!("low {low} above high {high}")));
                    }
                    Ok(model.clone())
                })),
            )
            .build();
        let assigning = Config {
            validate_assignment: true,
            ..Config::default()
        };
        let self_after_nan = ModelBuilder::new("SelfAfterNan")
            .config(assigning.clone())
            .field("n", Type::Float, Field::default(0.0))
            .field("z", Type::Int, Field::default(0))
            .model_validator(
                "keep",
                ModelValidatorFn::After(Arc::new(|instance, _| Ok(instance.clone()))),
            )
            .model_validator(
                "count",
                ModelValidatorFn::AfterInPlace(Arc::new(|instance, _| {
                    if let Value::Model(model) = instance {
                        let z = match model.get("z") {
                            Some(Value::Int(z)) => z.as_i64().unwrap_or(0),
                            _ => 0,
                        };
                        model.set_dict("z", Value::from(z + 1));
                    }
                    Ok(())
                })),
            )
            .build();
        let private_computed = ModelBuilder::new("PrivateComputed")
            .field("n", Type::Int, Field::default(1))
            .computed_field("_y", Type::Int, None, |_| Value::from(1))
            .build();
        let class_vars = ModelBuilder::new("ClassVars")
            .config(Config {
                validate_assignment: true,
                ..Config::default()
            })
            .class_var("config")
            .class_var("_hidden")
            .field("n", Type::Int, Field::default(0))
            .build();
        let class_vars_frozen = ModelBuilder::new("ClassVarsFrozen")
            .config(Config {
                frozen: true,
                ..Config::default()
            })
            .class_var("config")
            .field("n", Type::Int, Field::default(0))
            .build();
        let class_vars_child = ModelBuilder::new("ClassVarsChild")
            .subclass_of(&class_vars)
            .config(Config {
                validate_assignment: true,
                ..Config::default()
            })
            .field("n", Type::Int, Field::default(0))
            .field("m", Type::Int, Field::default(0))
            .build();
        registry.add(&[
            &self_after_nan,
            &private_computed,
            &class_vars,
            &class_vars_frozen,
            &class_vars_child,
        ]);
        for states in alias_config_states() {
            if let Ok(class) = alias_config_class(&states) {
                registry.add(&[&class]);
            }
        }
        let grow_after = ModelBuilder::new("GrowAfter")
            .config(assigning.clone())
            .field(
                "xs",
                Type::list(Type::Int),
                Field::factory("list", || Value::List(Vec::new())),
            )
            .model_validator(
                "grow",
                ModelValidatorFn::AfterInPlace(Arc::new(|instance, _| {
                    let Value::Model(model) = instance else {
                        return Ok(());
                    };
                    let mut xs = match model.get("xs") {
                        Some(Value::List(xs)) => xs.clone(),
                        _ => return Ok(()),
                    };
                    if xs.len() == 1 {
                        xs.push(Value::from(2));
                    }
                    let seven = xs.first().is_some_and(|x| py_eq(x, &Value::from(7)));
                    if seven {
                        xs.push(Value::from(8));
                    }
                    model.set_dict("xs", Value::List(xs));
                    if seven {
                        return Err(FnError::Value("seven".into()));
                    }
                    Ok(())
                })),
            )
            .build();
        let returns_other = ModelBuilder::new("ReturnsOther")
            .config(assigning.clone())
            .field("n", Type::Int, Field::default(0))
            .model_validator(
                "other",
                ModelValidatorFn::After(Arc::new(|instance, _| {
                    if py_eq(field(instance, "n"), &Value::from(5)) {
                        return Ok(model::model_copy(
                            instance,
                            Some(vec![("n".into(), Value::from(99))]),
                            false,
                        ));
                    }
                    Ok(instance.clone())
                })),
            )
            .build();
        let chained = ModelBuilder::new("Chained")
            .config(assigning.clone())
            .field("n", Type::Int, Field::default(0))
            .model_validator(
                "other",
                ModelValidatorFn::After(Arc::new(|instance, _| {
                    if py_eq(field(instance, "n"), &Value::from(5)) {
                        return Ok(model::model_copy(
                            instance,
                            Some(vec![("n".into(), Value::from(99))]),
                            false,
                        ));
                    }
                    Ok(instance.clone())
                })),
            )
            .model_validator(
                "refuse",
                ModelValidatorFn::After(Arc::new(|instance, _| {
                    if py_eq(field(instance, "n"), &Value::from(99)) {
                        return Err(FnError::Value("ninety nine".into()));
                    }
                    Ok(instance.clone())
                })),
            )
            .build();
        let other_then_mark = ModelBuilder::new("OtherThenMark")
            .field("n", Type::Int, Field::default(0))
            .field("m", Type::Int, Field::default(0))
            .model_validator(
                "other",
                ModelValidatorFn::After(Arc::new(|instance, _| {
                    let n = field(instance, "n");
                    for (from, to) in [(4, 98), (5, 99)] {
                        if py_eq(n, &Value::from(from)) {
                            return Ok(model::model_copy(
                                instance,
                                Some(vec![("n".into(), Value::from(to))]),
                                false,
                            ));
                        }
                    }
                    Ok(instance.clone())
                })),
            )
            .model_validator(
                "mark",
                ModelValidatorFn::AfterInPlace(Arc::new(|instance, _| {
                    let Value::Model(model) = instance else {
                        return Ok(());
                    };
                    let m = match model.get("m") {
                        Some(Value::Int(m)) => Int::from_big(m.to_big() + 1),
                        _ => return Ok(()),
                    };
                    model.set_dict("m", Value::Int(m));
                    model.add_field_set("m");
                    if model.get("n").is_some_and(|n| py_eq(n, &Value::from(99))) {
                        return Err(FnError::Value("marked".into()));
                    }
                    Ok(())
                })),
            )
            .build();
        let wrap_copy = ModelBuilder::new("WrapCopy")
            .config(assigning.clone())
            .field("n", Type::Int, Field::default(0))
            .model_validator(
                "around",
                ModelValidatorFn::Wrap(Arc::new(|data, handler: &mut Handler<'_>, _| {
                    if matches!(data, Value::Model(_)) {
                        return handler.call(&model::model_copy(data, None, false));
                    }
                    handler.call(data)
                })),
            )
            .build();
        let fail_wrap = ModelBuilder::new("FailWrap")
            .config(assigning.clone())
            .field("n", Type::Int, Field::default(0))
            .model_validator(
                "around",
                ModelValidatorFn::Wrap(Arc::new(|data, handler: &mut Handler<'_>, _| {
                    let result = handler.call(data)?;
                    if matches!(data, Value::Model(_)) {
                        return Err(FnError::Value("after".into()));
                    }
                    Ok(result)
                })),
            )
            .build();
        let wrap_assign = ModelBuilder::new("WrapAssign")
            .config(assigning.clone())
            .field("n", Type::Int, Field::default(0))
            .model_validator(
                "around",
                ModelValidatorFn::Wrap(Arc::new(|data, handler: &mut Handler<'_>, _| {
                    if matches!(data, Value::Model(_)) {
                        handler.call(data)?;
                        return Ok(Value::None);
                    }
                    handler.call(data)
                })),
            )
            .build();
        let validated_union = ModelBuilder::new("ValidatedUnion")
            .field(
                "member",
                union(vec![
                    Type::Model(Arc::clone(&other_then_mark)),
                    Type::Model(Arc::clone(&wrap_assign)),
                    Type::Model(Arc::clone(&assign_computed)),
                ]),
                Field::required(),
            )
            .build();
        let privates = ModelBuilder::new("Privates")
            .config(Config {
                extra: Extra::Allow,
                ..assigning.clone()
            })
            .field("x", Type::Int, Field::default(1))
            .private_attr("_cache", || Value::from(0))
            .build();
        let privates_frozen = ModelBuilder::new("PrivatesFrozen")
            .config(Config {
                extra: Extra::Forbid,
                frozen: true,
                ..assigning
            })
            .field("x", Type::Int, Field::default(1))
            .private_attr("_cache", || Value::from(0))
            .build();
        let config_defaults = ModelBuilder::new("ConfigDefaults")
            .config(Config {
                validate_default: true,
                allow_inf_nan: false,
                arbitrary_types_allowed: true,
                ..Config::default()
            })
            .field("a", Type::Int, Field::default("3"))
            .field("b", Type::Float, Field::default(1.0))
            .build();

        // Validators.
        let not_blank = Meta::after("_not_blank", |value| match value.as_str_like() {
            Some(text) if py_strip(text).is_empty() => {
                Err(FnError::Value("must not be blank".into()))
            }
            _ => Ok(value.clone()),
        });
        let field_validators = ModelBuilder::new("FieldValidators")
            .field("before", Type::Int, Field::default(0))
            .field("after", Type::Int, Field::default(0))
            .field("wrap", Type::Int, Field::default(0))
            .field("plain", Type::Int, Field::default(0))
            .field("pair_a", Type::Str, Field::default("a"))
            .field("pair_b", Type::Str, Field::default("b"))
            .field(
                "annotated",
                Type::annotated(
                    Type::Str,
                    [
                        Meta::string_constraints(Some(true), Some(1), None, None, None),
                        vec![not_blank],
                    ]
                    .concat(),
                ),
                Field::default("x"),
            )
            .field_validator(
                &["before"],
                "strip_text",
                FieldValidatorFn::Before(Arc::new(|value, _| {
                    if let Value::Str(text) = value {
                        let stripped = py_strip(text);
                        if stripped == "none" {
                            return Ok(Value::from(0));
                        }
                        return Ok(Value::from(stripped));
                    }
                    Ok(value.clone())
                })),
            )
            .field_validator(
                &["after"],
                "positive",
                after(|value, _| {
                    let int = int_of(value);
                    if int < BigInt::from(0) {
                        return Err(FnError::Value("must not be negative".into()));
                    }
                    if int == BigInt::from(13) {
                        return Err(FnError::Assertion("13 is unlucky".into()));
                    }
                    Ok(Value::Int(Int::from_big(int * 2)))
                }),
            )
            .field_validator(
                &["after"],
                "below_limit",
                after(|value, _| {
                    if int_of(value) > BigInt::from(100) {
                        return Err(FnError::Value(format!("{} is above 100", value.str())));
                    }
                    Ok(value.clone())
                }),
            )
            .field_validator(
                &["wrap"],
                "fallback",
                FieldValidatorFn::Wrap(Arc::new(
                    |value, handler: &mut Handler<'_>, _| match handler.call(value) {
                        Ok(output) => Ok(output),
                        Err(FnError::Validation(_)) if matches!(value, Value::Str(_)) => {
                            Ok(Value::from(-1))
                        }
                        Err(error) => Err(error),
                    },
                )),
            )
            .field_validator(
                &["plain"],
                "length",
                FieldValidatorFn::Plain(Arc::new(|value, _| match value {
                    Value::Str(text) => Ok(Value::from(
                        i64::try_from(text.chars().count()).expect("short"),
                    )),
                    Value::Int(_) => Ok(value.clone()),
                    _ => Err(FnError::Value("expected a string or an int".into())),
                })),
            )
            .field_validator(
                &["pair_a", "pair_b"],
                "not_empty",
                after(|value, info| {
                    if matches!(value, Value::Str(text) if text.is_empty()) {
                        let name = info.field_name.clone().unwrap_or_default();
                        return Err(FnError::Value(format!("{name} must not be empty")));
                    }
                    Ok(value.clone())
                }),
            )
            .build();
        let star_validator = ModelBuilder::new("StarValidator")
            .field("a", Type::Str, Field::default("a"))
            .field("b", Type::Str, Field::default("b"))
            .field_validator(
                &["*"],
                "nonblank",
                after(|value, _| match value.as_str_like() {
                    Some(text) if py_strip(text).is_empty() => Err(FnError::Value("blank".into())),
                    _ => Ok(value.clone()),
                }),
            )
            .build();
        let model_validators = ModelBuilder::new("ModelValidators")
            .field("a", Type::Int, Field::default(0))
            .field("b", Type::Int, Field::default(0))
            .model_validator(
                "from_list",
                ModelValidatorFn::Before(Arc::new(|data, _| match data {
                    Value::List(items) if items.len() == 2 => {
                        Ok(Value::Dict(Dict::from_str_pairs(vec![
                            ("a".into(), items[0].clone()),
                            ("b".into(), items[1].clone()),
                        ])))
                    }
                    other => Ok(other.clone()),
                })),
            )
            .model_validator(
                "from_text",
                ModelValidatorFn::Before(Arc::new(|data, _| match data {
                    Value::Str(text) => Ok(Value::List(text.split(',').map(Value::from).collect())),
                    other => Ok(other.clone()),
                })),
            )
            .model_validator(
                "sum_small",
                ModelValidatorFn::After(Arc::new(|model, _| {
                    if int_of(field(model, "a")) + int_of(field(model, "b")) > BigInt::from(10) {
                        return Err(FnError::Value("sum above 10".into()));
                    }
                    Ok(model.clone())
                })),
            )
            .model_validator(
                "catch",
                ModelValidatorFn::Wrap(Arc::new(|data, handler: &mut Handler<'_>, _| {
                    if py_eq(data, &Value::from("zero")) {
                        return handler.call(&Value::Dict(Dict::from_str_pairs(vec![
                            ("a".into(), Value::from(0)),
                            ("b".into(), Value::from(0)),
                        ])));
                    }
                    handler.call(data)
                })),
            )
            .model_validator(
                "b_not_negative",
                ModelValidatorFn::After(Arc::new(|model, _| {
                    if int_of(field(model, "b")) < BigInt::from(0) {
                        return Err(FnError::Assertion("b is negative".into()));
                    }
                    Ok(model.clone())
                })),
            )
            .build();

        // Serialization.
        let float_of = |model: &ModelInstance, name: &str| match model.get(name) {
            Some(Value::Float(float)) => *float,
            Some(Value::Int(int)) => int.to_f64().expect("a small int"),
            other => panic!("not a float: {other:?}"),
        };
        let computed = ModelBuilder::new("Computed")
            .field("width", Type::Float, Field::default(2.0))
            .field("height", Type::Float, Field::default(3.0))
            .field(
                "tags",
                Type::list(Type::Str),
                Field::factory("list", || Value::List(Vec::new())),
            )
            .computed_field(
                "area",
                Type::Float,
                Some("Width times height."),
                move |model| Value::Float(float_of(model, "width") * float_of(model, "height")),
            )
            .computed_field(
                "tag_count",
                Type::Int,
                Some("The number of tags."),
                |model| match model.get("tags") {
                    Some(Value::List(tags)) => {
                        Value::from(i64::try_from(tags.len()).expect("few tags"))
                    }
                    _ => Value::from(0),
                },
            )
            .field_serializer(&["tags"], "join_tags", |_, tags| match tags {
                Value::List(tags) => {
                    Value::Str(tags.iter().map(Value::str).collect::<Vec<_>>().join(","))
                }
                other => other.clone(),
            })
            .serializer_return_type(Type::Str)
            .build();
        let serializer_returns = |name: &str, ser_json_inf_nan: InfNan| {
            let keep = |_: &ModelInstance, value: &Value| value.clone();
            let mut builder = ModelBuilder::new(name).config(Config {
                ser_json_inf_nan,
                ..Config::default()
            });
            for field in [
                "typed",
                "untyped",
                "any_typed",
                "as_str",
                "as_int",
                "listed",
            ] {
                builder = builder.field(field, Type::Float, Field::default(1.0));
            }
            builder
                .field(
                    "optional",
                    Type::optional(Type::Float),
                    Field::default(Value::None),
                )
                .field_serializer(&["typed"], "keep_typed", keep)
                .serializer_return_type(Type::Float)
                .field_serializer(&["untyped"], "keep_untyped", keep)
                .field_serializer(&["any_typed"], "keep_any", keep)
                .serializer_return_type(Type::Any)
                .field_serializer(&["as_str"], "keep_as_str", keep)
                .serializer_return_type(Type::Str)
                .field_serializer(&["as_int"], "keep_as_int", keep)
                .serializer_return_type(Type::Int)
                .field_serializer(&["listed"], "keep_listed", |_, value| {
                    Value::List(vec![value.clone()])
                })
                .serializer_return_type(Type::list(Type::Float))
                .field_serializer(&["optional"], "keep_optional", keep)
                .serializer_return_type(Type::optional(Type::Float))
        };
        let int_of = |model: &ModelInstance| match model.get("x") {
            Some(Value::Int(x)) => x.as_i64().expect("a small int"),
            other => panic!("not an int: {other:?}"),
        };
        let computed_info = ModelBuilder::new("ComputedInfo")
            .field("x", Type::Int, Field::default(2))
            .computed_field("doubled", Type::Int, Some("Two times x."), move |model| {
                Value::from(2 * int_of(model))
            })
            .computed_alias("Doubled")
            .computed_title("Twice")
            .computed_examples(vec![Value::from(4)])
            .computed_deprecated("use x")
            .computed_json_schema_extra(Value::Dict(Dict::from_str_pairs(vec![(
                "unit".to_owned(),
                Value::from("x"),
            )])))
            .computed_repr(false)
            .computed_field(
                "tripled",
                Type::Int,
                Some("Three times ``x``."),
                move |model| Value::from(3 * int_of(model)),
            )
            .computed_deprecated("True")
            .build();
        let serializer_returns_null = serializer_returns("SerializerReturns", InfNan::Null).build();
        let serializer_returns_constants =
            serializer_returns("SerializerReturnsConstants", InfNan::Constants)
                .subclass_of(&serializer_returns_null)
                .build();
        let dumped = ModelBuilder::new("Dumped")
            .config(Config {
                populate_by_name: true,
                ..Config::default()
            })
            .field("number", Type::Float, Field::default(0.5))
            .field(
                "count",
                Type::optional(Type::Int),
                Field::default(Value::None),
            )
            .field(
                "text",
                Type::Str,
                Field::default("t").serialization_alias("Text"),
            )
            .field(
                "raw",
                Type::Bytes,
                Field::default(Value::Bytes(b"\x00ab".to_vec())),
            )
            .field(
                "color",
                Type::Enum(Arc::clone(&color)),
                Field::default(color.member("GREEN")),
            )
            .field(
                "pair",
                Type::tuple_of(Type::Int),
                Field::default(Value::Tuple(vec![Value::from(1), Value::from(2)])),
            )
            .field(
                "numbers",
                Type::set(Type::Int),
                Field::factory("<lambda>", || {
                    Value::Set(py_set(vec![Value::from(3), Value::from(1), Value::from(2)]))
                }),
            )
            .field(
                "path",
                PathType::annotation(),
                Field::default(PathObject::new("/var/x", true).value()),
            )
            .field(
                "inner",
                Type::optional(Type::Model(Arc::clone(&inner))),
                Field::default(Value::None),
            )
            .field(
                "mapping",
                Type::dict(Type::Str, Type::Any),
                Field::factory("dict", || Value::Dict(Dict::new())),
            )
            .build();
        let depth_inner = ModelBuilder::new("DepthInner")
            .field("a", Type::Any, Field::default(Value::None))
            .field("n", Type::Int, Field::default(0))
            .build();
        let depth_leaf = ModelBuilder::new("DepthLeaf")
            .field("n", Type::Int, Field::default(0))
            .build();
        let new_inner = {
            let class = Arc::clone(&depth_inner);
            move || model::model_construct(&class, Vec::new())
        };
        let depth_once = ModelBuilder::new("DepthOnce")
            .field(
                "i",
                Type::Model(Arc::clone(&depth_inner)),
                Field::try_factory("DepthInner", new_inner.clone()),
            )
            .build();
        let depth_twice = ModelBuilder::new("DepthTwice")
            .field(
                "i",
                Type::Model(Arc::clone(&depth_inner)),
                Field::try_factory("DepthInner", new_inner),
            )
            .field(
                "j",
                Type::optional(Type::Model(Arc::clone(&depth_inner))),
                Field::default(Value::None),
            )
            .build();
        let depth_top = ModelBuilder::new("DepthTop")
            .field("a", Type::Any, Field::default(Value::None))
            .field(
                "l",
                Type::list(Type::Any),
                Field::factory("list", || Value::List(Vec::new())),
            )
            .build();
        let float_defaults = ModelBuilder::new("FloatDefaults")
            .field("plain", Type::Float, Field::default(18))
            .field("maybe", Type::optional(Type::Float), Field::default(2))
            .field(
                "floats",
                Type::list(Type::Float),
                Field::factory("<lambda>", || {
                    Value::List(vec![Value::from(1), Value::from(2.5), Value::Bool(true)])
                }),
            )
            .field(
                "by_key",
                Type::dict(Type::Str, Type::Float),
                Field::factory("<lambda>", || {
                    Value::Dict(Dict::from_str_pairs(vec![("a".into(), Value::from(1))]))
                }),
            )
            .field(
                "pair",
                Type::tuple_of(Type::Float),
                Field::default(Value::Tuple(vec![Value::from(1), Value::from(2)])),
            )
            .field("flag", Type::Float, Field::default(true))
            .field(
                "huge",
                Type::Float,
                Field::default(Value::Int(Int::from_big(BigInt::from(10).pow(400)))),
            )
            .field(
                "either",
                Type::Union(vec![Type::list(Type::Float), Type::Float]),
                Field::default(3),
            )
            .field(
                "with_model",
                Type::Union(vec![Type::Model(Arc::clone(&inner)), Type::Float]),
                Field::default(4),
            )
            .computed_field(
                "doubled",
                Type::Float,
                Some("An int where the return type says float."),
                |_| Value::from(3),
            )
            .build();

        let celsius = || Type::Ext(Arc::new(common::celsius::CelsiusType));
        let temperature_inner = ModelBuilder::new("TemperatureInner")
            .field("c", celsius(), Field::default(CelsiusObject::value(1.0)))
            .build();
        let temperatures = ModelBuilder::new("Temperatures")
            .field("x", celsius(), Field::required())
            .field("o", Type::optional(celsius()), Field::default(Value::None))
            .field(
                "items",
                Type::list(celsius()),
                Field::default(Value::List(Vec::new())),
            )
            .field(
                "keys",
                Type::dict(celsius(), Type::Int),
                Field::default(Value::Dict(Dict::new())),
            )
            .field(
                "pair",
                Type::Tuple(vec![celsius(), Type::Int]),
                Field::default(Value::Tuple(vec![
                    CelsiusObject::value(0.0),
                    Value::from(0),
                ])),
            )
            .field(
                "tags",
                Type::Set(Box::new(celsius())),
                Field::default(Value::Set(Vec::new())),
            )
            .field(
                "u",
                Type::Union(vec![celsius(), Type::Int]),
                Field::default(0),
            )
            .field(
                "inner",
                Type::optional(Type::Model(Arc::clone(&temperature_inner))),
                Field::default(Value::None),
            )
            .build();
        let untyped = ModelBuilder::new("Untyped")
            .config(Config {
                extra: Extra::Allow,
                ..Config::default()
            })
            .field("a", Type::Any, Field::default(Value::None))
            .build();
        registry.add(&[&temperature_inner, &temperatures, &untyped]);
        let parent = ModelBuilder::new("Parent")
            .field("a", Type::Int, Field::default(0))
            .build();
        let child = ModelBuilder::new("Child")
            .subclass_of(&parent)
            .field("a", Type::Int, Field::default(0))
            .field("b", Type::Str, Field::default("s"))
            .build();
        let revalidating = |name: &str, revalidate: Revalidate, base: Option<&Arc<ModelClass>>| {
            let builder = ModelBuilder::new(name).config(Config {
                revalidate_instances: revalidate,
                ..Config::default()
            });
            let builder = builder.field("a", Type::Int, Field::default(0));
            match base {
                Some(base) => builder
                    .subclass_of(base)
                    .field("b", Type::Str, Field::default("s"))
                    .build(),
                None => builder.build(),
            }
        };
        let parent_always = revalidating("ParentAlways", Revalidate::Always, None);
        let child_always = revalidating("ChildAlways", Revalidate::Always, Some(&parent_always));
        let parent_subclass = revalidating("ParentSubclass", Revalidate::SubclassInstances, None);
        let child_subclass = revalidating(
            "ChildSubclass",
            Revalidate::SubclassInstances,
            Some(&parent_subclass),
        );
        let parent_default =
            model::model_validate(&parent, &Value::Dict(Dict::new()), None).expect("Parent()");
        let parent_fields = ModelBuilder::new("ParentFields")
            .field(
                "x",
                Type::Model(Arc::clone(&parent)),
                Field::default(parent_default),
            )
            .field(
                "u",
                Type::Union(vec![Type::Model(Arc::clone(&parent)), Type::Int]),
                Field::default(0),
            )
            .field(
                "items",
                Type::list(Type::Model(Arc::clone(&parent))),
                Field::default(Value::List(Vec::new())),
            )
            .field(
                "always",
                Type::optional(Type::Model(Arc::clone(&parent_always))),
                Field::default(Value::None),
            )
            .build();
        let nested = ModelBuilder::new("Nested")
            .qualname("Holder.Nested")
            .field("x", Type::Int, Field::required())
            .build();
        registry.add(&[
            &nested,
            &parent,
            &child,
            &parent_always,
            &child_always,
            &parent_subclass,
            &child_subclass,
            &parent_fields,
        ]);
        registry.add(&[
            &int_field,
            &int_strict,
            &float_field,
            &float_strict,
            &float_finite,
            &bool_field,
            &bool_strict,
            &str_field,
            &str_strict,
            &bytes_field,
            &none_field,
            &any_field,
            &optional_int,
            &uuid_field,
            &path_field,
            &int_bounds,
            &float_bounds,
            &str_constraints,
            &list_bounds,
            &set_dict_bounds,
            &literal_str,
            &literal_mixed,
            &literal_int,
            &enum_plain,
            &enum_values,
            &cat,
            &dog,
            &union_scalars,
            &union_models,
            &tagged_items,
            &score_a,
            &score_b,
            &score_first,
            &score_other,
            &scored_unions,
            &tagged,
            &containers,
            &inner,
            &outer,
            &numbers,
            &has_root,
            &defaults,
            &aliases_plain,
            &aliases_by_name,
            &aliases_forbid,
            &aliases_allow,
            &excluded,
            &extra_forbid,
            &extra_ignore,
            &extra_allow,
            &extra_nested,
            &excluded_if,
            &excluded_if_late,
            &raising,
            &repr_order,
            &needs_field,
            &tuple_set,
            &any_containers,
            &bare_containers,
            &enum_kinds,
            &before_model_enum,
            &assign_computed,
            &frozen_computed,
            &factory_raises,
            &serialized_defaults,
            &private_raises,
            &series,
            &window,
            &value_window,
            &windows,
            &windows_of_values,
            &value_windows,
            &pair,
            &pair_of_int_str,
            &generic_fields,
            &constrained,
            &deep_alias,
            &inf_nan_leaf_constants,
            &inf_nan_leaf_strings,
            &inf_nan_null,
            &inf_nan_constants,
            &inf_nan_strings,
            &keys_null,
            &keys_constants,
            &keys_strings,
            &frozen,
            &assigned,
            &grow_after,
            &returns_other,
            &chained,
            &other_then_mark,
            &wrap_copy,
            &fail_wrap,
            &wrap_assign,
            &validated_union,
            &privates,
            &privates_frozen,
            &config_defaults,
            &field_validators,
            &star_validator,
            &model_validators,
            &computed,
            &serializer_returns_null,
            &serializer_returns_constants,
            &computed_info,
            &alias_forms_forbid,
            &alias_forms_allow,
            &alias_forms_by_name,
            &validate_by_name,
            &validate_by_both,
            &validate_alias_off,
            &populate_alias_off,
            &by_name_holder,
            &metadata_order,
            &annotated_reprs,
            &ordered_bounds,
            &sampled_rates,
            &transition_shaped,
            &aliased_computed,
            &annotated_field_info,
            &grouped_after_validator,
            &tagged_after_metadata,
            &enum_bounds,
            &int_tag_one,
            &int_tag_two,
            &int_tags,
            &root_before,
            &root_repr,
            &root_private,
            &root_private_raises,
            &private_value_error,
            &private_assertion_error,
            &private_override,
            &dumped,
            &float_defaults,
            &depth_inner,
            &depth_leaf,
            &depth_once,
            &depth_twice,
            &depth_top,
        ]);
        let key_celsius = || Type::Ext(Arc::new(CelsiusType));
        let frozen_class = Arc::clone(registry.model("Frozen"));
        let key_slot = |builder: ModelBuilder, name: &str, key: Type| {
            builder.field(
                name,
                Type::dict(key, Type::Int),
                Field::default(Value::Dict(Dict::new())),
            )
        };
        let mut key_slots = ModelBuilder::new("KeySlots");
        for (name, key) in [
            ("opt_celsius", Type::optional(key_celsius())),
            (
                "ann_celsius",
                Type::Annotated(Box::new(key_celsius()), Vec::new()),
            ),
            ("union_celsius", Type::Union(vec![key_celsius(), Type::Int])),
            ("int_celsius", Type::Union(vec![Type::Int, key_celsius()])),
            ("tuple_celsius", Type::Tuple(vec![key_celsius(), Type::Int])),
            ("opt_any", Type::optional(Type::Any)),
            ("str_key", Type::Str),
            (
                "opt_tuple_float",
                Type::optional(Type::Tuple(vec![Type::Float])),
            ),
            ("float_key", Type::Float),
            ("int_key", Type::Int),
            ("frozen_set", Type::FrozenSet(Box::new(Type::Int))),
            ("frozen_model", Type::Model(Arc::clone(&frozen_class))),
        ] {
            key_slots = key_slot(key_slots, name, key);
        }
        registry.add(&[&key_slots.build()]);
        registry
    })
}

#[test]
fn dumps_at_the_depth_limit() -> Result<(), Error> {
    common::replay_nested_dump("pydantic/features/depth/nested_dump", registry())
}

/// The tuple `257` nested `levels` deep in one-item tuples, built without recursion.
fn deep_tuple(levels: usize) -> Value {
    let mut value = Value::from(257);
    for _ in 0..levels {
        value = Value::Tuple(vec![value]);
    }
    value
}

#[test]
fn keys_and_hashes_of_deep_tuples() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &eos_parity::Case::load("pydantic/features/depth/deep_key")?.calls {
        let levels = call.arg("levels")?.as_usize()?;
        let mut dict = Dict::new();
        dict.insert(deep_tuple(levels), Value::from(1));
        let result = match common::str_arg(call, "op")? {
            "jsonable" => common::encode(
                &eos_pydantic::serialize::to_jsonable_python(&Value::Dict(dict))
                    .expect("a JSON key"),
            ),
            _ => {
                let key = deep_tuple(levels);
                assert!(eos_pydantic::value::py_hashable(&key), "a hashable tuple");
                let hash = eos_pydantic::value::py_hash(&key).expect("a hash");
                let found = common::attempt_py(
                    dict.try_get(&deep_tuple(levels))
                        .map(|found| common::encode(found.expect("the key"))),
                );
                Golden::map([("hash", Golden::Int(hash)), ("found", found)])
            }
        };
        report.add(call.compare_result(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn recursion_errors_of_repr_str_and_eq() -> Result<(), Error> {
    common::replay_deep_value("pydantic/features/depth/deep_value", registry())
}

/// `try_repr_at_depth`, `try_str_at_depth`, `try_py_eq_at_depth` and
/// `try_py_compare_at_depth` with 7 levels open raise where the calls at the count 0 raise
/// on values nested 7 levels deeper.
#[test]
fn recursion_errors_with_open_levels() -> Result<(), Error> {
    common::check_deep_value_at_depth("pydantic/features/depth/deep_value", registry(), 7)
}

#[test]
fn validation_error_json_at_the_depth_limit() -> Result<(), Error> {
    common::replay_deep_error("pydantic/features/depth/deep_error", registry())
}

#[test]
fn int_of_every_kind_of_value() -> Result<(), Error> {
    common::replay_validate("pydantic/features/int/validate", registry())
}

#[test]
fn float_of_every_kind_of_value() -> Result<(), Error> {
    common::replay_validate("pydantic/features/float/validate", registry())
}

#[test]
fn bool_of_every_kind_of_value() -> Result<(), Error> {
    common::replay_validate("pydantic/features/bool/validate", registry())
}

#[test]
fn str_of_every_kind_of_value() -> Result<(), Error> {
    common::replay_validate("pydantic/features/str/validate", registry())
}

#[test]
fn bytes_of_every_kind_of_value() -> Result<(), Error> {
    common::replay_validate("pydantic/features/bytes/validate", registry())
}

#[test]
fn none_any_and_optional() -> Result<(), Error> {
    common::replay_validate("pydantic/features/none_any_optional/validate", registry())
}

#[test]
fn uuid_and_path() -> Result<(), Error> {
    common::replay_validate("pydantic/features/uuid_path/validate", registry())
}

#[test]
fn literals() -> Result<(), Error> {
    common::replay_validate("pydantic/features/literal_enum/validate", registry())
}

#[test]
fn broken_json() -> Result<(), Error> {
    common::replay_validate("pydantic/features/json/validate", registry())
}

#[test]
fn constraints() -> Result<(), Error> {
    common::replay_validate("pydantic/features/constraints/validate", registry())
}

#[test]
fn enums() -> Result<(), Error> {
    common::replay_validate("pydantic/features/enum/validate", registry())
}

#[test]
fn unions() -> Result<(), Error> {
    common::replay_validate("pydantic/features/union/validate", registry())
}

#[test]
fn containers_and_nested_models() -> Result<(), Error> {
    common::replay_validate("pydantic/features/containers/validate", registry())
}

#[test]
fn fields_defaults_aliases_extra() -> Result<(), Error> {
    common::replay_validate("pydantic/features/fields/validate", registry())
}

#[test]
fn field_and_model_validators() -> Result<(), Error> {
    common::replay_validate("pydantic/features/validators/validate", registry())
}

#[test]
fn computed_fields_and_dumps_of_values() -> Result<(), Error> {
    common::replay_validate("pydantic/features/serialization/validate", registry())
}

#[test]
fn assignment() -> Result<(), Error> {
    common::replay_assign("pydantic/features/assign", registry())
}

#[test]
fn ext_types() -> Result<(), Error> {
    common::replay_validate("pydantic/features/ext/validate", registry())
}

#[test]
fn ext_equality() -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/ext_equal")?.calls {
        let class = registry().model(common::str_arg(call, "model")?);
        let validated = |name: &str| -> Result<Value, Error> {
            let data = common::decode(call.arg(name)?, registry());
            Ok(model::model_validate(class, &data, None).expect("a valid input"))
        };
        let (left, right) = (validated("left")?, validated("right")?);
        let equal = eos_pydantic::value::try_py_eq(&left, &right).map(Golden::Bool);
        report.add(call.compare_result(Golden::map([("equal", common::attempt_py(equal))])));
    }
    report.finish();
    Ok(())
}

#[test]
fn raising_comparisons() -> Result<(), Error> {
    use common::celsius::StampObject;
    use eos_pydantic::value::{try_py_eq, try_py_set};
    let single = |key: Value, value: i64| {
        let mut dict = Dict::new();
        dict.insert(key, Value::from(value));
        Value::Dict(dict)
    };
    let set_adapter = TypeAdapter::new(&Type::Set(Box::new(Type::Any)));
    let validate_len = |items: Vec<Value>| match set_adapter
        .validate_python(&Value::List(items), model::ValidateOptions::default())
    {
        Ok(Value::Set(items)) => Ok(Golden::Int(i64::try_from(items.len()).expect("a len"))),
        Ok(other) => panic!("no set: {other:?}"),
        Err(model::Error::Validation(error)) => Err(PyErrorValue {
            class: "ValidationError".into(),
            message: error.to_string(),
        }),
        Err(model::Error::Raised(error)) => Err(error),
    };
    let mut report = Report::new();
    for call in &eos_parity::Case::load("pydantic/features/raising_eq")?.calls {
        let (first, second) = (StampObject::value(), StampObject::value());
        let outcome = match common::str_arg(call, "op")? {
            "dict ==" => try_py_eq(&single(first, 1), &single(second, 1)).map(Golden::Bool),
            "tuple ==" => try_py_eq(
                &Value::Tuple(vec![first]),
                &Value::Tuple(vec![second, Value::from(1)]),
            )
            .map(Golden::Bool),
            "list ==" => try_py_eq(
                &Value::List(vec![first]),
                &Value::List(vec![second, Value::from(1)]),
            )
            .map(Golden::Bool),
            "set" => try_py_set(vec![first, second])
                .map(|items| Golden::Int(i64::try_from(items.len()).expect("a len"))),
            "insert" => {
                let Value::Dict(mut dict) = single(first, 1) else {
                    unreachable!("a dict")
                };
                dict.try_insert(second, Value::from(2))
                    .map(|()| Golden::Null)
            }
            "insert list" => Dict::new()
                .try_insert(Value::List(Vec::new()), Value::from(1))
                .map(|()| Golden::Null),
            "validate set" => validate_len(vec![first, second]),
            _ => validate_len(vec![Value::List(vec![Value::from(1)])]),
        };
        report.add(call.compare_result(common::attempt_py(outcome)));
    }
    report.finish();
    Ok(())
}

#[test]
fn exclude_defaults_dumps() -> Result<(), Error> {
    let class = ModelBuilder::new("CelsiusDefault")
        .field(
            "c",
            Type::Ext(Arc::new(CelsiusType)),
            Field::default(CelsiusObject::value(1.0)),
        )
        .build();
    let options = eos_pydantic::serialize::DumpOptions {
        exclude_defaults: true,
        ..eos_pydantic::serialize::DumpOptions::default()
    };
    let mut report = Report::new();
    for call in &eos_parity::Case::load("pydantic/features/exclude_defaults_dump")?.calls {
        let data = Value::Dict(Dict::from_str_pairs(vec![(
            "c".to_owned(),
            CelsiusObject::value(call.arg("degrees")?.as_f64()?),
        )]));
        let instance = model::model_validate(&class, &data, None).expect("a temperature");
        let outcome = Golden::map([
            (
                "python",
                common::attempt(
                    eos_pydantic::serialize::model_dump(&instance, &options)
                        .map(|v| common::encode(&v)),
                ),
            ),
            (
                "json_mode",
                common::attempt(
                    eos_pydantic::serialize::model_dump_json_mode(&instance, &options)
                        .map(|v| common::encode(&v)),
                ),
            ),
            (
                "json",
                common::attempt(
                    eos_pydantic::serialize::model_dump_json(&instance, &options, None)
                        .map(Golden::Str),
                ),
            ),
        ]);
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

/// The calls of `Early.y` (only the test `early_dumps` uses the class).
static EARLY_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[test]
fn early_dumps() -> Result<(), Error> {
    use std::sync::atomic::Ordering::SeqCst;
    let early = ModelBuilder::new("Early")
        .field("x", Type::Ext(Arc::new(CelsiusType)), Field::required())
        .computed_field("y", Type::Int, None, |_| {
            EARLY_CALLS.fetch_add(1, SeqCst);
            Value::from(3)
        })
        .build();
    let options = eos_pydantic::serialize::DumpOptions::default();
    let mut report = Report::new();
    for call in &eos_parity::Case::load("pydantic/features/early_dump")?.calls {
        let degrees = call.arg("degrees")?.as_f64()?;
        let data = Value::Dict(Dict::from_str_pairs(vec![(
            "x".to_owned(),
            CelsiusObject::value(degrees),
        )]));
        let instance = model::model_validate(&early, &data, None).expect("a temperature");
        let mut outcome = Vec::new();
        for name in ["python", "json_mode", "json"] {
            EARLY_CALLS.store(0, SeqCst);
            let result = match name {
                "python" => eos_pydantic::serialize::model_dump(&instance, &options)
                    .map(|v| common::encode(&v)),
                "json_mode" => eos_pydantic::serialize::model_dump_json_mode(&instance, &options)
                    .map(|v| common::encode(&v)),
                _ => eos_pydantic::serialize::model_dump_json(&instance, &options, None)
                    .map(Golden::Str),
            };
            let calls = i64::try_from(EARLY_CALLS.load(SeqCst)).expect("a count");
            outcome.push((
                name,
                Golden::map([
                    ("result", common::attempt(result)),
                    ("calls", Golden::Int(calls)),
                ]),
            ));
        }
        report.add(call.compare_result(Golden::map(outcome)));
    }
    report.finish();
    Ok(())
}

#[test]
fn ext_adapters() -> Result<(), Error> {
    let celsius = || Type::Ext(Arc::new(CelsiusType));
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/ext_adapter")?.calls {
        let annotation_name = common::str_arg(call, "annotation")?;
        let annotation = match annotation_name {
            "Celsius" => celsius(),
            "list[Celsius]" => Type::list(celsius()),
            "dict[Celsius, int]" => Type::dict(celsius(), Type::Int),
            "Optional[Celsius]" => Type::optional(celsius()),
            "Union[Celsius, int]" => Type::Union(vec![celsius(), Type::Int]),
            "Union[int, Celsius]" => Type::Union(vec![Type::Int, celsius()]),
            "Union[list[Celsius], int]" => Type::Union(vec![Type::list(celsius()), Type::Int]),
            other => panic!("no annotation {other}"),
        };
        let adapter = TypeAdapter::new(&annotation);
        let value = common::decode(call.arg("value")?, registry());
        let mut outcome = vec![
            (
                "python",
                common::attempt(
                    adapter
                        .dump_python(&value, SerMode::Python)
                        .map(|v| common::encode(&v)),
                ),
            ),
            (
                "json_mode",
                common::attempt(
                    adapter
                        .dump_python(&value, SerMode::Json)
                        .map(|v| common::encode(&v)),
                ),
            ),
            (
                "json",
                common::attempt(adapter.dump_json(&value, None).map(Golden::Str)),
            ),
            (
                "jsonable",
                common::attempt(
                    eos_pydantic::serialize::to_jsonable_python(&value).map(|v| common::encode(&v)),
                ),
            ),
        ];
        if annotation_name == "Celsius" {
            for (key, mode) in [
                ("schema_validation", JsonSchemaMode::Validation),
                ("schema_serialization", JsonSchemaMode::Serialization),
            ] {
                let schema = CelsiusType.json_schema(mode).expect("a schema");
                outcome.push((key, common::encode(&schema)));
            }
        }
        report.add(call.compare_result(Golden::map(outcome)));
    }
    report.finish();
    Ok(())
}

/// The annotation of a `union_dump` call.
fn union_dumped(name: &str) -> Type {
    let priority = || Type::Enum(Arc::clone(&registry().enums["Priority"]));
    let celsius = || Type::Ext(Arc::new(CelsiusType));
    let union = |choices: Vec<Type>| Type::Union(choices);
    match name {
        "Union[int, str]" => union(vec![Type::Int, Type::Str]),
        "Union[float, str]" => union(vec![Type::Float, Type::Str]),
        "Union[tuple[int, ...], float]" => union(vec![Type::tuple_of(Type::Int), Type::Float]),
        "Union[list[int], float]" => union(vec![Type::list(Type::Int), Type::Float]),
        "Union[list[str], float]" => union(vec![Type::list(Type::Str), Type::Float]),
        "Union[Optional[int], str]" => union(vec![Type::optional(Type::Int), Type::Str]),
        "Union[Priority, float]" => union(vec![priority(), Type::Float]),
        "Union[dict[str, int], float]" => {
            union(vec![Type::dict(Type::Str, Type::Int), Type::Float])
        }
        "Union[set[int], float]" => union(vec![Type::set(Type::Int), Type::Float]),
        "Union[int, bool]" => union(vec![Type::Int, Type::Bool]),
        "list[Union[int, str]]" => Type::list(union(vec![Type::Int, Type::Str])),
        "dict[str, Union[int, str]]" => Type::dict(Type::Str, union(vec![Type::Int, Type::Str])),
        "Union[list[Celsius], int]" => union(vec![Type::list(celsius()), Type::Int]),
        "dict[Union[Literal[1], Celsius], int]" => Type::dict(
            union(vec![Type::Literal(vec![Value::from(1)]), celsius()]),
            Type::Int,
        ),
        "Union[Literal[1], Celsius]" => union(vec![Type::Literal(vec![Value::from(1)]), celsius()]),
        "Union[Literal[True], Celsius]" => {
            union(vec![Type::Literal(vec![Value::Bool(true)]), celsius()])
        }
        "Union[Literal['a'], Celsius]" => {
            union(vec![Type::Literal(vec![Value::from("a")]), celsius()])
        }
        "list[float]" => Type::list(Type::Float),
        "Union[list[int], list[float]]" => {
            union(vec![Type::list(Type::Int), Type::list(Type::Float)])
        }
        other => panic!("no annotation {other}"),
    }
}

#[test]
fn union_dumps() -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/union_dump")?.calls {
        let adapter = TypeAdapter::new(&union_dumped(common::str_arg(call, "annotation")?));
        let value = common::decode(call.arg("value")?, registry());
        let (options, _, _) = common::dump_options(
            call.arg("options")?,
            eos_pydantic::serialize::DumpOptions::default(),
            registry(),
        )?;
        let dumped = |mode| {
            common::attempt(
                adapter
                    .dump_python_with(&value, mode, &options)
                    .map(|v| common::encode(&v)),
            )
        };
        let outcome = vec![
            ("python", dumped(SerMode::Python)),
            ("json_mode", dumped(SerMode::Json)),
            (
                "json",
                common::attempt(
                    adapter
                        .dump_json_with(&value, None, &options)
                        .map(Golden::Str),
                ),
            ),
        ];
        report.add(call.compare_result(Golden::map(outcome)));
    }
    report.finish();
    Ok(())
}

#[test]
fn ext_core_schema() -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/ext_core_schema")?.calls {
        let description = CelsiusType
            .core_schema_description()
            .expect("a description");
        report.add(call.compare_result(common::encode(&description)));
    }
    report.finish();
    Ok(())
}

#[test]
fn date_error_templates() -> Result<(), Error> {
    use eos_pydantic::errors::{ErrorKind, InputType, LineError, LocItem, ValidationError};
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/date_errors/validate")?.calls {
        let recorded = call.result().expect("a result").get("error")?;
        let Value::List(entries) = common::decode(recorded.get("errors")?, registry()) else {
            panic!("a list of errors");
        };
        let errors = entries
            .iter()
            .map(|entry| {
                let Value::Dict(entry) = entry else {
                    panic!("an error entry")
                };
                let text = |key: &str| entry.get_str(key).cloned().unwrap_or(Value::None);
                let ctx = match text("ctx") {
                    Value::Dict(ctx) => ctx
                        .iter()
                        .map(|(k, v)| (k.str(), v.clone()))
                        .collect::<Vec<_>>(),
                    _ => Vec::new(),
                };
                let kind = ErrorKind::new(
                    &text("type").str(),
                    ctx.iter().map(|(k, v)| (k.as_str(), v.clone())).collect(),
                );
                let mut line = LineError::new(kind, text("input"));
                if let Value::Tuple(loc) = text("loc") {
                    for item in loc.iter().rev() {
                        line = line.with_outer(match item {
                            Value::Int(int) => {
                                LocItem::Int(i64::try_from(int.to_big()).expect("an index"))
                            }
                            other => LocItem::Str(other.str()),
                        });
                    }
                }
                line
            })
            .collect();
        let kind = common::str_arg(call, "kind")?;
        let error = ValidationError {
            title: "DateTypes".into(),
            input_type: if kind == "json" {
                InputType::Json
            } else {
                InputType::Python
            },
            errors,
        };
        report.add(call.compare_result(Golden::map([("error", common::error_outcome(&error))])));
    }
    report.finish();
    Ok(())
}

#[test]
fn declarations_match_the_field_descriptions() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &eos_parity::Case::load("pydantic/features/describe")?.calls {
        let class = registry().model(call.arg("model")?.as_str()?);
        report.add(call.compare_result(common::describe::description(class)));
    }
    report.finish();
    Ok(())
}

#[test]
fn alias_paths_and_lookup_by_alias_or_name() -> Result<(), Error> {
    common::replay_validate("pydantic/features/aliases/validate", registry())
}

#[test]
fn root_models() -> Result<(), Error> {
    common::replay_validate("pydantic/features/root/validate", registry())
}

#[test]
fn generic_models() -> Result<(), Error> {
    common::replay_validate("pydantic/features/generic/validate", registry())
}

#[test]
fn generic_classes() -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/generic/generic_class")?.calls {
        let class = registry().model(common::str_arg(call, "model")?);
        let fields = class
            .fields
            .iter()
            .map(|field| (field.name.clone(), Golden::Str(field.annotation.text())))
            .collect::<Vec<_>>();
        report.add(call.compare_result(Golden::map([
            ("name", Golden::Str(class.name.clone())),
            ("qualname", Golden::Str(class.qualified_name().to_owned())),
            ("fields", Golden::Map(fields.into_iter().collect())),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn generic_equality() -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/generic/equal_across")?.calls {
        let first = registry().model(common::str_arg(call, "first")?);
        let second = registry().model(common::str_arg(call, "second")?);
        let validated =
            |class, data| model::model_validate(class, &common::decode(data, registry()), None);
        let (one, other) = match (
            validated(first, call.arg("first_data")?),
            validated(second, call.arg("second_data")?),
        ) {
            (Ok(Value::Model(one)), Ok(Value::Model(other))) => (one, other),
            (Err(model::Error::Validation(error)), _)
            | (_, Err(model::Error::Validation(error))) => {
                report.add(call.compare_raised(&common::raised_validation(&error)));
                continue;
            }
            _ => panic!("models or a ValidationError"),
        };
        report.add(call.compare_result(Golden::map([
            (
                "equal",
                Golden::Bool(eos_pydantic::value::model_eq(&one, &other)),
            ),
            ("first_is_second", Golden::Bool(one.class.inherits(second))),
            ("second_is_first", Golden::Bool(other.class.inherits(first))),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn factories_that_raise() -> Result<(), Error> {
    common::replay_validate("pydantic/features/factories/validate", registry())
}

#[test]
fn ints_past_the_digit_limit() -> Result<(), Error> {
    common::replay_validate("pydantic/features/huge_int/validate", registry())
}

#[test]
fn subclass_instances() -> Result<(), Error> {
    common::replay_validate("pydantic/features/subclass/validate", registry())
}

#[test]
fn class_attributes() -> Result<(), Error> {
    let module = "parity.targets.pydanticfeatures";
    let declared = |name: &str| match name {
        "IntField" => ModelBuilder::new("IntField").module(module).doc("``int``."),
        "Nested" => ModelBuilder::new("Nested")
            .module(module)
            .qualname("Holder.Nested")
            .doc("A model nested in a class.\n\nIts docstring has two paragraphs.\n"),
        _ => ModelBuilder::new(name).module(module),
    };
    let text = |text: Option<&str>| text.map_or(Golden::Null, |text| Golden::Str(text.to_owned()));
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/class_attributes")?.calls {
        let class = declared(common::str_arg(call, "model")?)
            .field("x", Type::Int, Field::required())
            .build();
        report.add(call.compare_result(Golden::map([
            ("module", text(class.module.as_deref())),
            ("qualname", text(Some(class.qualified_name()))),
            ("doc", text(class.doc.as_deref())),
            ("repr", Golden::Str(class.repr())),
        ])));
    }
    report.finish();
    Ok(())
}

/// Replays `enum_attributes(name)`: [`EnumClass::module`], the name as `__qualname__`,
/// [`EnumClass::doc`], `repr` of the class (`Value::class_repr` of a member) and
/// [`EnumClass::typing_repr`] inside `typing.Optional[...]` and `list[...]`.
#[test]
fn enum_attributes() -> Result<(), Error> {
    let registry = registry();
    let bare = EnumClass::new_in_module(
        FEATURES,
        "Bare",
        EnumKind::Plain,
        vec![("A", Value::from(1))],
        None,
    );
    let text = |text: Option<&str>| text.map_or(Golden::Null, |text| Golden::Str(text.to_owned()));
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/enum_attributes")?.calls {
        let class = match common::str_arg(call, "name")? {
            "Bare" => &bare,
            name => &registry.enums[name],
        };
        let member = class.member(&class.members[0].0);
        report.add(call.compare_result(Golden::map([
            ("module", text(class.module.as_deref())),
            ("qualname", Golden::Str(class.name.clone())),
            ("doc", text(class.doc.as_deref())),
            ("repr", Golden::Str(member.class_repr())),
            (
                "optional",
                Golden::Str(format!("typing.Optional[{}]", class.typing_repr())),
            ),
            (
                "list",
                Golden::Str(format!("list[{}]", class.typing_repr())),
            ),
        ])));
    }
    report.finish();
    Ok(())
}

/// The letters of `ALIAS_CONFIG_STATES` of the recorder: `populate_by_name`,
/// `validate_by_alias` and `validate_by_name` each not given (`N`), `True` (`T`) or `False`
/// (`F`).
fn alias_config_states() -> Vec<String> {
    let mut states = Vec::new();
    for populate in ['N', 'T', 'F'] {
        for by_alias in ['N', 'T', 'F'] {
            for by_name in ['N', 'T', 'F'] {
                states.push(format!("{populate}{by_alias}{by_name}"));
            }
        }
    }
    states
}

/// `alias_config_class(states)` of the recorder: `AliasConfig<states>` with
/// `x: int = Field(alias="a")`.
fn alias_config_class(states: &str) -> Result<Arc<ModelClass>, PyErrorValue> {
    let given = |letter: u8| match letter {
        b'N' => None,
        b'T' => Some(true),
        _ => Some(false),
    };
    let [populate, by_alias, by_name] = states.as_bytes() else {
        panic!("three letters: {states}");
    };
    let mut config = Config {
        validate_by_alias: given(*by_alias),
        validate_by_name: given(*by_name),
        ..Config::default()
    };
    if let Some(populate) = given(*populate) {
        config = config.with_populate_by_name(populate);
    }
    ModelBuilder::new(&format!("AliasConfig{states}"))
        .config(config)
        .field("x", Type::Int, Field::required().alias("a"))
        .try_build()
}

#[test]
fn alias_config_classes() -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/alias_config_class")?.calls {
        let outcome = alias_config_class(common::str_arg(call, "states")?)
            .map(|class| Golden::Str(class.name.clone()))
            .map_err(|error| common::raised(&error));
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn alias_config_validation() -> Result<(), Error> {
    common::replay_validate("pydantic/features/alias_config/validate", registry())
}

#[test]
fn class_reprs() -> Result<(), Error> {
    let registry = registry();
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/class_repr")?.calls {
        let repr = match call.arg("annotation")? {
            Golden::Str(name) if name == "UUID" => UuidType.class_repr(),
            Golden::Str(name) if name == "Path" => PathType.class_repr(),
            Golden::Str(class) => Value::Exception(PyErrorValue {
                class: class.clone(),
                message: String::new(),
            })
            .class_repr(),
            _ => common::decode(call.arg("value")?, registry).class_repr(),
        };
        report.add(call.compare_result(Golden::Str(repr)));
    }
    report.finish();
    Ok(())
}

#[test]
fn metadata_order_and_field_info_in_annotated() -> Result<(), Error> {
    common::replay_validate("pydantic/features/metadata/validate", registry())
}

#[test]
fn annotated_reprs() -> Result<(), Error> {
    let class = registry().model("AnnotatedReprs");
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/annotated_reprs")?.calls {
        let Golden::Str(name) = call.arg("field")? else {
            panic!("no field name in {}", call.label);
        };
        let field = class
            .fields
            .iter()
            .find(|field| &field.name == name)
            .expect("a declared field");
        let Type::Optional(inner) = &field.annotation else {
            panic!("{name} is not Optional");
        };
        let Type::Annotated(_, metadata) = inner.as_ref() else {
            panic!("{name} holds no Annotated");
        };
        let texts = metadata
            .iter()
            .map(|item| Golden::Str(item.text()))
            .collect();
        report.add(call.compare_result(Golden::List(texts)));
    }
    report.finish();
    Ok(())
}

#[test]
fn order_comparisons() -> Result<(), Error> {
    let registry = registry();
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/order")?.calls {
        let op = match common::str_arg(call, "op")? {
            "<" => CompareOp::Lt,
            "<=" => CompareOp::Le,
            ">" => CompareOp::Gt,
            ">=" => CompareOp::Ge,
            other => panic!("no operator {other}"),
        };
        let left = common::decode(call.arg("a")?, registry);
        let right = common::decode(call.arg("b")?, registry);
        let outcome = try_py_compare(&left, &right, op).map(Golden::Bool);
        report.add(call.compare_result(common::attempt_py(outcome)));
    }
    report.finish();
    Ok(())
}

/// `py_compare` against the four operators recorded for each pair: `Less` where `<` holds,
/// `Greater` where `>` does, `Equal` where `<=` does besides, else `None`; an error where
/// any of them raises.
#[test]
fn py_compare_follows_the_operators() -> Result<(), Error> {
    let registry = registry();
    let calls = eos_parity::Case::load("pydantic/features/order")?.calls;
    for pair in calls.chunks(4) {
        let mut holds = Vec::new();
        for call in pair {
            let outcome = call.result().expect("a recorded result");
            holds.push(match outcome.get("ok") {
                Ok(ok) => Some(ok.as_bool()?),
                Err(_) => None,
            });
        }
        let expected = match holds[..] {
            [Some(lt), Some(_), Some(_), Some(_)] if lt => Ok(Some(std::cmp::Ordering::Less)),
            [Some(_), Some(_), Some(gt), Some(_)] if gt => Ok(Some(std::cmp::Ordering::Greater)),
            [Some(_), Some(le), Some(_), Some(_)] if le => Ok(Some(std::cmp::Ordering::Equal)),
            [Some(_), Some(_), Some(_), Some(_)] => Ok(None),
            _ => Err(eos_pydantic::value::Unorderable),
        };
        let left = common::decode(pair[0].arg("a")?, registry);
        let right = common::decode(pair[0].arg("b")?, registry);
        assert_eq!(
            eos_pydantic::value::py_compare(&left, &right),
            expected,
            "{}",
            pair[0].label
        );
    }
    Ok(())
}

#[test]
fn bounds_checked_by_order_comparisons() -> Result<(), Error> {
    common::replay_validate("pydantic/features/order/validate", registry())
}

#[test]
fn iterables_that_are_no_sequence() -> Result<(), Error> {
    common::replay_validate("pydantic/features/iterable/validate", registry())
}

#[test]
fn core_validate_assignment() -> Result<(), Error> {
    common::replay_assign_with(
        "pydantic/features/validate_assignment",
        registry(),
        |instance, name, value| model::validate_assignment(instance, name, value).map(Some),
    )
}

#[test]
fn dump_options() -> Result<(), Error> {
    common::replay_dump("pydantic/features/dump", registry())
}

#[test]
fn aliased_dumps() -> Result<(), Error> {
    common::replay_aliased_dumps("pydantic/features/aliased_dumps", registry())
}

#[test]
fn error_entries() -> Result<(), Error> {
    common::replay_error_entries("pydantic/features/error_entries", registry())
}

#[test]
fn type_adapters() -> Result<(), Error> {
    let inner = registry().model("Inner").clone();
    let algorithm = Type::Literal(vec![
        Value::from("GENETIC"),
        Value::from("GENETIC0"),
        Value::from("OHMRAKEL42"),
    ]);
    let at_least = |bound: i64| {
        Type::optional(Type::annotated(
            Type::Int,
            vec![eos_pydantic::schema::Meta::Ge(Value::from(bound))],
        ))
    };
    let ratio = Type::annotated(
        Type::Float,
        vec![
            eos_pydantic::schema::Meta::Ge(Value::from(0)),
            eos_pydantic::schema::Meta::Le(Value::from(1)),
        ],
    );
    let adapters = std::collections::HashMap::from([
        ("algorithm", TypeAdapter::new(&algorithm)),
        ("count", TypeAdapter::new(&at_least(0))),
        ("workers", TypeAdapter::new(&at_least(1))),
        ("flag", TypeAdapter::new(&Type::Bool)),
        ("ratio", TypeAdapter::new(&ratio)),
        ("ints", TypeAdapter::new(&Type::list(Type::Int))),
        ("inner", TypeAdapter::new(&Type::Model(inner))),
    ]);
    common::replay_adapt("pydantic/features/adapt", registry(), &adapters)
}

#[test]
fn to_jsonable_python() -> Result<(), Error> {
    common::replay_jsonable("pydantic/features/jsonable", registry())
}

#[test]
fn construct() -> Result<(), Error> {
    common::replay_construct("pydantic/features/construct", registry())
}

#[test]
fn construct_with_fields_set() -> Result<(), Error> {
    common::replay_construct_fields_set("pydantic/features/construct_fields_set", registry())
}

#[test]
fn copy() -> Result<(), Error> {
    common::replay_copy("pydantic/features/copy", registry())
}

/// Replays `dict_ops(steps)`: `insert` or `replace`, `remove` and `get_mut` of [`Dict`]
/// for the steps of the recorder, then the items and what each lookup returned; a `swap`
/// is [`Dict::replace`] and its returned value.
#[test]
fn dict_operations() -> Result<(), Error> {
    let registry = registry();
    let missing = || Value::from("missing");
    let mut report = Report::new();
    for call in &eos_parity::Case::load("pydantic/features/dict_ops")?.calls {
        let Value::List(steps) = common::decode(call.arg("steps")?, registry) else {
            panic!("the steps are a list");
        };
        let mut dict = Dict::new();
        let mut found = Vec::new();
        for step in steps {
            let Value::List(mut step) = step else {
                panic!("a step is a list");
            };
            let key = step.remove(1);
            // `d[key] = value` of a key that is there replaces its value in place.
            match step[0].as_str_like() {
                Some("set") if dict.position(&key).is_some() => {
                    dict.replace(&key, step.remove(1));
                }
                Some("set") => dict.insert(key, step.remove(1)),
                Some("swap") => {
                    found.push(dict.replace(&key, step.remove(1)).unwrap_or_else(missing))
                }
                Some("pop") => found.push(dict.remove(&key).unwrap_or_else(missing)),
                _ => found.push(
                    dict.get_mut(&key)
                        .map_or_else(missing, |value| value.clone()),
                ),
            }
        }
        report.add(call.compare_result(Golden::map([
            ("items", common::encode(&Value::Dict(dict))),
            ("found", common::encode(&Value::List(found))),
        ])));
    }
    report.finish();
    Ok(())
}

/// Replays `hash_value(value)`: [`py_hash`](eos_pydantic::value::py_hash) of each value,
/// and [`tuple_hash`](eos_pydantic::value::tuple_hash) of the item hashes of a tuple.
#[test]
fn hashes() -> Result<(), Error> {
    let registry = registry();
    let mut report = Report::new();
    for call in &eos_parity::Case::load("pydantic/features/hash_value")?.calls {
        let value = common::decode(call.arg("value")?, registry);
        let hash = eos_pydantic::value::py_hash(&value).expect("a hash of the crate");
        if let Value::Tuple(items) = &value {
            // The public tuple hash over the hashes of the items gives the same.
            let lanes: Vec<i64> = items
                .iter()
                .map(|item| eos_pydantic::value::py_hash(item).expect("a hash of the crate"))
                .collect();
            assert_eq!(
                eos_pydantic::value::tuple_hash(&lanes),
                call.result().expect("a recorded result").as_i64()?,
                "{}",
                call.label
            );
        }
        report.add(call.compare_result(Golden::Int(hash)));
    }
    report.finish();
    Ok(())
}

#[test]
fn equality() -> Result<(), Error> {
    common::replay_equal("pydantic/features/equal", registry())
}

/// Whether a float NaN is in `value`, in its containers or the fields of a model.
fn holds_nan(value: &Value) -> bool {
    match value {
        Value::Float(float) => float.is_nan(),
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            items.iter().any(holds_nan)
        }
        Value::Dict(dict) => dict.iter().any(|(k, v)| holds_nan(k) || holds_nan(v)),
        Value::Model(model) => model.dict.iter().any(|(_, v)| holds_nan(v)),
        _ => false,
    }
}

#[test]
fn equality_with_itself() -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/equal_self")?.calls {
        let class = registry().model(common::str_arg(call, "model")?);
        let instance = common::validated(class, call.arg("data")?, registry());
        let other = common::str_arg(call, "other")?;
        let equal = match other {
            "itself" => py_eq(&instance, &instance),
            "field itself" => {
                let field = field(&instance, "x");
                py_eq(field, field)
            }
            "copy" | "deep copy" => {
                let copied = model::model_copy(&instance, None, other == "deep copy");
                let equal = py_eq(&instance, &copied);
                if holds_nan(&instance) {
                    // The documented limit: Python's copies share the NaN object, which the
                    // dict comparison takes as equal to itself; the port's copy is a new
                    // value.
                    assert!(!equal, "{}", call.label);
                    call.skip("a copy shares no NaN object: a documented limit");
                    continue;
                }
                equal
            }
            unknown => panic!("no right operand {unknown}"),
        };
        report.add(call.compare_result(Golden::Bool(equal)));
    }
    report.finish();
    Ok(())
}

/// The annotation of `CONSTRAINED_TYPES[name]` of the recorder.
fn constrained_type(name: &str) -> Type {
    let unchanged: eos_pydantic::validate::ValidatorFn =
        Arc::new(|value: &Value, _| Ok(value.clone()));
    match name {
        "Any" => Type::Any,
        "None" => Type::None,
        "bool" => Type::Bool,
        "int" => Type::Int,
        "float" => Type::Float,
        "str" => Type::Str,
        "bytes" => Type::Bytes,
        "Literal['ab', 1]" => Type::Literal(vec![Value::from("ab"), Value::from(1)]),
        "Level" => Type::Enum(Arc::clone(&registry().enums["Level"])),
        "Optional[int]" => Type::optional(Type::Int),
        "Union[int, str]" => Type::Union(vec![Type::Int, Type::Str]),
        "list[int]" => Type::list(Type::Int),
        "tuple[int, ...]" => Type::tuple_of(Type::Int),
        "set[int]" => Type::set(Type::Int),
        "dict[str, int]" => Type::dict(Type::Str, Type::Int),
        "Inner" => Type::Model(Arc::clone(registry().model("Inner"))),
        "UUID" => UuidType::annotation(),
        "Path" => PathType::annotation(),
        "Annotated[int, AfterValidator]" => Type::Annotated(
            Box::new(Type::Int),
            vec![Meta::After(unchanged, "_unchanged".into())],
        ),
        "Annotated[int, PlainValidator]" => Type::Annotated(
            Box::new(Type::Int),
            vec![Meta::Plain(unchanged, "_unchanged".into())],
        ),
        "Color" | "Mode" | "Priority" => Type::Enum(Arc::clone(&registry().enums[name])),
        other => panic!("no constrained type {other}"),
    }
}

/// `x: Annotated[annotation, Field(constraint=bound)]` (`StringConstraints` for
/// `strip_whitespace`).
fn constrained_model(
    annotation: &str,
    constraint: &str,
    bound: &Value,
) -> Result<Arc<ModelClass>, PyErrorValue> {
    let annotation = constrained_type(annotation);
    // The constraints of the `Field(...)` inside `Annotated`.
    let mut field = Field::required();
    let length = || match bound {
        Value::Int(int) => usize::try_from(int.as_i64().expect("a small bound")).expect("a length"),
        other => panic!("a length bound {}", other.repr()),
    };
    field = match constraint {
        "strict" => field.strict(matches!(bound, Value::Bool(true))),
        "gt" => field.gt(bound.clone()),
        "ge" => field.ge(bound.clone()),
        "lt" => field.lt(bound.clone()),
        "le" => field.le(bound.clone()),
        "multiple_of" => field.multiple_of(bound.clone()),
        "min_length" => field.min_length(length()),
        "max_length" => field.max_length(length()),
        "pattern" => field.pattern(bound.as_str_like().expect("a pattern")),
        "allow_inf_nan" => field.allow_inf_nan(matches!(bound, Value::Bool(true))),
        "strip_whitespace" => {
            let constraints = StringConstraints {
                strip_whitespace: Some(matches!(bound, Value::Bool(true))),
                ..StringConstraints::default()
            };
            return ModelBuilder::new("Constrained")
                .field(
                    "x",
                    Type::Annotated(
                        Box::new(annotation),
                        vec![Meta::StringConstraints(constraints)],
                    ),
                    Field::required(),
                )
                .try_build();
        }
        other => panic!("no constraint {other}"),
    };
    let annotated = Type::Annotated(Box::new(annotation), vec![Meta::field_info(&field)]);
    ModelBuilder::new("Constrained")
        .field("x", annotated, Field::required())
        .try_build()
}

#[test]
fn constraints_on_every_type() -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/constrained")?.calls {
        let bound = common::decode(call.arg("bound")?, registry());
        let class = constrained_model(
            common::str_arg(call, "annotation")?,
            common::str_arg(call, "constraint")?,
            &bound,
        );
        let outcome = match class {
            Err(error) => Golden::map([(
                "declaration",
                Golden::List(vec![Golden::Str(error.class), Golden::Str(error.message)]),
            )]),
            Ok(class) => {
                let Value::List(inputs) = common::decode(call.arg("inputs")?, registry()) else {
                    panic!("a list of inputs");
                };
                let results = inputs
                    .iter()
                    .map(|input| {
                        let data = Value::Dict(Dict::from_str_pairs(vec![(
                            "x".to_owned(),
                            input.clone(),
                        )]));
                        match model::model_validate(&class, &data, None) {
                            Ok(Value::Model(instance)) => common::attempt_py(Ok(common::encode(
                                instance.get("x").unwrap_or(&Value::None),
                            ))),
                            Ok(other) => panic!("not a model: {}", other.repr()),
                            Err(model::Error::Validation(error)) => {
                                Golden::map([("error", common::error_outcome(&error))])
                            }
                            Err(model::Error::Raised(error)) => common::attempt_py(Err(error)),
                        }
                    })
                    .collect();
                Golden::map([("results", Golden::List(results))])
            }
        };
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

/// The annotation of `x` in the target's `discriminated` (before `Field(discriminator=...)`).
fn discriminated_annotation(name: &str) -> Type {
    let literal = |tags: &[&str]| Type::Literal(tags.iter().map(|&tag| Value::from(tag)).collect());
    let choice = |class: &str, kind: Type, field: Field, extra: Option<&str>| {
        let mut builder = ModelBuilder::new(class).field("kind", kind, field);
        if let Some(extra) = extra {
            builder = builder.field(extra, Type::Int, Field::default(0));
        }
        Type::Model(builder.build())
    };
    let model = |class: &str| match class {
        "DiscA" => choice(class, literal(&["a"]), Field::required(), Some("n")),
        "DiscA2" => choice(class, literal(&["a"]), Field::required(), Some("m")),
        "DiscC" => choice(class, literal(&["c", "cc"]), Field::required(), Some("n")),
        "DiscD" => choice(class, literal(&["d"]), Field::required().alias("tag"), None),
        "DiscE" => choice(class, literal(&["e"]), Field::required().alias("tag"), None),
        "DiscF" => choice(class, literal(&["f"]), Field::required(), None),
        "DiscStr" => choice(class, Type::Str, Field::required(), None),
        "DiscNoKind" => Type::Model(
            ModelBuilder::new(class)
                .field("n", Type::Int, Field::default(0))
                .build(),
        ),
        "DiscUnionLiteral" => choice(
            class,
            Type::Union(vec![literal(&["u"]), literal(&["v"])]),
            Field::required(),
            None,
        ),
        "DiscBefore" | "DiscAfter" => {
            let unchanged: eos_pydantic::validate::ValidatorFn =
                Arc::new(|value: &Value, _: &Info| Ok(value.clone()));
            let (tag, meta) = if class == "DiscBefore" {
                ("b", Meta::Before(unchanged, "_unchanged".into()))
            } else {
                ("t", Meta::After(unchanged, "_unchanged".into()))
            };
            choice(
                class,
                Type::Annotated(Box::new(literal(&[tag])), vec![meta]),
                Field::required(),
                None,
            )
        }
        other => panic!("no choice {other}"),
    };
    let union = |classes: &[&str]| Type::Union(classes.iter().map(|&class| model(class)).collect());
    // `_validator_named_f`: two functions named `f`, one shared `DiscA`.
    let named_f = |keep: bool| -> Meta {
        let f: eos_pydantic::validate::ValidatorFn = if keep {
            Arc::new(|value: &Value, _: &Info| Ok(value.clone()))
        } else {
            Arc::new(|_: &Value, _: &Info| Ok(Value::None))
        };
        Meta::After(f, "f".into())
    };
    let disc_a = model("DiscA");
    let with = |metadata: Vec<Meta>| Type::Annotated(Box::new(disc_a.clone()), metadata);
    let keep = named_f(true);
    match name {
        "DiscA f | DiscA other f" => {
            return Type::Union(vec![with(vec![keep]), with(vec![named_f(false)])]);
        }
        // `typing.Union` keeps one of two equal members.
        "DiscA f | DiscA f" => return with(vec![keep]),
        "DiscA f | DiscA f f" => {
            return Type::Union(vec![
                with(vec![keep.clone()]),
                with(vec![keep.clone(), keep]),
            ]);
        }
        "DiscA | DiscA f" => return Type::Union(vec![disc_a.clone(), with(vec![keep])]),
        _ => {}
    }
    match name {
        "DiscA" => model("DiscA"),
        "list[DiscA | DiscC]" => Type::list(union(&["DiscA", "DiscC"])),
        "DiscA | int" => Type::Union(vec![model("DiscA"), Type::Int]),
        "DiscA | DiscC | None" => Type::Union(vec![model("DiscA"), model("DiscC"), Type::None]),
        other => union(&other.split(" | ").collect::<Vec<_>>()),
    }
}

#[test]
fn discriminated_unions() -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/discriminated")?.calls {
        let annotation = Type::Annotated(
            Box::new(discriminated_annotation(common::str_arg(
                call,
                "declaration",
            )?)),
            vec![Meta::Discriminator("kind".into())],
        );
        let declared = ModelBuilder::new("Tagged")
            .field("x", annotation, Field::required())
            .try_build();
        let outcome = match declared {
            Err(error) => Golden::map([(
                "declaration",
                Golden::List(vec![Golden::Str(error.class), Golden::Str(error.message)]),
            )]),
            Ok(class) => {
                let Value::List(inputs) = common::decode(call.arg("inputs")?, registry()) else {
                    panic!("a list of inputs");
                };
                let texts = call.arg("texts")?.as_list()?;
                let outcome = |result: Result<Value, model::Error>| match result {
                    Ok(Value::Model(instance)) => Golden::map([(
                        "ok",
                        common::encode(instance.get("x").unwrap_or(&Value::None)),
                    )]),
                    Ok(other) => panic!("not a model: {}", other.repr()),
                    Err(model::Error::Validation(error)) => {
                        Golden::map([("error", common::error_outcome(&error))])
                    }
                    Err(model::Error::Raised(error)) => {
                        panic!("{}: {}", error.class, error.message)
                    }
                };
                let mut results = Vec::new();
                for (input, text) in inputs.iter().zip(texts) {
                    let data =
                        Value::Dict(Dict::from_str_pairs(vec![("x".to_owned(), input.clone())]));
                    results.push(Golden::map([
                        (
                            "python",
                            outcome(model::model_validate(&class, &data, None)),
                        ),
                        (
                            "json",
                            outcome(model::model_validate_json(&class, text.as_str()?, None)),
                        ),
                    ]));
                }
                Golden::map([("results", Golden::List(results))])
            }
        };
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn repr_and_str() -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/repr_str")?.calls {
        let class = registry().model(common::str_arg(call, "model")?);
        let data = common::decode(call.arg("data")?, registry());
        let Value::Model(instance) =
            model::model_validate(class, &data, None).expect("a valid input")
        else {
            panic!("not a model");
        };
        let text =
            |result: Result<String, PyErrorValue>| common::attempt_py(result.map(Golden::Str));
        report.add(call.compare_result(Golden::map([
            ("repr", text(model::try_model_repr(&instance))),
            ("str", text(model::try_model_str(&instance))),
        ])));
    }
    report.finish();
    Ok(())
}

/// The declarations of `DECLARED` of the target: `Ok` if the class or adapter builds.
#[allow(
    clippy::too_many_lines,
    reason = "one declaration per entry of the target"
)]
/// `_tagged_alias(alias)` of the target: a union tagged on `kind`, whose field has `alias`.
fn tagged_alias(alias: ValidationAlias) -> Result<(), PyErrorValue> {
    let tag = |name: &str, value: &str| {
        ModelBuilder::new(name)
            .field(
                "kind",
                Type::Literal(vec![Value::from(value)]),
                Field::required().validation_alias_form(alias.clone()),
            )
            .try_build()
    };
    let (a, b) = (tag("TagA", "a")?, tag("TagB", "b")?);
    ModelBuilder::new("Declared")
        .field(
            "item",
            Type::Union(vec![Type::Model(a), Type::Model(b)]),
            Field::required().discriminator("kind"),
        )
        .try_build()
        .map(|_| ())
}

fn declaration(name: &str) -> Result<(), PyErrorValue> {
    let same: eos_pydantic::validate::ValidatorFn = Arc::new(|value: &Value, _| Ok(value.clone()));
    let same_wrapped: eos_pydantic::validate::WrapFn =
        Arc::new(|value: &Value, handler: &mut Handler<'_>, _| handler.call(value));
    let gt_float = || Type::annotated(Type::Int, vec![Meta::Gt(Value::Float(1.5))]);
    let bad_pattern = || {
        Type::annotated(
            Type::Str,
            vec![Meta::General {
                pattern: Some("(".into()),
                strip_whitespace: None,
                allow_inf_nan: None,
            }],
        )
    };
    let huge = || Value::Int(Int::from_big(num_traits::pow(BigInt::from(10), 4300)));
    let int_with = |metadata: Vec<Meta>| Type::annotated(Type::Int, metadata);
    let adapter = |annotation: Type| TypeAdapter::try_new(&annotation).map(|_| ());
    let model = |builder: ModelBuilder| builder.try_build().map(|_| ());
    match name {
        "list" => adapter(Type::list(gt_float())),
        "set" => adapter(Type::set(gt_float())),
        "tuple" => adapter(Type::Tuple(vec![Type::Int, gt_float()])),
        "tuple variadic" => adapter(Type::tuple_of(gt_float())),
        "dict key and value" => adapter(Type::dict(gt_float(), bad_pattern())),
        "dict value" => adapter(Type::dict(Type::Str, bad_pattern())),
        "Optional list" => adapter(Type::optional(Type::list(gt_float()))),
        "Union" => adapter(Type::Union(vec![Type::Str, gt_float()])),
        "Union with None" => adapter(Type::Union(vec![Type::Str, gt_float(), Type::None])),
        "list list" => adapter(Type::list(Type::list(gt_float()))),
        "after" => adapter(Type::annotated(
            gt_float(),
            vec![Meta::After(same, "_same".into())],
        )),
        "before" => adapter(Type::annotated(
            gt_float(),
            vec![Meta::Before(same, "_same".into())],
        )),
        "wrap" => adapter(Type::annotated(
            gt_float(),
            vec![Meta::Wrap(same_wrapped, "_same_wrapped".into())],
        )),
        "plain" => adapter(Type::annotated(
            gt_float(),
            vec![Meta::Plain(same, "_same".into())],
        )),
        "gt then lt" => adapter(int_with(vec![Meta::Gt(1.5.into()), Meta::Lt(2.5.into())])),
        "lt then gt" => adapter(int_with(vec![Meta::Lt(2.5.into()), Meta::Gt(1.5.into())])),
        "le then ge" => adapter(int_with(vec![Meta::Le(2.5.into()), Meta::Ge(1.5.into())])),
        "lt then le" => adapter(int_with(vec![Meta::Lt(2.5.into()), Meta::Le(2.5.into())])),
        "gt then ge" => adapter(int_with(vec![Meta::Gt(1.5.into()), Meta::Ge(1.5.into())])),
        "gt then a valid gt" => adapter(int_with(vec![Meta::Gt(1.5.into()), Meta::Gt(2.into())])),
        "gt then multiple_of=0" => adapter(int_with(vec![
            Meta::Gt(1.5.into()),
            Meta::MultipleOf(0.into()),
        ])),
        "gt then min_length" => adapter(int_with(vec![Meta::Gt(1.5.into()), Meta::MinLen(2)])),
        "gt then strict" => adapter(int_with(vec![Meta::Gt(1.5.into()), Meta::Strict(true)])),
        "float gt 10**400 then multiple_of=0" => adapter(Type::annotated(
            Type::Float,
            vec![
                Meta::Gt(Value::Int(Int::from_big(num_traits::pow(
                    BigInt::from(10),
                    400,
                )))),
                Meta::MultipleOf(0.into()),
            ],
        )),
        "float gt huge then multiple_of=0" => adapter(Type::annotated(
            Type::Float,
            vec![
                Meta::field_info(&Field::required().gt(huge())),
                Meta::field_info(&Field::required().multiple_of(0)),
            ],
        )),
        "Any multiple_of huge" => adapter(Type::annotated(
            Type::Any,
            vec![Meta::field_info(&Field::required().multiple_of(huge()))],
        )),
        "list of Any multiple_of huge" => adapter(Type::list(Type::annotated(
            Type::Any,
            vec![Meta::field_info(&Field::required().multiple_of(huge()))],
        ))),
        "gt then after then min_length" => adapter(Type::annotated(
            gt_float(),
            vec![Meta::After(same, "_same".into()), Meta::MinLen(1)],
        )),
        "model default" => {
            model(ModelBuilder::new("Declared").field("x", gt_float(), Field::default(5)))
        }
        "model default_factory" => model(ModelBuilder::new("Declared").field(
            "x",
            gt_float(),
            Field::factory("<lambda>", || Value::from(5)),
        )),
        "model field validator" => model(
            ModelBuilder::new("Declared")
                .field("x", gt_float(), Field::default(5))
                .field_validator(&["x"], "check", FieldValidatorFn::After(same)),
        ),
        "model validators" => model(
            ModelBuilder::new("Declared")
                .field("x", gt_float(), Field::required())
                .model_validator("after", ModelValidatorFn::After(Arc::clone(&same)))
                .model_validator("before", ModelValidatorFn::Before(Arc::clone(&same)))
                .model_validator("wrap", ModelValidatorFn::Wrap(same_wrapped))
                .model_validator("before_too", ModelValidatorFn::Before(same)),
        ),
        "model second field" => model(
            ModelBuilder::new("Declared")
                .field("x", Type::Int, Field::required())
                .field("y", gt_float(), Field::required()),
        ),
        "model RuntimeError after a SchemaError" => model(
            ModelBuilder::new("Declared")
                .field("x", gt_float(), Field::required())
                .field("y", Type::Int, Field::required().allow_inf_nan(true)),
        ),
        "model Any multiple_of huge" => model(ModelBuilder::new("Declared").field(
            "x",
            Type::annotated(Type::Any, vec![Meta::MultipleOf(huge())]),
            Field::required(),
        )),
        "model Any multiple_of huge then min_length" => model(ModelBuilder::new("Declared").field(
            "x",
            Type::annotated(Type::Any, vec![Meta::MultipleOf(huge()), Meta::MinLen(1)]),
            Field::required(),
        )),
        "model Any multiple_of huge then strict" => model(ModelBuilder::new("Declared").field(
            "x",
            Type::annotated(
                Type::Any,
                vec![Meta::MultipleOf(huge()), Meta::Strict(true)],
            ),
            Field::required(),
        )),
        "float gt a member of a str enum" | "float gt a member of a plain enum" => {
            let enum_name = if name.ends_with("str enum") {
                "Color"
            } else {
                "Level"
            };
            let class = &registry().enums[enum_name];
            let first = class.all_members()[0].clone();
            model(ModelBuilder::new("Declared").field(
                "x",
                Type::Float,
                Field::required().gt(Value::Enum(first)),
            ))
        }
        "float multiple_of a member of a str, Enum" => {
            let class = &registry().enums["Mode"];
            model(ModelBuilder::new("Declared").field(
                "x",
                Type::Float,
                Field::required().multiple_of(Value::Enum(class.all_members()[0].clone())),
            ))
        }
        "discriminator with Strict in the Annotated" => model(ModelBuilder::new("Declared").field(
            "pet",
            Type::annotated(cat_or_dog(), vec![Meta::Strict(true)]),
            Field::default(Value::None).discriminator("kind"),
        )),
        "Field(discriminator) with Strict in the same Annotated" => {
            model(ModelBuilder::new("Declared").field(
                "pet",
                Type::annotated(
                    cat_or_dog(),
                    vec![
                        Meta::Strict(true),
                        Meta::field_info(&Field::default(Value::None).discriminator("kind")),
                    ],
                ),
                Field::required(),
            ))
        }
        "root model with extra forbid" => model(
            ModelBuilder::root("Declared", Type::Int, Field::required()).config(Config {
                extra: Extra::Forbid,
                ..Config::default()
            }),
        ),
        "root model" => model(ModelBuilder::root(
            "Declared",
            gt_float(),
            Field::default(5),
        )),
        "validate_by_alias and validate_by_name False" => model(
            ModelBuilder::new("Declared")
                .config(Config {
                    validate_by_alias: Some(false),
                    validate_by_name: Some(false),
                    ..Config::default()
                })
                .field("x", Type::Int, Field::default(0)),
        ),
        "tagged by a str validation_alias" => tagged_alias(ValidationAlias::Name("k".into())),
        "tagged by AliasChoices of one name" => {
            tagged_alias(ValidationAlias::Choices(vec![AliasChoice::Name(
                "k".into(),
            )]))
        }
        "tagged by AliasChoices of two names" => tagged_alias(ValidationAlias::Choices(vec![
            AliasChoice::Name("k".into()),
            AliasChoice::Name("t".into()),
        ])),
        "tagged by an AliasPath" => tagged_alias(ValidationAlias::Path(AliasPath::new(
            "k",
            vec![PathItem::Index(0)],
        ))),
        "tagged by AliasChoices with an AliasPath" => tagged_alias(ValidationAlias::Choices(vec![
            AliasChoice::Name("k".into()),
            AliasChoice::Path(AliasPath::new("t", vec![PathItem::Index(1)])),
        ])),
        "Annotated default_factory, assigned default" => {
            model(ModelBuilder::new("Declared").field(
                "x",
                Type::annotated(
                    Type::Int,
                    vec![Meta::field_info(&Field::factory("<lambda>", || {
                        Value::from(1)
                    }))],
                ),
                Field::default(4),
            ))
        }
        "Annotated default, assigned default_factory" => {
            model(ModelBuilder::new("Declared").field(
                "x",
                Type::annotated(Type::Int, vec![Meta::field_info(&Field::default(2))]),
                Field::factory("<lambda>", || Value::from(1)),
            ))
        }
        "Annotated default and default_factory" => model(ModelBuilder::new("Declared").field(
            "x",
            Type::annotated(
                Type::Int,
                vec![
                    Meta::field_info(&Field::default(2)),
                    Meta::field_info(&Field::factory("<lambda>", || Value::from(1))),
                ],
            ),
            Field::required(),
        )),
        other => panic!("no declaration {other}"),
    }
}

#[test]
fn schema_errors_of_declarations() -> Result<(), Error> {
    let mut report = eos_parity::Report::new();
    for call in &eos_parity::Case::load("pydantic/features/declared")?.calls {
        let result = declaration(common::str_arg(call, "name")?);
        report.add(call.compare_result(common::attempt_py(result.map(|()| Golden::Bool(true)))));
    }
    report.finish();
    Ok(())
}

/// A model call's result, a `ValidationError` raised as Python's `str` of it.
fn model_result(result: Result<Value, model::Error>) -> Result<Golden, PyErrorValue> {
    match result {
        Ok(value) => Ok(common::encode(&value)),
        Err(model::Error::Validation(error)) => Err(PyErrorValue {
            class: "ValidationError".into(),
            message: error.to_string(),
        }),
        Err(model::Error::Raised(error)) => Err(error),
    }
}

/// `TypeAdapter(model).validate_python(data, ...)` (`int` for a name not in the registry).
fn adapter_of(model: &str) -> TypeAdapter {
    match registry().models.get(model) {
        Some(class) => TypeAdapter::new(&Type::Model(Arc::clone(class))),
        None => TypeAdapter::new(&Type::Int),
    }
}

/// The options `by_alias` and `by_name` of a validation.
fn lookup(by_alias: Option<bool>, by_name: Option<bool>) -> model::ValidateOptions {
    model::ValidateOptions {
        by_alias,
        by_name,
        ..model::ValidateOptions::default()
    }
}

/// `Union[Cat, Dog]` of the registry.
fn cat_or_dog() -> Type {
    Type::Union(vec![
        Type::Model(Arc::clone(registry().model("Cat"))),
        Type::Model(Arc::clone(registry().model("Dog"))),
    ])
}

/// The call `name` of `DIRECT` of the target.
fn direct(name: &str) -> Result<Golden, PyErrorValue> {
    let known = |type_name: &str, key: &str, bound: Value| {
        eos_pydantic::errors::ErrorKind::known_number(type_name, key, bound)
            .map(|kind| Golden::Str(kind.message(eos_pydantic::errors::InputType::Python)))
    };
    let huge = || Value::Int(Int::from_big(BigInt::from(10).pow(400)));
    let from_ = |key: &str| {
        Value::Dict(Dict::from_str_pairs(vec![(
            key.to_owned(),
            Value::from("a"),
        )]))
    };
    match name {
        "known greater_than 10**400" => known("greater_than", "gt", huge()),
        "known greater_than None" => known("greater_than", "gt", Value::None),
        "known greater_than_equal list" => known(
            "greater_than_equal",
            "ge",
            Value::List(vec![Value::from(1)]),
        ),
        "known less_than 10**400" => known("less_than", "lt", huge()),
        "known less_than_equal None" => known("less_than_equal", "le", Value::None),
        "known multiple_of 10**400" => known("multiple_of", "multiple_of", huge()),
        "known greater_than 5" => known("greater_than", "gt", Value::from(5)),
        "adapter int python by_alias False" => model_result(
            adapter_of("int").validate_python(&Value::from(1), lookup(Some(false), None)),
        ),
        "adapter int python by_alias False by_name False" => model_result(
            adapter_of("int").validate_python(&Value::from(1), lookup(Some(false), Some(false))),
        ),
        "adapter int python by_alias False by_name True" => model_result(
            adapter_of("int").validate_python(&Value::from(1), lookup(Some(false), Some(true))),
        ),
        "adapter int json invalid by_alias False" => {
            model_result(adapter_of("int").validate_json("!", lookup(Some(false), None)))
        }
        "adapter int json by_alias False by_name True" => {
            model_result(adapter_of("int").validate_json("1", lookup(Some(false), Some(true))))
        }
        "adapter aliased python by name only" => model_result(
            adapter_of("TransitionShaped")
                .validate_python(&from_("from_"), lookup(Some(false), Some(true))),
        ),
        "adapter aliased python alias by name only" => model_result(
            adapter_of("TransitionShaped")
                .validate_python(&from_("from"), lookup(Some(false), Some(true))),
        ),
        "adapter aliased json by name only" => model_result(
            adapter_of("TransitionShaped")
                .validate_json(r#"{"from_": "a"}"#, lookup(Some(false), Some(true))),
        ),
        "adapter aliased json alias by name only" => model_result(
            adapter_of("TransitionShaped")
                .validate_json(r#"{"from": "a"}"#, lookup(Some(false), Some(true))),
        ),
        "adapter aliased python by alias" => model_result(
            adapter_of("TransitionShaped")
                .validate_python(&from_("from"), model::ValidateOptions::default()),
        ),
        "RootModel[int](1) == RootModel[float](1)"
        | "RootModel(1) == RootModel[int](1)"
        | "RootModel[int](1) == RootModel[int](1)"
        | "RootModel[int](1) == RootModel[Optional[int]](1)"
        | "RootPrivate(1) == RootModel[int](1)" => {
            static ROOTS: OnceLock<[Arc<ModelClass>; 4]> = OnceLock::new();
            let [origin, of_int, of_float, of_optional] = ROOTS.get_or_init(|| {
                let origin = ModelBuilder::root(
                    "RootModel",
                    TypeVar::unbound("RootModelRootType"),
                    Field::required(),
                )
                .build();
                let of = |name: &str, root: Type| {
                    ModelBuilder::root(name, root, Field::required())
                        .generic_of(&origin)
                        .build()
                };
                [
                    Arc::clone(&origin),
                    of("RootModel[int]", Type::Int),
                    of("RootModel[float]", Type::Float),
                    of("RootModel[Optional[int]]", Type::optional(Type::Int)),
                ]
            });
            let one = |class: &Arc<ModelClass>| {
                model::model_validate(class, &Value::from(1), None).expect("a valid root")
            };
            let (first, second) = match name {
                "RootModel[int](1) == RootModel[float](1)" => (one(of_int), one(of_float)),
                "RootModel(1) == RootModel[int](1)" => (one(origin), one(of_int)),
                "RootModel[int](1) == RootModel[int](1)" => (one(of_int), one(of_int)),
                "RootModel[int](1) == RootModel[Optional[int]](1)" => {
                    (one(of_int), one(of_optional))
                }
                _ => (one(registry().model("RootPrivate")), one(of_int)),
            };
            eos_pydantic::value::try_py_eq(&first, &second).map(Golden::Bool)
        }
        "FieldInfo reused in two annotations" | "FieldInfo of two equal Field calls" => {
            let first = Meta::field_info(&Field::required().ge(1));
            let second = if name.starts_with("FieldInfo reused") {
                first.clone()
            } else {
                Meta::field_info(&Field::required().ge(1))
            };
            // Each annotation holds its item; a clone of an annotation keeps the object.
            let annotations = [
                Type::annotated(Type::Int, vec![first]),
                Type::annotated(Type::Int, vec![second]).clone(),
            ];
            let [Type::Annotated(_, one), Type::Annotated(_, other)] = &annotations else {
                panic!("no Annotated");
            };
            let (Meta::FieldInfo(one), Meta::FieldInfo(other)) = (&one[0], &other[0]) else {
                panic!("no FieldInfo");
            };
            let same = one.is_same(other);
            Ok(Golden::map([
                ("is", Golden::Bool(same)),
                ("eq", Golden::Bool(same)),
                ("repr", Golden::Str(other.repr())),
            ]))
        }
        other => panic!("no direct call {other}"),
    }
}

#[test]
fn direct_calls() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &eos_parity::Case::load("pydantic/features/direct")?.calls {
        let result = direct(common::str_arg(call, "name")?);
        report.add(call.compare_result(common::attempt_py(result)));
    }
    report.finish();
    Ok(())
}
