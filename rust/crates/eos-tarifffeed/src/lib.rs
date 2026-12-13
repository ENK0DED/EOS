//! The feed-in tariff and electricity fee providers of EOS (`prediction/feedintariff*.py`,
//! `prediction/elecfee*.py`) with plain Rust types.
//!
//! - [`records`]: `FeedInTariffDataRecord` and `ElecFeeDataRecord`;
//! - [`elecfee`]: `elecfeeabc.py`, `elecfee.py` and `ElecFeeFixed`;
//! - [`feedintariff`]: `feedintariffabc.py`, `feedintariff.py` and `FeedInTariffFixed`;
//! - [`dvhubonline`], [`akkudoktor`], [`tibber`], [`energycharts`]: the providers that
//!   ask a service;
//! - [`answers`]: the answers of the services as the providers validate them;
//! - [`common`], [`store`]: what the providers share.
//!
//! Providers update raw and fee-inclusive records in place. The caller supplies the
//! active fee sequence (if any), the provider state and the request transport.
// WAITING (eos-prediction): wrap requests in cache_request with each provider's config paths.

pub mod akkudoktor;
pub mod answers;
pub mod common;
pub mod dvhubonline;
pub mod elecfee;
pub mod energycharts;
pub mod feedintariff;
mod forecast;
pub mod records;
pub mod store;
pub mod tibber;

pub use common::Result;

/// The class and the text of an error of `eos-timewindow`.
#[must_use]
pub fn timewindow_error(error: &eos_timewindow::error::Error) -> eos_data::DataError {
    use eos_numeric::PyException as _;
    eos_data::DataError::new(error.class_name(), error.to_string())
}
