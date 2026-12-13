//! The time windows of `akkudoktoreos.config.configabc` (lines 83 to 1280) as pydantic
//! models, on `eos-pydantic` and `eos-pydantic-time`.
//!
//! [`configabc`] declares `TimeWindow`, `ValueTimeWindow`, the generic
//! `TimeWindowSequence`, `TimeWindowSequence[ValueTimeWindow]`, `ValueTimeWindowSequence`
//! and `CycleTimeWindowSequence` with every field, validator and serializer of the
//! reference, so that validation, errors, dumps, assignment, copies and equality are
//! pydantic's. The methods convert a model instance into the plain types of
//! `eos-timewindow` and call the logic there, which is not ported a second time.

pub mod configabc;

pub use configabc::{Models, models};
