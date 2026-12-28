//! FastAPI's serialization of a handler's return value: `serialize_response` with
//! `jsonable_encoder` and Starlette's `JSONResponse`, or with the route's response model
//! (`TypeAdapter.validate_python` and `dump_json`).

use eos_pydantic::serialize::{DumpOptions, model_dump_json_mode};
use std::sync::Arc;

use eos_pydantic::schema::{ModelClass, Type};
use eos_pydantic::value::{Dict, Value};

use crate::app::{Reply, ResponseModel};
use crate::params::{self, Failure};
use crate::problem::{self, Exception, Raised, RequestValidationError};
use crate::response::Response;

/// The deepest value [`jsonable_encoder`] walks. FastAPI recurses in Python and raises
/// `RecursionError` near the interpreter's limit of 1000 frames (each level of a value
/// takes one frame of `jsonable_encoder`); the port raises the same class at this depth.
pub const ENCODER_DEPTH_LIMIT: usize = 900;

/// `fastapi.encoders.jsonable_encoder(obj)` with its defaults (`by_alias=True`,
/// `sqlalchemy_safe=True`) for the values of `eos-pydantic`.
///
/// - a model: `model_dump(mode="json", by_alias=True)`, then encoded again,
/// - an enum member: its value, as it is,
/// - `str`, `int`, `float`, `bool`, `None`: as they are,
/// - a dict: the items whose key is no str starting with `_sa`, key and value encoded,
/// - a list, tuple, set or frozenset: a list of the encoded items,
/// - `bytes`: `bytes.decode()` (UTF-8, strict),
/// - an extension value (`pathlib.Path`, `uuid.UUID`): `str(value)`,
/// - an exception object: `{}` (`vars(exc)`, after `dict(exc)` fails).
///
/// # Errors
///
/// `UnicodeDecodeError` of bytes that are not UTF-8, the serialization error of a model,
/// `RecursionError` beyond [`ENCODER_DEPTH_LIMIT`].
pub fn jsonable_encoder(value: &Value) -> Result<Value, Exception> {
    encode(value, 0)
}

fn encode(value: &Value, depth: usize) -> Result<Value, Exception> {
    if depth > ENCODER_DEPTH_LIMIT {
        return Err(Exception::new(
            "RecursionError",
            "maximum recursion depth exceeded",
        ));
    }
    Ok(match value {
        Value::None | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Str(_) => {
            value.clone()
        }
        Value::Model(_) => {
            let options = DumpOptions {
                by_alias: true,
                ..DumpOptions::default()
            };
            let dumped = model_dump_json_mode(value, &options)
                .map_err(|error| Exception::new(error.class, &error.message))?;
            encode(&dumped, depth + 1)?
        }
        Value::Enum(member) => member.value().clone(),
        Value::Dict(dict) => {
            let mut encoded = Dict::new();
            for (key, item) in dict.iter() {
                if let Value::Str(text) = key
                    && text.starts_with("_sa")
                {
                    continue;
                }
                encoded.insert(encode(key, depth + 1)?, encode(item, depth + 1)?);
            }
            Value::Dict(encoded)
        }
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            Value::List(
                items
                    .iter()
                    .map(|item| encode(item, depth + 1))
                    .collect::<Result<_, _>>()?,
            )
        }
        Value::Bytes(data) => Value::Str(
            eos_time::pystr::decode_utf8(data)
                .map_err(|error| Exception::new("UnicodeDecodeError", &error.message))?,
        ),
        // DATE FIELDS WAITING: jsonable_encoder: datetime/date/time = isoformat(),
        // timedelta = total_seconds() (float); a value of another crate is written as its
        // str() until eos-pydantic-time gives the types. No case records one.
        Value::Ext(_) => Value::Str(value.str()),
        // `dict(exc)` raises, `vars(exc)` is the instance's empty `__dict__`.
        Value::Exception(_) => Value::Dict(Dict::new()),
    })
}

/// `JSONResponse(content)`: `jsonable_encoder` and then `json.dumps` with compact
/// separators, UTF-8 and `allow_nan=False`.
///
/// # Errors
///
/// What `jsonable_encoder` and `json.dumps` raise (`ValueError: Out of range float values
/// are not JSON compliant: nan` for a non-finite float).
pub fn json_response(status: u16, content: &Value) -> Result<Response, Exception> {
    let encoded = jsonable_encoder(content)?;
    let body = problem::render_json(&encoded)?;
    Ok(Response::json_bytes(status, body, &[]))
}

/// The model class an annotation declares at the top (`Model`, `Optional[Model]`).
fn declared_model(annotation: &Type) -> Option<&Arc<ModelClass>> {
    match annotation {
        Type::Model(class) => Some(class),
        Type::Optional(inner) | Type::Annotated(inner, _) => declared_model(inner),
        _ => None,
    }
}

/// The response for a handler's reply, as FastAPI's `get_request_handler` builds it.
///
/// # Errors
///
/// The exception of a failing serialization; `ResponseValidationError` when the content
/// does not validate against the response model (`endpoint` is `"<METHOD> <path>"` of
/// the route for its text).
pub fn render_reply(
    reply: Reply,
    model: &ResponseModel,
    endpoint: &str,
) -> Result<Response, Raised> {
    let content = match reply {
        Reply::Response(response) => return Ok(response),
        Reply::Content(content) => content,
    };
    let mut response = match model {
        ResponseModel::None => json_response(200, &content)?,
        ResponseModel::Model(adapter, annotation) => {
            let validated = match params::validate_field(
                adapter,
                &content,
                &[Value::Str("response".to_owned())],
            ) {
                Ok(value) => value,
                Err(Failure::Errors(errors)) => {
                    let text = RequestValidationError::new(errors, endpoint).text();
                    return Err(Raised::other("ResponseValidationError", &text));
                }
                Err(Failure::Raised(raised)) => return Err(params::raised_error(&raised)),
            };
            // WAITING (eos-pydantic): `TypeAdapter::dump_json` takes no `by_alias`; FastAPI
            // dumps with `by_alias=True`. A model is dumped with `model_dump_json` here,
            // restricted to the fields of the declared model when it is an instance of a
            // subclass (pydantic dumps it by the declared schema; case
            // `http/responses/answer_model`, `subclass`). Models nested in other
            // annotations, and nested instances of subclasses, are dumped by the adapter,
            // which is the same for every response model of EOS whose fields have no
            // serialization alias.
            let text = match &validated {
                Value::Model(instance) => eos_pydantic::serialize::model_dump_json(
                    &validated,
                    &DumpOptions {
                        by_alias: true,
                        include: declared_model(annotation)
                            .filter(|class| !Arc::ptr_eq(class, &instance.class))
                            .map(|class| {
                                Value::Set(
                                    class
                                        .fields
                                        .iter()
                                        .map(|field| Value::Str(field.name.clone()))
                                        .collect(),
                                )
                            }),
                        ..DumpOptions::default()
                    },
                    None,
                ),
                _ => adapter.dump_json(&validated, None),
            }
            .map_err(|error| Raised::other(error.class, &error.message))?;
            Response::new(200, text.into_bytes(), Some("application/json"), &[])
        }
    };
    if !problem::is_body_allowed(response.status) {
        response.body.clear();
    }
    Ok(response)
}
