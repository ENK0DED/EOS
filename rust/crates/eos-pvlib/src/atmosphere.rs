//! Air pressure, air mass and precipitable water, `pvlib/atmosphere.py`.

use eos_numeric::{np, py};

use crate::npmath::{power_array, radians};

/// Returns `pvlib/atmosphere.py:pres2alt`: the altitude in metres of a pressure in pascal.
///
/// For a negative pressure the Python function returns a complex number, this one NaN.
#[must_use]
pub fn pres2alt(pressure: f64) -> f64 {
    44331.5 - 4946.62 * py::pow(pressure, 0.190_263)
}

/// Returns `pvlib/atmosphere.py:alt2pres`: the pressure in pascal at an altitude in metres.
///
/// Above 44331.514 m the Python function returns a complex number, this one NaN.
#[must_use]
pub fn alt2pres(altitude: f64) -> f64 {
    100.0 * py::pow((44331.514 - altitude) / 11880.516, 1.0 / 0.190_263_2)
}

/// Returns `pvlib/atmosphere.py:get_absolute_airmass`: the relative air mass corrected for
/// a pressure in pascal.
#[must_use]
pub fn get_absolute_airmass(airmass_relative: f64, pressure: f64) -> f64 {
    airmass_relative * pressure / 101_325.0
}

/// The models of [`get_relative_airmass`] that the reference uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AirmassModel {
    /// `kastenyoung1989`, the default of pvlib. Takes the apparent zenith.
    KastenYoung1989,
    /// `kasten1966`, used inside the DISC model. Takes the apparent zenith.
    Kasten1966,
}

/// Returns `pvlib/atmosphere.py:get_relative_airmass` of one zenith angle in degrees.
///
/// NaN for a zenith above 90 degrees.
#[must_use]
pub fn get_relative_airmass(zenith: f64, model: AirmassModel) -> f64 {
    // set zenith values greater than 90 to nans
    let z = if zenith > 90.0 { f64::NAN } else { zenith };
    let zenith_rad = radians(z);
    match model {
        AirmassModel::KastenYoung1989 => {
            1.0 / (zenith_rad.cos() + 0.50572 * power_array(6.07995 + (90.0 - z), -1.6364))
        }
        AirmassModel::Kasten1966 => {
            1.0 / (zenith_rad.cos() + 0.15 * power_array(93.885 - z, -1.253))
        }
    }
}

/// Returns `pvlib/atmosphere.py:gueymard94_pw`: the precipitable water in cm from the air
/// temperature in degrees Celsius and the relative humidity in percent, at least 0.1.
///
/// The value of an array element: `(100 / T) ** 2` is a product.
#[must_use]
pub fn gueymard94_pw(temp_air: f64, relative_humidity: f64) -> f64 {
    let t = temp_air + 273.15; // Convert to Kelvin
    let rh = relative_humidity;

    let theta = t / 273.15;

    // Eq. 1 from Keogh and Blakers
    let pw = 0.1
        * (0.4976 + 1.5265 * theta + (13.6897 * theta - 14.9188 * power_array(theta, 3.0)).exp())
        * (216.7 * rh / (100.0 * t)
            * (22.330
                - 49.140 * (100.0 / t)
                - 10.922 * ((100.0 / t) * (100.0 / t))
                - 0.39015 * t / 100.0)
                .exp());

    np::maximum(pw, 0.1)
}
