//! Replays the golden cases of `parity/targets/pydanticschemafieldinfo.py`: a `Field(...)`
//! inside `Annotated` (`Meta::FieldInfo`) at the top level of a model field, below it and
//! in a type adapter, and unions of `Annotated` members decided by the identity of a
//! `FieldInfo` or a function, declared here as the Python classes declare them.

mod common;

use std::sync::{Arc, OnceLock};

use common::outcome;
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::schema::{Config, Field, Meta, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_schema::core::Kind;
use eos_pydantic_schema::{
    Json, Mode, Options, Registry, model_json_schema, type_adapter_core_schema,
    type_adapter_json_schema,
};

const MODULE: &str = "parity.targets.pydanticschemafieldinfo";
const FEATURES: &str = "parity.targets.pydanticschemafeatures";

fn str_dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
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

/// A new `FieldInfo` object of `Field(...)`.
fn info(field: Field) -> Meta {
    Meta::field_info(&field)
}

/// `_full()`: a new `Field(...)` that sets a constraint and every attribute the schema shows.
fn full() -> Meta {
    info(
        Field::default(3)
            .ge(1)
            .alias("X")
            .title("T")
            .description("D")
            .examples(vec![Value::from(1)])
            .json_schema_extra(str_dict(vec![("k", Value::from(1))])),
    )
}

/// `AfterValidator(_same)`: one function object, shared by its clones.
fn same() -> Meta {
    static SAME: OnceLock<Meta> = OnceLock::new();
    SAME.get_or_init(|| Meta::after("_same", |value| Ok(value.clone())))
        .clone()
}

/// `AfterValidator(_same_twin)`: another function object of the name `_same`.
fn same_twin() -> Meta {
    Meta::after("_same", |value| Ok(value.clone()))
}

struct Classes {
    registry: Registry,
    models: Vec<(&'static str, Arc<ModelClass>)>,
    inner: Arc<ModelClass>,
    cat: Arc<ModelClass>,
    dog: Arc<ModelClass>,
}

fn build() -> Classes {
    let inner = ModelBuilder::new("Inner")
        .module(MODULE)
        .doc("An inner model.")
        .field("v", Type::Int, Field::required())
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
    let top = ModelBuilder::new("Top")
        .module(MODULE)
        .field("a", annotated(Type::Int, vec![full()]), Field::required())
        .field(
            "b",
            annotated(
                Type::Int,
                vec![info(
                    Field::required()
                        .title("A")
                        .ge(1)
                        .json_schema_extra(str_dict(vec![("e", Value::from(1))])),
                )],
            ),
            Field::required()
                .description("B")
                .le(5)
                .json_schema_extra(str_dict(vec![("f", Value::from(2))])),
        )
        .field(
            "c",
            annotated(
                Type::Int,
                vec![
                    info(Field::required().title("C1").examples(vec![Value::from(0)])),
                    info(Field::required().description("C2").ge(0)),
                ],
            ),
            Field::required(),
        )
        .field(
            "dep",
            annotated(
                Type::Int,
                vec![info(Field::required().deprecated("old").le(9))],
            ),
            Field::default(1),
        )
        .field(
            "m",
            annotated(
                model(&inner),
                vec![info(Field::required().description("nested"))],
            ),
            Field::required(),
        )
        .build();
    let below = ModelBuilder::new("Below")
        .module(MODULE)
        .field(
            "xs",
            Type::list(annotated(Type::Int, vec![full()])),
            Field::required(),
        )
        .field(
            "d",
            Type::dict(Type::Str, annotated(Type::Int, vec![full()])),
            Field::required(),
        )
        .field(
            "o",
            Type::optional(annotated(Type::Int, vec![full()])),
            Field::default(Value::None),
        )
        .field(
            "u",
            Type::Union(vec![
                annotated(Type::Int, vec![info(Field::required().title("I"))]),
                annotated(Type::Str, vec![info(Field::required().title("S"))]),
            ]),
            Field::required(),
        )
        .field(
            "ms",
            Type::list(annotated(
                model(&inner),
                vec![info(Field::required().description("nested").title("N"))],
            )),
            Field::required(),
        )
        .field(
            "dep",
            Type::list(annotated(
                Type::Int,
                vec![info(Field::required().deprecated("old"))],
            )),
            Field::default(Value::List(vec![])),
        )
        .field(
            "two",
            Type::list(annotated(
                Type::Int,
                vec![
                    info(Field::required().ge(1).title("W")),
                    info(Field::required().le(3).description("W2")),
                ],
            )),
            Field::required(),
        )
        .field(
            "defaults",
            Type::list(annotated(
                Type::Int,
                vec![info(Field::default(1)), info(Field::default(2))],
            )),
            Field::default(Value::List(vec![])),
        )
        .build();
    // `repr` of a computed field of a private name is false (eos-pydantic's default), which
    // the schema does not read.
    let private_computed = ModelBuilder::new("PrivateComputed")
        .module(MODULE)
        .field("x", Type::Int, Field::default(1))
        .computed_field("_y", Type::Int, Some("Return 2."), |_| Value::from(2))
        .build();
    let by_name = |name: &str, config: Config| {
        ModelBuilder::new(name)
            .module(MODULE)
            .config(config)
            .field("x", Type::Int, Field::default(1).alias("X"))
            .build()
    };
    let models = vec![
        ("Top", top),
        ("Below", below),
        ("PrivateComputed", private_computed),
        ("ByNameUnset", by_name("ByNameUnset", Config::default())),
        (
            "ByNameFalse",
            by_name(
                "ByNameFalse",
                Config::default().with_populate_by_name(false),
            ),
        ),
        (
            "ByNameTrue",
            by_name("ByNameTrue", Config::default().with_populate_by_name(true)),
        ),
    ];
    let mut registry = Registry::new();
    for class in [&inner, &cat, &dog] {
        registry.model(class);
    }
    for (_, class) in &models {
        registry.model(class);
    }
    Classes {
        registry,
        models,
        inner,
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

/// The annotation of a type adapter of the target's `ADAPTERS`, and the field the port
/// takes apart (`Annotated[annotation, *field.metadata, Field(...)]`).
fn adapter_with_field(key: &str) -> (Type, Option<Field>) {
    match key {
        "default_then_field" => (
            annotated(Type::Int, vec![info(Field::default(3).title("A"))]),
            Some(Field::required().description("B")),
        ),
        other => (adapter(other), None),
    }
}

/// The annotation of a type adapter of the target's `ADAPTERS`.
fn adapter(key: &str) -> Type {
    // `_shared`: one `FieldInfo` object used twice.
    static SHARED: OnceLock<Meta> = OnceLock::new();
    let shared = || SHARED.get_or_init(|| info(Field::required().ge(1))).clone();
    let classes = classes();
    let float = |metadata: Vec<Meta>| annotated(Type::Float, metadata);
    let pets = || Type::Union(vec![model(&classes.cat), model(&classes.dog)]);
    match key {
        "top" => annotated(Type::Int, vec![full()]),
        "listed" => Type::list(annotated(Type::Int, vec![full()])),
        "model" => annotated(
            model(&classes.inner),
            vec![info(Field::required().description("nested").title("N"))],
        ),
        "two" => annotated(
            Type::Int,
            vec![
                info(Field::required().ge(1).title("A")),
                info(Field::required().description("B")),
            ],
        ),
        "default" => annotated(Type::Int, vec![info(Field::default(3).title("A"))]),
        "after_and_field" => annotated(
            Type::Int,
            vec![same(), info(Field::required().ge(1).title("A"))],
        ),
        "union_one_object" => Type::Union(vec![float(vec![shared()]), float(vec![shared()])]),
        "union_two_objects" => Type::Union(vec![
            float(vec![info(Field::required().ge(1))]),
            float(vec![info(Field::required().ge(1))]),
        ]),
        "union_field_then_ge" => Type::Union(vec![
            float(vec![info(Field::required().ge(1))]),
            float(vec![Meta::Ge(Value::from(1))]),
        ]),
        "union_ge_then_field" => Type::Union(vec![
            float(vec![Meta::Ge(Value::from(1))]),
            float(vec![info(Field::required().ge(1))]),
        ]),
        "union_titled" => Type::Union(vec![
            float(vec![info(Field::required().ge(1).title("a"))]),
            float(vec![info(Field::required().ge(1).title("b"))]),
        ]),
        "union_one_object_titled" => Type::Union(vec![
            float(vec![shared()]),
            float(vec![shared()]),
            float(vec![info(Field::required().ge(1).title("b"))]),
        ]),
        "union_one_function" => Type::Union(vec![
            annotated(Type::Int, vec![same()]),
            annotated(Type::Int, vec![same()]),
        ]),
        "union_two_functions" => Type::Union(vec![
            annotated(Type::Int, vec![same()]),
            annotated(Type::Int, vec![same_twin()]),
        ]),
        "union_discriminators" => Type::Union(vec![
            annotated(pets(), vec![Meta::Discriminator("pet_type".to_owned())]),
            annotated(pets(), vec![Meta::Discriminator("pet_type".to_owned())]),
        ]),
        other => panic!("no adapter {other}"),
    }
}

#[test]
fn model_json_schema_of_each_model() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/fieldinfo/model_json_schema")?.calls {
        let key = call.arg("model")?.as_str()?;
        let class = &classes
            .models
            .iter()
            .find(|(k, _)| *k == key)
            .unwrap_or_else(|| panic!("no model {key}"))
            .1;
        let options = Options::mode(mode_of(call.arg("mode")?.as_str()?));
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
    for call in &Case::load("pydanticschema/fieldinfo/type_adapter_json_schema")?.calls {
        let (annotation, field) = adapter_with_field(call.arg("annotation")?.as_str()?);
        let options = Options::mode(mode_of(call.arg("mode")?.as_str()?));
        let result =
            type_adapter_json_schema(&classes.registry, &annotation, field.as_ref(), &options)
                .map(|g| (Json::Object(g.schema), g.warnings));
        report.add(call.compare_result(outcome(result)));
    }
    report.finish();
    Ok(())
}

/// The members `typing` keeps of each union are the choices of the port's core schema (a
/// union of one member is that member, a union of models is inside the definitions).
#[test]
fn a_union_keeps_the_members_typing_keeps() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/fieldinfo/union_members")?.calls {
        let Some(Golden::Map(expected)) = call.result() else {
            panic!("a map of member counts");
        };
        let mut counted = Vec::new();
        for key in expected.keys() {
            let schema = type_adapter_core_schema(&classes.registry, &adapter(key), None)
                .unwrap_or_else(|error| panic!("{key}: {error}"));
            // A union of models comes inside the schema of its definitions.
            let outer = match &schema.kind {
                Kind::Definitions { schema, .. } => schema.as_ref(),
                _ => &schema,
            };
            let members = match &outer.kind {
                Kind::Union(choices) => choices.len(),
                _ => 1,
            };
            counted.push((
                key.as_str(),
                Golden::Int(i64::try_from(members).unwrap_or(i64::MAX)),
            ));
        }
        report.add(call.compare_result(Golden::map(counted)));
    }
    report.finish();
    Ok(())
}
