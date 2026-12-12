//! What the call sites of pvlib in `src/akkudoktoreos/prediction` compute, from plain
//! inputs to plain outputs.
//!
//! The provider classes themselves (configuration, HTTP, caching, the data frames) are not
//! part of this crate. Each function names the statements it stands for.

pub mod pvakkuadapt;
pub mod pvakkuadaptresponse;
pub mod pvforecastakkudoktorlocal;
pub mod pvforecastpvlib;
pub mod weatherabc;

/// Returns `series.fillna(0.0).clip(lower=0.0)` for one element.
#[must_use]
pub fn fillna0_clip0(value: f64) -> f64 {
    if value.is_nan() || value < 0.0 {
        0.0
    } else {
        value
    }
}
