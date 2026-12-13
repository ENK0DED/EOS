//! The parameters of an operation and their validation, as FastAPI 0.162 solves them
//! (`solve_dependencies`, `request_params_to_args`, `request_body_to_args`).
//!
//! A [`Signature`] declares the parameters of a handler in the order of its Python
//! signature; [`Signature::solve`] is the one call that reads the request, validates every
//! parameter with eos-pydantic and returns the [`Arguments`], or the
//! `RequestValidationError` of every error together, which the EOS handler answers with
//! the 422 problem document.
//!
//! The order of the errors is FastAPI's: the path parameters, then the query, header and
//! cookie parameters, each group in the order of the signature, then the body.

use std::sync::Arc;

use eos_pydantic::adapter::TypeAdapter;
use eos_pydantic::errors::ErrorsOptions;
use eos_pydantic::model::{Error as ModelError, ValidateOptions};
use eos_pydantic::schema::Type;
use eos_pydantic::value::{Dict, PyErrorValue, Value};

use crate::body::{Body, read_body};
use crate::problem::{Raised, RequestValidationError};
use crate::request::Request;

/// Where a parameter comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Location {
    /// `Path(...)`: `request.path_params`.
    Path,
    /// `Query(...)`: `request.query_params`.
    Query,
    /// `Header(...)`: `request.headers`, the alias with `_` written `-`.
    Header,
}

impl Location {
    /// The first item of the `loc` of an error.
    fn name(self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::Query => "query",
            Self::Header => "header",
        }
    }
}

/// The default of a parameter.
#[derive(Clone)]
pub enum Default {
    /// No default: the parameter is required (`Field required`).
    Required,
    /// `default=` (deep-copied, not validated).
    Value(Value),
    /// `default_factory=`: called for each request that lacks the parameter.
    Factory(Arc<dyn Fn() -> Value + Send + Sync>),
}

impl std::fmt::Debug for Default {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Required => f.write_str("Required"),
            Self::Value(value) => write!(f, "Value({})", value.repr()),
            Self::Factory(_) => f.write_str("Factory"),
        }
    }
}

/// One parameter of a handler.
#[derive(Clone)]
pub struct Param {
    /// The name of the Python argument.
    pub name: String,
    /// The alias it is read by (the name unless `alias=` is given).
    pub alias: String,
    /// Where it comes from (unused for the body).
    pub location: Location,
    /// The annotation with the constraints of `Query(...)`/`Body(...)` as metadata.
    pub adapter: Arc<TypeAdapter>,
    /// Whether the annotation is a sequence (`list[str]`): read with `getlist`.
    pub sequence: bool,
    /// The default.
    pub default: Default,
    /// `validate_default=True`.
    pub validate_default: bool,
}

impl Param {
    /// A parameter of `location` named `name` with the annotation `annotation`.
    ///
    /// # Errors
    ///
    /// The exception pydantic raises for an annotation it refuses.
    pub fn new(
        location: Location,
        name: &str,
        annotation: &Type,
        default: Default,
    ) -> Result<Self, PyErrorValue> {
        let sequence = is_sequence(annotation);
        Ok(Self {
            name: name.to_owned(),
            alias: match location {
                Location::Header => name.replace('_', "-"),
                _ => name.to_owned(),
            },
            location,
            adapter: Arc::new(TypeAdapter::try_new(annotation)?),
            sequence,
            default,
            validate_default: false,
        })
    }

    /// `alias=`.
    #[must_use]
    pub fn alias(mut self, alias: &str) -> Self {
        alias.clone_into(&mut self.alias);
        self
    }

    /// `_validate_value_with_model_field`: the value, or the errors with `loc` before them.
    fn validate(&self, value: Option<Value>, loc: &[Value]) -> Result<Value, Failure> {
        let value = match value {
            Some(value) => value,
            None => {
                let value = match &self.default {
                    Default::Required => return Err(Failure::Errors(vec![missing_error(loc)])),
                    Default::Value(value) => value.clone(),
                    Default::Factory(factory) => factory(),
                };
                if !self.validate_default {
                    return Ok(value);
                }
                value
            }
        };
        validate_field(&self.adapter, &value, loc)
    }
}

/// `ModelField.validate(value, loc=loc)` of FastAPI: `validate_python(value,
/// from_attributes=True)`, the errors with `include_url=False` and `loc` before theirs.
pub(crate) fn validate_field(
    adapter: &TypeAdapter,
    value: &Value,
    loc: &[Value],
) -> Result<Value, Failure> {
    match adapter.validate_python(value, ValidateOptions::default()) {
        Ok(value) => Ok(value),
        Err(ModelError::Validation(error)) => {
            // as_dict_with clones its input. Move it out first and replace
            // the placeholder in place, keeping input before ctx in the log.
            let options = ErrorsOptions {
                include_url: false,
                ..ErrorsOptions::default()
            };
            let errors = error
                .errors
                .into_iter()
                .map(|mut line| {
                    let input = std::mem::replace(&mut line.input, Value::None);
                    let mut entry = line.as_dict_with(error.input_type, options);
                    if let Value::Dict(dict) = &mut entry {
                        dict.insert("input".into(), input);
                    }
                    entry
                })
                .collect();
            Err(Failure::Errors(with_loc_prefix(errors, loc)))
        }
        Err(ModelError::Raised(raised)) => Err(Failure::Raised(raised)),
    }
}

/// Why a parameter has no value.
pub(crate) enum Failure {
    /// The errors of its validation.
    Errors(Vec<Value>),
    /// The exception a validator raised: it ends the request at once.
    Raised(PyErrorValue),
}

/// `field_annotation_is_sequence` for the annotations the port declares.
fn is_sequence(annotation: &Type) -> bool {
    match annotation {
        Type::List(_) | Type::Tuple(_) | Type::TupleOf(_) | Type::Set(_) | Type::FrozenSet(_) => {
            true
        }
        Type::Annotated(inner, _) | Type::Optional(inner) | Type::Bare(inner) => is_sequence(inner),
        Type::Union(members) => members.iter().any(is_sequence),
        _ => false,
    }
}

/// `get_missing_field_error(loc)`.
fn missing_error(loc: &[Value]) -> Value {
    Value::Dict(Dict::from_str_pairs(vec![
        ("type".to_owned(), Value::Str("missing".to_owned())),
        ("loc".to_owned(), Value::Tuple(loc.to_vec())),
        ("msg".to_owned(), Value::Str("Field required".to_owned())),
        ("input".to_owned(), Value::None),
    ]))
}

/// `_regenerate_error_with_loc`: `{**err, "loc": loc_prefix + err["loc"]}`.
fn with_loc_prefix(errors: Vec<Value>, prefix: &[Value]) -> Vec<Value> {
    errors
        .into_iter()
        .map(|error| match error {
            Value::Dict(mut dict) => {
                let mut loc = prefix.to_vec();
                if let Some(Value::Tuple(items) | Value::List(items)) = dict.get_str("loc") {
                    loc.extend(items.iter().cloned());
                }
                dict.insert(Value::Str("loc".to_owned()), Value::Tuple(loc));
                from_attributes_error(dict)
            }
            other => other,
        })
        .collect()
}

/// The error of `validate_python(value, from_attributes=True)` for a model where
/// eos-pydantic gives that of `from_attributes=False`.
///
/// WAITING (eos-pydantic): `ValidateOptions` has no `from_attributes`. With it, pydantic
/// answers every input of a model that is neither a dict nor an instance with
/// `model_attributes_type` (`Input should be a valid dictionary or object to extract
/// fields from`, no `ctx`) where it answers `model_type` without it (`Input should be a
/// valid dictionary or instance of Entry`, `ctx` `class_name`); case
/// `http/requests/answer_body`, `model array`. The inputs of the HTTP layer (JSON values,
/// bytes, text) are never objects with attributes, so the error is rewritten here.
fn from_attributes_error(mut dict: Dict) -> Value {
    if !matches!(dict.get_str("type"), Some(Value::Str(kind)) if kind == "model_type") {
        return Value::Dict(dict);
    }
    let loc = dict.remove(&"loc".into()).unwrap_or(Value::None);
    let input = dict.remove(&"input".into()).unwrap_or(Value::None);
    Value::Dict(Dict::from_str_pairs(vec![
        (
            "type".to_owned(),
            Value::Str("model_attributes_type".to_owned()),
        ),
        ("loc".to_owned(), loc),
        (
            "msg".to_owned(),
            Value::Str(
                "Input should be a valid dictionary or object to extract fields from".to_owned(),
            ),
        ),
        ("input".to_owned(), input),
    ]))
}

/// The parameters of a handler and the text of its endpoint.
#[derive(Clone, Debug, Default)]
pub struct Signature {
    /// The path of the route as declared: `"<METHOD> <path>"` with the method of the
    /// request is the endpoint of `str(RequestValidationError)`.
    pub path: String,
    /// The path, query and header parameters in the order of the Python signature.
    pub params: Vec<Param>,
    /// The one body parameter, not embedded.
    pub body: Option<Param>,
}

impl std::fmt::Debug for Param {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Param")
            .field("name", &self.name)
            .field("alias", &self.alias)
            .field("location", &self.location)
            .field("default", &self.default)
            .finish_non_exhaustive()
    }
}

/// The validated arguments of a handler, by the name of the Python argument.
#[derive(Clone, Debug, Default)]
pub struct Arguments {
    values: Vec<(String, Value)>,
}

impl Arguments {
    /// The value of the argument `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.values
            .iter()
            .find(|(found, _)| found == name)
            .map(|(_, value)| value)
    }

    /// The arguments in their order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.values
            .iter()
            .map(|(name, value)| (name.as_str(), value))
    }
}

impl Signature {
    /// The signature of the operation of the route `path` with no parameters.
    #[must_use]
    pub fn new(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            params: Vec::new(),
            body: None,
        }
    }

    /// Adds a path, query or header parameter.
    #[must_use]
    pub fn param(mut self, param: Param) -> Self {
        self.params.push(param);
        self
    }

    /// Sets the body parameter.
    #[must_use]
    pub fn body(mut self, param: Param) -> Self {
        self.body = Some(param);
        self
    }

    /// The raw value of a parameter (`_get_multidict_value`); `None` is `Undefined`.
    fn raw(param: &Param, request: &Request) -> Option<Value> {
        let value = match param.location {
            Location::Path => request
                .path_param(&param.alias)
                .map(|value| Value::Str(value.to_owned())),
            Location::Query if param.sequence => Some(Value::List(
                request
                    .query_list(&param.alias)
                    .into_iter()
                    .map(Value::Str)
                    .collect(),
            )),
            Location::Query => request.query_param(&param.alias).map(Value::Str),
            Location::Header if param.sequence => Some(Value::List(
                request
                    .header_list(&param.alias)
                    .into_iter()
                    .map(Value::Str)
                    .collect(),
            )),
            Location::Header => request.header(&param.alias).map(Value::Str),
        };
        match value {
            Some(Value::List(items)) if items.is_empty() => None,
            other => other,
        }
    }

    /// Read and validate every parameter of the request: the body first (a malformed
    /// JSON body fails at once), then the parameters and the body with all their errors
    /// together.
    ///
    /// # Errors
    ///
    /// `RequestValidationError` with the errors of every parameter; the 422 or 400 of a
    /// body that does not read (see [`read_body`]); an exception a validator raised.
    pub fn solve(&self, request: &Request) -> Result<Arguments, Raised> {
        let endpoint = format!("{} {}", request.method, self.path);
        let body = match &self.body {
            Some(_) => read_body(request, &endpoint)?,
            None => Body::Undefined,
        };
        let mut values = Vec::new();
        let mut errors = Vec::new();
        for location in [Location::Path, Location::Query, Location::Header] {
            for param in self
                .params
                .iter()
                .filter(|param| param.location == location)
            {
                let loc = [
                    Value::Str(location.name().to_owned()),
                    Value::Str(param.alias.clone()),
                ];
                match param.validate(Self::raw(param, request), &loc) {
                    Ok(value) => values.push((param.name.clone(), value)),
                    Err(Failure::Errors(found)) => errors.extend(found),
                    Err(Failure::Raised(raised)) => return Err(raised_error(&raised)),
                }
            }
        }
        if let Some(param) = &self.body {
            let value = match body {
                Body::Undefined => None,
                Body::Json(value) => Some(value),
                Body::Bytes(bytes) => Some(Value::Bytes(bytes)),
            };
            match param.validate(value, &[Value::Str("body".to_owned())]) {
                Ok(value) => values.push((param.name.clone(), value)),
                Err(Failure::Errors(found)) => errors.extend(found),
                Err(Failure::Raised(raised)) => return Err(raised_error(&raised)),
            }
        }
        if errors.is_empty() {
            Ok(Arguments { values })
        } else {
            Err(RequestValidationError::new(errors, &endpoint).into())
        }
    }
}

/// The exception of a validator function, raised as it is.
pub(crate) fn raised_error(raised: &PyErrorValue) -> Raised {
    Raised::other(&raised.class, &raised.message)
}
