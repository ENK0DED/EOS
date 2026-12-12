//! Solar position of a location over time, `pvlib/solarposition.py`.

use crate::Numeric;
use crate::atmosphere;
use crate::spa;

/// The columns of the frame `pvlib/solarposition.py:spa_python` returns, one element per
/// time, all in degrees but the equation of time (minutes).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SolarPositions {
    /// Zenith angle with refraction.
    pub apparent_zenith: Vec<f64>,
    /// Zenith angle without refraction.
    pub zenith: Vec<f64>,
    /// Elevation with refraction.
    pub apparent_elevation: Vec<f64>,
    /// Elevation without refraction.
    pub elevation: Vec<f64>,
    /// Azimuth clockwise from north.
    pub azimuth: Vec<f64>,
    /// Equation of time in minutes.
    pub equation_of_time: Vec<f64>,
}

impl SolarPositions {
    /// Returns the number of times.
    #[must_use]
    pub fn len(&self) -> usize {
        self.zenith.len()
    }

    /// Returns whether there is no time.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.zenith.is_empty()
    }
}

/// The default of `delta_t` of `pvlib/solarposition.py:spa_python`, seconds.
pub const DELTA_T: f64 = 67.0;

/// The default of `atmos_refract` of `pvlib/solarposition.py:spa_python`, degrees.
pub const ATMOS_REFRACT: f64 = 0.5667;

/// Returns `pvlib/solarposition.py:spa_python` with `how="numpy"` and the default
/// `delta_t` and `atmos_refract`.
///
/// `unixtime` holds the times in seconds since 1970 UTC, which is what the reference makes
/// of its index: its number of ticks divided by the ticks of a second, as floats.
/// `pressure` is in pascal, `temperature` in degrees Celsius.
#[must_use]
pub fn spa_python(
    unixtime: &[f64],
    latitude: f64,
    longitude: f64,
    altitude: f64,
    pressure: f64,
    temperature: Numeric<'_>,
) -> SolarPositions {
    let observer = spa::Observer {
        latitude,
        longitude,
        elevation: altitude,
        // pressure must be in millibars for calculation
        pressure: pressure / 100.0,
        delta_t: DELTA_T,
        atmos_refract: ATMOS_REFRACT,
    };
    let mut result = SolarPositions::default();
    for (index, &time) in unixtime.iter().enumerate() {
        let position = spa::solar_position(time, &observer, temperature.at(index));
        result.apparent_zenith.push(position.apparent_zenith);
        result.zenith.push(position.zenith);
        result.apparent_elevation.push(position.apparent_elevation);
        result.elevation.push(position.elevation);
        result.azimuth.push(position.azimuth);
        result.equation_of_time.push(position.equation_of_time);
    }
    result
}

/// Returns `pvlib/solarposition.py:get_solarposition` with the default method
/// `nrel_numpy`.
///
/// Without altitude and pressure the location is at sea level with 101325 Pa; with one of
/// them the other one follows from it.
#[must_use]
pub fn get_solarposition(
    unixtime: &[f64],
    latitude: f64,
    longitude: f64,
    altitude: Option<f64>,
    pressure: Option<f64>,
    temperature: Numeric<'_>,
) -> SolarPositions {
    let (altitude, pressure) = match (altitude, pressure) {
        (None, None) => (0.0, 101_325.0),
        (None, Some(pressure)) => (atmosphere::pres2alt(pressure), pressure),
        (Some(altitude), None) => (altitude, atmosphere::alt2pres(altitude)),
        (Some(altitude), Some(pressure)) => (altitude, pressure),
    };
    spa_python(
        unixtime,
        latitude,
        longitude,
        altitude,
        pressure,
        temperature,
    )
}

/// Returns `pvlib/solarposition.py:_calculate_simple_day_angle` in radians.
#[must_use]
pub fn calculate_simple_day_angle(dayofyear: f64, offset: f64) -> f64 {
    (2.0 * std::f64::consts::PI / 365.0) * (dayofyear - offset)
}
