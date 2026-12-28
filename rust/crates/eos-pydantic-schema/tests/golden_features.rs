//! Replays the golden cases of `parity/targets/pydanticschemafeatures.py`: one small model
//! per feature of pydantic's JSON Schema, declared here as the Python classes declare them.

mod common;

use std::sync::{Arc, OnceLock};

use common::{definitions_outcome, outcome};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::ext::{PathObject, PathType, UuidObject, UuidType};
use eos_pydantic::model::model_validate;
use eos_pydantic::schema::{
    Config, Extra, Field, FieldValidatorFn, Meta, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::uuid::Uuid;
use eos_pydantic::value::{Dict, EnumClass, EnumKind, Value};
use eos_pydantic_schema::fastapi::ApiField;
use eos_pydantic_schema::{
    ClassInfo, Json, Mode, Object, Options, Registry, model_json_schema, models_json_schema,
    type_adapter_json_schema,
};

const MODULE: &str = "parity.targets.pydanticschemafeatures";

/// The docstring of each documented model class, as Python 3.13 stores it.
const DOCS: &[(&str, &str)] = &[
    (
        "Documented",
        "First line.\n\n    An indented line.\nLast line.\n\u{c}\nHidden in FastAPI.\n",
    ),
    ("Inner", "An inner model."),
    ("Defaults", "Defaults of every kind."),
    ("UseValues", "``use_enum_values``."),
    ("Cat", "A cat."),
    ("Outer", "An outer model."),
    ("DocRoot", "The root docstring."),
    ("RootInner", "A root of a model."),
    ("First", "An item of one module."),
    ("Second", "An item of another module."),
];

/// The docstring of a model class.
fn doc(key: &str) -> &'static str {
    DOCS.iter()
        .find(|(k, _)| *k == key)
        .map(|(_, d)| *d)
        .unwrap_or_else(|| panic!("no docstring of {key}"))
}

/// `class <name>(BaseModel):` in the module of the target, with its docstring.
fn declare(name: &str) -> ModelBuilder {
    let builder = ModelBuilder::new(name).module(MODULE);
    match DOCS.iter().find(|(k, _)| *k == name) {
        Some((_, text)) => builder.doc(text),
        None => builder,
    }
}

/// `class <name>(RootModel[<root>]):` in the module of the target, with its docstring.
fn declare_root(name: &str, root: Type, field: Field) -> ModelBuilder {
    let builder = ModelBuilder::root(name, root, field).module(MODULE);
    match DOCS.iter().find(|(k, _)| *k == name) {
        Some((_, text)) => builder.doc(text),
        None => builder,
    }
}

/// `__module__`, `__qualname__` and `__doc__` of a model class as it declares them.
fn class_facts(class: &ModelClass) -> ClassInfo {
    ClassInfo::new(
        class.module.as_deref().unwrap_or("__main__"),
        class.qualified_name(),
        class.doc.as_deref(),
    )
}

/// The classes of the target: the enums and models by the key the target gives them.
struct Classes {
    registry: Registry,
    models: Vec<(&'static str, Arc<ModelClass>)>,
    infos: Vec<(&'static str, ClassInfo)>,
    enums: Vec<(&'static str, Arc<EnumClass>)>,
}

impl Classes {
    fn model(&self, key: &str) -> &Arc<ModelClass> {
        &self
            .models
            .iter()
            .find(|(k, _)| *k == key)
            .unwrap_or_else(|| panic!("no model {key}"))
            .1
    }

    fn enumeration(&self, key: &str) -> &Arc<EnumClass> {
        &self
            .enums
            .iter()
            .find(|(k, _)| *k == key)
            .expect("an enum")
            .1
    }
}

fn str_dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
}

fn same() -> Meta {
    Meta::after("_same", |value| Ok(value.clone()))
}

fn plain() -> Meta {
    Meta::Plain(Arc::new(|value, _| Ok(value.clone())), "_same".to_owned())
}

fn model(class: &Arc<ModelClass>) -> Type {
    Type::Model(Arc::clone(class))
}

fn enum_type(class: &Arc<EnumClass>) -> Type {
    Type::Enum(Arc::clone(class))
}

fn annotated(inner: Type, metadata: Vec<Meta>) -> Type {
    Type::Annotated(Box::new(inner), metadata)
}

fn pattern(text: &str) -> Meta {
    Meta::General {
        pattern: Some(text.to_owned()),
        strip_whitespace: None,
        allow_inf_nan: None,
    }
}

fn inner_instance(inner: &Arc<ModelClass>, a: i64) -> Value {
    model_validate(inner, &str_dict(vec![("A", Value::from(a))]), None).expect("an Inner")
}

#[allow(clippy::too_many_lines)]
fn build() -> Classes {
    let color = EnumClass::new(
        "Color",
        EnumKind::StrEnum,
        vec![("RED", Value::from("red")), ("GREEN", Value::from("green"))],
    );
    let mode = EnumClass::new(
        "Mode",
        EnumKind::StrMixin,
        vec![("FAST", Value::from("fast")), ("SLOW", Value::from("slow"))],
    );
    let level = EnumClass::new(
        "Level",
        EnumKind::Plain,
        vec![("LOW", Value::from(1)), ("HIGH", Value::from(2))],
    );
    let size = EnumClass::new(
        "Size",
        EnumKind::IntMixin,
        vec![("S", Value::from(1)), ("L", Value::from(3))],
    );
    let flag = EnumClass::new("Flag", EnumKind::Plain, vec![("ON", Value::from("on"))]);
    let mixed = EnumClass::new(
        "Mixed",
        EnumKind::Plain,
        vec![("ONE", Value::from(1)), ("TWO", Value::from("two"))],
    );
    let path = PathType::annotation;
    let uuid = UuidType::annotation;

    let plain_model = declare("Plain")
        .field("x", Type::Int, Field::required())
        .field("y", Type::Str, Field::default("a"))
        .build();
    let documented = declare("Documented")
        .field(
            "my_field_2x",
            Type::Int,
            Field::required().title("Custom").description("The field."),
        )
        .field("aBC_def", Type::Float, Field::required())
        .field(
            "with_form_feed",
            Type::Str,
            Field::required().description("Shown.\u{c}Hidden in FastAPI."),
        )
        .field("trailing_", Type::Int, Field::default(0))
        .build();
    let inner = declare("Inner")
        .field("a", Type::Int, Field::required().alias("A"))
        .build();
    let mut int_keys = Dict::new();
    int_keys.insert(Value::from(1), Value::from("a"));
    let defaults = declare("Defaults")
        .field(
            "none",
            Type::optional(Type::Int),
            Field::default(Value::None),
        )
        .field("i", Type::Int, Field::default(3))
        .field("f", Type::Float, Field::default(1.5))
        .field("inf", Type::Float, Field::default(f64::INFINITY))
        .field("neg_zero", Type::Float, Field::default(-0.0))
        .field("big", Type::Float, Field::default(1e16))
        .field("b", Type::Bool, Field::default(true))
        .field("s", Type::Str, Field::default("h\u{e9}llo \u{2603} \u{1}"))
        .field(
            "t",
            Type::tuple_of(Type::Int),
            Field::default(Value::Tuple(vec![Value::from(1), Value::from(2)])),
        )
        .field(
            "lst",
            Type::list(Type::Str),
            Field::default(Value::List(vec![Value::from("a")])),
        )
        .field(
            "factory",
            Type::list(Type::Int),
            Field::factory("list", || Value::List(Vec::new())),
        )
        .field(
            "st",
            Type::set(Type::Int),
            Field::default(Value::Set(vec![
                Value::from(1),
                Value::from(2),
                Value::from(3),
            ])),
        )
        .field(
            "names",
            Type::set(Type::Str),
            Field::default(Value::Set(vec![
                Value::from("b"),
                Value::from("a"),
                Value::from("c"),
            ])),
        )
        .field(
            "color",
            enum_type(&color),
            Field::default(color.member("RED")),
        )
        .field(
            "level",
            enum_type(&level),
            Field::default(level.member("LOW")),
        )
        .field("size", enum_type(&size), Field::default(size.member("L")))
        .field(
            "path",
            path(),
            Field::default(PathObject::new("/var/x", true).value()),
        )
        .field(
            "ident",
            uuid(),
            Field::default(
                UuidObject(
                    Uuid::parse_str("12345678-1234-5678-1234-567812345678").expect("a UUID"),
                )
                .value(),
            ),
        )
        .field(
            "inner",
            model(&inner),
            Field::default(inner_instance(&inner, 1)),
        )
        .field(
            "raw",
            Type::Bytes,
            Field::default(Value::Bytes(b"ab".to_vec())),
        )
        .field(
            "broken",
            Type::Bytes,
            Field::default(Value::Bytes(vec![0xff])),
        )
        .field(
            "mapping",
            Type::dict(Type::Str, Type::Int),
            Field::default(str_dict(vec![("k", Value::from(1))])),
        )
        .field(
            "int_keys",
            Type::dict(Type::Int, Type::Str),
            Field::default(Value::Dict(int_keys)),
        )
        .field(
            "any_value",
            Type::Any,
            Field::default(Value::Tuple(vec![
                Value::from(1),
                Value::from("x"),
                Value::None,
            ])),
        )
        .build();
    let use_values = declare("UseValues")
        .config(Config {
            use_enum_values: true,
            ..Config::default()
        })
        .field("color", enum_type(&color), Field::required())
        .field(
            "level",
            enum_type(&level),
            Field::default(level.member("HIGH")),
        )
        .field(
            "colors",
            Type::list(enum_type(&color)),
            Field::default(Value::List(vec![color.member("GREEN")])),
        )
        .field(
            "maybe",
            Type::optional(enum_type(&mode)),
            Field::default(Value::None),
        )
        .build();
    let extras = declare("Extras")
        .field(
            "a",
            Type::Int,
            Field::required().examples(vec![Value::from(1), Value::from(2)]),
        )
        .field("b", Type::Str, Field::default("x").deprecated("old"))
        .field("c", Type::Int, Field::default(0).deprecated(""))
        .field(
            "d",
            Type::Int,
            Field::default(0).json_schema_extra(str_dict(vec![
                ("x-scope", Value::List(vec![Value::from("a")])),
                (
                    "example",
                    Value::Tuple(vec![Value::from(1), Value::from(2)]),
                ),
                ("title", Value::from("D!")),
            ])),
        )
        .field(
            "e",
            Type::optional(Type::Int),
            Field::default(Value::None)
                .description("Maybe.")
                .examples(vec![Value::None, Value::from(3)]),
        )
        .field(
            "f",
            model(&inner),
            Field::default(inner_instance(&inner, 2))
                .examples(vec![inner_instance(&inner, 3)])
                .description("An inner model."),
        )
        .field(
            "g",
            enum_type(&color),
            Field::default(color.member("GREEN"))
                .description("A colour.\n\nIts members are strings."),
        )
        .build();
    let constraints = declare("Constraints")
        .field(
            "i",
            Type::Int,
            Field::required().ge(0).lt(10).multiple_of(2),
        )
        .field(
            "f",
            Type::Float,
            Field::required().gt(0.5).le(f64::INFINITY),
        )
        .field("fi", Type::Float, Field::required().ge(0))
        .field(
            "finite",
            Type::Float,
            Field::required().allow_inf_nan(false).ge(-1.5),
        )
        .field(
            "s",
            Type::Str,
            Field::required().min_length(1).max_length(5).pattern("^a"),
        )
        .field(
            "stripped",
            annotated(
                Type::Str,
                Meta::string_constraints(None, None, Some(3), None, Some(true)),
            ),
            Field::required(),
        )
        .field(
            "lst",
            Type::list(Type::Int),
            Field::required().min_length(1).max_length(3),
        )
        .field(
            "tup",
            Type::tuple_of(Type::Int),
            Field::required().max_length(2),
        )
        .field("st", Type::set(Type::Str), Field::required().min_length(1))
        .field(
            "d",
            Type::dict(Type::Str, Type::Int),
            Field::required().min_length(1).max_length(4),
        )
        .field(
            "opt",
            Type::optional(Type::Int),
            Field::default(Value::None).ge(1),
        )
        .field(
            "union",
            Type::Union(vec![Type::Int, Type::Float]),
            Field::required().gt(0),
        )
        .field(
            "union_le",
            Type::Union(vec![Type::Int, Type::Str]),
            Field::required().le(9).lt(10),
        )
        .field("code", Type::Int, Field::required().pattern("^[0-9]+$"))
        .field(
            "items",
            Type::list(annotated(Type::Float, vec![Meta::Gt(Value::from(0))])),
            Field::default(Value::List(Vec::new())),
        )
        .field(
            "nested",
            Type::optional(Type::list(annotated(Type::Str, vec![Meta::MinLen(2)]))),
            Field::default(Value::None),
        )
        .build();
    let unions = declare("Unions")
        .field("a", Type::optional(Type::Str), Field::required())
        .field(
            "b",
            Type::Union(vec![Type::Int, Type::Str, Type::None]),
            Field::default(Value::None),
        )
        .field(
            "c",
            Type::Union(vec![Type::Int, Type::Float]),
            Field::required(),
        )
        .field(
            "d",
            Type::optional(Type::Union(vec![Type::Int, Type::Str])),
            Field::default(Value::None),
        )
        .field(
            "same",
            Type::Union(vec![Type::Str, annotated(Type::Str, vec![same()])]),
            Field::required(),
        )
        .field(
            "lit",
            Type::Union(vec![Type::Literal(vec![Value::from("x")]), Type::Str]),
            Field::required(),
        )
        .field(
            "paths",
            Type::optional(Type::Union(vec![path(), Type::Int])),
            Field::default(Value::None),
        )
        .field(
            "bound",
            Type::Union(vec![
                annotated(Type::Float, vec![Meta::Ge(Value::from(1))]),
                annotated(Type::Float, vec![Meta::Ge(Value::from(1.0)), same()]),
            ]),
            Field::default(2.0),
        )
        .build();
    let cat = declare("Cat")
        .field(
            "pet_type",
            Type::Literal(vec![Value::from("cat")]),
            Field::required(),
        )
        .field("meow", Type::Int, Field::required())
        .build();
    let dog = declare("Dog")
        .field(
            "pet_type",
            Type::Literal(vec![Value::from("dog"), Value::from("hound")]),
            Field::required(),
        )
        .field("bark", Type::Str, Field::default("woof"))
        .build();
    let pets = declare("Pets")
        .field(
            "pet",
            Type::Union(vec![model(&cat), model(&dog)]),
            Field::required().discriminator("pet_type"),
        )
        .field(
            "maybe",
            Type::optional(Type::Union(vec![model(&cat), model(&dog)])),
            Field::default(Value::None).discriminator("pet_type"),
        )
        .build();
    let choices = declare("Choices")
        .field(
            "lit",
            Type::Literal(vec![Value::from("a")]),
            Field::required(),
        )
        .field(
            "lits",
            Type::Literal(vec![Value::from("a"), Value::from("b")]),
            Field::required(),
        )
        .field(
            "mixed",
            Type::Literal(vec![
                Value::from(1),
                Value::from("a"),
                Value::from(true),
                Value::None,
            ]),
            Field::required(),
        )
        .field(
            "ints",
            Type::Literal(vec![Value::from(1), Value::from(2)]),
            Field::required(),
        )
        .field(
            "floats",
            Type::Literal(vec![Value::from(1.5)]),
            Field::required(),
        )
        .field(
            "nothing",
            Type::Literal(vec![Value::None]),
            Field::required(),
        )
        .field("color", enum_type(&color), Field::required())
        .field("mode", enum_type(&mode), Field::required())
        .field("level", enum_type(&level), Field::required())
        .field("levels", Type::list(enum_type(&level)), Field::required())
        .field("size", enum_type(&size), Field::required())
        .field("mixed_enum", enum_type(&mixed), Field::required())
        .field("flag", enum_type(&flag), Field::required())
        .field(
            "maybe_color",
            Type::optional(enum_type(&color)),
            Field::default(Value::None),
        )
        .build();
    let containers = declare("Containers")
        .field("ints", Type::list(Type::Int), Field::required())
        .field(
            "pair",
            Type::Tuple(vec![Type::Int, Type::Str]),
            Field::required(),
        )
        .field("many", Type::tuple_of(Type::Int), Field::required())
        .field("empty", Type::Tuple(Vec::new()), Field::required())
        .field("names", Type::set(Type::Str), Field::required())
        .field(
            "counts",
            Type::dict(Type::Str, Type::Int),
            Field::required(),
        )
        .field(
            "anything",
            Type::dict(Type::Str, Type::Any),
            Field::required(),
        )
        .field(
            "patterned",
            Type::dict(annotated(Type::Str, vec![pattern("^x")]), Type::Int),
            Field::required(),
        )
        .field(
            "by_color",
            Type::dict(enum_type(&color), Type::Int),
            Field::required(),
        )
        .field(
            "long_keys",
            Type::dict(annotated(Type::Str, vec![Meta::MinLen(2)]), Type::Float),
            Field::required(),
        )
        .field(
            "grid",
            Type::list(Type::list(Type::Float)),
            Field::required(),
        )
        .field(
            "inners",
            Type::tuple_of(model(&inner)),
            Field::default(Value::Tuple(Vec::new())),
        )
        .field(
            "any_list",
            Type::list(Type::Any),
            Field::default(Value::List(Vec::new())),
        )
        .build();
    let outer = declare("Outer")
        .field(
            "inner",
            model(&inner),
            Field::required().description("An inner model."),
        )
        .field("inners", Type::list(model(&inner)), Field::required())
        .field(
            "maybe",
            Type::optional(model(&inner)),
            Field::default(Value::None),
        )
        .field(
            "color",
            enum_type(&color),
            Field::default(color.member("GREEN")),
        )
        .build();
    let once = declare("Once")
        .field("inner", model(&inner), Field::required())
        .build();
    let deep = declare("Deep")
        .field("outer", model(&outer), Field::required())
        .field("inner", model(&inner), Field::required())
        .field("once", model(&once), Field::required())
        .field(
            "colors",
            Type::dict(Type::Str, enum_type(&color)),
            Field::default(Value::Dict(Dict::new())),
        )
        .build();
    let forbid = declare("Forbid")
        .config(Config {
            extra: Extra::Forbid,
            ..Config::default()
        })
        .field("a", Type::Int, Field::required())
        .build();
    let allow = declare("Allow")
        .config(Config {
            extra: Extra::Allow,
            ..Config::default()
        })
        .field("a", Type::Int, Field::required())
        .build();
    let computed = declare("Computed")
        .field("a", Type::Float, Field::required())
        .computed_field("double", Type::Float, Some("Not the description."), |_| {
            Value::from(0.0)
        })
        .computed_field("label", Type::Str, Some("A label."), |_| Value::from(""))
        .computed_json_schema_extra(str_dict(vec![("x-unit", Value::from("m"))]))
        .computed_field("inner", model(&inner), None, |_| Value::None)
        .computed_field("color", enum_type(&color), None, |_| Value::None)
        .computed_field("values", Type::list(Type::Int), None, |_| Value::None)
        .build();
    let root = declare_root("Root", Type::list(Type::Int), Field::required()).build();
    let doc_root = declare_root(
        "DocRoot",
        Type::Int,
        Field::required()
            .description("Replaced by the docstring.")
            .json_schema_extra(str_dict(vec![("x", Value::from(1))])),
    )
    .build();
    let plain_root = declare_root(
        "PlainRoot",
        Type::Int,
        Field::default(3)
            .description("Kept.")
            .examples(vec![Value::from(4)]),
    )
    .build();
    let root_inner = declare_root("RootInner", model(&inner), Field::required()).build();
    let first = ModelBuilder::new("Item")
        .module("eos.first")
        .doc(doc("First"))
        .field("a", Type::Int, Field::required())
        .build();
    let second = ModelBuilder::new("Item")
        .module("eos.second")
        .doc(doc("Second"))
        .field("b", Type::Str, Field::required())
        .build();
    let holder = declare("Holder")
        .field("first", model(&first), Field::required())
        .field("second", model(&second), Field::required())
        .field("computed", model(&computed), Field::required())
        .build();
    let aliased = declare("Aliased")
        .field("a", Type::Int, Field::required().alias("A"))
        .field(
            "b",
            Type::Int,
            Field::required()
                .validation_alias_name("b_in")
                .serialization_alias("b_out"),
        )
        .field(
            "c",
            Type::Int,
            Field::required().validation_alias(&["c_one", "c_two"]),
        )
        .field("d_e", Type::Int, Field::default(0).serialization_alias("d"))
        .build();
    let path_uuid = declare("PathUuid")
        .field("p", path(), Field::required())
        .field("u", uuid(), Field::required())
        .field("maybe", Type::optional(path()), Field::default(Value::None))
        .field(
            "many",
            Type::list(uuid()),
            Field::default(Value::List(Vec::new())),
        )
        .build();
    let validated = declare("Validated")
        .field(
            "after",
            annotated(Type::Int, vec![same()]),
            Field::required(),
        )
        .field(
            "before",
            annotated(
                Type::Str,
                vec![Meta::Before(
                    Arc::new(|value, _| Ok(value.clone())),
                    "_same".to_owned(),
                )],
            ),
            Field::required(),
        )
        .field(
            "plain",
            annotated(Type::Int, vec![plain()]),
            Field::required(),
        )
        .field(
            "wrap",
            annotated(
                Type::Float,
                vec![Meta::Wrap(
                    Arc::new(|value, handler, _| handler.call(value)),
                    "_wrap".to_owned(),
                )],
            ),
            Field::required(),
        )
        .field(
            "plain_color",
            annotated(enum_type(&color), vec![plain()]),
            Field::default(color.member("RED")),
        )
        .field("decorated", Type::Int, Field::default(0))
        .field(
            "decorated_plain",
            Type::optional(Type::Str),
            Field::default(Value::None),
        )
        .field_validator(
            &["decorated"],
            "_decorated",
            FieldValidatorFn::After(Arc::new(|value, _| Ok(value.clone()))),
        )
        .field_validator(
            &["decorated_plain"],
            "_decorated_plain",
            FieldValidatorFn::Plain(Arc::new(|value, _| Ok(value.clone()))),
        )
        .model_validator(
            "_before",
            ModelValidatorFn::Before(Arc::new(|value, _| Ok(value.clone()))),
        )
        .model_validator(
            "_after",
            ModelValidatorFn::After(Arc::new(|value, _| Ok(value.clone()))),
        )
        .build();
    let excluded = declare("Excluded")
        .field("a", Type::Int, Field::required())
        .field("b", Type::Int, Field::default(0).exclude())
        .build();
    let plain_on_path = declare("PlainOnPath")
        .field("p", annotated(path(), vec![plain()]), Field::required())
        .build();
    let skipped_choice = declare("SkippedChoice")
        .field(
            "value",
            Type::Union(vec![Type::Int, annotated(path(), vec![plain()])]),
            Field::required(),
        )
        .build();
    let bytes_model = declare("BytesModel")
        .field("data", Type::Bytes, Field::required())
        .field(
            "maybe",
            Type::optional(Type::Bytes),
            Field::default(Value::None),
        )
        .build();

    let models: Vec<(&'static str, Arc<ModelClass>)> = vec![
        ("Plain", plain_model),
        ("Documented", documented),
        ("Inner", inner),
        ("Defaults", defaults),
        ("UseValues", use_values),
        ("Extras", extras),
        ("Constraints", constraints),
        ("Unions", unions),
        ("Cat", cat),
        ("Dog", dog),
        ("Pets", pets),
        ("Choices", choices),
        ("Containers", containers),
        ("Outer", outer),
        ("Once", once),
        ("Deep", deep),
        ("Forbid", forbid),
        ("Allow", allow),
        ("Computed", computed),
        ("Root", root),
        ("DocRoot", doc_root),
        ("PlainRoot", plain_root),
        ("RootInner", root_inner),
        ("First", first),
        ("Second", second),
        ("Holder", holder),
        ("Aliased", aliased),
        ("PathUuid", path_uuid),
        ("Validated", validated),
        ("Excluded", excluded),
        ("PlainOnPath", plain_on_path),
        ("SkippedChoice", skipped_choice),
        ("BytesModel", bytes_model),
    ];
    let enums: Vec<(&'static str, Arc<EnumClass>, Option<&'static str>)> = vec![
        (
            "Color",
            color,
            Some("A colour.\n\nIts members are strings.\n"),
        ),
        ("Mode", mode, Some("A mode, a ``str`` mixed into ``Enum``.")),
        ("Level", level, None),
        ("Size", size, Some("A size.")),
        ("Flag", flag, Some("An enumeration.")),
        ("Mixed", mixed, Some("Members of two types.")),
    ];

    let mut registry = Registry::new();
    let mut infos = Vec::new();
    for (key, class) in &models {
        registry.model(class);
        infos.push((*key, class_facts(class)));
    }
    for (key, class, doc) in &enums {
        let info = ClassInfo::new(MODULE, key, *doc);
        registry.enum_class(class, info.clone());
        infos.push((*key, info));
    }
    Classes {
        registry,
        models,
        infos,
        enums: enums.into_iter().map(|(k, c, _)| (k, c)).collect(),
    }
}

fn classes() -> &'static Classes {
    static CLASSES: OnceLock<Classes> = OnceLock::new();
    CLASSES.get_or_init(build)
}

fn mode_of(text: &str) -> Mode {
    match text {
        "validation" => Mode::Validation,
        "serialization" => Mode::Serialization,
        other => panic!("no mode {other}"),
    }
}

/// The annotation and `Field(...)` of a type adapter of the target's `ADAPTERS`.
fn adapter(key: &str) -> (Type, Option<Field>) {
    let classes = classes();
    let inner = model(classes.model("Inner"));
    let color = enum_type(classes.enumeration("Color"));
    match key {
        "int" => (Type::Int, None),
        "optional_str" => (Type::optional(Type::Str), None),
        "inner" => (inner, None),
        "list_inner" => (Type::list(inner), None),
        "color" => (color, None),
        "dict_inner" => (Type::dict(Type::Str, inner), None),
        "field_optional" => (
            Type::optional(Type::Int),
            Some(
                Field::required()
                    .description("A limit.")
                    .examples(vec![Value::from(3)]),
            ),
        ),
        "field_model" => (
            inner,
            Some(Field::required().title("T").description("An inner model.")),
        ),
        "field_model_other" => (inner, Some(Field::required().description("Another text."))),
        "field_default" => (Type::Int, Some(Field::default(5).ge(1))),
        "field_list" => (
            Type::list(color),
            Some(Field::required().description("Colours.")),
        ),
        "field_extra" => (
            Type::Str,
            Some(
                Field::required()
                    .json_schema_extra(str_dict(vec![("x-a", Value::from(1))]))
                    .deprecated("no"),
            ),
        ),
        other => panic!("no adapter {other}"),
    }
}

/// A field of the target's `API_FIELDS` in a mode.
fn api_field(key: &str, mode: Mode) -> ApiField {
    let classes = classes();
    let (name, annotation, field) = match key {
        "outer" => ("Outer", model(classes.model("Outer")), Field::required()),
        "computed" => (
            "Computed",
            model(classes.model("Computed")),
            Field::required(),
        ),
        "holder" => ("Holder", model(classes.model("Holder")), Field::required()),
        "documented" => (
            "Documented",
            model(classes.model("Documented")),
            Field::required(),
        ),
        "limit" => (
            "limit",
            Type::optional(Type::Int),
            Field::default(Value::None).description("A limit."),
        ),
        "page_size" => ("page_size", Type::Int, Field::default(10).ge(1)),
        "aliased_q" => ("q", Type::Str, Field::required().alias("query_text")),
        "titled" => ("titled", Type::Str, Field::required().title("Given")),
        "trailing" => ("page_", Type::Int, Field::default(1)),
        "body" => (
            "body",
            Type::list(model(classes.model("Inner"))),
            Field::required(),
        ),
        "pets" => ("pets", model(classes.model("Pets")), Field::required()),
        "data" => ("data", Type::Bytes, Field::required()),
        "computed_items" => (
            "items",
            Type::optional(Type::dict(
                Type::Str,
                Type::Tuple(vec![model(classes.model("Computed")), Type::Int]),
            )),
            Field::default(Value::None),
        ),
        other => panic!("no field {other}"),
    };
    let mut api = ApiField::new(name, annotation, mode);
    api.field = field;
    api
}

fn pairs(value: &Golden) -> Result<Vec<(String, String)>, Error> {
    value
        .as_list()?
        .iter()
        .map(|pair| {
            let pair = pair.as_list()?;
            Ok((pair[0].as_str()?.to_owned(), pair[1].as_str()?.to_owned()))
        })
        .collect()
}

fn optional_str(value: &Golden) -> Result<Option<&str>, Error> {
    if value.is_null() {
        Ok(None)
    } else {
        value.as_str().map(Some)
    }
}

#[test]
fn model_json_schema_of_each_feature() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/features/model_json_schema")?.calls {
        let class = classes.model(call.arg("model")?.as_str()?);
        let by_alias = call.arg("by_alias")?;
        let options = Options {
            by_alias: if by_alias.is_null() {
                None
            } else {
                Some(by_alias.as_bool()?)
            },
            ref_template: optional_str(call.arg("ref_template")?)?
                .unwrap_or(eos_pydantic_schema::DEFAULT_REF_TEMPLATE)
                .to_owned(),
            mode: mode_of(call.arg("mode")?.as_str()?),
        };
        let result = model_json_schema(&classes.registry, class, &options)
            .map(|g| (Json::Object(g.schema), g.warnings));
        report.add(call.compare_result(outcome(result)));
    }
    report.finish();
    Ok(())
}

#[test]
fn type_adapter_json_schema_of_each_annotation() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/features/type_adapter_json_schema")?.calls {
        let (annotation, field) = adapter(call.arg("annotation")?.as_str()?);
        let options = Options::mode(mode_of(call.arg("mode")?.as_str()?));
        let result =
            type_adapter_json_schema(&classes.registry, &annotation, field.as_ref(), &options)
                .map(|g| (Json::Object(g.schema), g.warnings));
        report.add(call.compare_result(outcome(result)));
    }
    report.finish();
    Ok(())
}

#[test]
fn models_json_schema_of_several_models() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/features/models_json_schema")?.calls {
        let models: Vec<(Arc<ModelClass>, Mode)> = pairs(call.arg("models")?)?
            .iter()
            .map(|(name, mode)| (Arc::clone(classes.model(name)), mode_of(mode)))
            .collect();
        let result = models_json_schema(
            &classes.registry,
            &models,
            None,
            optional_str(call.arg("title")?)?,
            optional_str(call.arg("description")?)?,
            eos_pydantic_schema::DEFAULT_REF_TEMPLATE,
        )
        .map(|many| {
            let json = Json::Object(Object::of([
                (
                    "schemas",
                    Json::Array(many.schemas.into_iter().map(Json::Object).collect()),
                ),
                ("definitions", Json::Object(many.definitions)),
            ]));
            (json, many.warnings)
        });
        report.add(call.compare_result(outcome(result)));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_definitions_of_fastapi_fields() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/features/get_definitions")?.calls {
        let fields: Vec<ApiField> = pairs(call.arg("fields")?)?
            .iter()
            .map(|(key, mode)| api_field(key, mode_of(mode)))
            .collect();
        let separate = call.arg("separate_input_output_schemas")?.as_bool()?;
        report.add(call.compare_result(definitions_outcome(&classes.registry, &fields, separate)));
    }
    report.finish();
    Ok(())
}

#[test]
fn describe_classes_states_the_python_facts() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/features/describe_classes")?.calls {
        let described = Golden::map(classes.infos.iter().map(|(key, info)| {
            (
                *key,
                Golden::map([
                    ("module", Golden::Str(info.module.clone())),
                    ("qualname", Golden::Str(info.qualname.clone())),
                    ("doc", info.doc.clone().map_or(Golden::Null, Golden::Str)),
                ]),
            )
        }));
        report.add(call.compare_result(described));
    }
    report.finish();
    Ok(())
}
