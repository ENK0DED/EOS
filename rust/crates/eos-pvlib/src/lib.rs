//! The pvlib functions that EOS uses for PV and weather predictions, ported by hand.
//!
//! The Python reference computes PV forecasts and irradiance values with pvlib 0.16.2.
//! This crate ports the code paths the reference takes, one Rust module per pvlib module,
//! and on top of them the computations of the EOS call sites.
//!
//! pandas is not ported: functions take times as a [`times::DatetimeIndex`] (whole
//! nanoseconds since 1970 UTC and the unit of the pandas index) and values as plain
//! slices, one element per time step. Most pvlib functions work element by element;
//! those are ported as functions of one element.

pub mod atmosphere;
pub mod chandrupatla;
pub mod clearsky;
mod decimal;
pub mod iam;
pub mod inverter;
pub mod irradiance;
pub mod ivtools;
pub mod location;
pub mod modelchain;
pub mod npmath;
pub mod prediction;
pub mod pvsystem;
pub mod pystr;
pub mod sam;
pub mod singlediode;
pub mod solarposition;
pub mod spa;
pub mod temperature;
pub mod times;
pub mod tools;
pub mod tracking;

/// An argument that pvlib accepts as one number for all times or as one number per time
/// (a tilt of a fixed or a tracked plane, a temperature, an albedo).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Numeric<'a> {
    /// The same value at every time.
    Scalar(f64),
    /// One value per time.
    Array(&'a [f64]),
}

impl Numeric<'_> {
    /// Returns the value at a time step.
    ///
    /// # Panics
    ///
    /// If an array is shorter than the index.
    #[must_use]
    pub fn at(&self, index: usize) -> f64 {
        match self {
            Self::Scalar(value) => *value,
            Self::Array(values) => values[index],
        }
    }
}

impl From<f64> for Numeric<'_> {
    fn from(value: f64) -> Self {
        Self::Scalar(value)
    }
}

impl<'a> From<&'a [f64]> for Numeric<'a> {
    fn from(values: &'a [f64]) -> Self {
        Self::Array(values)
    }
}

impl<'a> From<&'a Vec<f64>> for Numeric<'a> {
    fn from(values: &'a Vec<f64>) -> Self {
        Self::Array(values)
    }
}
