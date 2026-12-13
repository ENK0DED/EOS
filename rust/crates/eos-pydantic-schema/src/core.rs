//! The core schema that pydantic's JSON Schema generator reads.
//!
//! pydantic builds a core schema of each class (`_generate_schema.py`), cleans it
//! (`clean_schema`: pydantic-core's `gather_schemas_for_cleaning` and the inlining of
//! `finalize_schema`) and keeps it as `__pydantic_core_schema__`. The JSON Schema
//! generator walks that tree. [`Node`] holds the parts of a core schema the generator
//! reads; [`Session`] ports the building from the declarations of `eos-pydantic` and the
//! cleaning, with the cleaned schema of a class reused by the classes that nest it, as
//! pydantic reuses `__pydantic_core_schema__`.
//!
//! The parts that only validate (functions, strictness, error types) are left out: they do
//! not change the JSON Schema.

use std::sync::Arc;

use eos_pydantic::schema::{
    AliasChoice, Config, Default as FieldDefault, ExtType, Field, FieldValidatorFn, JsonSchemaMode,
    Meta, ModelClass, ModelValidatorFn, Type, TypeVar, ValidationAlias,
};
use eos_pydantic::value::{Dict, EnumClass, EnumKind, Value};

use crate::depth;
use crate::encode::to_jsonable;
use crate::error::SchemaError;
use crate::json::{Json, Object};
use crate::registry::{ModelEntry, Registry};

/// A plain serializer function of a core schema: what `_get_ser_schema_for_default_value`
/// applies to a default in mode `serialization`. An `Err` is the exception's message.
pub type SerFn = Arc<dyn Fn(&Value) -> Result<Value, String> + Send + Sync>;

/// `when_used` of a serialization schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhenUsed {
    /// `always` (the default).
    Always,
    /// `unless-none`.
    UnlessNone,
    /// `json`.
    Json,
    /// `json-unless-none`.
    JsonUnlessNone,
}

/// A serialization schema (`serialization` of a core schema).
#[derive(Clone)]
pub enum Ser {
    /// `plain_serializer_function_ser_schema`.
    FunctionPlain {
        /// `return_schema`: the core schema of the returned type, if known.
        return_schema: Option<Box<Node>>,
        /// `info_arg`.
        info_arg: bool,
        /// `when_used`.
        when_used: WhenUsed,
        /// The function, where a default is serialized with it; `None` if the port does
        /// not have it.
        function: Option<SerFn>,
    },
    /// `wrap_serializer_function_ser_schema`.
    FunctionWrap {
        /// `schema`.
        schema: Option<Box<Node>>,
        /// `return_schema`.
        return_schema: Option<Box<Node>>,
        /// `when_used`.
        when_used: WhenUsed,
    },
    /// `to_string_ser_schema` (or `format_ser_schema`).
    ToString,
    /// `simple_ser_schema` (`use_enum_values`).
    Simple,
}

impl Ser {
    pub(crate) fn when_used(&self) -> WhenUsed {
        match self {
            Self::FunctionPlain { when_used, .. } | Self::FunctionWrap { when_used, .. } => {
                *when_used
            }
            Self::ToString | Self::Simple => WhenUsed::Always,
        }
    }
}

/// A function of `pydantic_js_functions` that changes the JSON Schema of its core schema.
///
/// The functions pydantic adds to models (`BaseModel.__get_pydantic_json_schema__`) and to
/// enums (`get_json_schema` of `_enum_schema`) return the schema unchanged, through the
/// generator's own steps; the port leaves them out.
#[derive(Debug, Clone, PartialEq)]
pub enum JsFunction {
    /// `lambda source, handler: {**handler(source), **keys}`: the function of `Path`
    /// (`{'format': 'path'}`).
    AddKeys(Object),
    /// `__get_pydantic_json_schema__` of a type of another package that returns a schema of
    /// its own (`ExtType::json_schema`) without calling the handler: the dict of each mode
    /// (converted as `to_jsonable_python` converts it), `None` where the type leaves the
    /// schema to the core schema.
    Replace {
        /// The schema in validation mode.
        validation: Option<Object>,
        /// The schema in serialization mode.
        serialization: Option<Object>,
    },
    /// `get_json_schema_no_cases` of `_enum_schema`, on the is-instance schema of an enum
    /// without members: the JSON Schema of an enum schema, from the handler that does not
    /// store definitions (the `ref` it gives the enum schema is never used), so inline.
    EnumWithoutMembers {
        /// `__name__`.
        name: String,
        /// `__doc__`.
        doc: Option<String>,
    },
}

/// The `metadata` of a core schema that the JSON Schema generator reads.
#[derive(Debug, Clone, Default)]
pub struct Metadata {
    /// `pydantic_js_functions`.
    pub js_functions: Vec<JsFunction>,
    /// `pydantic_js_updates`, already converted to JSON.
    pub js_updates: Option<Object>,
    /// `pydantic_js_extra` (a dict) as declared: the generator converts it with
    /// `to_jsonable_python` only when it writes the schema it belongs to, so the extra of a
    /// field that the schema leaves out is never converted.
    pub js_extra: Option<Dict>,
}

impl Metadata {
    /// `not metadata`: nothing is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.js_functions.is_empty() && self.js_updates.is_none() && self.js_extra.is_none()
    }

    /// `update_core_metadata(metadata, pydantic_js_updates=..., pydantic_js_extra=...)`: an
    /// extra merges into the existing one as `{**existing, **extra}`.
    pub fn update(&mut self, js_updates: Option<Object>, js_extra: Option<Dict>) {
        if let Some(updates) = js_updates.filter(|u| !u.is_empty()) {
            match &mut self.js_updates {
                Some(existing) => existing.update(&updates),
                None => self.js_updates = Some(updates),
            }
        }
        if let Some(extra) = js_extra {
            match &mut self.js_extra {
                Some(existing) => {
                    for (key, value) in extra.into_pairs() {
                        existing.insert(key, value);
                    }
                }
                None => self.js_extra = Some(extra),
            }
        }
    }
}

/// The bounds of an `int` or `float` schema, as the annotation gives them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NumberBounds {
    /// `multiple_of`.
    pub multiple_of: Option<Json>,
    /// `le`.
    pub le: Option<Json>,
    /// `ge`.
    pub ge: Option<Json>,
    /// `lt`.
    pub lt: Option<Json>,
    /// `gt`.
    pub gt: Option<Json>,
}

/// `min_length` and `max_length` of a schema.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Lengths {
    /// `min_length`.
    pub min_length: Option<usize>,
    /// `max_length`.
    pub max_length: Option<usize>,
}

/// A model field (`core_schema.model_field`).
#[derive(Clone)]
pub struct FieldNode {
    /// The field name.
    pub name: String,
    /// `schema`.
    pub schema: Node,
    /// `validation_alias`: a name, an `AliasPath` or `AliasChoices` (pydantic-core holds
    /// the last two as the lists of `convert_to_aliases`).
    pub validation_alias: Option<ValidationAlias>,
    /// `serialization_alias`.
    pub serialization_alias: Option<String>,
    /// `serialization_exclude`.
    pub serialization_exclude: bool,
    /// `metadata`.
    pub metadata: Metadata,
}

/// A computed field (`core_schema.computed_field`).
#[derive(Clone)]
pub struct ComputedNode {
    /// `property_name`.
    pub name: String,
    /// `return_schema`.
    pub return_schema: Node,
    /// `alias`.
    pub alias: Option<String>,
    /// `metadata`.
    pub metadata: Metadata,
}

/// The kind of a core schema (its `type`) with the parts the JSON Schema reads.
#[derive(Clone)]
#[allow(
    missing_docs,
    reason = "each variant is the core schema of the same name"
)]
pub enum Kind {
    Any,
    None,
    Bool,
    Int(NumberBounds),
    Float(NumberBounds),
    Str {
        lengths: Lengths,
        pattern: Option<String>,
    },
    Bytes(Lengths),
    Date,
    Time,
    Datetime,
    Timedelta,
    Uuid,
    /// `expected`: the literal values.
    Literal(Vec<Value>),
    Enum {
        class: Arc<EnumClass>,
        doc: Option<String>,
    },
    Nullable(Box<Node>),
    Union(Vec<Node>),
    /// `choices`: the tag of each choice in order; one choice can stand under several tags.
    /// `alias`: the validation alias of the discriminator field where it differs from the
    /// field name; pydantic's discriminator is then the list `[[discriminator], [alias]]`.
    TaggedUnion {
        discriminator: String,
        alias: Option<String>,
        choices: Vec<(Value, Node)>,
    },
    List {
        items: Box<Node>,
        lengths: Lengths,
    },
    /// `variadic_item_index`: `Some(i)` for `tuple[X, ...]`.
    Tuple {
        items: Vec<Node>,
        variadic: Option<usize>,
        lengths: Lengths,
    },
    /// `set_schema`, or `frozenset_schema` where `frozen`.
    Set {
        items: Box<Node>,
        lengths: Lengths,
        frozen: bool,
    },
    Dict {
        keys: Box<Node>,
        values: Box<Node>,
        lengths: Lengths,
    },
    Model {
        class: Arc<ModelEntry>,
        schema: Box<Node>,
    },
    ModelFields {
        fields: Vec<FieldNode>,
        computed: Vec<ComputedNode>,
    },
    DefinitionRef(String),
    Definitions {
        schema: Box<Node>,
        definitions: Vec<Node>,
    },
    FunctionBefore {
        schema: Box<Node>,
        input: Option<Box<Node>>,
    },
    FunctionAfter(Box<Node>),
    FunctionWrap {
        schema: Box<Node>,
        input: Option<Box<Node>>,
    },
    /// `function`: the text of the function's dict (`{'type': 'no-info', 'function': ...}`)
    /// that pydantic writes in the error of a schema it cannot generate; `None` if the
    /// port does not have it.
    FunctionPlain {
        input: Option<Box<Node>>,
        function: Option<String>,
    },
    Chain(Vec<Node>),
    LaxOrStrict {
        lax: Box<Node>,
        strict_schema: Box<Node>,
        strict: bool,
    },
    JsonOrPython {
        json: Box<Node>,
        python: Box<Node>,
    },
    /// `cls`: the repr of the class (`<class 'pathlib.Path'>`).
    IsInstance(String),
    /// `default`: `None` for a `default_factory`, which the JSON Schema never shows.
    Default {
        schema: Box<Node>,
        default: Option<Value>,
    },
}

impl Kind {
    /// The `type` of the core schema.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::None => "none",
            Self::Bool => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Str { .. } => "str",
            Self::Bytes(_) => "bytes",
            Self::Date => "date",
            Self::Time => "time",
            Self::Datetime => "datetime",
            Self::Timedelta => "timedelta",
            Self::Uuid => "uuid",
            Self::Literal(_) => "literal",
            Self::Enum { .. } => "enum",
            Self::Nullable(_) => "nullable",
            Self::Union(_) => "union",
            Self::TaggedUnion { .. } => "tagged-union",
            Self::List { .. } => "list",
            Self::Tuple { .. } => "tuple",
            Self::Set { frozen: false, .. } => "set",
            Self::Set { frozen: true, .. } => "frozenset",
            Self::Dict { .. } => "dict",
            Self::Model { .. } => "model",
            Self::ModelFields { .. } => "model-fields",
            Self::DefinitionRef(_) => "definition-ref",
            Self::Definitions { .. } => "definitions",
            Self::FunctionBefore { .. } => "function-before",
            Self::FunctionAfter(_) => "function-after",
            Self::FunctionWrap { .. } => "function-wrap",
            Self::FunctionPlain { .. } => "function-plain",
            Self::Chain(_) => "chain",
            Self::LaxOrStrict { .. } => "lax-or-strict",
            Self::JsonOrPython { .. } => "json-or-python",
            Self::IsInstance(_) => "is-instance",
            Self::Default { .. } => "default",
        }
    }
}

/// A core schema: its kind, `ref`, `metadata` and `serialization`.
#[derive(Clone)]
pub struct Node {
    /// The kind and its parts.
    pub kind: Kind,
    /// `ref`.
    pub reference: Option<String>,
    /// `metadata`.
    pub metadata: Metadata,
    /// `serialization`.
    pub serialization: Option<Box<Ser>>,
}

impl Node {
    /// A core schema of the kind, without `ref`, `metadata` and `serialization`.
    #[must_use]
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            reference: None,
            metadata: Metadata::default(),
            serialization: None,
        }
    }

    /// The schema with a `serialization` schema.
    #[must_use]
    pub fn with_serialization(mut self, ser: Ser) -> Self {
        self.serialization = Some(Box::new(ser));
        self
    }

    /// The schema with one more function of `pydantic_js_functions`.
    #[must_use]
    pub fn with_js_function(mut self, function: JsFunction) -> Self {
        self.metadata.js_functions.push(function);
        self
    }

    /// `core_schema.str_schema()`.
    #[must_use]
    pub fn str() -> Self {
        Self::new(Kind::Str {
            lengths: Lengths::default(),
            pattern: None,
        })
    }

    /// `core_schema.no_info_after_validator_function(f, inner)`.
    #[must_use]
    pub fn after(inner: Self) -> Self {
        Self::new(Kind::FunctionAfter(Box::new(inner)))
    }

    /// `core_schema.no_info_plain_validator_function(f, json_schema_input_schema=input)`,
    /// with the text of the function's dict for the error message (`None` if unknown).
    #[must_use]
    pub fn plain(input: Option<Self>, function: Option<String>) -> Self {
        Self::new(Kind::FunctionPlain {
            input: input.map(Box::new),
            function,
        })
    }

    /// `core_schema.definition_reference_schema(ref)`.
    fn definition_ref(reference: &str) -> Self {
        Self::new(Kind::DefinitionRef(reference.to_owned()))
    }

    /// The function schemas that have an inner `schema` (`is_function_with_inner_schema`).
    pub(crate) fn function_inner(&self) -> Option<&Self> {
        match &self.kind {
            Kind::FunctionBefore { schema, .. }
            | Kind::FunctionWrap { schema, .. }
            | Kind::FunctionAfter(schema) => Some(schema),
            _ => None,
        }
    }

    /// The core schemas below this one, as pydantic-core's gathering visits them.
    fn children(&self) -> Vec<&Self> {
        let mut out: Vec<&Self> = Vec::new();
        match &self.kind {
            Kind::Nullable(inner)
            | Kind::FunctionAfter(inner)
            | Kind::List { items: inner, .. }
            | Kind::Set { items: inner, .. }
            | Kind::Default { schema: inner, .. } => out.push(inner),
            Kind::Union(items) | Kind::Chain(items) | Kind::Tuple { items, .. } => {
                out.extend(items.iter());
            }
            Kind::TaggedUnion { choices, .. } => out.extend(choices.iter().map(|(_, c)| c)),
            Kind::Dict { keys, values, .. } => {
                out.push(keys);
                out.push(values);
            }
            Kind::Model { schema, .. } => out.push(schema),
            Kind::ModelFields { fields, computed } => {
                out.extend(computed.iter().map(|c| &c.return_schema));
                out.extend(fields.iter().map(|f| &f.schema));
            }
            Kind::Definitions {
                schema,
                definitions,
            } => {
                out.extend(definitions.iter());
                out.push(schema);
            }
            Kind::FunctionBefore { schema, input } | Kind::FunctionWrap { schema, input } => {
                out.push(schema);
                if let Some(input) = input {
                    out.push(input);
                }
            }
            Kind::FunctionPlain { input, .. } => {
                if let Some(input) = input {
                    out.push(input);
                }
            }
            Kind::LaxOrStrict {
                lax, strict_schema, ..
            } => {
                out.push(lax);
                out.push(strict_schema);
            }
            Kind::JsonOrPython { json, python } => {
                out.push(json);
                out.push(python);
            }
            Kind::Any
            | Kind::None
            | Kind::Bool
            | Kind::Int(_)
            | Kind::Float(_)
            | Kind::Str { .. }
            | Kind::Bytes(_)
            | Kind::Date
            | Kind::Time
            | Kind::Datetime
            | Kind::Timedelta
            | Kind::Uuid
            | Kind::Literal(_)
            | Kind::Enum { .. }
            | Kind::DefinitionRef(_)
            | Kind::IsInstance(_) => {}
        }
        if let Some(ser) = &self.serialization {
            match &**ser {
                Ser::FunctionPlain { return_schema, .. } => out.extend(return_schema.as_deref()),
                Ser::FunctionWrap {
                    schema,
                    return_schema,
                    ..
                } => {
                    out.extend(return_schema.as_deref());
                    out.extend(schema.as_deref());
                }
                Ser::ToString | Ser::Simple => {}
            }
        }
        out
    }

    /// Rebuilds the schema with each core schema below it passed through `map`.
    fn map_children(
        self,
        map: &mut dyn FnMut(Self) -> Result<Self, SchemaError>,
    ) -> Result<Self, SchemaError> {
        let boxed = |node: Box<Self>, map: &mut dyn FnMut(Self) -> Result<Self, SchemaError>| {
            map(*node).map(Box::new)
        };
        let Self {
            kind,
            reference,
            metadata,
            serialization,
        } = self;
        let kind = match kind {
            Kind::Nullable(inner) => Kind::Nullable(boxed(inner, map)?),
            Kind::FunctionAfter(inner) => Kind::FunctionAfter(boxed(inner, map)?),
            Kind::List { items, lengths } => Kind::List {
                items: boxed(items, map)?,
                lengths,
            },
            Kind::Set {
                items,
                lengths,
                frozen,
            } => Kind::Set {
                items: boxed(items, map)?,
                lengths,
                frozen,
            },
            Kind::Default { schema, default } => Kind::Default {
                schema: boxed(schema, map)?,
                default,
            },
            Kind::Union(items) => {
                Kind::Union(items.into_iter().map(&mut *map).collect::<Result<_, _>>()?)
            }
            Kind::Chain(items) => {
                Kind::Chain(items.into_iter().map(&mut *map).collect::<Result<_, _>>()?)
            }
            Kind::Tuple {
                items,
                variadic,
                lengths,
            } => Kind::Tuple {
                items: items.into_iter().map(&mut *map).collect::<Result<_, _>>()?,
                variadic,
                lengths,
            },
            Kind::TaggedUnion {
                discriminator,
                alias,
                choices,
            } => Kind::TaggedUnion {
                discriminator,
                alias,
                choices: choices
                    .into_iter()
                    .map(|(tag, choice)| map(choice).map(|c| (tag, c)))
                    .collect::<Result<_, _>>()?,
            },
            Kind::Dict {
                keys,
                values,
                lengths,
            } => Kind::Dict {
                keys: boxed(keys, map)?,
                values: boxed(values, map)?,
                lengths,
            },
            Kind::Model { class, schema } => Kind::Model {
                class,
                schema: boxed(schema, map)?,
            },
            Kind::ModelFields { fields, computed } => Kind::ModelFields {
                fields: fields
                    .into_iter()
                    .map(|mut field| {
                        field.schema = map(field.schema)?;
                        Ok(field)
                    })
                    .collect::<Result<_, SchemaError>>()?,
                computed: computed
                    .into_iter()
                    .map(|mut field| {
                        field.return_schema = map(field.return_schema)?;
                        Ok(field)
                    })
                    .collect::<Result<_, SchemaError>>()?,
            },
            Kind::Definitions {
                schema,
                definitions,
            } => Kind::Definitions {
                schema: boxed(schema, map)?,
                definitions: definitions
                    .into_iter()
                    .map(&mut *map)
                    .collect::<Result<_, _>>()?,
            },
            Kind::FunctionBefore { schema, input } => Kind::FunctionBefore {
                schema: boxed(schema, map)?,
                input: input.map(|i| boxed(i, map)).transpose()?,
            },
            Kind::FunctionWrap { schema, input } => Kind::FunctionWrap {
                schema: boxed(schema, map)?,
                input: input.map(|i| boxed(i, map)).transpose()?,
            },
            Kind::FunctionPlain { input, function } => Kind::FunctionPlain {
                input: input.map(|i| boxed(i, map)).transpose()?,
                function,
            },
            Kind::LaxOrStrict {
                lax,
                strict_schema,
                strict,
            } => Kind::LaxOrStrict {
                lax: boxed(lax, map)?,
                strict_schema: boxed(strict_schema, map)?,
                strict,
            },
            Kind::JsonOrPython { json, python } => Kind::JsonOrPython {
                json: boxed(json, map)?,
                python: boxed(python, map)?,
            },
            leaf @ (Kind::Any
            | Kind::None
            | Kind::Bool
            | Kind::Int(_)
            | Kind::Float(_)
            | Kind::Str { .. }
            | Kind::Bytes(_)
            | Kind::Date
            | Kind::Time
            | Kind::Datetime
            | Kind::Timedelta
            | Kind::Uuid
            | Kind::Literal(_)
            | Kind::Enum { .. }
            | Kind::DefinitionRef(_)
            | Kind::IsInstance(_)) => leaf,
        };
        let serialization = match serialization {
            None => None,
            Some(ser) => Some(Box::new(match *ser {
                Ser::FunctionPlain {
                    return_schema,
                    info_arg,
                    when_used,
                    function,
                } => Ser::FunctionPlain {
                    return_schema: return_schema.map(|r| boxed(r, map)).transpose()?,
                    info_arg,
                    when_used,
                    function,
                },
                Ser::FunctionWrap {
                    schema,
                    return_schema,
                    when_used,
                } => Ser::FunctionWrap {
                    schema: schema.map(|s| boxed(s, map)).transpose()?,
                    return_schema: return_schema.map(|r| boxed(r, map)).transpose()?,
                    when_used,
                },
                other @ (Ser::ToString | Ser::Simple) => other,
            })),
        };
        Ok(Self {
            kind,
            reference,
            metadata,
            serialization,
        })
    }
}

/// An item of `Annotated[...]`, of `Field(...)` or a field validator, as
/// `_apply_annotations` applies them.
enum Annotation<'a> {
    /// A constraint or validator of `eos-pydantic`.
    Meta(&'a Meta),
    /// A field validator of the class (`field_validator`), with the text of its function's
    /// dict in an error message.
    Validator(&'a FieldValidatorFn, String),
    /// The `FieldInfo` of `Annotated[T, ..., Field(...)]` (TypeAdapter) without its
    /// metadata, which come before it as annotations of their own: its discriminator and
    /// JSON Schema updates.
    FieldInfo(&'a Field, Option<&'a str>),
}

/// The type, metadata and discriminator of a field or type adapter as pydantic collects
/// them.
pub(crate) struct Collected<'t> {
    /// The annotation without the `Annotated` around it.
    pub(crate) source: &'t Type,
    /// The items applied in order, grouped metadata (`Field(...)` and `StringConstraints`
    /// inside `Annotated`) expanded at its place.
    pub(crate) metadata: Vec<Meta>,
    /// The `discriminator` of the `FieldInfo` the field ends with.
    pub(crate) discriminator: Option<String>,
}

/// The type and metadata of a field as `FieldInfo.from_annotated_attribute` collects
/// them (`FieldInfo._construct`): the annotation without the `Annotated` around it
/// (nested ones flattened, as `typing` does), the metadata of the assigned `Field(...)`
/// (in pydantic's order of the keywords) before those of the `Annotated`, the metadata of
/// a `Field(...)` inside that `Annotated` at its place.
///
/// The other attributes of such a `Field(...)` (default, alias, title, description,
/// examples, `json_schema_extra`, discriminator) are taken from `field`, which holds them
/// merged, as `ModelField::field` does (`eos-pydantic` merges them when the class is
/// built, `Field::merged`).
pub(crate) fn field_metadata<'t>(annotation: &'t Type, field: &Field) -> Collected<'t> {
    let mut outer = Vec::new();
    let source = split_annotated(annotation, &mut outer);
    let mut metadata: Vec<Meta> = field
        .all_metadata()
        .iter()
        .flat_map(expand_grouped)
        .collect();
    for item in outer {
        match item {
            Meta::FieldInfo(info) => {
                metadata.extend(info.field().all_metadata().iter().flat_map(expand_grouped));
            }
            other => metadata.extend(expand_grouped(&other)),
        }
    }
    Collected {
        source,
        metadata,
        discriminator: field.discriminator.clone(),
    }
}

/// `expand_grouped_metadata`: the items of `StringConstraints` at its place; a
/// `Field(...)` (`Meta::FieldInfo`) stays one item, applied whole (see
/// `Session::apply_annotation`).
fn expand_grouped(meta: &Meta) -> Vec<Meta> {
    match meta {
        Meta::StringConstraints(constraints) => constraints.items(),
        other => vec![other.clone()],
    }
}

/// The type and metadata of `Annotated[annotation, *field.metadata, Field(...)]` in the
/// written order, as `typing` flattens it and `expand_grouped_metadata` expands it: the
/// metadata of the annotation (a `Field(...)` inside it whole, at its place), then those
/// of the field.
fn written_metadata<'t>(annotation: &'t Type, field: &Field) -> Collected<'t> {
    let mut outer = Vec::new();
    let source = split_annotated(annotation, &mut outer);
    let mut metadata: Vec<Meta> = outer.iter().flat_map(expand_grouped).collect();
    metadata.extend(field.all_metadata().iter().flat_map(expand_grouped));
    Collected {
        source,
        metadata,
        discriminator: field.discriminator.clone(),
    }
}

/// The annotation without the `Annotated` around it (nested ones flattened), its metadata
/// appended to `metadata` as written.
fn split_annotated<'t>(annotation: &'t Type, metadata: &mut Vec<Meta>) -> &'t Type {
    match annotation {
        Type::Annotated(inner, items) => {
            let source = split_annotated(inner, metadata);
            metadata.extend(items.iter().cloned());
            source
        }
        other => other,
    }
}

/// The exception `TypeAdapter(annotation)` raises when it is made: the declarations
/// pydantic refuses (`RuntimeError` of a constraint the type cannot take,
/// `PydanticUserError`), and the `SchemaError` of pydantic-core for a schema it refuses to
/// build (`CoreSchema::Refused`), as `eos-pydantic` raises them.
fn adapter_error(annotation: &Type) -> Result<(), SchemaError> {
    match eos_pydantic::adapter::TypeAdapter::try_new(annotation) {
        Ok(_) => Ok(()),
        Err(error) => Err(SchemaError::raised(&error)),
    }
}

/// `repr` of the list pydantic-core holds for an `AliasPath` (`['a', 1]`) or `AliasChoices`
/// (`[['a'], ['b', 0]]`) (`convert_to_aliases`), or of the str of a name.
pub(crate) fn core_alias_repr(alias: &ValidationAlias) -> String {
    match alias {
        ValidationAlias::Name(name) => Value::from(name.as_str()).repr(),
        ValidationAlias::Path(path) => path.list_repr(),
        ValidationAlias::Choices(choices) => format!(
            "[{}]",
            choices
                .iter()
                .map(|choice| choice.path().list_repr())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The name `_get_alias_name` reads from a validation alias: a str itself, else the first
/// path of `AliasChoices` that is a single str key (an `AliasPath` alone gives none: its
/// list holds keys, not paths).
pub(crate) fn schema_alias_name(alias: &ValidationAlias) -> Option<&str> {
    match alias {
        ValidationAlias::Name(name) => Some(name),
        ValidationAlias::Path(_) => None,
        ValidationAlias::Choices(choices) => choices.iter().find_map(|choice| match choice {
            AliasChoice::Name(name) => Some(name.as_str()),
            AliasChoice::Path(path) if path.rest.is_empty() => Some(path.first.as_str()),
            AliasChoice::Path(_) => None,
        }),
    }
}

/// `_extract_json_schema_info_from_field_info`: the JSON Schema updates of a field
/// (`title`, `description`, `deprecated`, `examples`) and its `json_schema_extra`.
pub(crate) fn field_json_info(
    field: &Field,
) -> Result<(Option<Object>, Option<Dict>), SchemaError> {
    let mut updates = Object::new();
    if let Some(title) = &field.title {
        updates.insert("title", Json::str(title));
    }
    if let Some(description) = &field.description {
        updates.insert("description", Json::str(description));
    }
    if field.deprecated.is_some() {
        updates.insert("deprecated", Json::Bool(true));
    }
    if let Some(examples) = &field.examples {
        updates.insert("examples", to_jsonable(examples, true)?);
    }
    let extra = field
        .json_schema_extra
        .as_ref()
        .map(extra_dict)
        .transpose()?;
    Ok(((!updates.is_empty()).then_some(updates), extra))
}

/// The dict of a `json_schema_extra`, unconverted.
pub(crate) fn extra_dict(extra: &Value) -> Result<Dict, SchemaError> {
    match extra {
        Value::Dict(dict) => Ok(dict.clone()),
        _ => Err(not_a_dict(extra)),
    }
}

fn not_a_dict(extra: &Value) -> SchemaError {
    SchemaError::Unsupported(format!(
        "json_schema_extra that is not a dict: {}",
        extra.repr()
    ))
}

/// `to_jsonable_python(json_schema_extra)` of a dict.
pub(crate) fn extra_object(extra: &Value) -> Result<Object, SchemaError> {
    match to_jsonable(extra, true)? {
        Json::Object(object) => Ok(object),
        _ => Err(not_a_dict(extra)),
    }
}

/// A `GenerateSchema` of pydantic: the building of one class or type adapter, with its
/// definitions (`self.defs._definitions`).
pub(crate) struct Session<'r> {
    registry: &'r Registry,
    config: Config,
    definitions: Vec<(String, Node)>,
    /// The registry id of the class this session builds (`None` for a type adapter).
    class: Option<usize>,
}

impl<'r> Session<'r> {
    /// A session with the config of a class (or the default config of a type adapter).
    pub(crate) fn new(registry: &'r Registry, config: Config) -> Self {
        Self {
            registry,
            config,
            definitions: Vec::new(),
            class: None,
        }
    }

    fn store_definition(&mut self, node: Node) -> Result<Node, SchemaError> {
        let Some(reference) = node.reference.clone() else {
            return Err(SchemaError::Unsupported(
                "a definition without a ref".to_owned(),
            ));
        };
        match self.definitions.iter_mut().find(|(r, _)| *r == reference) {
            Some(entry) => entry.1 = node,
            None => self.definitions.push((reference.clone(), node)),
        }
        Ok(Node::definition_ref(&reference))
    }

    /// `CallbackGetCoreSchemaHandler` in mode `to-def`: a schema with a `ref` becomes a
    /// definition and a reference to it.
    fn make_definition_ref(&mut self, node: Node) -> Result<Node, SchemaError> {
        if node.reference.is_some() {
            self.store_definition(node)
        } else {
            Ok(node)
        }
    }

    /// `GenerateSchema.generate_schema` of a type, one level deeper ([`depth::descend`]).
    pub(crate) fn generate_schema(&mut self, annotation: &Type) -> Result<Node, SchemaError> {
        let _level = depth::descend(1)?;
        self.match_type(annotation)
    }

    /// `GenerateSchema.match_type`.
    fn match_type(&mut self, annotation: &Type) -> Result<Node, SchemaError> {
        let leaf = |kind| Ok(Node::new(kind));
        match annotation {
            Type::Any => leaf(Kind::Any),
            Type::None => leaf(Kind::None),
            Type::Bool | Type::StrictBool => leaf(Kind::Bool),
            Type::Int => leaf(Kind::Int(NumberBounds::default())),
            Type::Float => leaf(Kind::Float(NumberBounds::default())),
            Type::Str => Ok(Node::str()),
            Type::Bytes => leaf(Kind::Bytes(Lengths::default())),
            Type::Literal(values) => leaf(Kind::Literal(literal_values(values))),
            Type::Enum(class) => self.enum_schema(class),
            Type::Optional(_) | Type::Union(_) => {
                let members = union_members(annotation)?;
                let nullable = members.iter().any(Option::is_none);
                let mut choices = Vec::new();
                for member in members.into_iter().flatten() {
                    choices.push(self.generate_schema(member)?);
                }
                let schema = match choices.len() {
                    0 => return leaf(Kind::None),
                    1 => choices.remove(0),
                    _ => Node::new(Kind::Union(choices)),
                };
                Ok(if nullable {
                    Node::new(Kind::Nullable(Box::new(schema)))
                } else {
                    schema
                })
            }
            Type::List(item) => Ok(Node::new(Kind::List {
                items: Box::new(self.generate_schema(item)?),
                lengths: Lengths::default(),
            })),
            Type::Tuple(items) => Ok(Node::new(Kind::Tuple {
                items: items
                    .iter()
                    .map(|item| self.generate_schema(item))
                    .collect::<Result<_, _>>()?,
                variadic: None,
                lengths: Lengths::default(),
            })),
            Type::TupleOf(item) => Ok(Node::new(Kind::Tuple {
                items: vec![self.generate_schema(item)?],
                variadic: Some(0),
                lengths: Lengths::default(),
            })),
            Type::Set(item) | Type::FrozenSet(item) => Ok(Node::new(Kind::Set {
                items: Box::new(self.generate_schema(item)?),
                lengths: Lengths::default(),
                frozen: matches!(annotation, Type::FrozenSet(_)),
            })),
            Type::Dict(key, value) => Ok(Node::new(Kind::Dict {
                keys: Box::new(self.generate_schema(key)?),
                values: Box::new(self.generate_schema(value)?),
                lengths: Lengths::default(),
            })),
            Type::Model(class) => self.nested_model(class),
            // `_annotated_schema`: the annotations, then the default of each `Field(...)`
            // among them in order, the last outermost.
            Type::Annotated(..) => {
                let mut written = Vec::new();
                let source = split_annotated(annotation, &mut written);
                let metadata: Vec<Meta> = written.iter().flat_map(expand_grouped).collect();
                let annotations: Vec<Annotation<'_>> =
                    metadata.iter().map(Annotation::Meta).collect();
                let schema = self.apply_annotations(source, &annotations, None)?;
                Ok(wrap_field_info_defaults(schema, &metadata))
            }
            // A bare `list`, `dict`, `set`, `frozenset` or `tuple` is the schema of its form
            // with `Any` (`_get_first_arg_or_any`).
            Type::Bare(form) => self.match_type(form),
            Type::TypeVar(variable) => self.typevar_schema(variable),
            Type::Ext(ext) => self.ext_schema(ext.as_ref()),
        }
    }

    /// The schema of a type of another package: the core schema of its hook
    /// ([`Registry::ext`]), with the JSON Schema the type states (`ExtType::json_schema`) as
    /// a function of its metadata. A type that states its JSON Schema in both modes needs no
    /// hook; the port then stands `any` for its core schema.
    fn ext_schema(&self, ext: &dyn ExtType) -> Result<Node, SchemaError> {
        let stated = |mode| ext.json_schema(mode).as_ref().map(extra_object).transpose();
        let validation = stated(JsonSchemaMode::Validation)?;
        let serialization = stated(JsonSchemaMode::Serialization)?;
        if validation.is_none() && serialization.is_none() {
            return self.registry.ext_schema(ext.name());
        }
        let node = if validation.is_some() && serialization.is_some() {
            self.registry
                .ext_schema(ext.name())
                .unwrap_or_else(|_| Node::new(Kind::Any))
        } else {
            self.registry.ext_schema(ext.name())?
        };
        Ok(node.with_js_function(JsFunction::Replace {
            validation,
            serialization,
        }))
    }

    /// `_unsubstituted_typevar_schema`: the union of the constraints, else the schema of
    /// the bound with a simple serializer of `any`, else `any`. (`eos-pydantic` declares
    /// no default of a type variable.)
    fn typevar_schema(&mut self, variable: &TypeVar) -> Result<Node, SchemaError> {
        if !variable.constraints.is_empty() {
            return self.match_type(&Type::Union(variable.constraints.clone()));
        }
        match &variable.bound {
            Some(bound) => {
                let mut schema = self.generate_schema(bound)?;
                schema.serialization = Some(Box::new(Ser::Simple));
                Ok(schema)
            }
            None => Ok(Node::new(Kind::Any)),
        }
    }

    /// `_enum_schema`: the enum with its `ref`, wrapped in an after validator with a simple
    /// serializer under `use_enum_values`; an enum without members is an is-instance
    /// schema whose JSON Schema function writes the enum.
    fn enum_schema(&self, class: &Arc<EnumClass>) -> Result<Node, SchemaError> {
        let (info, id) = self.registry.enum_info(class)?;
        if class.members.is_empty() {
            // `is_instance_schema(enum_type)` with `get_json_schema_no_cases`; without a ref
            // and without the serializer of `use_enum_values`.
            return Ok(
                Node::new(Kind::IsInstance(format!("<enum '{}'>", class.name))).with_js_function(
                    JsFunction::EnumWithoutMembers {
                        name: class.name.clone(),
                        doc: info.doc.clone(),
                    },
                ),
            );
        }
        let mut node = Node::new(Kind::Enum {
            class: Arc::clone(class),
            doc: info.doc.clone(),
        });
        node.reference = Some(format!("{}.{}:{id}", info.module, info.qualname));
        if !self.config.use_enum_values {
            return Ok(node);
        }
        let ser = match class.kind {
            EnumKind::IntMixin | EnumKind::IntEnum | EnumKind::StrEnum | EnumKind::StrMixin => {
                Ser::Simple
            }
            EnumKind::Plain => Ser::FunctionPlain {
                return_schema: None,
                info_arg: false,
                when_used: WhenUsed::Always,
                function: Some(Arc::new(|value: &Value| Ok(value.clone()))),
            },
        };
        Ok(Node::after(node).with_serialization(ser))
    }

    /// `_model_schema` of a nested class: its cleaned schema as a definition, and a
    /// reference to it.
    ///
    /// A class whose schema is being built is reached again only through the return type
    /// of a field serializer (an `Arc` of `eos-pydantic` cannot hold a cycle). pydantic then
    /// returns a reference to the class (`get_schema_or_ref`); the port does so for the
    /// class of this session, whose definition the session stores, and returns
    /// [`SchemaError::Unsupported`] for a cycle through the classes of other sessions.
    fn nested_model(&mut self, class: &Arc<ModelClass>) -> Result<Node, SchemaError> {
        let entry = self.registry.model_entry(class)?;
        let reference = entry.core_ref();
        if self.definitions.iter().any(|(r, _)| *r == reference) {
            return Ok(Node::definition_ref(&reference));
        }
        if self.registry.is_building(entry.id) {
            if self.class == Some(entry.id) {
                return Ok(Node::definition_ref(&reference));
            }
            return Err(SchemaError::Unsupported(format!(
                "a cycle of field serializer return types through {} and other classes",
                entry.name()
            )));
        }
        let cached = self.registry.class_schema(&entry)?;
        let schema = match cached.kind {
            Kind::Definitions {
                schema,
                definitions,
            } => {
                for definition in definitions {
                    self.store_definition(definition)?;
                }
                *schema
            }
            _ => cached,
        };
        self.store_definition(schema)
    }

    /// `_apply_annotations(source, annotations)`: the schema of the source type (with the
    /// discriminator of the field), then each annotation around it.
    fn apply_annotations(
        &mut self,
        source: &Type,
        annotations: &[Annotation<'_>],
        discriminator: Option<&str>,
    ) -> Result<Node, SchemaError> {
        let _level = depth::descend(annotations.len())?;
        let mut schema = self.generate_schema(source)?;
        if let Some(discriminator) = discriminator {
            schema = self.apply_discriminator(schema, discriminator)?;
        }
        schema = self.make_definition_ref(schema)?;
        for annotation in annotations {
            schema = self.apply_annotation(source, schema, annotation)?;
            schema = self.make_definition_ref(schema)?;
        }
        Ok(schema)
    }

    /// One annotation of `_apply_annotations` around the schema.
    fn apply_annotation(
        &mut self,
        source: &Type,
        mut schema: Node,
        annotation: &Annotation<'_>,
    ) -> Result<Node, SchemaError> {
        Ok(match annotation {
            Annotation::Meta(Meta::Before(..)) => Node::new(Kind::FunctionBefore {
                schema: Box::new(schema),
                input: None,
            }),
            Annotation::Meta(Meta::After(..)) => Node::after(schema),
            Annotation::Meta(Meta::Wrap(..)) => Node::new(Kind::FunctionWrap {
                schema: Box::new(schema),
                input: None,
            }),
            Annotation::Meta(Meta::Plain(func, name)) => {
                let function = format!(
                    "{{'type': 'no-info', 'function': <function {name} at {:p}>}}",
                    Arc::as_ptr(func).cast::<()>()
                );
                self.plain_validator(source, schema, function)?
            }
            Annotation::Validator(func, function) => match func {
                FieldValidatorFn::Before(_) => Node::new(Kind::FunctionBefore {
                    schema: Box::new(schema),
                    input: None,
                }),
                FieldValidatorFn::After(_) => Node::after(schema),
                FieldValidatorFn::Wrap(_) => Node::new(Kind::FunctionWrap {
                    schema: Box::new(schema),
                    input: None,
                }),
                FieldValidatorFn::Plain(_) => {
                    self.plain_validator(source, schema, function.clone())?
                }
            },
            Annotation::Meta(Meta::Discriminator(key)) => self.apply_discriminator(schema, key)?,
            // `_apply_single_annotation` and `_apply_single_annotation_json_schema` of a
            // `Field(...)` inside `Annotated` (below the top level of a field, or in a type
            // adapter): its metadata in pydantic's order of the keywords, its
            // discriminator, then its title, description, deprecated, examples and
            // `json_schema_extra` as updates of the schema they made. (Its default is
            // applied after all annotations, see `wrap_field_info_defaults`.)
            Annotation::Meta(Meta::FieldInfo(info)) => {
                let _level = depth::descend(1)?;
                let field = info.field();
                for item in field.all_metadata().iter().flat_map(expand_grouped) {
                    schema = self.apply_annotation(source, schema, &Annotation::Meta(&item))?;
                }
                self.apply_annotation(
                    source,
                    schema,
                    &Annotation::FieldInfo(field, field.discriminator.as_deref()),
                )?
            }
            Annotation::Meta(meta) => apply_single_annotation(schema, meta)?,
            Annotation::FieldInfo(field, discriminator) => {
                if let Some(discriminator) = discriminator {
                    schema = self.apply_discriminator(schema, discriminator)?;
                }
                let (updates, extra) = field_json_info(field)?;
                schema.metadata.update(updates, extra);
                schema
            }
        })
    }

    /// `PlainValidator.__get_pydantic_core_schema__`: a plain validator with the input
    /// schema `Any` and, unless the inner schema has one, a wrap serializer that returns
    /// the source type.
    fn plain_validator(
        &mut self,
        source: &Type,
        inner: Node,
        function: String,
    ) -> Result<Node, SchemaError> {
        let serialization = match inner.serialization {
            Some(ser) => *ser,
            None => {
                let return_schema = self.generate_schema(source)?;
                Ser::FunctionWrap {
                    schema: Some(Box::new(inner)),
                    return_schema: Some(Box::new(return_schema)),
                    when_used: WhenUsed::Always,
                }
            }
        };
        Ok(Node::plain(Some(Node::new(Kind::Any)), Some(function))
            .with_serialization(serialization))
    }

    /// `_apply_discriminator_to_union` with `_ApplyInferredDiscriminator.apply`: the union
    /// (or a single choice, wrapped in a union) becomes a tagged union on the values of the
    /// discriminator that each choice's built schema allows.
    fn apply_discriminator(&self, schema: Node, discriminator: &str) -> Result<Node, SchemaError> {
        let mut inferred = Inferred {
            discriminator,
            choices: Vec::new(),
            should_be_nullable: false,
            is_nullable: false,
            alias: None,
        };
        let schema = self.apply_to_root(schema, &mut inferred)?;
        let tagged = match &schema.kind {
            Kind::Nullable(inner) => &inner.kind,
            other => other,
        };
        if matches!(tagged, Kind::TaggedUnion { choices, .. } if choices.is_empty()) {
            // pydantic-core raises `SchemaError` ("One or more union choices required"),
            // with the path of the serializer it builds.
            return Err(SchemaError::Unsupported(format!(
                "a discriminator {discriminator} on a union of no choices but None"
            )));
        }
        Ok(if inferred.should_be_nullable && !inferred.is_nullable {
            Node::new(Kind::Nullable(Box::new(schema)))
        } else {
            schema
        })
    }

    /// `_apply_to_root`: unwraps a nullable schema, then handles each choice of the union.
    fn apply_to_root(
        &self,
        schema: Node,
        inferred: &mut Inferred<'_>,
    ) -> Result<Node, SchemaError> {
        let Node {
            kind,
            reference,
            metadata,
            serialization,
        } = schema;
        let choices = match kind {
            Kind::Nullable(inner) => {
                inferred.is_nullable = true;
                let wrapped = self.apply_to_root(*inner, inferred)?;
                return Ok(Node {
                    kind: Kind::Nullable(Box::new(wrapped)),
                    reference,
                    metadata,
                    serialization,
                });
            }
            Kind::Union(choices) => choices,
            Kind::Definitions { .. } => {
                return Err(SchemaError::Unsupported(
                    "a discriminator on a definitions schema".to_owned(),
                ));
            }
            other => {
                // `union_schema([schema])`: the schema keeps its own parts as the choice.
                let single = Node {
                    kind: other,
                    reference,
                    metadata,
                    serialization,
                };
                self.handle_choice(&single, inferred)?;
                return Ok(Node::new(inferred.tagged_union()));
            }
        };
        for choice in &choices {
            self.handle_choice(choice, inferred)?;
        }
        Ok(Node {
            kind: inferred.tagged_union(),
            reference,
            metadata,
            serialization,
        })
    }

    /// `_handle_choice`: a choice of the union, its own union's choices in their place.
    fn handle_choice(&self, choice: &Node, inferred: &mut Inferred<'_>) -> Result<(), SchemaError> {
        match &choice.kind {
            Kind::None => inferred.should_be_nullable = true,
            Kind::Definitions { schema, .. } => self.handle_choice(schema, inferred)?,
            Kind::Nullable(inner) => {
                inferred.should_be_nullable = true;
                self.handle_choice(inner, inferred)?;
            }
            Kind::Union(choices) => {
                for choice in choices {
                    self.handle_choice(choice, inferred)?;
                }
            }
            // `_is_discriminator_shared`: the same field name (`[name]` in a list).
            Kind::TaggedUnion {
                discriminator,
                choices,
                ..
            } if discriminator == inferred.discriminator => {
                for (_, choice) in choices {
                    self.handle_choice(choice, inferred)?;
                }
            }
            Kind::Model { .. }
            | Kind::TaggedUnion { .. }
            | Kind::LaxOrStrict { .. }
            | Kind::DefinitionRef(_) => {
                let values = self.infer_values(choice, None, inferred)?;
                set_unique_choice(choice, values, inferred)?;
            }
            _ if choice.function_inner().is_some() => {
                let values = self.infer_values(choice, None, inferred)?;
                set_unique_choice(choice, values, inferred)?;
            }
            other => return Err(not_a_variant(other)),
        }
        Ok(())
    }

    /// `_infer_discriminator_values_for_choice`: the values of the discriminator that lead
    /// to a choice, with the model it is a field of.
    fn infer_values(
        &self,
        choice: &Node,
        model: Option<&ModelEntry>,
        inferred: &mut Inferred<'_>,
    ) -> Result<Vec<Value>, SchemaError> {
        if let Some(inner) = choice.function_inner() {
            return self.infer_values(inner, model, inferred);
        }
        match &choice.kind {
            Kind::Definitions { schema, .. } => self.infer_values(schema, model, inferred),
            Kind::LaxOrStrict { .. } => Err(SchemaError::Unsupported(
                "a lax-or-strict choice of a discriminated union".to_owned(),
            )),
            Kind::TaggedUnion { choices, .. } => {
                let mut values = Vec::new();
                for (_, choice) in choices {
                    values.extend(self.infer_values(choice, None, inferred)?);
                }
                Ok(values)
            }
            Kind::Union(choices) => {
                let mut values = Vec::new();
                for choice in choices {
                    values.extend(self.infer_values(choice, None, inferred)?);
                }
                Ok(values)
            }
            Kind::Nullable(inner) => {
                inferred.should_be_nullable = true;
                self.infer_values(inner, None, inferred)
            }
            Kind::Model { class, schema } => self.infer_values(schema, Some(class), inferred),
            Kind::ModelFields { fields, .. } => {
                let source = model.map_or_else(
                    || "ModelFields".to_owned(),
                    |m| format!("Model {}", Value::from(m.name()).repr()),
                );
                let discriminator = inferred.discriminator;
                let Some(field) = fields.iter().find(|f| f.name == discriminator) else {
                    return Err(user_error(
                        &format!(
                            "{source} needs a discriminator field for key {}",
                            Value::from(discriminator).repr()
                        ),
                        "discriminator-no-field",
                    ));
                };
                let alias = match &field.validation_alias {
                    None => discriminator.to_owned(),
                    Some(ValidationAlias::Name(name)) => name.clone(),
                    Some(other) => {
                        return Err(user_error(
                            &format!(
                                "Alias {} is not supported in a discriminated union",
                                core_alias_repr(other)
                            ),
                            "discriminator-alias-type",
                        ));
                    }
                };
                match &inferred.alias {
                    None => inferred.alias = Some(alias),
                    Some(previous) if *previous != alias => {
                        return Err(user_error(
                            &format!(
                                "Aliases for discriminator {} must be the same (got {alias}, {previous})",
                                Value::from(discriminator).repr()
                            ),
                            "discriminator-alias",
                        ));
                    }
                    Some(_) => {}
                }
                self.infer_field_values(&field.schema, &source, inferred.discriminator)
            }
            Kind::DefinitionRef(reference) => {
                let definition = self
                    .definitions
                    .iter()
                    .find(|(r, _)| r == reference)
                    .map(|(_, node)| node)
                    .ok_or_else(|| {
                        SchemaError::Unsupported(format!(
                            "a discriminated union of the unknown ref {reference}"
                        ))
                    })?;
                self.infer_values(definition, model, inferred)
            }
            other => Err(not_a_variant(other)),
        }
    }

    /// `_infer_discriminator_values_for_inner_schema`: the values of the discriminator
    /// field's schema.
    #[allow(
        clippy::self_only_used_in_recursion,
        reason = "a method of the session, as pydantic's"
    )]
    fn infer_field_values(
        &self,
        schema: &Node,
        source: &str,
        discriminator: &str,
    ) -> Result<Vec<Value>, SchemaError> {
        match &schema.kind {
            Kind::Literal(values) => Ok(values.clone()),
            Kind::None => Ok(vec![Value::None]),
            Kind::Union(choices) => {
                let mut values = Vec::new();
                for choice in choices {
                    values.extend(self.infer_field_values(choice, source, discriminator)?);
                }
                Ok(values)
            }
            Kind::Default { schema: inner, .. } | Kind::FunctionAfter(inner) => {
                self.infer_field_values(inner, source, discriminator)
            }
            Kind::Model {
                class,
                schema: inner,
            } if class.class.root => self.infer_field_values(inner, source, discriminator),
            Kind::FunctionBefore { .. }
            | Kind::FunctionWrap { .. }
            | Kind::FunctionPlain { .. } => {
                let mode = match &schema.kind {
                    Kind::FunctionBefore { .. } => "before",
                    Kind::FunctionWrap { .. } => "wrap",
                    _ => "plain",
                };
                Err(user_error(
                    &format!(
                        "Cannot use a mode='{mode}' validator in the discriminator field {} of {source}",
                        Value::from(discriminator).repr()
                    ),
                    "discriminator-validator",
                ))
            }
            _ => Err(user_error(
                &format!(
                    "{source} needs field {} to be of type `Literal`",
                    Value::from(discriminator).repr()
                ),
                "discriminator-needs-literal",
            )),
        }
    }

    /// `_common_field_schema` and `_generate_md_field_schema`: the model field.
    fn model_field(
        &mut self,
        class: &ModelEntry,
        name: &str,
        annotation: &Type,
        field: &Field,
    ) -> Result<FieldNode, SchemaError> {
        let (schema, metadata) = self.common_field_schema(class, name, annotation, field)?;
        Ok(FieldNode {
            name: name.to_owned(),
            schema,
            validation_alias: field.effective_validation_alias(),
            serialization_alias: field
                .serialization_alias
                .clone()
                .or_else(|| field.alias.clone()),
            serialization_exclude: field.exclude,
            metadata,
        })
    }

    fn common_field_schema(
        &mut self,
        class: &ModelEntry,
        name: &str,
        annotation: &Type,
        field: &Field,
    ) -> Result<(Node, Metadata), SchemaError> {
        depth::check_type(annotation)?;
        let collected = field_metadata(annotation, field);
        let mut annotations: Vec<Annotation<'_>> =
            collected.metadata.iter().map(Annotation::Meta).collect();
        for validator in &class.class.field_validators {
            if validator.fields.iter().any(|f| f == name || f == "*") {
                // A classmethod: the function of the schema is the method bound to the class,
                // defined in the body of the class (of its origin for `Base[Rec]`).
                // `eos-pydantic` declares neither the `__qualname__` of the function nor
                // whether it takes `info` (EOS has no plain validator, whose text shows them).
                let defined_in = class.class.generic_origin.as_ref().unwrap_or(&class.class);
                let function = format!(
                    "{{'type': 'no-info', 'function': <bound method {}.{} of {}>}}",
                    defined_in.qualified_name(),
                    validator.name,
                    class.class.repr()
                );
                annotations.push(Annotation::Validator(&validator.func, function));
            }
        }
        let mut schema = self.apply_annotations(
            collected.source,
            &annotations,
            collected.discriminator.as_deref(),
        )?;
        schema = wrap_default(schema, &field.default);
        if class.field_serializer(name).is_some() {
            schema = self.field_serializer(class, name, schema)?;
        }
        let (updates, extra) = field_json_info(field)?;
        let mut core_metadata = Metadata::default();
        core_metadata.update(updates, extra);
        Ok((schema, core_metadata))
    }

    /// `_apply_field_serializers` with the last plain field serializer of the field (its
    /// name or `'*'`).
    fn field_serializer(
        &mut self,
        class: &ModelEntry,
        name: &str,
        schema: Node,
    ) -> Result<Node, SchemaError> {
        let mut schema = match schema.kind {
            Kind::Definitions { .. } => {
                return Err(SchemaError::Unsupported(
                    "a field serializer on a definitions schema".to_owned(),
                ));
            }
            _ if schema.reference.is_some() => self.store_definition(schema)?,
            _ => schema,
        };
        let return_schema = match class.serializer_return(name) {
            Some(return_type) => {
                depth::check_type(return_type)?;
                Some(Box::new(self.generate_schema(return_type)?))
            }
            None => None,
        };
        schema.serialization = Some(Box::new(Ser::FunctionPlain {
            return_schema,
            info_arg: false,
            when_used: WhenUsed::Always,
            function: None,
        }));
        Ok(schema)
    }

    /// `_model_schema` of the class itself: the model schema with its `ref`, as a
    /// definition and a reference to it.
    pub(crate) fn class_schema(&mut self, class: &Arc<ModelEntry>) -> Result<Node, SchemaError> {
        self.class = Some(class.id);
        let model = &class.class;
        let (inner, metadata) = if model.root {
            let Some(root) = model.fields.first() else {
                return Err(SchemaError::Unsupported(
                    "a RootModel without a root field".to_owned(),
                ));
            };
            let (inner, mut metadata) =
                self.common_field_schema(class, "root", &root.annotation, &root.field)?;
            if let Some(doc) = class.doc()
                && !doc.is_empty()
                && metadata
                    .js_updates
                    .as_ref()
                    .is_some_and(|u| u.get("description").is_some_and(|d| d.as_str() != Some("")))
            {
                metadata.update(
                    Some(Object::of([(
                        "description",
                        Json::str(&crate::pystr::cleandoc(doc)),
                    )])),
                    None,
                );
            }
            (
                apply_model_validators(inner, &model.model_validators, true),
                metadata,
            )
        } else {
            let mut fields = Vec::new();
            for field in &model.fields {
                fields.push(self.model_field(
                    class,
                    &field.name,
                    &field.annotation,
                    &field.field,
                )?);
            }
            let mut computed = Vec::new();
            for field in &model.computed {
                depth::check_type(&field.return_type)?;
                let mut return_schema = self.generate_schema(&field.return_type)?;
                if class.field_serializer(&field.name).is_some() {
                    return_schema = self.field_serializer(class, &field.name, return_schema)?;
                }
                // `{'readOnly': True, **pydantic_js_updates}` of
                // `_extract_json_schema_info_from_field_info`.
                let mut updates = Object::of([("readOnly", Json::Bool(true))]);
                if let Some(title) = &field.title {
                    updates.insert("title", Json::str(title));
                }
                if let Some(description) = &field.description {
                    updates.insert("description", Json::str(description));
                }
                if field.deprecated.is_some() {
                    updates.insert("deprecated", Json::Bool(true));
                }
                if let Some(examples) = &field.examples {
                    updates.insert("examples", to_jsonable(examples, true)?);
                }
                let extra = field
                    .json_schema_extra
                    .as_ref()
                    .map(extra_dict)
                    .transpose()?;
                let mut metadata = Metadata::default();
                metadata.update(Some(updates), extra);
                computed.push(ComputedNode {
                    name: field.name.clone(),
                    return_schema,
                    alias: field.alias.clone(),
                    metadata,
                });
            }
            let fields = Node::new(Kind::ModelFields { fields, computed });
            (
                apply_model_validators(fields, &model.model_validators, true),
                Metadata::default(),
            )
        };
        let mut node = Node::new(Kind::Model {
            class: Arc::clone(class),
            schema: Box::new(inner),
        });
        node.reference = Some(class.core_ref());
        node.metadata = metadata;
        let node = apply_model_validators(node, &model.model_validators, false);
        self.store_definition(node)
    }

    /// `TypeAdapter(Annotated[T, *field.metadata, Field(**attributes)])` or
    /// `TypeAdapter(T)`: the metadata in the written order ([`written_metadata`]).
    pub(crate) fn type_adapter(
        &mut self,
        annotation: &Type,
        field: Option<&Field>,
    ) -> Result<Node, SchemaError> {
        self.adapter(annotation, field, written_metadata)
    }

    /// FastAPI's `TypeAdapter(Annotated[field_info.annotation, field_info])` of a field
    /// declared `name: annotation = field`: the metadata as `FieldInfo` collects them
    /// ([`field_metadata`], those of the field first).
    pub(crate) fn field_type_adapter(
        &mut self,
        annotation: &Type,
        field: &Field,
    ) -> Result<Node, SchemaError> {
        self.adapter(annotation, Some(field), field_metadata)
    }

    /// A type adapter of the type and metadata `collect` takes from the annotation and
    /// field: each item of the metadata is an annotation of its own, as
    /// `expand_grouped_metadata` expands a `FieldInfo`, before the `FieldInfo` with the
    /// other attributes.
    fn adapter(
        &mut self,
        annotation: &Type,
        field: Option<&Field>,
        collect: for<'t> fn(&'t Type, &Field) -> Collected<'t>,
    ) -> Result<Node, SchemaError> {
        depth::check_type(annotation)?;
        match field {
            None => {
                adapter_error(annotation)?;
                self.generate_schema(annotation)
            }
            Some(field) => {
                let collected = collect(annotation, field);
                // The adapter of `Annotated[source, *metadata]` with the metadata in the
                // order they are applied, the discriminator of the `FieldInfo` last.
                let mut metadata = collected.metadata.clone();
                metadata.extend(collected.discriminator.clone().map(Meta::Discriminator));
                adapter_error(&Type::Annotated(
                    Box::new(collected.source.clone()),
                    metadata,
                ))?;
                let mut annotations: Vec<Annotation<'_>> =
                    collected.metadata.iter().map(Annotation::Meta).collect();
                annotations.push(Annotation::FieldInfo(
                    field,
                    collected.discriminator.as_deref(),
                ));
                let schema = self.apply_annotations(collected.source, &annotations, None)?;
                let schema = wrap_field_info_defaults(schema, &collected.metadata);
                Ok(wrap_default(schema, &field.default))
            }
        }
    }

    /// `clean_schema`: pydantic-core's gathering of the references and the inlining of
    /// `_Definitions.finalize_schema`.
    pub(crate) fn finalize(self, schema: &Node) -> Result<Node, SchemaError> {
        let mut gathered: Vec<(String, usize, bool)> = Vec::new();
        self.gather(schema, &mut gathered)?;
        let inline: Vec<&str> = gathered
            .iter()
            .filter(|(_, count, inlinable)| *count == 1 && *inlinable)
            .map(|(r, _, _)| r.as_str())
            .collect();
        let resolve_ref = |reference: &str| -> Result<Node, SchemaError> {
            self.definitions
                .iter()
                .find(|(r, _)| r == reference)
                .map(|(_, node)| node.clone())
                .ok_or_else(|| {
                    SchemaError::Declaration(
                        "InvalidSchemaError",
                        format!("Definition reference '{reference}' not found"),
                    )
                })
        };
        fn resolve(
            node: Node,
            inline: &[&str],
            resolve_ref: &dyn Fn(&str) -> Result<Node, SchemaError>,
        ) -> Result<Node, SchemaError> {
            if let Kind::DefinitionRef(reference) = &node.kind
                && inline.contains(&reference.as_str())
            {
                return resolve(resolve_ref(reference)?, inline, resolve_ref);
            }
            node.map_children(&mut |child| resolve(child, inline, resolve_ref))
        }
        let root = resolve(schema.clone(), &inline, &resolve_ref)?;
        let mut kept = Vec::new();
        for (reference, _, _) in gathered
            .iter()
            .filter(|(r, _, _)| !inline.contains(&r.as_str()))
        {
            kept.push(resolve(resolve_ref(reference)?, &inline, &resolve_ref)?);
        }
        Ok(if kept.is_empty() {
            root
        } else {
            Node::new(Kind::Definitions {
                schema: Box::new(root),
                definitions: kept,
            })
        })
    }

    /// Counts the encounters of each definition reference (`collected_references`); a
    /// definition is visited at the first reference to it. The flag tells whether the one
    /// reference could be inlined (`_inlining_behavior`: no metadata, no serialization).
    fn gather(
        &self,
        node: &Node,
        gathered: &mut Vec<(String, usize, bool)>,
    ) -> Result<(), SchemaError> {
        if let Kind::DefinitionRef(reference) = &node.kind {
            let inlinable = node.metadata.is_empty() && node.serialization.is_none();
            if let Some(entry) = gathered.iter_mut().find(|(r, _, _)| r == reference) {
                entry.1 += 1;
            } else {
                gathered.push((reference.clone(), 1, inlinable));
                let definition = self
                    .definitions
                    .iter()
                    .find(|(r, _)| r == reference)
                    .map(|(_, d)| d)
                    .ok_or_else(|| {
                        SchemaError::Declaration(
                            "InvalidSchemaError",
                            format!("Definition reference '{reference}' not found"),
                        )
                    })?;
                self.gather(definition, gathered)?;
            }
        }
        for child in node.children() {
            self.gather(child, gathered)?;
        }
        Ok(())
    }
}

/// Whether two values of `Literal[...]` are one for `typing` (`_value_and_type_iter`):
/// equal and of the same type, the type of an enum member being its class (`TwinA.X` and
/// `TwinB.X` of two string enums are equal and kept apart).
fn literal_same(a: &Value, b: &Value) -> bool {
    let same_type = match (a, b) {
        (Value::Enum(x), Value::Enum(y)) => Arc::ptr_eq(&x.class, &y.class),
        _ => std::mem::discriminant(a) == std::mem::discriminant(b),
    };
    same_type && eos_pydantic::value::py_eq(a, b)
}

/// The values of `Literal[...]` as `typing` keeps them: a value repeated with the same
/// type is dropped (`1` and `True` are kept apart, so are members of two enum classes).
fn literal_values(values: &[Value]) -> Vec<Value> {
    let mut kept: Vec<Value> = Vec::new();
    for value in values {
        let repeated = kept.iter().any(|k| literal_same(k, value));
        if !repeated {
            kept.push(value.clone());
        }
    }
    kept
}

/// The members of a union (or `Optional`) as `typing.Union` keeps them: nested unions and
/// `Optional` flattened (`None` stands for `NoneType`), a member equal to an earlier one
/// dropped.
///
/// # Errors
///
/// [`SchemaError::Unsupported`] where the port cannot tell whether two members are equal
/// in Python (see [`type_eq`]).
fn union_members(annotation: &Type) -> Result<Vec<Option<&Type>>, SchemaError> {
    fn flatten<'t>(annotation: &'t Type, out: &mut Vec<Option<&'t Type>>) {
        match annotation {
            Type::Union(members) => {
                for member in members {
                    flatten(member, out);
                }
            }
            Type::Optional(inner) => {
                flatten(inner, out);
                out.push(None);
            }
            Type::None => out.push(None),
            other => out.push(Some(other)),
        }
    }
    let mut flat = Vec::new();
    flatten(annotation, &mut flat);
    let mut kept: Vec<Option<&Type>> = Vec::new();
    for member in flat {
        let mut repeated = false;
        for earlier in &kept {
            repeated = match (earlier, member) {
                (None, None) => true,
                (Some(a), Some(b)) => type_eq(a, b)?,
                _ => false,
            };
            if repeated {
                break;
            }
        }
        if !repeated {
            kept.push(member);
        }
    }
    Ok(kept)
}

/// `a == b` of two annotations in Python, as `typing` compares the members of a union.
///
/// # Errors
///
/// [`SchemaError::Unsupported`] where the declaration does not tell: two `Annotated` that
/// are equal but for metadata whose equality depends on what Python object it stands
/// for (see [`meta_eq`]).
fn type_eq(a: &Type, b: &Type) -> Result<bool, SchemaError> {
    fn flat_annotated<'t>(annotation: &'t Type, metadata: &mut Vec<&'t Meta>) -> &'t Type {
        match annotation {
            Type::Annotated(inner, items) => {
                let source = flat_annotated(inner, metadata);
                metadata.extend(items.iter());
                source
            }
            other => other,
        }
    }
    Ok(match (a, b) {
        (Type::Annotated(..), Type::Annotated(..)) => {
            let (mut first, mut second) = (Vec::new(), Vec::new());
            let source_a = flat_annotated(a, &mut first);
            let source_b = flat_annotated(b, &mut second);
            if first.len() != second.len() || !type_eq(source_a, source_b)? {
                return Ok(false);
            }
            let mut undecided = None;
            for (x, y) in first.iter().zip(&second) {
                match meta_eq(x, y) {
                    Ok(true) => {}
                    Ok(false) => return Ok(false),
                    Err(error) => undecided = Some(error),
                }
            }
            if let Some(error) = undecided {
                return Err(error);
            }
            true
        }
        (Type::Optional(_) | Type::Union(_), Type::Optional(_) | Type::Union(_)) => {
            let (first, second) = (union_members(a)?, union_members(b)?);
            let contains = |members: &[Option<&Type>], member: &Option<&Type>| {
                members.iter().try_fold(false, |found, m| {
                    Ok::<bool, SchemaError>(
                        found
                            || match (m, member) {
                                (None, None) => true,
                                (Some(x), Some(y)) => type_eq(x, y)?,
                                _ => false,
                            },
                    )
                })
            };
            let mut equal = true;
            for member in &first {
                equal &= contains(&second, member)?;
            }
            for member in &second {
                equal &= contains(&first, member)?;
            }
            equal
        }
        (Type::Any, Type::Any)
        | (Type::None, Type::None)
        | (Type::Bool, Type::Bool)
        | (Type::StrictBool, Type::StrictBool)
        | (Type::Int, Type::Int)
        | (Type::Float, Type::Float)
        | (Type::Str, Type::Str)
        | (Type::Bytes, Type::Bytes) => true,
        (Type::Literal(x), Type::Literal(y)) => {
            let (x, y) = (literal_values(x), literal_values(y));
            let has = |values: &[Value], v: &Value| values.iter().any(|w| literal_same(w, v));
            x.len() == y.len() && x.iter().all(|v| has(&y, v))
        }
        (Type::Enum(x), Type::Enum(y)) => Arc::ptr_eq(x, y),
        (Type::Model(x), Type::Model(y)) => Arc::ptr_eq(x, y),
        (Type::List(x), Type::List(y))
        | (Type::Set(x), Type::Set(y))
        | (Type::TupleOf(x), Type::TupleOf(y)) => type_eq(x, y)?,
        (Type::Tuple(x), Type::Tuple(y)) => {
            if x.len() != y.len() {
                return Ok(false);
            }
            for (p, q) in x.iter().zip(y) {
                if !type_eq(p, q)? {
                    return Ok(false);
                }
            }
            true
        }
        (Type::Dict(k, v), Type::Dict(l, w)) => type_eq(k, l)? && type_eq(v, w)?,
        (Type::Ext(x), Type::Ext(y)) => x.name() == y.name(),
        _ => false,
    })
}

/// `a == b` of two items of `Annotated` metadata in Python.
///
/// A validator (`AfterValidator(f)`, ...) is a dataclass that compares its function by
/// identity: an `Arc` stands for one Python function object, as in `eos-pydantic`'s
/// `same_annotation`, so the same `Arc` is the same function and two `Arc`s are two
/// functions, also of one name. A constraint is an `annotated_types` object or `Strict`, a
/// dataclass that compares its values (`Ge(1) == Ge(1.0)`), as are `StringConstraints` and
/// `Discriminator`. A `Field(...)` inside `Annotated` (`Meta::FieldInfo`) compares by
/// identity (`FieldInfo` has no `__eq__`): the same object is equal, two equal calls of
/// `Field(ge=1)` are not.
///
/// # Errors
///
/// [`SchemaError::Unsupported`] for two general metadata items (`Meta::General`) of equal
/// values: they stand for pydantic's `_PydanticGeneralMetadata`, which compares by identity
/// and which no declaration in Python writes on its own (it is part of a `Field(...)`,
/// `Meta::FieldInfo`), so whether the two are one object is not stated. Also the error of
/// comparing two values of constraints.
fn meta_eq(a: &Meta, b: &Meta) -> Result<bool, SchemaError> {
    let same_function = |x: *const (), y: *const ()| std::ptr::addr_eq(x, y);
    let number = |x: &Value, y: &Value| {
        eos_pydantic::value::try_py_eq(x, y).map_err(|error| {
            SchemaError::Unsupported(format!(
                "the comparison of two Annotated members: {}: {}",
                error.class, error.message
            ))
        })
    };
    match (a, b) {
        (Meta::Before(x, _), Meta::Before(y, _))
        | (Meta::After(x, _), Meta::After(y, _))
        | (Meta::Plain(x, _), Meta::Plain(y, _)) => Ok(same_function(
            Arc::as_ptr(x).cast::<()>(),
            Arc::as_ptr(y).cast::<()>(),
        )),
        (Meta::Wrap(x, _), Meta::Wrap(y, _)) => Ok(same_function(
            Arc::as_ptr(x).cast::<()>(),
            Arc::as_ptr(y).cast::<()>(),
        )),
        (Meta::Strict(x), Meta::Strict(y)) => Ok(x == y),
        (Meta::MinLen(x), Meta::MinLen(y)) | (Meta::MaxLen(x), Meta::MaxLen(y)) => Ok(x == y),
        (Meta::Gt(x), Meta::Gt(y))
        | (Meta::Ge(x), Meta::Ge(y))
        | (Meta::Lt(x), Meta::Lt(y))
        | (Meta::Le(x), Meta::Le(y))
        | (Meta::MultipleOf(x), Meta::MultipleOf(y)) => number(x, y),
        (Meta::StringConstraints(x), Meta::StringConstraints(y)) => Ok(x == y),
        (Meta::Discriminator(x), Meta::Discriminator(y)) => Ok(x == y),
        (Meta::FieldInfo(x), Meta::FieldInfo(y)) => Ok(x.is_same(y)),
        (
            Meta::General {
                pattern: p,
                strip_whitespace: s,
                allow_inf_nan: i,
            },
            Meta::General {
                pattern: q,
                strip_whitespace: t,
                allow_inf_nan: j,
            },
        ) => {
            if (p, s, i) == (q, t, j) {
                Err(SchemaError::Unsupported(format!(
                    "a union of two Annotated members that may be equal in Python: {} and {}",
                    a.text(),
                    b.text()
                )))
            } else {
                Ok(false)
            }
        }
        _ => Ok(false),
    }
}

/// The state of `_ApplyInferredDiscriminator`.
struct Inferred<'d> {
    discriminator: &'d str,
    /// `_tagged_union_choices`, in the order the values are found.
    choices: Vec<(Value, Node)>,
    should_be_nullable: bool,
    is_nullable: bool,
    /// `_discriminator_alias`.
    alias: Option<String>,
}

impl Inferred<'_> {
    /// The tagged union of the choices found, with the alias of the discriminator where
    /// it differs from the field name.
    fn tagged_union(&mut self) -> Kind {
        Kind::TaggedUnion {
            discriminator: self.discriminator.to_owned(),
            alias: self
                .alias
                .clone()
                .filter(|alias| alias != self.discriminator),
            choices: std::mem::take(&mut self.choices),
        }
    }
}

/// A `PydanticUserError` with its code: the message and the link to the documentation.
fn user_error(message: &str, code: &str) -> SchemaError {
    SchemaError::Declaration(
        "PydanticUserError",
        format!(
            "{message}\n\nFor further information visit {}{code}",
            crate::error::ERRORS_URL
        ),
    )
}

/// The `TypeError` of a choice that cannot be discriminated.
fn not_a_variant(kind: &Kind) -> SchemaError {
    let type_name = kind.type_name();
    let mut message = format!(
        "The core schema type {} is not a valid discriminated union variant.",
        Value::from(type_name).repr()
    );
    if type_name == "list" {
        message.push_str(
            " If you are making use of a list of union types, make sure the discriminator is \
             applied to the union type and not the list (e.g. \
             `list[Annotated[<T> | <U>, Field(discriminator=...)]]`).",
        );
    }
    SchemaError::Declaration("TypeError", message)
}

/// `_set_unique_choice_for_values`: each value leads to the choice, unless it leads to
/// another choice already. Two choices are the same where they reference the same
/// definition; the port compares no other choices.
fn set_unique_choice(
    choice: &Node,
    values: Vec<Value>,
    inferred: &mut Inferred<'_>,
) -> Result<(), SchemaError> {
    for value in values {
        let existing = inferred
            .choices
            .iter()
            .find(|(tag, _)| eos_pydantic::value::py_eq(tag, &value))
            .map(|(_, existing)| existing);
        match existing {
            None => inferred.choices.push((value, choice.clone())),
            Some(existing) => match (&existing.kind, &choice.kind) {
                (Kind::DefinitionRef(a), Kind::DefinitionRef(b)) if a == b => {}
                (Kind::DefinitionRef(_), Kind::DefinitionRef(_)) => {
                    return Err(SchemaError::Declaration(
                        "TypeError",
                        format!(
                            "Value {} for discriminator {} mapped to multiple choices",
                            value.repr(),
                            Value::from(inferred.discriminator).repr()
                        ),
                    ));
                }
                _ => {
                    return Err(SchemaError::Unsupported(
                        "a value of a discriminator that leads to two choices that are not \
                         references"
                            .to_owned(),
                    ));
                }
            },
        }
    }
    Ok(())
}

/// The default of each `Field(...)` (`Meta::FieldInfo`) of `metadata` around the schema in
/// order (`wrap_default` in `_annotated_schema`).
fn wrap_field_info_defaults(schema: Node, metadata: &[Meta]) -> Node {
    metadata.iter().fold(schema, |schema, meta| match meta {
        Meta::FieldInfo(info) => wrap_default(schema, &info.field().default),
        _ => schema,
    })
}

/// `wrap_default`: a field with a default (or a default factory).
fn wrap_default(schema: Node, default: &FieldDefault) -> Node {
    match default {
        FieldDefault::Required => schema,
        FieldDefault::Value(value) => Node::new(Kind::Default {
            schema: Box::new(schema),
            default: Some(value.clone()),
        }),
        FieldDefault::Factory(..) => Node::new(Kind::Default {
            schema: Box::new(schema),
            default: None,
        }),
    }
}

/// `apply_model_validators(schema, validators, 'inner' | 'outer')`: the before validators
/// around the fields, the others around the model; the `ref` moves to the outermost.
fn apply_model_validators(
    mut schema: Node,
    validators: &[eos_pydantic::schema::ModelValidator],
    inner: bool,
) -> Node {
    let reference = schema.reference.take();
    for validator in validators {
        let before = matches!(validator.func, ModelValidatorFn::Before(_));
        if inner != before {
            continue;
        }
        schema = match validator.func {
            ModelValidatorFn::Before(_) => Node::new(Kind::FunctionBefore {
                schema: Box::new(schema),
                input: None,
            }),
            ModelValidatorFn::After(_) | ModelValidatorFn::AfterInPlace(_) => Node::after(schema),
            ModelValidatorFn::Wrap(_) => Node::new(Kind::FunctionWrap {
                schema: Box::new(schema),
                input: None,
            }),
        };
    }
    schema.reference = reference;
    schema
}

/// One constraint of an item of metadata, as `collect_known_metadata` lists it.
enum Constraint {
    Number(&'static str, Value),
    Length(&'static str, usize),
    Strict(bool),
    Pattern(String),
    StripWhitespace,
    AllowInfNan(bool),
}

impl Constraint {
    fn name(&self) -> &'static str {
        match self {
            Self::Number(name, _) | Self::Length(name, _) => name,
            Self::Strict(_) => "strict",
            Self::Pattern(_) => "pattern",
            Self::StripWhitespace => "strip_whitespace",
            Self::AllowInfNan(_) => "allow_inf_nan",
        }
    }

    /// Whether the core schema of the type takes the constraint itself
    /// (`CONSTRAINTS_TO_ALLOWED_SCHEMAS`).
    fn native(&self, schema_type: &str) -> bool {
        let allowed: &[&str] = match self {
            Self::Number("multiple_of", _) => &["int", "float", "timedelta"],
            Self::Number(..) => &["int", "float", "date", "time", "datetime", "timedelta"],
            Self::Length(..) => &["str", "bytes", "list", "tuple", "set", "frozenset", "dict"],
            Self::Strict(_) => &[
                "str",
                "bytes",
                "list",
                "tuple",
                "set",
                "frozenset",
                "dict",
                "float",
                "int",
                "date",
                "time",
                "datetime",
                "timedelta",
                "model",
                "bool",
                "uuid",
                "lax-or-strict",
                "enum",
            ],
            Self::Pattern(_) | Self::StripWhitespace => &["str"],
            Self::AllowInfNan(_) => &["float"],
        };
        allowed.contains(&schema_type)
    }
}

fn constraints(meta: &Meta) -> Vec<Constraint> {
    match meta {
        Meta::Strict(strict) => vec![Constraint::Strict(*strict)],
        Meta::Gt(v) => vec![Constraint::Number("gt", v.clone())],
        Meta::Ge(v) => vec![Constraint::Number("ge", v.clone())],
        Meta::Lt(v) => vec![Constraint::Number("lt", v.clone())],
        Meta::Le(v) => vec![Constraint::Number("le", v.clone())],
        Meta::MultipleOf(v) => vec![Constraint::Number("multiple_of", v.clone())],
        Meta::MinLen(n) => vec![Constraint::Length("min_length", *n)],
        Meta::MaxLen(n) => vec![Constraint::Length("max_length", *n)],
        Meta::General {
            pattern,
            strip_whitespace,
            allow_inf_nan,
        } => {
            let mut out = Vec::new();
            if let Some(pattern) = pattern {
                out.push(Constraint::Pattern(pattern.clone()));
            }
            if strip_whitespace.is_some() {
                out.push(Constraint::StripWhitespace);
            }
            if let Some(allow) = allow_inf_nan {
                out.push(Constraint::AllowInfNan(*allow));
            }
            out
        }
        Meta::StringConstraints(grouped) => grouped.items().iter().flat_map(constraints).collect(),
        // A `Field(...)` is applied whole by `Session::apply_annotation` and does not come
        // here; its own constraints, one level, where it does.
        Meta::FieldInfo(info) => info
            .field()
            .all_metadata()
            .iter()
            .filter(|item| !matches!(item, Meta::FieldInfo(_)))
            .flat_map(constraints)
            .collect(),
        Meta::Before(..)
        | Meta::After(..)
        | Meta::Wrap(..)
        | Meta::Plain(..)
        | Meta::Discriminator(_) => Vec::new(),
    }
}

/// `as_jsonable_value` of a constraint.
fn constraint_json(value: &Value) -> Result<Json, SchemaError> {
    to_jsonable(value, true)
}

/// `_apply_single_annotation` and `apply_known_metadata` of one constraint.
fn apply_single_annotation(schema: Node, meta: &Meta) -> Result<Node, SchemaError> {
    if let Kind::Nullable(inner) = schema.kind {
        let inner = apply_single_annotation(*inner, meta)?;
        return Ok(Node {
            kind: Kind::Nullable(Box::new(inner)),
            ..schema
        });
    }
    if schema.reference.is_some() || matches!(schema.kind, Kind::DefinitionRef(_)) {
        return Err(SchemaError::Unsupported(format!(
            "the constraint {} on a schema with a ref (pydantic copies it under a new ref)",
            meta.text()
        )));
    }
    apply_known_metadata(meta, schema)
}

fn apply_known_metadata(meta: &Meta, mut schema: Node) -> Result<Node, SchemaError> {
    let schema_type = schema.kind.type_name();
    let mut chain_steps: Vec<Node> = Vec::new();
    for constraint in constraints(meta) {
        if matches!(constraint, Constraint::Strict(_))
            && matches!(
                schema.kind,
                Kind::FunctionBefore { .. } | Kind::FunctionAfter(_) | Kind::FunctionWrap { .. }
            )
        {
            return set_function_inner(schema, |inner| apply_known_metadata(meta, inner));
        }
        if constraint.native(schema_type) {
            set_native(&mut schema, &constraint)?;
            continue;
        }
        match constraint {
            Constraint::Pattern(pattern) => chain_steps.push(Node::new(Kind::FunctionWrap {
                schema: Box::new(Node::new(Kind::Str {
                    lengths: Lengths::default(),
                    pattern: Some(pattern),
                })),
                input: None,
            })),
            Constraint::StripWhitespace => chain_steps.push(Node::new(Kind::FunctionWrap {
                schema: Box::new(Node::str()),
                input: None,
            })),
            Constraint::Number(name, value) => {
                let updates = Object::of([(name, constraint_json(&value)?)]);
                schema = Node::after(schema);
                schema.metadata.update(Some(updates), None);
            }
            Constraint::Length(name, length) => {
                let mut inner = &schema;
                while let Some(next) = inner.function_inner() {
                    inner = next;
                }
                let list = match &inner.kind {
                    Kind::List { .. } => true,
                    Kind::JsonOrPython { json, .. } => matches!(json.kind, Kind::List { .. }),
                    _ => false,
                };
                let key = match (list, name) {
                    (true, "min_length") => "minItems",
                    (true, _) => "maxItems",
                    (false, "min_length") => "minLength",
                    (false, _) => "maxLength",
                };
                schema = Node::after(schema);
                schema
                    .metadata
                    .update(Some(Object::of([(key, Json::length(length))])), None);
            }
            Constraint::AllowInfNan(false) => schema = Node::after(schema),
            other => {
                return Err(SchemaError::Declaration(
                    "RuntimeError",
                    format!(
                        "Unable to apply constraint '{}' to schema of type '{schema_type}'",
                        other.name()
                    ),
                ));
            }
        }
    }
    if chain_steps.is_empty() {
        Ok(schema)
    } else {
        let mut steps = vec![schema];
        steps.extend(chain_steps);
        Ok(Node::new(Kind::Chain(steps)))
    }
}

fn set_function_inner(
    schema: Node,
    change: impl FnOnce(Node) -> Result<Node, SchemaError>,
) -> Result<Node, SchemaError> {
    let Node {
        kind,
        reference,
        metadata,
        serialization,
    } = schema;
    let kind = match kind {
        Kind::FunctionBefore { schema, input } => Kind::FunctionBefore {
            schema: Box::new(change(*schema)?),
            input,
        },
        Kind::FunctionAfter(schema) => Kind::FunctionAfter(Box::new(change(*schema)?)),
        Kind::FunctionWrap { schema, input } => Kind::FunctionWrap {
            schema: Box::new(change(*schema)?),
            input,
        },
        other => other,
    };
    Ok(Node {
        kind,
        reference,
        metadata,
        serialization,
    })
}

/// `schema[constraint] = value` on a schema that takes the constraint.
fn set_native(schema: &mut Node, constraint: &Constraint) -> Result<(), SchemaError> {
    match (&mut schema.kind, constraint) {
        (Kind::Int(bounds) | Kind::Float(bounds), Constraint::Number(name, value)) => {
            let value = Some(to_jsonable(value, true)?);
            match *name {
                "gt" => bounds.gt = value,
                "ge" => bounds.ge = value,
                "lt" => bounds.lt = value,
                "le" => bounds.le = value,
                _ => bounds.multiple_of = value,
            }
        }
        (
            Kind::Str { lengths, .. }
            | Kind::Bytes(lengths)
            | Kind::List { lengths, .. }
            | Kind::Tuple { lengths, .. }
            | Kind::Set { lengths, .. }
            | Kind::Dict { lengths, .. },
            Constraint::Length(name, length),
        ) => {
            if *name == "min_length" {
                lengths.min_length = Some(*length);
            } else {
                lengths.max_length = Some(*length);
            }
        }
        (Kind::Str { pattern, .. }, Constraint::Pattern(text)) => *pattern = Some(text.clone()),
        (Kind::LaxOrStrict { strict, .. }, Constraint::Strict(value)) => *strict = *value,
        // Strictness, white space and `allow_inf_nan` only validate; the bounds of a date
        // or time leave its JSON Schema as it is (`_common_temporal_schema`).
        _ => {}
    }
    Ok(())
}
