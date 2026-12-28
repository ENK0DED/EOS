//! The definitions FastAPI 0.168.4 builds for its OpenAPI document (`fastapi/_compat/v2.py`).

use std::sync::Arc;

use eos_pydantic::schema::{Config, Field, ModelClass, Type, ValidationAlias};
use eos_pydantic::value::EnumClass;

use crate::core::{Kind, Node, Session};
use crate::depth;
use crate::error::{Failure, SchemaError};
use crate::generate::{Flavor, Generator, Mode};
use crate::json::{Json, Object};
use crate::registry::Registry;

/// `REF_TEMPLATE` of `fastapi.openapi.constants`.
pub const REF_TEMPLATE: &str = "#/components/schemas/{model}";

/// A `ModelField` of FastAPI: a parameter or body of a route, with its `FieldInfo` and
/// mode.
#[derive(Clone)]
pub struct ApiField {
    /// `name`.
    pub name: String,
    /// `field_info.annotation`.
    pub annotation: Type,
    /// The `FieldInfo`: its metadata (constraints) and attributes.
    pub field: Field,
    /// `mode`.
    pub mode: Mode,
}

impl ApiField {
    /// `ModelField(field_info=FieldInfo(annotation=...), name=..., mode=...)`.
    #[must_use]
    pub fn new(name: &str, annotation: Type, mode: Mode) -> Self {
        Self {
            name: name.to_owned(),
            annotation,
            field: Field::required(),
            mode,
        }
    }

    /// `alias`: the alias of the field info, or the name.
    fn alias(&self) -> &str {
        self.field.alias.as_deref().unwrap_or(&self.name)
    }

    /// `validation_alias`: `field_info.validation_alias` if it is a non-empty str (`alias`
    /// where none is declared).
    fn validation_alias(&self) -> Option<String> {
        match self.field.effective_validation_alias() {
            Some(ValidationAlias::Name(name)) if !name.is_empty() => Some(name),
            _ => None,
        }
    }

    /// `serialization_alias`.
    fn serialization_alias(&self) -> Option<&str> {
        self.field
            .serialization_alias
            .as_deref()
            .or(self.field.alias.as_deref())
            .filter(|a| !a.is_empty())
    }
}

/// What `get_definitions` returns: the JSON Schema of each field given (in their order;
/// `field_mapping[(field, mode)]`), and the definitions by name.
#[derive(Debug, Clone, PartialEq)]
pub struct ApiDefinitions {
    /// The schema of each field, as `generate_definitions` returns it (not sorted).
    pub field_schemas: Vec<Object>,
    /// The definitions, sorted, each description cut at the first form feed.
    pub definitions: Object,
    /// The warnings of the generation.
    pub warnings: Vec<String>,
}

/// A class `get_flat_models_from_fields` collects.
#[derive(Clone)]
enum Flat {
    Model(Arc<ModelClass>),
    Enum(Arc<EnumClass>),
}

impl Flat {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Model(a), Self::Model(b)) => Arc::ptr_eq(a, b),
            (Self::Enum(a), Self::Enum(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn of(annotation: &Type) -> Option<Self> {
        match annotation {
            Type::Model(class) => Some(Self::Model(Arc::clone(class))),
            Type::Enum(class) => Some(Self::Enum(Arc::clone(class))),
            _ => None,
        }
    }
}

/// `field_info.annotation`: the type without the `Annotated` around it.
fn bare(annotation: &Type) -> &Type {
    match annotation {
        Type::Annotated(inner, _) => bare(inner),
        other => other,
    }
}

fn add(known: &mut Vec<Flat>, flat: Flat) -> bool {
    if known.iter().any(|k| k.same(&flat)) {
        false
    } else {
        known.push(flat);
        true
    }
}

/// `get_flat_models_from_field`.
fn flat_from_field(annotation: &Type, known: &mut Vec<Flat>) {
    match bare(annotation) {
        Type::Model(class) => {
            if add(known, Flat::Model(Arc::clone(class))) {
                flat_from_model(class, known);
            }
        }
        Type::Enum(class) => {
            add(known, Flat::Enum(Arc::clone(class)));
        }
        other => flat_from_annotation(other, known),
    }
}

/// `get_flat_models_from_model`.
fn flat_from_model(class: &ModelClass, known: &mut Vec<Flat>) {
    for field in &class.fields {
        flat_from_field(&field.annotation, known);
    }
}

/// `get_args(annotation)`: the types among them.
fn args(annotation: &Type) -> Vec<&Type> {
    match annotation {
        Type::Union(members) | Type::Tuple(members) => members.iter().collect(),
        Type::Optional(item)
        | Type::List(item)
        | Type::Set(item)
        | Type::FrozenSet(item)
        | Type::TupleOf(item)
        | Type::Annotated(item, _) => vec![item],
        Type::Dict(key, value) => vec![key, value],
        _ => Vec::new(),
    }
}

/// `get_flat_models_from_annotation`: the models and enums among the arguments of a
/// generic type.
fn flat_from_annotation(annotation: &Type, known: &mut Vec<Flat>) {
    for arg in args(annotation) {
        match Flat::of(arg) {
            Some(flat) => {
                if add(known, flat)
                    && let Type::Model(class) = arg
                {
                    flat_from_model(class, known);
                }
            }
            None => flat_from_annotation(arg, known),
        }
    }
}

/// `_annotation_has_computed_fields`: a model the annotation reaches has computed fields.
fn reaches_computed_fields(annotation: &Type, known: &mut Vec<Flat>) -> bool {
    if let Type::Model(class) = annotation {
        return add(known, Flat::Model(Arc::clone(class)))
            && (!class.computed.is_empty()
                || class
                    .fields
                    .iter()
                    .any(|field| reaches_computed_fields(bare(&field.annotation), known)));
    }
    args(annotation)
        .into_iter()
        .any(|arg| reaches_computed_fields(arg, known))
}

/// `_has_computed_fields`: the core schema of the field's type adapter is a model with
/// computed fields (`core_schema['schema']['computed_fields']`), or its annotation reaches
/// one.
fn has_computed_fields(field: &ApiField, schema: &Node) -> bool {
    if let Kind::Model { schema, .. } = &schema.kind
        && matches!(&schema.kind, Kind::ModelFields { computed, .. } if !computed.is_empty())
    {
        return true;
    }
    reaches_computed_fields(bare(&field.annotation), &mut Vec::new())
}

/// The cleaned core schema of `field._type_adapter`:
/// `TypeAdapter(Annotated[field_info.annotation, field_info])`, the metadata of the field
/// before those of the annotation.
fn type_adapter_schema(registry: &Registry, field: &ApiField) -> Result<Node, SchemaError> {
    let mut session = Session::new(registry, Config::default());
    let schema = session.field_type_adapter(&field.annotation, &field.field)?;
    session.finalize(&schema)
}

/// `get_definitions(fields=..., model_name_map=..., separate_input_output_schemas=...)`.
///
/// The flat models are added after the fields in the order they are found; FastAPI adds
/// them from a set. The definitions are sorted, so the order shows only in the counters
/// of two classes of the same module and qualified name (`mod__Item__1`), which Python
/// assigns in the order of the set and so can differ from one Python process to the
/// next; the port assigns them in the order it finds the classes.
///
/// # Errors
///
/// The errors of the schema generation ([`SchemaError`]), with the warnings emitted before
/// the error ([`Failure`]).
pub fn get_definitions(
    registry: &Registry,
    fields: &[ApiField],
    separate_input_output_schemas: bool,
) -> Result<ApiDefinitions, Failure> {
    depth::on_own_stack(|| definitions(registry, fields, separate_input_output_schemas))
}

/// [`get_definitions`] on the calling thread.
fn definitions(
    registry: &Registry,
    fields: &[ApiField],
    separate_input_output_schemas: bool,
) -> Result<ApiDefinitions, Failure> {
    for field in fields {
        depth::check_type(&field.annotation)?;
    }
    let mut flat_fields: Vec<ApiField> = Vec::new();
    for mode in [Mode::Validation, Mode::Serialization] {
        let mut known: Vec<Flat> = Vec::new();
        for field in fields.iter().filter(|f| f.mode == mode) {
            flat_from_field(&field.annotation, &mut known);
        }
        for flat in known {
            let (name, annotation) = match &flat {
                Flat::Model(class) => (class.name.clone(), Type::Model(Arc::clone(class))),
                Flat::Enum(class) => (class.name.clone(), Type::Enum(Arc::clone(class))),
            };
            let is_input = fields
                .iter()
                .any(|f| Flat::of(bare(&f.annotation)).is_some_and(|i| i.same(&flat)));
            if !is_input {
                flat_fields.push(ApiField::new(&name, annotation, mode));
            }
        }
    }
    let mut schemas = Vec::new();
    for field in fields.iter().chain(flat_fields.iter()) {
        let schema = type_adapter_schema(registry, field)?;
        let mode = if separate_input_output_schemas || has_computed_fields(field, &schema) {
            field.mode
        } else {
            Mode::Validation
        };
        schemas.push((mode, schema));
    }
    let inputs: Vec<(Mode, &Node)> = schemas
        .iter()
        .map(|(mode, schema)| (*mode, schema))
        .collect();
    let mut generator = Generator::new(None, REF_TEMPLATE, Flavor::FastApi);
    let (mut field_schemas, mut definitions) = match generator.generate_definitions(&inputs) {
        Ok(generated) => generated,
        Err(error) => {
            return Err(Failure {
                error,
                warnings: generator.into_warnings(),
            });
        }
    };
    field_schemas.truncate(fields.len());
    for (_, definition) in definitions.iter_mut() {
        if let Json::Object(definition) = definition
            && let Some(description) = definition.get_mut("description")
        {
            let Json::Str(text) = description else {
                return Err(Failure {
                    error: SchemaError::Declaration(
                        "AttributeError",
                        format!(
                            "'{}' object has no attribute 'split'",
                            description.type_name()
                        ),
                    ),
                    warnings: generator.into_warnings(),
                });
            };
            if let Some((first, _)) = text.split_once('\u{c}') {
                *text = first.to_owned();
            }
        }
    }
    Ok(ApiDefinitions {
        field_schemas,
        definitions,
        warnings: generator.into_warnings(),
    })
}

/// `get_schema_from_model_field(..., field_alias=...)`: the schema of a field from
/// `get_definitions`, with the title of the field where it is not a reference. The title
/// is the field's own, or made from `field_alias`; without it, from the validation alias
/// (validation) or the serialization alias (serialization), else the alias or name.
///
/// # Errors
///
/// [`SchemaError::Unsupported`] for a name outside ASCII (its `str.title()`).
pub fn get_schema_from_model_field(
    field: &ApiField,
    schema: &Object,
    field_alias: Option<&str>,
) -> Result<Object, SchemaError> {
    let mut json = schema.clone();
    if !json.contains("$ref") {
        let title = match &field.field.title {
            Some(title) if !title.is_empty() => title.clone(),
            _ => {
                let alias = field_alias.map_or_else(
                    || match field.mode {
                        Mode::Validation => field
                            .validation_alias()
                            .unwrap_or_else(|| field.alias().to_owned()),
                        Mode::Serialization => field
                            .serialization_alias()
                            .unwrap_or(field.alias())
                            .to_owned(),
                    },
                    str::to_owned,
                );
                crate::pystr::title(&alias)?.replace('_', " ")
            }
        };
        json.insert("title", Json::Str(title));
    }
    Ok(json)
}
