//! The settings models of Akkudoktor-EOS that belong to no device and no forecast
//! provider, ported by hand on `eos-pydantic` and `eos-coremodel`.
//!
//! Reference: Akkudoktor-EOS on Python 3.13.13 with pydantic 2.14.4. Every function names
//! the Python source it reproduces; `rust/PORTING.md` (section `eos-commonsettings`) lists
//! the rules, the golden case that proves each and what is left out.
//!
//! - [`runtime`][]: what the models read from outside (environment, configuration, log).
//! - [`configabc`][]: `config/configabc.py` without the time windows.
//! - [`emsettings`][]: `core/emsettings.py`.
//! - [`logsettings`][]: `core/logsettings.py` and `core/logabc.py`.
//! - [`utils`][]: `UtilsCommonSettings` of `utils/utils.py`.
//! - [`searchsettings`][]: `optimization/searchsettings.py`.
//! - [`optimization`][]: `optimization/optimization.py` without `OptimizationSolution`.

pub mod configabc;
pub mod emsettings;
pub mod logsettings;
pub mod optimization;
pub mod runtime;
pub mod searchsettings;
pub mod utils;

use eos_pydantic::value::{Dict, Value};

/// `json_schema_extra={"description": ..., "examples": [...]}` (without `examples` where
/// the reference gives none).
pub(crate) fn extra(description: &str, examples: Option<Vec<Value>>) -> Value {
    let mut pairs = vec![("description".to_owned(), Value::from(description))];
    if let Some(examples) = examples {
        pairs.push(("examples".to_owned(), Value::List(examples)));
    }
    Value::Dict(Dict::from_str_pairs(pairs))
}
