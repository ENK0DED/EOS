//! The pvlib computations of `prediction/weatherabc.py`.

use crate::Numeric;
use crate::atmosphere;
use crate::irradiance;
use crate::location::{self, Location};
use crate::npmath::radians;
use crate::times::{self, DatetimeIndex};
use crate::tools::OutOfRange;

/// The estimated irradiance, the three lists of
/// `WeatherProvider.estimate_irradiance_from_cloud_cover`.
#[derive(Debug, Clone, PartialEq)]
pub struct EstimatedIrradiance {
    /// Global horizontal irradiance in W/m².
    pub ghi: Vec<f64>,
    /// Direct normal irradiance in W/m².
    pub dni: Vec<f64>,
    /// Diffuse horizontal irradiance in W/m².
    pub dhi: Vec<f64>,
}

/// Returns `prediction/weatherabc.py:WeatherProvider.estimate_irradiance_from_cloud_cover`:
/// irradiance from the cloud cover in percent at the times of its index.
///
/// The clear sky irradiance of the Ineichen model is scaled by the cloud cover, of which
/// `offset` percent stay under a closed cover; the DISC model splits it into beam and
/// diffuse.
///
/// `altitude_raw` and `linke_turbidity` are the values of pvlib's `Altitude.h5` and
/// `LinkeTurbidities.h5` at [`location::grid_cell`] of the place.
///
/// # Errors
///
/// If the place is outside the grids of pvlib.
///
/// # Panics
///
/// If there is not one cloud cover per time.
pub fn estimate_irradiance_from_cloud_cover(
    lat: f64,
    lon: f64,
    index: &DatetimeIndex,
    cloud_cover: &[f64],
    offset: f64,
    altitude_raw: u8,
    linke_turbidity: &[u8; 12],
) -> Result<EstimatedIrradiance, OutOfRange> {
    assert!(index.len() == cloud_cover.len(), "one cloud cover per time");
    // Adjust offset percentage to scaling factor
    let offset_fraction = offset / 100.0;

    // Create a location object
    location::grid_cell(lat, lon)?;
    let location = Location {
        latitude: lat,
        longitude: lon,
        altitude: location::lookup_altitude(altitude_raw),
    };

    // Get solar position and clear-sky GHI using the Ineichen model
    let solpos = location.get_solarposition(index, None, Numeric::Scalar(12.0));
    let clear_sky = location.get_clearsky(index, linke_turbidity);

    let count = index.len();
    let mut estimate = EstimatedIrradiance {
        ghi: Vec::with_capacity(count),
        dni: Vec::with_capacity(count),
        dhi: Vec::with_capacity(count),
    };
    for position in 0..count {
        // Convert cloud cover percentage to a scaling factor
        let cloud_cover_fraction = cloud_cover[position] / 100.0;

        // Calculate adjusted GHI with proportional offset adjustment
        let adjusted_ghi = clear_sky[position].ghi
            * (offset_fraction + (1.0 - offset_fraction) * (1.0 - cloud_cover_fraction));
        let adjusted_ghi = if adjusted_ghi.is_nan() {
            0.0
        } else {
            adjusted_ghi
        };

        // Apply DISC model to estimate Direct Normal Irradiance (DNI) from adjusted GHI
        let zenith = solpos.zenith[position];
        let disc_output = irradiance::disc(
            adjusted_ghi,
            zenith,
            times::day_of_year(index.nanoseconds()[position]),
            101_325.0,
        );
        let adjusted_dni = if disc_output.dni.is_nan() {
            0.0
        } else {
            disc_output.dni
        };

        // Calculate Diffuse Horizontal Irradiance (DHI) as DHI = GHI - DNI * cos(zenith)
        let zenith_rad = radians(zenith);
        let adjusted_dhi = adjusted_ghi - adjusted_dni * zenith_rad.cos();
        let adjusted_dhi = if adjusted_dhi.is_nan() {
            0.0
        } else {
            adjusted_dhi
        };

        estimate.ghi.push(adjusted_ghi);
        estimate.dni.push(adjusted_dni);
        estimate.dhi.push(adjusted_dhi);
    }
    Ok(estimate)
}

/// Returns `prediction/weatherabc.py:WeatherProvider.estimate_preciptable_water` for one
/// element: the precipitable water in cm from air temperature in degrees Celsius and
/// relative humidity in percent.
///
/// `prediction/weatherbrightsky.py` and `prediction/weatheropenmeteo.py` call the same
/// function of pvlib on their arrays.
#[must_use]
pub fn estimate_preciptable_water(temperature: f64, relative_humidity: f64) -> f64 {
    atmosphere::gueymard94_pw(temperature, relative_humidity)
}
