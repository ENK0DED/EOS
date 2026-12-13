//! Replays the golden cases of `parity/targets/pydanticschemaedges.py`: the declarations
//! at the edges of the first review, declared here as the Python classes declare them.

mod common;

use std::sync::{Arc, OnceLock};

use common::{definitions_outcome_with_aliases, outcome};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::ext::PathType;
use eos_pydantic::schema::{
    Config, ExtType, Field, FieldValidatorFn, Meta, ModelBuilder, ModelClass, Type,
};
use eos_pydantic::validate::{CoreSchema, IntBounds};
use eos_pydantic::value::{Dict, EnumClass, EnumKind, Int, Value};
use eos_pydantic_schema::core::{Kind, Node, NumberBounds, Ser, WhenUsed};
use eos_pydantic_schema::fastapi::ApiField;
use eos_pydantic_schema::{
    ClassInfo, DEFAULT_REF_TEMPLATE, Json, Mode, Options, Registry, model_json_schema,
    type_adapter_json_schema,
};

const MODULE: &str = "parity.targets.pydanticschemaedges";
const FEATURES: &str = "parity.targets.pydanticschemafeatures";

/// The classes of the target by the key the target gives them.
struct Classes {
    registry: Registry,
    models: Vec<(&'static str, Arc<ModelClass>)>,
    color: Arc<EnumClass>,
    /// `TwinA`, `TwinB`, `PlainA` and `PlainB`.
    twins: Vec<Arc<EnumClass>>,
    /// `Empty`, without members.
    empty: Arc<EnumClass>,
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

/// `Tens` of the target: an int whose plain serializer (`_tenfold`, without info) returns
/// ten times the value.
struct TensType;

impl ExtType for TensType {
    fn name(&self) -> &str {
        "Tens"
    }

    fn core_schema(&self) -> CoreSchema {
        CoreSchema::Int {
            strict: false,
            bounds: IntBounds::default(),
        }
    }
}

/// `_tenfold`.
fn tenfold(value: &Value) -> Result<Value, String> {
    match value {
        Value::Int(int) => int
            .as_i64()
            .and_then(|v| v.checked_mul(10))
            .map(|v| Value::Int(Int::from(v)))
            .ok_or_else(|| "an int beyond i64".to_owned()),
        other => Err(format!("not an int: {}", other.repr())),
    }
}

/// The schema hook of `Tens` (its `__get_pydantic_core_schema__`).
fn tens_schema() -> Node {
    Node::new(Kind::Int(NumberBounds::default())).with_serialization(Ser::FunctionPlain {
        return_schema: None,
        info_arg: false,
        when_used: WhenUsed::Always,
        function: Some(Arc::new(tenfold)),
    })
}

fn str_dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
}

/// `AfterValidator(_same)`.
fn same() -> Meta {
    Meta::after("_same", |value| Ok(value.clone()))
}

/// `PlainValidator(_same)`.
fn plain() -> Meta {
    Meta::Plain(Arc::new(|value, _| Ok(value.clone())), "_same".to_owned())
}

/// `BeforeValidator(_same)`.
fn before() -> Meta {
    Meta::Before(Arc::new(|value, _| Ok(value.clone())), "_same".to_owned())
}

/// `WrapValidator(_wrap)`.
fn wrap() -> Meta {
    Meta::Wrap(
        Arc::new(|value, handler, _| handler.call(value)),
        "_wrap".to_owned(),
    )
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

fn literal(values: &[&str]) -> Type {
    Type::Literal(values.iter().map(|v| Value::from(*v)).collect())
}

fn bytes(text: &[u8]) -> Value {
    Value::Bytes(text.to_vec())
}

/// A field with metadata before the constraints of `Field(...)` (the metadata of an
/// `Annotated` that `FieldInfo` collects).
fn with_metadata(mut field: Field, metadata: Vec<Meta>) -> Field {
    field.metadata.extend(metadata);
    field
}

/// A field validator of a model that returns the value.
fn returns_value() -> FieldValidatorFn {
    FieldValidatorFn::After(Arc::new(|value, _| Ok(value.clone())))
}

#[allow(clippy::too_many_lines)]
fn build() -> Classes {
    let color = EnumClass::new(
        "Color",
        EnumKind::StrEnum,
        vec![("RED", Value::from("red")), ("GREEN", Value::from("green"))],
    );
    let empty = EnumClass::new("Empty", EnumKind::Plain, Vec::new());
    let twins = vec![
        EnumClass::new("TwinA", EnumKind::StrMixin, vec![("X", Value::from("x"))]),
        EnumClass::new("TwinB", EnumKind::StrMixin, vec![("X", Value::from("x"))]),
        EnumClass::new("PlainA", EnumKind::Plain, vec![("X", Value::from(1))]),
        EnumClass::new("PlainB", EnumKind::Plain, vec![("X", Value::from(1))]),
    ];
    let path = PathType::annotation;
    let tens = || Type::Ext(Arc::new(TensType));

    let inner = ModelBuilder::new("Inner")
        .module(FEATURES)
        .doc("An inner model.")
        .field("a", Type::Int, Field::required().alias("A"))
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

    let recursive = ModelBuilder::new("Recursive")
        .module(MODULE)
        .field("x", Type::Int, Field::required())
        .field_serializer(&["x"], "_self", |_, value| value.clone())
        .build();
    let recursive_list = ModelBuilder::new("RecursiveList")
        .module(MODULE)
        .field("x", Type::Int, Field::default(1))
        .field_serializer(&["x"], "_list", |_, _| Value::None)
        .build();
    let recursive_root = ModelBuilder::root("RecursiveRoot", Type::Int, Field::required())
        .module(MODULE)
        .field_serializer(&["root"], "_root", |_, value| value.clone())
        .build();
    let recursive_computed = ModelBuilder::new("RecursiveComputed")
        .module(MODULE)
        .computed_field("c", Type::Int, None, |_| Value::from(1))
        .field_serializer(&["c"], "_computed", |_, _| Value::from(1))
        .build();

    let wildcard = ModelBuilder::new("Wildcard")
        .module(MODULE)
        .field("x", Type::Int, Field::default(1))
        .field("y", Type::Float, Field::required())
        .computed_field("c", Type::Int, None, |_| Value::from(1))
        .field_serializer(&["*"], "_all", |_, value| Value::from(value.str()))
        .serializer_return_type(Type::Str)
        .build();
    let named = ModelBuilder::new("Named")
        .module(MODULE)
        .field("x", Type::Int, Field::required())
        .field("y", Type::Int, Field::default(2))
        .field_serializer(&["x"], "_x", |_, value| Value::from(value.str()))
        .serializer_return_type(Type::Str)
        .build();

    let shared = same();
    let normalized = ModelBuilder::new("Normalized")
        .module(MODULE)
        .field(
            "optional_inside",
            Type::Union(vec![Type::optional(Type::Int), Type::Str]),
            Field::required(),
        )
        .field(
            "nested",
            Type::Union(vec![Type::Int, Type::Union(vec![Type::Str, Type::Int])]),
            Field::required(),
        )
        .field(
            "same_model",
            Type::Union(vec![model(&inner), model(&inner)]),
            Field::required(),
        )
        .field(
            "same_enum",
            Type::Union(vec![enum_type(&color), enum_type(&color)]),
            Field::required(),
        )
        .field(
            "repeated",
            Type::Literal(vec![Value::from(1), Value::from(2), Value::from(1)]),
            Field::required(),
        )
        .field(
            "typed",
            Type::Literal(vec![Value::from(1), Value::Bool(true), Value::from("1")]),
            Field::required(),
        )
        .field(
            "none_twice",
            Type::optional(Type::Union(vec![Type::Int, Type::None])),
            Field::default(Value::None),
        )
        .field(
            "same_validator",
            Type::Union(vec![
                annotated(Type::Int, vec![shared.clone()]),
                annotated(Type::Int, vec![shared]),
            ]),
            Field::default(0),
        )
        .build();

    let single_tagged = ModelBuilder::new("SingleTagged")
        .module(MODULE)
        .field(
            "pet",
            model(&dog),
            Field::required().discriminator("pet_type"),
        )
        .field(
            "maybe",
            Type::optional(model(&cat)),
            Field::default(Value::None).discriminator("pet_type"),
        )
        .build();
    let kc = ModelBuilder::new("Kc")
        .module(MODULE)
        .field("kind", literal(&["c"]), Field::required())
        .build();
    let km = ModelBuilder::new("Km")
        .module(MODULE)
        .field("kind", literal(&["c"]), Field::required())
        .build();
    let kn = ModelBuilder::new("Kn")
        .module(MODULE)
        .field("kind", Type::Str, Field::required())
        .build();
    let knone = ModelBuilder::new("Knone")
        .module(MODULE)
        .field("name", Type::Int, Field::required())
        .build();
    let kchoices = ModelBuilder::new("Kchoices")
        .module(MODULE)
        .field(
            "kind",
            literal(&["h"]),
            Field::required().validation_alias(&["kind", "k"]),
        )
        .build();
    let kwrap = ModelBuilder::new("Kwrap")
        .module(MODULE)
        .field(
            "kind",
            annotated(literal(&["w"]), vec![wrap()]),
            Field::required(),
        )
        .build();
    let kbefore = ModelBuilder::new("Kbefore")
        .module(MODULE)
        .field("kind", literal(&["t"]), Field::required())
        .field_validator(
            &["kind"],
            "_kind",
            FieldValidatorFn::Before(Arc::new(|value, _| Ok(value.clone()))),
        )
        .build();
    let kafter = ModelBuilder::new("Kafter")
        .module(MODULE)
        .field("kind", literal(&["a", "b"]), Field::default("a"))
        .field_validator(&["kind"], "_kind", returns_value())
        .build();
    let kunion = ModelBuilder::new("Kunion")
        .module(MODULE)
        .field(
            "kind",
            Type::Union(vec![literal(&["u"]), literal(&["v"]), Type::None]),
            Field::required(),
        )
        .build();

    let set_defaults = ModelBuilder::new("SetDefaults")
        .module(MODULE)
        .field(
            "blobs",
            Type::set(Type::Bytes),
            Field::default(Value::Set(vec![bytes(b"z"), bytes(b"a"), bytes(b"c")])),
        )
        .field(
            "pairs",
            Type::set(Type::Tuple(vec![Type::Int, Type::Str])),
            Field::default(Value::Set(vec![
                Value::Tuple(vec![Value::from(2), Value::from("b")]),
                Value::Tuple(vec![Value::from(1), Value::from("a")]),
                Value::Tuple(vec![Value::from(1), Value::from("B")]),
            ])),
        )
        .field(
            "lengths",
            Type::set(Type::Bytes),
            Field::default(Value::Set(vec![bytes(b"ab"), bytes(b"a"), bytes(b"b")])),
        )
        .build();
    let with_empty = ModelBuilder::new("WithEmpty")
        .module(MODULE)
        .field("e", enum_type(&empty), Field::required())
        .field(
            "maybe",
            Type::optional(enum_type(&empty)),
            Field::default(Value::None),
        )
        .build();
    let huge = ModelBuilder::new("Huge")
        .module(MODULE)
        .field("s", Type::Str, Field::required().max_length(1 << 63))
        .field(
            "items",
            Type::list(Type::Int),
            Field::required().min_length(1 << 63),
        )
        .build();
    let excluded_bytes = ModelBuilder::new("ExcludedBytes")
        .module(MODULE)
        .field(
            "x",
            Type::Int,
            Field::required()
                .exclude()
                .json_schema_extra(str_dict(vec![("x", bytes(b"ab\xe2\x82"))])),
        )
        .field("y", Type::Int, Field::default(0))
        .build();
    let warning_error = ModelBuilder::new("WarningError")
        .module(MODULE)
        .field("b", Type::Bytes, Field::default(bytes(b"\xff")))
        .field("path", annotated(path(), vec![plain()]), Field::required())
        .build();
    let enum_values = ModelBuilder::new("EnumValues")
        .module(MODULE)
        .config(Config {
            use_enum_values: true,
            ..Config::default()
        })
        .field(
            "plain",
            annotated(enum_type(&color), vec![plain()]),
            Field::default(color.member("RED")),
        )
        .field(
            "color",
            enum_type(&color),
            Field::default(color.member("GREEN")),
        )
        .build();
    let tenfold_model = ModelBuilder::new("Tenfold")
        .module(MODULE)
        .field("t", tens(), Field::default(1))
        .field("u", Type::optional(tens()), Field::default(Value::None))
        .build();
    let child = ModelBuilder::new("Child")
        .module(MODULE)
        .doc("A child.")
        .field("kind", literal(&["d"]), Field::default("d"))
        .build();
    let hidden = ModelBuilder::new("Hidden")
        .module(MODULE)
        .field("child", model(&child), Field::required().exclude())
        .build();
    let ordered = ModelBuilder::new("Ordered")
        .module(MODULE)
        .field(
            "assigned",
            annotated(Type::Int, vec![wrap()]),
            Field::required().ge(1),
        )
        .field(
            "inside",
            annotated(Type::Int, vec![wrap(), Meta::Ge(Value::from(1))]),
            Field::required(),
        )
        .field(
            "nested",
            Type::optional(annotated(Type::Int, vec![wrap()])),
            Field::default(Value::None).le(3),
        )
        .build();
    let quoted_ref = ModelBuilder::new("QuotedRef")
        .module(MODULE)
        .field(
            "x",
            Type::Int,
            Field::default(0).json_schema_extra(str_dict(vec![("$ref", Value::from("a'b"))])),
        )
        .build();
    let ref_extra = |name: &str, value: Value| {
        ModelBuilder::new(name)
            .module(MODULE)
            .field(
                "x",
                Type::Int,
                Field::default(0).json_schema_extra(str_dict(vec![("$ref", value)])),
            )
            .build()
    };
    let ref_int = ref_extra("RefInt", Value::from(1));
    let ref_list = ref_extra("RefList", Value::List(vec![]));
    let ref_none = ref_extra("RefNone", Value::None);
    let defs_extra = ModelBuilder::new("DefsExtra")
        .module(MODULE)
        .field(
            "x",
            Type::Int,
            Field::default(0).json_schema_extra(str_dict(vec![("$defs", Value::Bool(false))])),
        )
        .build();
    let described_root = ModelBuilder::root(
        "DescribedRoot",
        Type::Int,
        Field::required().json_schema_extra(str_dict(vec![("description", Value::from(1))])),
    )
    .module(MODULE)
    .build();
    let described_bytes = ModelBuilder::root(
        "DescribedBytes",
        Type::Bytes,
        Field::default(bytes(b"\xff"))
            .json_schema_extra(str_dict(vec![("description", Value::from(1))])),
    )
    .module(MODULE)
    .build();
    let bad_example = ModelBuilder::new("BadExample")
        .module(MODULE)
        .field(
            "x",
            Type::Int,
            Field::required().examples(vec![bytes(b"\xff")]),
        )
        .build();

    let mut registry = Registry::new();
    registry.ext("Tens", Arc::new(tens_schema));
    registry.enum_class(
        &color,
        ClassInfo::new(
            FEATURES,
            "Color",
            Some("A colour.\n\nIts members are strings.\n"),
        ),
    );
    registry.enum_class(&empty, ClassInfo::new(MODULE, "Empty", Some("No members.")));
    for twin in &twins {
        let doc = format!(
            "A {} enum with the value of ``{}``.",
            if twin.kind == EnumKind::Plain {
                "plain"
            } else {
                "string"
            },
            match twin.name.as_str() {
                "TwinA" => "TwinB",
                "TwinB" => "TwinA",
                "PlainA" => "PlainB",
                _ => "PlainA",
            }
        );
        registry.enum_class(twin, ClassInfo::new(MODULE, &twin.name, Some(&doc)));
    }
    registry.model(&inner);
    registry.model(&cat);
    registry.model(&dog);
    // The serializers that return their own class: `FieldSerializer::return_type` cannot
    // name it.
    registry.model_with_recursive_serializers(
        &recursive,
        vec![("_self".to_owned(), model(&recursive))],
    );
    registry.model_with_recursive_serializers(
        &recursive_list,
        vec![(
            "_list".to_owned(),
            Type::optional(Type::list(model(&recursive_list))),
        )],
    );
    registry.model_with_recursive_serializers(
        &recursive_root,
        vec![("_root".to_owned(), model(&recursive_root))],
    );
    registry.model_with_recursive_serializers(
        &recursive_computed,
        vec![(
            "_computed".to_owned(),
            Type::Union(vec![model(&recursive_computed), Type::Int]),
        )],
    );
    registry.model(&wildcard);
    registry.model(&named);
    registry.model(&child);

    let models: Vec<(&'static str, Arc<ModelClass>)> = vec![
        ("Normalized", normalized),
        ("SingleTagged", single_tagged),
        ("Kc", kc),
        ("Km", km),
        ("Kn", kn),
        ("Knone", knone),
        ("Kbefore", kbefore),
        ("Kchoices", kchoices),
        ("Kwrap", kwrap),
        ("Kafter", kafter),
        ("Kunion", kunion),
        ("SetDefaults", set_defaults),
        ("WithEmpty", with_empty),
        ("Huge", huge),
        ("ExcludedBytes", excluded_bytes),
        ("WarningError", warning_error),
        ("EnumValues", enum_values),
        ("Tenfold", tenfold_model),
        ("Hidden", hidden),
        ("Ordered", ordered),
        ("QuotedRef", quoted_ref),
        ("DefsExtra", defs_extra),
        ("RefInt", ref_int),
        ("RefList", ref_list),
        ("RefNone", ref_none),
        ("DescribedRoot", described_root),
        ("DescribedBytes", described_bytes),
        ("BadExample", bad_example),
    ];
    for (_, class) in &models {
        registry.model(class);
    }
    let registered: Vec<(&'static str, Arc<ModelClass>)> = vec![
        ("Inner", inner),
        ("Cat", cat),
        ("Dog", dog),
        ("Recursive", recursive),
        ("RecursiveList", recursive_list),
        ("RecursiveRoot", recursive_root),
        ("RecursiveComputed", recursive_computed),
        ("Wildcard", wildcard),
        ("Named", named),
        ("Child", child),
    ];
    Classes {
        registry,
        models: registered.into_iter().chain(models).collect(),
        color,
        twins,
        empty,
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

/// `Literal[...]` of members of the twin enums, by index in `Classes::twins` and name.
fn literal_of(members: &[(usize, &str)]) -> Type {
    let twins = &classes().twins;
    Type::Literal(
        members
            .iter()
            .map(|(index, name)| twins[*index].member(name))
            .collect(),
    )
}

/// The annotation and `FieldInfo` of a type adapter of the target's `ADAPTERS`:
/// `Annotated[annotation, *metadata, Field(...)]`.
fn adapter(key: &str) -> (Type, Field) {
    let classes = classes();
    let model_of = |key: &str| model(classes.model(key));
    let union_of = |keys: &[&str]| Type::Union(keys.iter().map(|k| model_of(k)).collect());
    let color = enum_type(&classes.color);
    let tagged = || Field::required().discriminator("kind");
    let empty = || enum_type(&classes.empty);
    let extra = |pairs| Field::required().json_schema_extra(str_dict(pairs));
    match key {
        "plain_meta" => (Type::Int, with_metadata(Field::required(), vec![plain()])),
        "before_meta" => (
            Type::Int,
            with_metadata(Field::required().description("Before."), vec![before()]),
        ),
        // `Annotated[int, WrapValidator(_wrap), Field(ge=1)]`: the bound of the `Field(...)`
        // after the validator, as written.
        "wrap_meta" => (
            annotated(
                Type::Int,
                vec![wrap(), Meta::field_info(&Field::required().ge(1))],
            ),
            Field::required(),
        ),
        "after_model" => (
            model_of("Inner"),
            with_metadata(Field::required(), vec![same()]),
        ),
        "plain_enum" => (color, with_metadata(Field::required(), vec![plain()])),
        "after_enum_default" => (
            color,
            with_metadata(Field::default(classes.color.member("RED")), vec![same()]),
        ),
        "tag_duplicate" => (union_of(&["Kc", "Km"]), tagged()),
        "tag_not_literal" => (union_of(&["Kc", "Kn"]), tagged()),
        "tag_missing" => (union_of(&["Kc", "Knone"]), tagged()),
        "tag_before" => (union_of(&["Kc", "Kbefore"]), tagged()),
        "tag_int" => (Type::Union(vec![model_of("Kc"), Type::Int]), tagged()),
        "tag_after_union" => (union_of(&["Kafter", "Kunion", "Kc"]), tagged()),
        "tag_single" => (model_of("Kafter"), tagged()),
        "tag_alias_choices" => (union_of(&["Kc", "Kchoices"]), tagged()),
        "tag_wrap" => (union_of(&["Kc", "Kwrap"]), tagged()),
        "ref_none" => (
            Type::Int,
            Field::required().json_schema_extra(str_dict(vec![("$ref", Value::None)])),
        ),
        "ref_dict" => (
            Type::Int,
            Field::required().json_schema_extra(str_dict(vec![("$ref", Value::Dict(Dict::new()))])),
        ),
        "after_huge" => (
            annotated(Type::Str, vec![same(), Meta::MaxLen(1 << 63)]),
            Field::required(),
        ),
        "literal_twins" => (literal_of(&[(0, "X"), (1, "X")]), Field::required()),
        "literal_twins_same" => (literal_of(&[(0, "X"), (0, "X")]), Field::required()),
        "literal_twins_union" => (
            Type::Union(vec![literal_of(&[(0, "X")]), literal_of(&[(1, "X")])]),
            Field::required(),
        ),
        "literal_plain_twins" => (literal_of(&[(2, "X"), (3, "X")]), Field::required()),
        // `Annotated[_Wrapped, Ge(1), Field()]`: the metadata of the annotation, then
        // those given apart.
        "written_order" => (
            annotated(Type::Int, vec![wrap()]),
            with_metadata(Field::required(), vec![Meta::Ge(Value::from(1))]),
        ),
        "empty_title" => (empty(), Field::required().title("hello")),
        "empty_description" => (empty(), Field::required().description("d")),
        "empty_extra_title" => (empty(), extra(vec![("title", Value::from("t2"))])),
        "empty_ref_none" => (empty(), extra(vec![("$ref", Value::None)])),
        "empty_ref_int" => (empty(), extra(vec![("$ref", Value::from(0))])),
        "empty_ref_list" => (empty(), extra(vec![("$ref", Value::List(Vec::new()))])),
        "empty_ref_text" => (empty(), extra(vec![("$ref", Value::from("x"))])),
        "empty_ref_http" => (empty(), extra(vec![("$ref", Value::from("http://x"))])),
        "path_ref_http" => (
            PathType::annotation(),
            extra(vec![("$ref", Value::from("http://x"))]),
        ),
        "default_nan" => (Type::Any, Field::default(Value::Float(f64::NAN))),
        "default_nan_list" => (
            Type::Any,
            Field::default(Value::List(vec![
                Value::Float(f64::NAN),
                Value::Float(f64::INFINITY),
                Value::Float(f64::NEG_INFINITY),
                Value::Float(1.5),
            ])),
        ),
        "default_nan_tuple" => (
            Type::Any,
            Field::default(Value::Tuple(vec![Value::Float(f64::NAN), Value::from(1)])),
        ),
        "default_nan_dict" => (
            Type::Any,
            Field::default(str_dict(vec![("a", Value::Float(f64::NAN))])),
        ),
        "default_nan_set" => (
            Type::Any,
            Field::default(Value::Set(vec![Value::Float(f64::NAN)])),
        ),
        "default_nan_frozenset" => (
            Type::Any,
            Field::default(Value::FrozenSet(vec![Value::Float(f64::NAN)])),
        ),
        "default_nan_tuple_set" => (
            Type::Any,
            Field::default(Value::Set(vec![Value::Tuple(vec![Value::Float(f64::NAN)])])),
        ),
        "default_inf_set" => (
            Type::Any,
            Field::default(Value::Set(vec![
                Value::Float(f64::INFINITY),
                Value::Float(1.0),
            ])),
        ),
        other => panic!("no adapter {other}"),
    }
}

/// A field of the target's `API_FIELDS` in a mode: `FieldInfo.from_annotated_attribute`
/// puts the constraints of `Field(...)` before the metadata of the annotation.
fn api_field(key: &str, mode: Mode) -> ApiField {
    let classes = classes();
    let (name, annotation, field) = match key {
        "plain" => ("x", annotated(Type::Int, vec![plain()]), Field::required()),
        "after_model" => (
            "inner",
            model(classes.model("Inner")),
            with_metadata(Field::required(), vec![same()]),
        ),
        "wrap_bounded" => (
            "w",
            annotated(Type::Int, vec![wrap()]),
            Field::default(2).ge(1),
        ),
        "choices" => (
            "x_",
            Type::Int,
            Field::required()
                .alias("q")
                .validation_alias(&["one", "two"]),
        ),
        "valias" => (
            "v",
            Type::Int,
            Field::required()
                .validation_alias_name("v_in")
                .serialization_alias("v_out"),
        ),
        "hidden" => ("hidden", model(classes.model("Hidden")), Field::required()),
        "with_empty" => (
            "with_empty",
            model(classes.model("WithEmpty")),
            Field::required(),
        ),
        "empty_titled" => (
            "e",
            enum_type(&classes.empty),
            Field::required().title("hello"),
        ),
        "described_bytes" => (
            "described_bytes",
            model(classes.model("DescribedBytes")),
            Field::required(),
        ),
        "warning_error" => (
            "warning_error",
            model(classes.model("WarningError")),
            Field::required(),
        ),
        "described" => (
            "described",
            model(classes.model("DescribedRoot")),
            Field::required(),
        ),
        "bounds" => (
            "bounds",
            Type::Float,
            Field::required().gt(0).le(5).ge(1).multiple_of(2),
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
fn model_json_schema_of_the_edges() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/edges/model_json_schema")?.calls {
        let class = classes.model(call.arg("model")?.as_str()?);
        let options = Options {
            by_alias: None,
            ref_template: optional_str(call.arg("ref_template")?)?
                .unwrap_or(DEFAULT_REF_TEMPLATE)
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
fn type_adapter_json_schema_of_the_edges() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/edges/type_adapter_json_schema")?.calls {
        let (annotation, field) = adapter(call.arg("annotation")?.as_str()?);
        let options = Options::mode(mode_of(call.arg("mode")?.as_str()?));
        let result =
            type_adapter_json_schema(&classes.registry, &annotation, Some(&field), &options)
                .map(|g| (Json::Object(g.schema), g.warnings));
        report.add(call.compare_result(outcome(result)));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_definitions_of_the_edges() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/edges/get_definitions")?.calls {
        let fields: Vec<ApiField> = pairs(call.arg("fields")?)?
            .iter()
            .map(|(key, mode)| api_field(key, mode_of(mode)))
            .collect();
        let aliases: Vec<Option<&str>> = call
            .arg("field_aliases")?
            .as_list()?
            .iter()
            .map(optional_str)
            .collect::<Result<_, _>>()?;
        report.add(call.compare_result(definitions_outcome_with_aliases(
            &classes.registry,
            &fields,
            true,
            &aliases,
        )));
    }
    report.finish();
    Ok(())
}

#[test]
fn models_json_schema_of_the_edges() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/edges/models_json_schema")?.calls {
        let models: Vec<(Arc<ModelClass>, Mode)> = pairs(call.arg("models")?)?
            .iter()
            .map(|(name, mode)| (Arc::clone(classes.model(name)), mode_of(mode)))
            .collect();
        let result = eos_pydantic_schema::models_json_schema(
            &classes.registry,
            &models,
            None,
            None,
            None,
            DEFAULT_REF_TEMPLATE,
        )
        .map(|many| {
            let json = Json::Object(eos_pydantic_schema::Object::of([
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
fn get_definitions_mapping_of_the_edges() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/edges/get_definitions_mapping")?.calls {
        let fields: Vec<ApiField> = pairs(call.arg("fields")?)?
            .iter()
            .map(|(key, mode)| api_field(key, mode_of(mode)))
            .collect();
        let result =
            eos_pydantic_schema::fastapi::get_definitions(&classes.registry, &fields, true).map(
                |defs| {
                    let json = Json::Object(eos_pydantic_schema::Object::of([
                        (
                            "fields",
                            Json::Array(defs.field_schemas.into_iter().map(Json::Object).collect()),
                        ),
                        ("definitions", Json::Object(defs.definitions)),
                    ]));
                    (json, defs.warnings)
                },
            );
        report.add(call.compare_result(outcome(result)));
    }
    report.finish();
    Ok(())
}

/// Runs a check on a thread with a stack of 2 MiB, the size of a spawned thread's stack, so
/// that a recursion the port does not stop fails the test instead of passing on a larger
/// main stack.
fn on_small_stack(check: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(check)
        .expect("a thread")
        .join()
        .expect("the check ends without a panic");
}

/// A serializer that returns its own model, by each route: the field, a list, a union, a
/// root model and a computed field, in both modes and through FastAPI. Each call ends on a
/// small stack; the test discards the results, which the golden cases compare:
/// `model_json_schema` gives Python's schema or error, while FastAPI's `get_definitions` in
/// serialization mode returns `Unsupported` ("a definition without a ref") where Python
/// writes a component that refers to itself, a refusal `PORTING.md` lists.
#[test]
fn a_serializer_that_returns_its_own_model_ends_on_a_small_stack() {
    on_small_stack(|| {
        let classes = classes();
        for key in [
            "Recursive",
            "RecursiveList",
            "RecursiveRoot",
            "RecursiveComputed",
        ] {
            for mode in [Mode::Validation, Mode::Serialization] {
                let class = classes.model(key);
                let _ = model_json_schema(&classes.registry, class, &Options::mode(mode));
                let field = ApiField::new("body", model(class), mode);
                let _ = eos_pydantic_schema::fastapi::get_definitions(
                    &classes.registry,
                    &[field],
                    true,
                );
            }
        }
    });
}

/// A cycle of serializer return types through two classes (each class's serializer returns
/// the other) ends with `Unsupported` on a small stack: the port builds each class in a
/// session of its own and returns the reference pydantic returns only for the class of
/// the session.
#[test]
fn a_cycle_of_serializers_through_two_classes_is_not_ported() {
    on_small_stack(|| {
        let first = ModelBuilder::new("First")
            .field("x", Type::Int, Field::required())
            .field_serializer(&["x"], "_other", |_, value| value.clone())
            .build();
        let second = ModelBuilder::new("Second")
            .field("y", Type::Int, Field::required())
            .field_serializer(&["y"], "_other", |_, value| value.clone())
            .build();
        let mut registry = Registry::new();
        registry
            .model_with_recursive_serializers(&first, vec![("_other".to_owned(), model(&second))]);
        registry
            .model_with_recursive_serializers(&second, vec![("_other".to_owned(), model(&first))]);
        for class in [&first, &second] {
            let failure = model_json_schema(&registry, class, &Options::mode(Mode::Serialization))
                .expect_err("a cycle through two classes");
            assert_eq!(
                eos_numeric::PyException::class_name(&failure),
                "NotPorted",
                "{failure}"
            );
        }
    });
}

/// `count` classes `Recur0`, `Recur1`, ... whose field `x` has a serializer returning the
/// next class (the last returns the first), the return type under `lists` lists.
fn serializer_ring(count: usize, lists: usize) -> (Registry, Vec<Arc<ModelClass>>) {
    let classes: Vec<Arc<ModelClass>> = (0..count)
        .map(|i| {
            ModelBuilder::new(&format!("Recur{i}"))
                .field("x", Type::Int, Field::required())
                .field_serializer(&["x"], "s", |_, value| value.clone())
                .build()
        })
        .collect();
    let mut registry = Registry::new();
    for (i, class) in classes.iter().enumerate() {
        let mut returned = model(&classes[(i + 1) % count]);
        for _ in 0..lists {
            returned = Type::list(returned);
        }
        registry.model_with_recursive_serializers(class, vec![("s".to_owned(), returned)]);
    }
    (registry, classes)
}

/// Asserts that the schema of the first class, by `model_json_schema` in both modes and by
/// FastAPI, ends with `Unsupported`.
fn assert_not_ported(registry: &Registry, class: &Arc<ModelClass>) {
    for mode in [Mode::Validation, Mode::Serialization] {
        let failure = model_json_schema(registry, class, &Options::mode(mode))
            .expect_err("a declaration the port refuses");
        assert_eq!(
            eos_numeric::PyException::class_name(&failure),
            "NotPorted",
            "{failure}"
        );
        let field = ApiField::new("body", model(class), mode);
        let failure = eos_pydantic_schema::fastapi::get_definitions(registry, &[field], true)
            .expect_err("a declaration the port refuses");
        assert_eq!(
            eos_numeric::PyException::class_name(&failure),
            "NotPorted",
            "{failure}"
        );
    }
}

/// A cycle of serializer return types through 256 classes: Python raises `RecursionError`,
/// the port returns `Unsupported` on a small stack.
#[test]
fn a_cycle_of_serializers_through_256_classes_is_not_ported() {
    on_small_stack(|| {
        let (registry, classes) = serializer_ring(256, 0);
        assert_not_ported(&registry, &classes[0]);
    });
}

/// A cycle of serializer return types through 48 classes: Python returns the 48
/// definitions; the port refuses it, as it refuses every cycle through more than one class,
/// and so on a small stack, before the depth limit.
#[test]
fn a_cycle_of_serializers_through_48_classes_is_not_ported() {
    on_small_stack(|| {
        let (registry, classes) = serializer_ring(48, 0);
        assert_not_ported(&registry, &classes[0]);
    });
}

/// A serializer that returns its own class under 160 lists: Python returns 160 levels of
/// `array` around a reference; the port refuses the depth (the class and its 160 lists are
/// deeper than its limit of 150 units) on a small stack.
#[test]
fn a_serializer_returning_its_class_under_160_lists_is_not_ported() {
    on_small_stack(|| {
        let (registry, classes) = serializer_ring(1, 160);
        assert_not_ported(&registry, &classes[0]);
    });
}

/// A type adapter of 1000 nested lists: Python raises `RecursionError`, the port returns
/// `Unsupported` on a small stack before it recurses into the type.
#[test]
fn a_type_nested_1000_lists_deep_is_not_ported() {
    on_small_stack(|| {
        let mut annotation = Type::Int;
        for _ in 0..1000 {
            annotation = Type::list(annotation);
        }
        let registry = Registry::new();
        let failure = type_adapter_json_schema(&registry, &annotation, None, &Options::default())
            .expect_err("a type nested too deep");
        assert_eq!(
            eos_numeric::PyException::class_name(&failure),
            "NotPorted",
            "{failure}"
        );
        let field = ApiField::new("body", annotation, Mode::Validation);
        let failure = eos_pydantic_schema::fastapi::get_definitions(&registry, &[field], true)
            .expect_err("a type nested too deep");
        assert_eq!(
            eos_numeric::PyException::class_name(&failure),
            "NotPorted",
            "{failure}"
        );
    });
}

/// A `Field(...)` whose metadata holds another, 200 deep (no Python declaration writes
/// one: `Field` takes no metadata): the port applies each as it applies a `Field(...)` inside
/// `Annotated`, one unit of depth each, and returns `Unsupported` past the limit on a small
/// stack.
#[test]
fn a_field_info_nested_200_deep_in_another_is_not_ported() {
    on_small_stack(|| {
        let mut field = Field::required().ge(1);
        for _ in 0..200 {
            let mut outer = Field::required();
            outer.metadata.push(Meta::field_info(&field));
            field = outer;
        }
        let annotation = annotated(Type::Int, vec![Meta::field_info(&field)]);
        let registry = Registry::new();
        let failure = type_adapter_json_schema(&registry, &annotation, None, &Options::default())
            .expect_err("metadata nested too deep");
        assert_eq!(
            eos_numeric::PyException::class_name(&failure),
            "NotPorted",
            "{failure}"
        );
    });
}

/// A chain of 100 classes built one by one, each with a field of the class before: each
/// class is cached when the next is built, and the port still counts the depth of the
/// cached schema, so the chain ends with `Unsupported` (Python raises `RecursionError` from
/// 62 classes) on a small stack.
#[test]
fn a_chain_of_classes_built_one_by_one_is_not_ported_past_the_limit() {
    on_small_stack(|| {
        let mut registry = Registry::new();
        let mut previous: Option<Arc<ModelClass>> = None;
        let mut last_failure = None;
        for i in 0..100 {
            let mut builder = ModelBuilder::new(&format!("Chain{i}"));
            builder = match &previous {
                Some(class) => builder.field("x", model(class), Field::required()),
                None => builder.field("x", Type::Int, Field::required()),
            };
            let class = builder.build();
            registry.model(&class);
            last_failure = model_json_schema(&registry, &class, &Options::default()).err();
            previous = Some(class);
        }
        let failure = last_failure.expect("a chain deeper than the limit");
        assert_eq!(
            eos_numeric::PyException::class_name(&failure),
            "NotPorted",
            "{failure}"
        );
    });
}

/// `Union[Literal[TwinA.X], Literal[TwinB.X]]`: `typing` keeps both members, since the
/// class of a member is part of a literal's identity, so the core schema is a union of
/// two choices, as `TypeAdapter(...).core_schema` of Python (the JSON Schema merges the
/// two equal choices).
#[test]
fn a_union_of_literals_of_two_enum_classes_keeps_both() {
    let annotation = Type::Union(vec![literal_of(&[(0, "X")]), literal_of(&[(1, "X")])]);
    let schema =
        eos_pydantic_schema::type_adapter_core_schema(&classes().registry, &annotation, None)
            .expect("a core schema");
    let Kind::Union(choices) = &schema.kind else {
        panic!("a union");
    };
    assert_eq!(choices.len(), 2);
}

/// A set default of more than one item with a NaN anywhere in it: Python's sort compares
/// the items in the order of the set, which for a NaN depends on its address, so the port
/// refuses each, also where Python's comparisons never reach the NaN
/// (`{(0, 0.0), (1, nan)}` gives `[[0, 0.0], [1, null]]` in Python).
#[test]
fn a_set_default_of_more_than_one_item_with_a_nan_is_not_ported() {
    let nan = || Value::Float(f64::NAN);
    let sets = [
        Value::Set(vec![
            Value::Tuple(vec![Value::from(0), Value::Float(0.0)]),
            Value::Tuple(vec![Value::from(1), nan()]),
        ]),
        Value::Set(vec![Value::Float(1.0), nan()]),
        Value::FrozenSet(vec![nan(), Value::from("a")]),
    ];
    let registry = Registry::new();
    for set in sets {
        let field = Field::default(set);
        let failure =
            type_adapter_json_schema(&registry, &Type::Any, Some(&field), &Options::default())
                .expect_err("a set default with a NaN");
        assert_eq!(
            eos_numeric::PyException::class_name(&failure),
            "NotPorted",
            "{failure}"
        );
    }
}

/// A discriminator on `None` alone: pydantic infers a tagged union without choices and
/// pydantic-core raises `SchemaError` ("... One or more union choices required"); the port
/// refuses it.
#[test]
fn a_discriminator_on_none_alone_is_not_ported() {
    let registry = Registry::new();
    let field = Field::required().discriminator("kind");
    for annotation in [Type::None, Type::Optional(Box::new(Type::None))] {
        for mode in [Mode::Validation, Mode::Serialization] {
            let failure = type_adapter_json_schema(
                &registry,
                &annotation,
                Some(&field),
                &Options::mode(mode),
            )
            .expect_err("a tagged union without choices");
            assert_eq!(
                eos_numeric::PyException::class_name(&failure),
                "NotPorted",
                "{failure}"
            );
        }
    }
}

/// `Union[A, A2]` of `A = Annotated[int, AfterValidator(f)]` and a second `Annotated` with
/// the same function: `typing` merges the two members (`AfterValidator` compares its
/// function), so the core schema is the after validator alone (`function-after` in
/// Python), not a union. The two members share the `Arc` of the function.
#[test]
fn a_union_of_two_annotated_members_with_one_validator_is_one_member() {
    let validator = same();
    let annotation = Type::Union(vec![
        annotated(Type::Int, vec![validator.clone()]),
        annotated(Type::Int, vec![validator]),
    ]);
    let schema = eos_pydantic_schema::type_adapter_core_schema(&Registry::new(), &annotation, None)
        .expect("a core schema");
    assert!(
        matches!(schema.kind, Kind::FunctionAfter(_)),
        "an after validator, not a union"
    );
}

/// The address of a function repr is masked only in the text of
/// `PydanticInvalidForJsonSchema`, as the targets' `error_text` masks it.
#[test]
fn only_the_function_address_of_the_validator_error_is_masked() {
    let invalid = "Cannot generate a JsonSchema for core_schema.PlainValidatorFunctionSchema \
                   ({'type': 'no-info', 'function': <function _same at 0x7fab12>})";
    assert_eq!(
        common::error_text("PydanticInvalidForJsonSchema", invalid),
        invalid.replace("0x7fab12", "0x?")
    );
    for (class, text) in [
        ("KeyError", "'literal at 0xabc>'"),
        ("PydanticInvalidForJsonSchema", "literal at 0xabc>"),
    ] {
        assert_eq!(common::error_text(class, text), text);
    }
}

/// Two `Annotated` members of a union whose general metadata (`Meta::General`, pydantic's
/// `_PydanticGeneralMetadata`, which compares by identity) have equal values may be one
/// Python object or two: the port returns `Unsupported`. Members of different general
/// metadata are two. (A `FieldInfo` and a function decide by their identity, a constraint
/// by its value: the cases of `pydanticschema/fieldinfo`.)
#[test]
fn a_union_of_members_that_may_be_equal_in_python_is_not_ported() {
    let general = |pattern: &str| {
        annotated(
            Type::Str,
            vec![Meta::General {
                pattern: Some(pattern.to_owned()),
                strip_whitespace: None,
                allow_inf_nan: None,
            }],
        )
    };
    let registry = Registry::new();
    let failure = type_adapter_json_schema(
        &registry,
        &Type::Union(vec![general("a"), general("a")]),
        None,
        &Options::default(),
    )
    .expect_err("members that may be equal");
    assert_eq!(
        eos_numeric::PyException::class_name(&failure),
        "NotPorted",
        "{failure}"
    );
    let generated = type_adapter_json_schema(
        &registry,
        &Type::Union(vec![general("a"), general("b")]),
        None,
        &Options::default(),
    )
    .expect("a schema");
    assert_eq!(
        Json::Object(generated.schema).dumps(),
        r#"{"anyOf": [{"pattern": "a", "type": "string"}, {"pattern": "b", "type": "string"}]}"#
    );
}

/// A ref template that Python formats with more than a plain `{model}` field (a conversion,
/// a format spec, an index, an attribute) or with an index of digits that are not ASCII
/// is not ported, while the KeyError of another key comes first.
#[test]
fn a_ref_template_that_formats_the_model_otherwise_is_not_ported() {
    let classes = classes();
    let hidden = classes.model("Hidden");
    let schema = |template: &str| {
        let options = Options {
            by_alias: None,
            ref_template: template.to_owned(),
            mode: Mode::Validation,
        };
        model_json_schema(&classes.registry, hidden, &options)
    };
    for template in [
        "{model!s}",
        "{model:>6}",
        "{model:}",
        "{model[0]}",
        "{model.x}",
        "{\u{0661}}",
    ] {
        let failure = schema(template).expect_err("a template that is not ported");
        assert_eq!(
            eos_numeric::PyException::class_name(&failure),
            "NotPorted",
            "{template}: {failure}"
        );
    }
    let failure = schema("{other!s:>6}").expect_err("a KeyError");
    assert_eq!(
        (
            eos_numeric::PyException::class_name(&failure),
            failure.to_string()
        ),
        ("KeyError", "'other'".to_owned())
    );
}
