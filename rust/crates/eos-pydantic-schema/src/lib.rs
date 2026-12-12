//! pydantic's JSON Schema of the models of EOS, ported by hand from pydantic 2.14.4.
//!
//! The crate builds the core schema of a class declared with `eos-pydantic` as pydantic
//! builds and cleans it ([`core`]), and walks it as `GenerateJsonSchema` does: the schema
//! of [`model_json_schema`] in both modes, of [`type_adapter_json_schema`], of the
//! many-models entry point [`models_json_schema`], and FastAPI's definitions
//! ([`fastapi::get_definitions`]). [`Json::dumps`] writes the text of `json.dumps`.
//!
//! What Python knows of a class and `eos-pydantic` does not declare (module, qualified
//! name, docstring) comes from the [`Registry`]; so does the schema of a type of another
//! package (the hook of `Path` and `UUID`, and later of the date types).
//!
//! Each entry point builds and writes on a thread of its own with a large stack, and
//! refuses a declaration nested deeper than a limit ([`SchemaError::Unsupported`]) where
//! pydantic would raise `RecursionError` or come near it.
//!
//! `PORTING.md` lists each rule with the golden case that proves it and what is left out.

pub mod core;
mod depth;
mod encode;
mod error;
pub mod fastapi;
mod generate;
mod json;
mod pystr;
mod registry;

use std::sync::Arc;

use eos_pydantic::schema::{Config, Field, ModelClass, Type};

pub use crate::core::Node;
pub use crate::encode::to_jsonable;
pub use crate::error::{Failure, SchemaError};
pub use crate::generate::Mode;
pub use crate::json::{Json, Object, py_eq};
pub use crate::pystr::cleandoc;
pub use crate::registry::{ClassInfo, ExtHook, Registry, path_schema};

use crate::core::Session;
use crate::generate::{Flavor, Generator};

/// `DEFAULT_REF_TEMPLATE` of pydantic.
pub const DEFAULT_REF_TEMPLATE: &str = "#/$defs/{model}";

/// The arguments of `model_json_schema` and `TypeAdapter.json_schema`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// `by_alias`: `None` uses the aliases unless the config says otherwise.
    pub by_alias: Option<bool>,
    /// `ref_template` (only `{model}` is ported as a placeholder).
    pub ref_template: String,
    /// `mode`.
    pub mode: Mode,
}

impl std::default::Default for Options {
    fn default() -> Self {
        Self {
            by_alias: None,
            ref_template: DEFAULT_REF_TEMPLATE.to_owned(),
            mode: Mode::Validation,
        }
    }
}

impl Options {
    /// The default options in a mode.
    #[must_use]
    pub fn mode(mode: Mode) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }
}

/// A JSON Schema and the warnings (`PydanticJsonSchemaWarning`) of its generation.
#[derive(Debug, Clone, PartialEq)]
pub struct Generated {
    /// The schema.
    pub schema: Object,
    /// The text of each warning, `"{detail} [{kind}]"`.
    pub warnings: Vec<String>,
}

/// `Model.model_json_schema(by_alias=..., ref_template=..., mode=...)`.
///
/// # Errors
///
/// The errors of the generation ([`SchemaError`]), among them a class the registry does
/// not hold, with the warnings emitted before the error ([`Failure`]).
pub fn model_json_schema(
    registry: &Registry,
    class: &Arc<ModelClass>,
    options: &Options,
) -> Result<Generated, Failure> {
    depth::on_own_stack(|| {
        let schema = registry.core_schema(class)?;
        generate(&schema, options)
    })
}

/// The JSON Schema of a cleaned core schema in the options.
fn generate(schema: &Node, options: &Options) -> Result<Generated, Failure> {
    let mut generator = Generator::new(options.by_alias, &options.ref_template, Flavor::Pydantic);
    match generator.generate(schema, options.mode) {
        Ok(schema) => Ok(Generated {
            schema,
            warnings: generator.into_warnings(),
        }),
        Err(error) => Err(Failure {
            error,
            warnings: generator.into_warnings(),
        }),
    }
}

/// The cleaned core schema of `TypeAdapter(annotation)`, or with a field
/// `TypeAdapter(Annotated[annotation, *field.metadata, Field(**attributes)])`: the
/// metadata of the annotation, then those of the field, as written. (FastAPI puts those of
/// the field first: see [`fastapi::get_definitions`].)
///
/// # Errors
///
/// The errors of the core schema ([`SchemaError`]).
pub fn type_adapter_core_schema(
    registry: &Registry,
    annotation: &Type,
    field: Option<&Field>,
) -> Result<Node, SchemaError> {
    depth::on_own_stack(|| {
        let mut session = Session::new(registry, Config::default());
        let schema = session.type_adapter(annotation, field)?;
        session.finalize(&schema)
    })
}

/// `TypeAdapter(...).json_schema(by_alias=..., ref_template=..., mode=...)` of the type
/// adapter of [`type_adapter_core_schema`].
///
/// # Errors
///
/// The errors of the generation ([`SchemaError`]), with the warnings emitted before the
/// error ([`Failure`]).
pub fn type_adapter_json_schema(
    registry: &Registry,
    annotation: &Type,
    field: Option<&Field>,
    options: &Options,
) -> Result<Generated, Failure> {
    depth::on_own_stack(|| {
        let schema = type_adapter_core_schema(registry, annotation, field)?;
        generate(&schema, options)
    })
}

/// What `models_json_schema` returns: the schema of each model and mode (in the order
/// given), the schema with the definitions, and the warnings.
#[derive(Debug, Clone, PartialEq)]
pub struct ManyModels {
    /// `json_schemas_map[(model, mode)]` in the order of the inputs.
    pub schemas: Vec<Object>,
    /// `{'$defs': ..., 'title': ..., 'description': ...}`.
    pub definitions: Object,
    /// The warnings.
    pub warnings: Vec<String>,
}

/// `models_json_schema(models, by_alias=..., title=..., description=..., ref_template=...)`.
///
/// # Errors
///
/// The errors of the generation ([`SchemaError`]), with the warnings emitted before the
/// error ([`Failure`]).
pub fn models_json_schema(
    registry: &Registry,
    models: &[(Arc<ModelClass>, Mode)],
    by_alias: Option<bool>,
    title: Option<&str>,
    description: Option<&str>,
    ref_template: &str,
) -> Result<ManyModels, Failure> {
    depth::on_own_stack(|| {
        many_models(registry, models, by_alias, title, description, ref_template)
    })
}

/// [`models_json_schema`] on the calling thread.
fn many_models(
    registry: &Registry,
    models: &[(Arc<ModelClass>, Mode)],
    by_alias: Option<bool>,
    title: Option<&str>,
    description: Option<&str>,
    ref_template: &str,
) -> Result<ManyModels, Failure> {
    let mut schemas = Vec::new();
    for (class, mode) in models {
        schemas.push((*mode, registry.core_schema(class)?));
    }
    let inputs: Vec<(Mode, &Node)> = schemas
        .iter()
        .map(|(mode, schema)| (*mode, schema))
        .collect();
    let mut generator = Generator::new(by_alias, ref_template, Flavor::Pydantic);
    let (schemas, definitions) = match generator.generate_definitions(&inputs) {
        Ok(generated) => generated,
        Err(error) => {
            return Err(Failure {
                error,
                warnings: generator.into_warnings(),
            });
        }
    };
    let mut json = Object::new();
    if !definitions.is_empty() {
        json.insert("$defs", Json::Object(definitions));
    }
    if let Some(title) = title.filter(|t| !t.is_empty()) {
        json.insert("title", Json::str(title));
    }
    if let Some(description) = description.filter(|d| !d.is_empty()) {
        json.insert("description", Json::str(description));
    }
    Ok(ManyModels {
        schemas,
        definitions: json,
        warnings: generator.into_warnings(),
    })
}
