//! pydantic's validation, errors and serialization of the models of EOS, ported by hand.
//!
//! Reference: pydantic 2.14.4 and pydantic-core 2.50.5 (both MIT, see `NOTICE`), with
//! annotated-types 0.8.0, on Python 3.13.13. The crate reproduces, for the features the
//! models of EOS use, what `model_validate`, `model_validate_json`, assignment, `model_dump`
//! and `model_dump_json` return and raise, bit for bit and message for message. The logic is
//! ported from the Rust and Python sources of both packages; nothing links them.
//!
//! - [`value`]: the Python objects a model receives and returns.
//! - [`schema`]: declaring a model class as Python writes it, and the core schema pydantic
//!   generates from it.
//! - [`validate`]: the validators of pydantic-core.
//! - [`model`]: `model_validate`, assignment, `model_construct`, `model_copy`, `repr`.
//! - [`adapter`]: `TypeAdapter` of an annotation that is not a model class.
//! - [`errors`]: `ValidationError` and its `errors()`, `str()` and `json()`.
//! - [`serialize`]: `model_dump`, `model_dump_json` and `to_jsonable_python`.
//! - [`json`]: pydantic's JSON reader (jiter) and serde_json's writer.
//! - [`ext`]: `pathlib.Path` and `uuid.UUID` through the extension point.
//! - [`uuid`]: the UUID parser of the `uuid` crate that pydantic-core uses.

pub mod adapter;
pub mod errors;
pub mod ext;
pub mod json;
pub mod model;
pub mod schema;
pub mod serialize;
pub mod stack;
pub mod uuid;
pub mod validate;
pub mod value;
