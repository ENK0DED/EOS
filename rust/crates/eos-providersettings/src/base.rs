//! The base class of the settings models and the validators several models share.

use std::sync::Arc;

use eos_core::pathlib::{Fs, PyPath};
use eos_pydantic::ext::PathObject;
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::{Field, FieldValidatorFn, ModelBuilder, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, ModelInstance, PyErrorValue, Value};
use eos_time::error::{Kind, PyError};

use crate::seams::{PredictionProviderIds, ProviderKind};

pub use eos_commonsettings::configabc::settings_model as settings_base_model;

/// `json_schema_extra={"description": ..., "examples": [...]}`, the examples left out
/// where the source has none.
#[must_use]
pub fn schema_extra(description: &str, examples: Option<Vec<Value>>) -> Value {
    let mut pairs = vec![("description".to_owned(), Value::from(description))];
    if let Some(examples) = examples {
        pairs.push(("examples".to_owned(), Value::List(examples)));
    }
    Value::Dict(Dict::from_str_pairs(pairs))
}

/// A dict of str keys, in the order given.
#[must_use]
pub fn str_dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

/// Schema and default factory shared by fixed prices, tariffs and fees. The examples are
/// `(start_time, end_time, value)`.
pub(crate) fn fixed_schedule(
    builder: ModelBuilder,
    name: &str,
    description: &str,
    examples: &[(&str, &str, f64)],
) -> ModelBuilder {
    let sequence = &eos_timewindow_model::configabc::models().value_time_window_sequence;
    let windows = examples
        .iter()
        .map(|&(start, end, value)| {
            str_dict(vec![
                ("start_time", Value::from(start)),
                ("end_time", Value::from(end)),
                ("value", Value::Float(value)),
            ])
        })
        .collect();
    let example = str_dict(vec![("windows", Value::List(windows))]);
    builder.field(
        name,
        Type::Model(Arc::clone(sequence)),
        factory_model(sequence).json_schema_extra(schema_extra(description, Some(vec![example]))),
    )
}

/// A list of strs.
#[must_use]
pub fn str_list(items: &[&str]) -> Value {
    Value::List(items.iter().map(|item| Value::from(*item)).collect())
}

/// The ids of `kind` as the Python list they are in the reference.
fn ids_value(provider_ids: &dyn PredictionProviderIds, kind: ProviderKind) -> Value {
    Value::List(
        provider_ids
            .prediction_provider_ids(kind)
            .into_iter()
            .map(Value::Str)
            .collect(),
    )
}

/// The `validate_provider` after validators of the `provider` fields
/// (`prediction/elecprice.py:ElecPriceCommonSettings.validate_provider` and the others):
///
/// ```python
/// if value is None or value in elecprice_provider_ids():
///     return value
/// raise ValueError(
///     f"Provider '{value}' is not a valid electricity price provider: {elecprice_provider_ids()}."
/// )
/// ```
///
/// `what` is the text between "a valid" and "provider" ("electricity price").
#[must_use]
pub fn validate_provider(
    provider_ids: &Arc<dyn PredictionProviderIds>,
    kind: ProviderKind,
    what: &'static str,
) -> FieldValidatorFn {
    let provider_ids = Arc::clone(provider_ids);
    FieldValidatorFn::After(Arc::new(move |value, _| {
        let Value::Str(text) = value else {
            // `None`: the field is `Optional[str]`, so nothing else arrives here.
            return Ok(value.clone());
        };
        if provider_ids
            .prediction_provider_ids(kind)
            .iter()
            .any(|id| id == text)
        {
            return Ok(value.clone());
        }
        Err(FnError::Value(format!(
            "Provider '{text}' is not a valid {what} provider: {}.",
            ids_value(provider_ids.as_ref(), kind).repr()
        )))
    }))
}

/// The computed field `providers` (`-> list[str]`) of the common settings: the provider
/// ids of `kind`, with the docstring of the property as its description.
#[must_use]
pub fn providers_computed(
    builder: ModelBuilder,
    provider_ids: &Arc<dyn PredictionProviderIds>,
    kind: ProviderKind,
    doc: &str,
) -> ModelBuilder {
    let provider_ids = Arc::clone(provider_ids);
    builder.computed_field(
        "providers",
        Type::list(Type::Str),
        Some(doc),
        move |_: &ModelInstance| ids_value(provider_ids.as_ref(), kind),
    )
}

/// The exception of a file operation as a validator raises it: a `ValueError` becomes a
/// `value_error`, every other exception (`OSError` and its subclasses) leaves the
/// validation as it is.
fn fn_error(error: PyError) -> FnError {
    if error.kind == Kind::ValueError {
        FnError::Value(error.message)
    } else {
        FnError::Other(PyErrorValue {
            class: error.kind.name().to_owned(),
            message: error.message,
        })
    }
}

/// The after validator of the `import_file_path` fields (`Optional[Union[str, Path]]`),
/// one body in six models under three names: `validate_import_file_path` of
/// `prediction/elecpriceimport.py`, `elecfeeimport.py`, `weatherimport.py` and
/// `pvforecastimport.py`, `feedintariffimport.py:validate_feedintariffimport_file_path`,
/// `loadimport.py:validate_loadimport_file_path`:
///
/// ```python
/// if value is None:
///     return None
/// if isinstance(value, str):
///     value = Path(value)
/// value.resolve()
/// if not value.is_file():
///     raise ValueError(f"Import file path '{value}' is not a file.")
/// return value
/// ```
///
/// `resolve()` is `os.path.realpath(strict=False)`, which ignores every `OSError` but
/// raises the `ValueError` of a name with a NUL byte; `is_file()` ignores only the errors
/// `pathlib` ignores (not found, not a folder, bad descriptor, link loop) and raises the
/// others (`PermissionError`, `OSError` of a name too long), which leave the validation.
///
/// # Errors
///
/// `FnError::Value` for a path that is no file or holds a NUL byte, `FnError::Other` for
/// the `OSError` of `stat` and of the working folder.
pub fn import_file_path(value: &Value) -> Result<Value, FnError> {
    let path = match value {
        Value::None => return Ok(Value::None),
        Value::Str(text) => PathObject::new(text, true),
        Value::Ext(ext) => match ext.0.as_any().downcast_ref::<PathObject>() {
            Some(path) => path.clone(),
            None => return Err(no_resolve(value)),
        },
        // The union `str | Path` lets nothing else through.
        other => return Err(no_resolve(other)),
    };
    let py_path = PyPath::new(path.text.as_bytes());
    // `realpath` asks `os.getcwd()` for a relative path only.
    let fs = if py_path.is_absolute() {
        Fs::new("/")
    } else {
        Fs::current().map_err(|error| fn_error(getcwd_error(&error)))?
    };
    fs.realpath(&py_path).map_err(fn_error)?;
    if !fs.is_file(&py_path).map_err(fn_error)? {
        return Err(FnError::Value(format!(
            "Import file path '{}' is not a file.",
            path.text
        )));
    }
    Ok(path.value())
}

/// The `OSError` of `os.getcwd()`, which names no file (`[Errno 2] No such file or
/// directory` once the working folder is removed).
fn getcwd_error(error: &std::io::Error) -> PyError {
    let mut e = eos_time::pystr::os_error(error, "");
    if let Some(stem) = e.message.strip_suffix(": ''") {
        e.message = stem.to_owned();
    }
    e
}

/// `value.resolve()` on a value that is neither `None`, a str nor a path.
fn no_resolve(value: &Value) -> FnError {
    FnError::Other(PyErrorValue {
        class: "AttributeError".to_owned(),
        message: format!(
            "'{}' object has no attribute 'resolve'",
            value.type_qualname()
        ),
    })
}

/// [`import_file_path`] as an after validator.
#[must_use]
pub fn import_file_path_validator() -> FieldValidatorFn {
    FieldValidatorFn::After(Arc::new(|value, _| import_file_path(value)))
}

/// The annotation `Optional[Union[str, Path]]` of the `import_file_path` fields, which
/// `typing` flattens to `Union[str, Path, None]`.
#[must_use]
pub fn str_or_path() -> Type {
    Type::Union(vec![
        Type::Str,
        Type::Ext(Arc::new(eos_pydantic::ext::PathType)),
        Type::None,
    ])
}

/// `Field(default_factory=<class>)` of a nested settings model: the class called without
/// arguments, which validates an empty input (`ValidationError` where a field is
/// required, as the class raises it).
#[must_use]
pub fn factory_model(class: &Arc<ModelClass>) -> Field {
    let class = Arc::clone(class);
    let name = class.name.clone();
    Field::try_factory(&name, move || {
        model::model_validate(&class, &Value::Dict(Dict::new()), None).map_err(
            |error| match error {
                ModelError::Validation(error) => PyErrorValue {
                    class: "ValidationError".to_owned(),
                    message: error.to_string(),
                },
                ModelError::Raised(error) => error,
            },
        )
    })
}

/// The texts of an import settings model: (description, example) of `import_file_path`
/// and of `import_json`, and the name of its validator.
pub struct ImportTexts<'a> {
    /// The class name.
    pub name: &'a str,
    /// The module of the class.
    pub module: &'a str,
    /// The docstring.
    pub doc: &'a str,
    /// `import_file_path`: the description and the second example (the first is `None`).
    pub file_path: (&'a str, &'a str),
    /// `import_json`: the description and the example.
    pub json: (&'a str, &'a str),
    /// The name of the validator of `import_file_path`.
    pub validator: &'a str,
}

/// The import settings models (`elecpriceimport.py:ElecPriceImportCommonSettings` and
/// its five siblings): `import_file_path: Optional[Union[str, Path]] = None` with the
/// import file validator, and `import_json: Optional[str] = None`.
#[must_use]
pub fn import_settings(texts: &ImportTexts<'_>) -> Arc<ModelClass> {
    settings_base_model(texts.name, texts.module, texts.doc)
        .field(
            "import_file_path",
            str_or_path(),
            Field::default(Value::None).json_schema_extra(schema_extra(
                texts.file_path.0,
                Some(vec![Value::None, Value::from(texts.file_path.1)]),
            )),
        )
        .field(
            "import_json",
            Type::optional(Type::Str),
            Field::default(Value::None).json_schema_extra(schema_extra(
                texts.json.0,
                Some(vec![Value::from(texts.json.1)]),
            )),
        )
        .field_validator(
            &["import_file_path"],
            texts.validator,
            import_file_path_validator(),
        )
        .build()
}

/// The common settings of a kind of provider: `provider: Optional[str] = None` with its
/// validator, the nested settings, and the computed field `providers`.
pub struct CommonTexts<'a> {
    /// The class name.
    pub name: &'a str,
    /// The module of the class.
    pub module: &'a str,
    /// The docstring.
    pub doc: &'a str,
    /// The description and the examples of `provider`.
    pub provider: (&'a str, &'a [&'a str]),
    /// The docstring of `providers`.
    pub providers_doc: &'a str,
    /// The text between "a valid" and "provider" in the message of the validator.
    pub what: &'static str,
}

/// The builder of a common settings model up to its `provider` field.
#[must_use]
pub fn common_settings_head(texts: &CommonTexts<'_>) -> ModelBuilder {
    settings_base_model(texts.name, texts.module, texts.doc).field(
        "provider",
        Type::optional(Type::Str),
        Field::default(Value::None).json_schema_extra(schema_extra(
            texts.provider.0,
            Some(texts.provider.1.iter().map(|e| Value::from(*e)).collect()),
        )),
    )
}

/// A nested settings field: the class as type and as factory, with a description.
#[must_use]
pub fn nested_field(
    builder: ModelBuilder,
    name: &str,
    class: &Arc<ModelClass>,
    description: &str,
) -> ModelBuilder {
    builder.field(
        name,
        Type::Model(Arc::clone(class)),
        factory_model(class).json_schema_extra(schema_extra(description, None)),
    )
}

/// The end of a common settings model: the computed field `providers`, the validator
/// `validate_provider` of `provider`, built.
#[must_use]
pub fn common_settings_tail(
    builder: ModelBuilder,
    texts: &CommonTexts<'_>,
    provider_ids: &Arc<dyn PredictionProviderIds>,
    kind: ProviderKind,
) -> Arc<ModelClass> {
    providers_computed(builder, provider_ids, kind, texts.providers_doc)
        .field_validator(
            &["provider"],
            "validate_provider",
            validate_provider(provider_ids, kind, texts.what),
        )
        .build()
}

/// `config/homeassistantaccess.py:HomeAssistantAccessSettings`: its fields, which the
/// settings of the Home Assistant adapter and of the PV forecast from Home Assistant inherit
/// as their first ones.
#[must_use]
pub fn home_assistant_access_fields(builder: ModelBuilder) -> ModelBuilder {
    builder
        .field(
            "base_url",
            Type::optional(Type::Str),
            Field::default(Value::None).json_schema_extra(schema_extra(
                "Base URL of the Home Assistant instance. Only required when EOS is not \
                 running as a Home Assistant add-on (no SUPERVISOR_TOKEN available), \
                 e.g. with Home Assistant Container.",
                Some(vec![Value::from("http://homeassistant.local:8123")]),
            )),
        )
        .field(
            "token",
            Type::optional(Type::Str),
            Field::default(Value::None).json_schema_extra(schema_extra(
                "Long-lived access token for the Home Assistant instance. Only required \
                 when EOS is not running as a Home Assistant add-on.",
                Some(vec![Value::None]),
            )),
        )
}
