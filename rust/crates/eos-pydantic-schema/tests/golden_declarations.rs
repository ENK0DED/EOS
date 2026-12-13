//! Replays the golden cases of `parity/targets/pydanticschemadeclarations.py`: the
//! declarations of eos-pydantic part 2 (generic models, root models, type variables,
//! frozensets, bare containers, alias paths and choices, serializer return types, the facts
//! of computed fields, a type with a JSON Schema of its own, `IntEnum`, declarations
//! pydantic-core refuses, a discriminator under another alias), declared here as the
//! Python classes declare them.

mod common;

use std::sync::{Arc, OnceLock};

use common::outcome;
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::schema::{
    AliasChoice, AliasPath, Config, ExtType, Field, JsonSchemaMode, Meta, ModelBuilder, ModelClass,
    PathItem, StringConstraints, Type, TypeVar, ValidationAlias,
};
use eos_pydantic::validate::CoreSchema;
use eos_pydantic::value::{Dict, EnumClass, EnumKind, Value};
use eos_pydantic_schema::core::{Node, Ser, WhenUsed};
use eos_pydantic_schema::{
    ClassInfo, Json, Mode, Options, Registry, model_json_schema, type_adapter_json_schema,
};

const MODULE: &str = "parity.targets.pydanticschemadeclarations";
const FEATURES: &str = "parity.targets.pydanticschemafeatures";

/// `Celsius` of the target: a plain validator and serializer, and a JSON Schema of its own
/// in each mode (`__get_pydantic_json_schema__` that does not call the handler).
struct CelsiusType;

fn str_dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
}

impl ExtType for CelsiusType {
    fn name(&self) -> &str {
        "Celsius"
    }

    fn core_schema(&self) -> CoreSchema {
        CoreSchema::Plain {
            func: Arc::new(|value, _| Ok(value.clone())),
            name: "_validate".into(),
        }
    }

    fn json_schema(&self, mode: JsonSchemaMode) -> Option<Value> {
        Some(match mode {
            JsonSchemaMode::Validation => str_dict(vec![
                ("type", Value::from("number")),
                ("examples", Value::List(vec![Value::from(21.5)])),
            ]),
            JsonSchemaMode::Serialization => str_dict(vec![
                ("type", Value::from("string")),
                ("pattern", Value::from("^-?[0-9.]+ °C$")),
            ]),
        })
    }
}

/// The core schema `Celsius.__get_pydantic_core_schema__` returns, as its hook: a plain
/// validator without an input schema, with a plain serializer that takes `info`. Both
/// raise `PydanticInvalidForJsonSchema` when generated; `__get_pydantic_json_schema__`
/// never asks for them.
fn celsius_schema() -> Node {
    Node::plain(
        None,
        Some("{'type': 'no-info', 'function': <function _validate at 0x?>}".to_owned()),
    )
    .with_serialization(Ser::FunctionPlain {
        return_schema: None,
        info_arg: true,
        when_used: WhenUsed::Always,
        function: None,
    })
}

fn model(class: &Arc<ModelClass>) -> Type {
    Type::Model(Arc::clone(class))
}

fn annotated(inner: Type, metadata: Vec<Meta>) -> Type {
    Type::Annotated(Box::new(inner), metadata)
}

fn literal(values: &[&str]) -> Type {
    Type::Literal(values.iter().map(|v| Value::from(*v)).collect())
}

fn celsius() -> Type {
    Type::Ext(Arc::new(CelsiusType))
}

/// `class <name>(BaseModel):` in the module of the target.
fn declare(name: &str) -> ModelBuilder {
    ModelBuilder::new(name).module(MODULE)
}

/// The classes of the target by their key in `MODELS`, the enum `Level`, and the classes of
/// the features target that the adapters use.
struct Classes {
    registry: Registry,
    models: Vec<(&'static str, Arc<ModelClass>)>,
    level: Arc<EnumClass>,
    cat: Arc<ModelClass>,
    dog: Arc<ModelClass>,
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
}

/// The fields of `Paths`, `PathsByName` and `PathsByBoth`.
fn paths(name: &str, config: Config) -> Arc<ModelClass> {
    declare(name)
        .config(config)
        .field(
            "path",
            Type::Int,
            Field::required().validation_alias_form(ValidationAlias::Path(AliasPath::new(
                "a",
                vec![PathItem::Index(0)],
            ))),
        )
        .field(
            "one_key_path",
            Type::Int,
            Field::required().validation_alias_form(ValidationAlias::Path(AliasPath::key("one"))),
        )
        .field(
            "path_then_name",
            Type::Int,
            Field::required().validation_alias_form(ValidationAlias::Choices(vec![
                AliasChoice::Path(AliasPath::new("b", vec![PathItem::Index(0)])),
                AliasChoice::Name("c".to_owned()),
            ])),
        )
        .field(
            "one_key_choice",
            Type::Int,
            Field::required().validation_alias_form(ValidationAlias::Choices(vec![
                AliasChoice::Path(AliasPath::key("d")),
            ])),
        )
        .field(
            "name",
            Type::Int,
            Field::required()
                .validation_alias_name("n")
                .serialization_alias("s"),
        )
        .field("alias", Type::Int, Field::required().alias("al"))
        .field(
            "choices",
            Type::Int,
            Field::required().validation_alias(&["first", "second"]),
        )
        .build()
}

#[expect(
    clippy::too_many_lines,
    reason = "the classes of the target, in its order"
)]
fn build() -> Classes {
    let rec = declare("Rec")
        .doc("A record.")
        .field("a", Type::Int, Field::default(1))
        .build();
    let variable = TypeVar::unbound("T");
    let base = declare("Base")
        .doc("A generic base.")
        .field("item", variable.clone(), Field::required())
        .field(
            "items",
            Type::list(variable),
            Field::default(Value::List(vec![])),
        )
        .build();
    let parametrized = |name: &str, argument: Type| {
        declare(name)
            .generic_of(&base)
            .field("item", argument.clone(), Field::required())
            .field(
                "items",
                Type::list(argument),
                Field::default(Value::List(vec![])),
            )
            .build()
    };
    let base_rec = parametrized("Base[Rec]", model(&rec));
    let base_int = parametrized("Base[int]", Type::Int);
    let constrained = TypeVar::constrained("Constrained", vec![Type::Int, Type::Str]);
    let with_bound = declare("WithBound")
        .field("b", TypeVar::bound("Bounded", Type::Int), Field::required())
        .build();
    let with_constraints = declare("WithConstraints")
        .field("c", constrained.clone(), Field::required())
        .field(
            "maybe",
            Type::optional(constrained),
            Field::default(Value::None),
        )
        .build();
    let with_model_bound = declare("WithModelBound")
        .field(
            "m",
            TypeVar::bound("RecBound", model(&rec)),
            Field::required(),
        )
        .build();
    let generic_holder = declare("GenericHolder")
        .field("p", model(&base_rec), Field::required())
        .field("q", model(&base_int), Field::required())
        .field(
            "r",
            Type::optional(model(&base_rec)),
            Field::default(Value::None),
        )
        .build();

    let int_list = ModelBuilder::root("IntList", Type::list(Type::Int), Field::required())
        .module(MODULE)
        .doc("A list of ints.")
        .build();
    let frozen_root = ModelBuilder::root(
        "FrozenRoot",
        Type::frozenset(Type::Int),
        Field::required().min_length(1),
    )
    .module(MODULE)
    .build();
    let ints = |values: &[i64]| values.iter().map(|v| Value::from(*v)).collect::<Vec<_>>();
    let frozen = declare("Frozen")
        .field(
            "numbers",
            Type::frozenset(Type::Int),
            Field::default(Value::FrozenSet(ints(&[5, 1, 100, 36]))),
        )
        .field(
            "names",
            Type::frozenset(Type::Str),
            Field::default(Value::FrozenSet(vec![Value::from("b"), Value::from("a")]))
                .max_length(3),
        )
        .field(
            "records",
            Type::frozenset(Type::Int),
            Field::factory("frozenset", || Value::FrozenSet(Vec::new())),
        )
        .build();
    let bare = declare("Bare")
        .field("bare_list", Type::bare_list(), Field::required())
        .field("any_list", Type::list(Type::Any), Field::required())
        .field("bare_dict", Type::bare_dict(), Field::required())
        .field(
            "any_dict",
            Type::dict(Type::Any, Type::Any),
            Field::required(),
        )
        .field("bare_set", Type::bare_set(), Field::required())
        .field("any_set", Type::set(Type::Any), Field::required())
        .field("bare_frozenset", Type::bare_frozenset(), Field::required())
        .field(
            "any_frozenset",
            Type::frozenset(Type::Any),
            Field::required(),
        )
        .field("bare_tuple", Type::bare_tuple(), Field::required())
        .field("any_tuple", Type::tuple_of(Type::Any), Field::required())
        .build();

    let paths_plain = paths("Paths", Config::default());
    let paths_by_name = paths(
        "PathsByName",
        Config {
            validate_by_alias: Some(false),
            validate_by_name: Some(true),
            ..Config::default()
        },
    );
    let paths_by_both = paths(
        "PathsByBoth",
        Config {
            validate_by_name: Some(true),
            ..Config::default()
        },
    );

    let returns = declare("Returns")
        .field("x", Type::Int, Field::default(1))
        .field("y", Type::Float, Field::default(2.0))
        .field("z", Type::Int, Field::default(3))
        .computed_field("total", Type::Float, None, |_| Value::from(3.0))
        .field_serializer(&["x"], "_x", |_, value| Value::from(value.str()))
        .serializer_return_type(Type::Str)
        .field_serializer(&["y"], "_y", |_, _| Value::None)
        .serializer_return_type(Type::optional(model(&rec)))
        .field_serializer(&["total"], "_total", |_, _| Value::List(vec![]))
        .serializer_return_type(Type::list(Type::Int))
        .build();
    let computed_facts = declare("ComputedFacts")
        .field("x", Type::Int, Field::default(1))
        .computed_field("doubled", Type::Int, Some("Twice x."), |_| Value::from(2))
        .computed_alias("doubled_alias")
        .computed_title("Doubled title")
        .computed_examples(vec![Value::from(2), Value::from(4)])
        .computed_deprecated("True")
        .computed_field("same", Type::Int, None, |_| Value::from(1))
        .computed_deprecated("Use x.")
        .build();

    let thermo = declare("Thermo")
        .field("t", celsius(), Field::required())
        .field(
            "maybe",
            Type::optional(celsius()),
            Field::default(Value::None),
        )
        .field(
            "temps",
            Type::list(celsius()),
            Field::default(Value::List(vec![])),
        )
        .build();

    let level = EnumClass::new(
        "Level",
        EnumKind::IntEnum,
        vec![("LOW", Value::from(1)), ("HIGH", Value::from(2))],
    );
    let leveled = declare("Leveled")
        .field(
            "level",
            Type::Enum(Arc::clone(&level)),
            Field::default(level.member("LOW")),
        )
        .field(
            "levels",
            Type::list(Type::Enum(Arc::clone(&level))),
            Field::default(Value::List(vec![level.member("HIGH")])),
        )
        .build();
    let leveled_values = declare("LeveledValues")
        .config(Config {
            use_enum_values: true,
            ..Config::default()
        })
        .field(
            "level",
            Type::Enum(Arc::clone(&level)),
            Field::default(level.member("HIGH")),
        )
        .build();

    let tag = |name: &str, kind: &str, field: Field, other: Option<&str>| {
        let builder = declare(name).field("kind", literal(&[kind]), field);
        match other {
            Some(other) => builder.field(other, Type::Int, Field::default(0)),
            None => builder,
        }
        .build()
    };
    let tag_a = tag(
        "TagA",
        "a",
        Field::required().validation_alias_name("k"),
        Some("x"),
    );
    let tag_b = tag(
        "TagB",
        "b",
        Field::required().validation_alias_name("k"),
        Some("y"),
    );
    let tagged = declare("Tagged")
        .field(
            "item",
            Type::Union(vec![model(&tag_a), model(&tag_b)]),
            Field::required().discriminator("kind"),
        )
        .build();
    let tag_c = tag("TagC", "c", Field::required().alias("k"), None);
    let tag_d = tag("TagD", "d", Field::required().alias("k"), None);
    let tagged_alias = declare("TaggedAlias")
        .field(
            "item",
            Type::Union(vec![model(&tag_c), model(&tag_d)]),
            Field::required().discriminator("kind"),
        )
        .build();

    let lengths = declare("Lengths")
        .field(
            "blob",
            Type::Bytes,
            Field::default(Value::Bytes(b"ab".to_vec())).max_length(4),
        )
        .field(
            "either",
            Type::Union(vec![Type::Str, Type::list(Type::Int)]),
            Field::default("x").min_length(1),
        )
        .field(
            "multiple",
            Type::Union(vec![Type::Int, Type::Float]),
            Field::default(4).multiple_of(2),
        )
        .field("counted", Type::Int, Field::default(3).max_length(2))
        .build();

    let cat = ModelBuilder::new("Cat")
        .module(FEATURES)
        .doc("A cat.")
        .field("pet_type", literal(&["cat"]), Field::required())
        .field("meow", Type::Int, Field::required())
        .build();
    let dog = ModelBuilder::new("Dog")
        .module(FEATURES)
        .field("pet_type", literal(&["dog", "hound"]), Field::required())
        .field("bark", Type::Str, Field::default("woof"))
        .build();
    // `Field(...)` inside the `Annotated` of a field: its metadata and discriminator merge
    // into the field (WAITING: `Meta::field_info` keeps only those, not a default, alias or
    // description).
    let annotated_field = declare("AnnotatedField")
        .field(
            "pets",
            annotated(
                Type::Union(vec![model(&cat), model(&dog)]),
                vec![Meta::field_info(
                    &Field::required().discriminator("pet_type"),
                )],
            ),
            Field::required(),
        )
        .field(
            "bounded",
            annotated(Type::Int, vec![Meta::field_info(&Field::required().ge(1))]),
            Field::default(3).le(5),
        )
        .field(
            "listed",
            Type::list(annotated(
                Type::Int,
                vec![Meta::field_info(&Field::required().ge(1))],
            )),
            Field::default(Value::List(vec![])),
        )
        .build();

    let models: Vec<(&'static str, Arc<ModelClass>)> = vec![
        ("Rec", rec),
        ("Base", base),
        ("Base[Rec]", base_rec),
        ("Base[int]", base_int),
        ("WithBound", with_bound),
        ("WithConstraints", with_constraints),
        ("WithModelBound", with_model_bound),
        ("GenericHolder", generic_holder),
        ("IntList", int_list),
        ("FrozenRoot", frozen_root),
        ("Frozen", frozen),
        ("Bare", bare),
        ("Paths", paths_plain),
        ("PathsByName", paths_by_name),
        ("PathsByBoth", paths_by_both),
        ("Returns", returns),
        ("ComputedFacts", computed_facts),
        ("Thermo", thermo),
        ("Leveled", leveled),
        ("LeveledValues", leveled_values),
        ("TagA", tag_a),
        ("TagB", tag_b),
        ("Tagged", tagged),
        ("TagC", tag_c),
        ("TagD", tag_d),
        ("TaggedAlias", tagged_alias),
        ("Lengths", lengths),
        ("AnnotatedField", annotated_field),
    ];
    let mut registry = Registry::new();
    registry.ext("Celsius", Arc::new(celsius_schema));
    for (_, class) in &models {
        registry.model(class);
    }
    registry.model(&cat);
    registry.model(&dog);
    registry.enum_class(&level, ClassInfo::new(MODULE, "Level", Some("A level.")));
    Classes {
        registry,
        models,
        level,
        cat,
        dog,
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
    let rec = model(classes.model("Rec"));
    let field_info = |field: Field| Meta::field_info(&field);
    match key {
        "typevar" => (TypeVar::unbound("T"), None),
        "typevar_bound" => (TypeVar::bound("Bounded", Type::Int), None),
        "typevar_constrained" => (
            TypeVar::constrained("Constrained", vec![Type::Int, Type::Str]),
            None,
        ),
        "typevar_model_bound" => (TypeVar::bound("RecBound", rec), None),
        "frozenset" => (Type::frozenset(Type::Int), None),
        "frozenset_bounded" => (
            Type::frozenset(Type::Str),
            Some(Field::required().min_length(1).max_length(2)),
        ),
        "bare_list" => (Type::bare_list(), None),
        "bare_tuple" => (Type::bare_tuple(), None),
        "int_enum" => (Type::Enum(Arc::clone(&classes.level)), None),
        "celsius" => (celsius(), None),
        "celsius_titled" => (celsius(), Some(Field::required().title("T"))),
        "merged_bounds" => (
            Type::Union(vec![
                annotated(Type::Float, vec![Meta::Ge(Value::from(1))]),
                annotated(Type::Float, vec![Meta::Ge(Value::from(1.0))]),
            ]),
            None,
        ),
        "field_in_list" => (
            Type::list(annotated(
                Type::Int,
                vec![field_info(Field::required().ge(1))],
            )),
            None,
        ),
        "string_constraints" => (
            annotated(
                Type::Str,
                vec![Meta::StringConstraints(StringConstraints {
                    min_length: Some(1),
                    pattern: Some("^a".to_owned()),
                    ..StringConstraints::default()
                })],
            ),
            None,
        ),
        "discriminator_in_list" => (
            Type::list(annotated(
                Type::Union(vec![model(&classes.cat), model(&classes.dog)]),
                vec![field_info(Field::required().discriminator("pet_type"))],
            )),
            None,
        ),
        "tagged_alias_union" => (
            Type::Union(vec![
                model(classes.model("TagA")),
                model(classes.model("TagB")),
            ]),
            Some(Field::required().discriminator("kind")),
        ),
        "discriminator_frozenset" => (
            Type::Union(vec![
                model(classes.model("TagA")),
                Type::frozenset(Type::Int),
            ]),
            Some(Field::required().discriminator("kind")),
        ),
        "refused_bound" => (
            Type::list(annotated(
                Type::Int,
                vec![field_info(Field::required().gt(1.5))],
            )),
            None,
        ),
        "refused_pattern" => (
            Type::dict(
                Type::Str,
                annotated(Type::Str, vec![field_info(Field::required().pattern("("))]),
            ),
            None,
        ),
        "refused_inf_nan" => (Type::Int, Some(Field::required().allow_inf_nan(true))),
        "refused_pattern_field" => (Type::Str, Some(Field::required().pattern("("))),
        other => panic!("no adapter {other}"),
    }
}

#[test]
fn model_json_schema_of_each_declaration() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/declarations/model_json_schema")?.calls {
        let class = classes.model(call.arg("model")?.as_str()?);
        let by_alias = call.arg("by_alias")?;
        let options = Options {
            by_alias: if by_alias.is_null() {
                None
            } else {
                Some(by_alias.as_bool()?)
            },
            mode: mode_of(call.arg("mode")?.as_str()?),
            ..Options::default()
        };
        let result = model_json_schema(&classes.registry, class, &options)
            .map(|g| (Json::Object(g.schema), g.warnings));
        report.add(call.compare_result(outcome(result)));
    }
    report.finish();
    Ok(())
}

#[test]
fn type_adapter_json_schema_of_each_declaration() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/declarations/type_adapter_json_schema")?.calls {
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

/// The facts each class declares (a model) or the registry holds (the enum) are those of
/// Python.
#[test]
fn describe_classes_states_the_python_facts() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    let fact = |module: &str, qualname: &str, doc: Option<&str>| {
        Golden::map([
            ("module", Golden::Str(module.to_owned())),
            ("qualname", Golden::Str(qualname.to_owned())),
            (
                "doc",
                doc.map_or(Golden::Null, |d| Golden::Str(d.to_owned())),
            ),
        ])
    };
    for call in &Case::load("pydanticschema/declarations/describe_classes")?.calls {
        let mut described: Vec<(&str, Golden)> = classes
            .models
            .iter()
            .map(|(key, class)| {
                (
                    *key,
                    fact(
                        class.module.as_deref().unwrap_or("__main__"),
                        class.qualified_name(),
                        class.doc.as_deref(),
                    ),
                )
            })
            .collect();
        described.push(("Level", fact(MODULE, "Level", Some("A level."))));
        report.add(call.compare_result(Golden::map(described)));
    }
    report.finish();
    Ok(())
}
