//! The pvlib computation of `prediction/pvakkuadaptresponse.py`.

use crate::Numeric;
use crate::solarposition;
use crate::times::{DatetimeIndex, TimeError, Timedelta};

/// The sun positions that `prediction/pvakkuadaptresponse.py:solar_basis` builds its
/// angular basis from.
#[derive(Debug, Clone, PartialEq)]
pub struct BasisAngles {
    /// `solar.azimuth` in degrees.
    pub azimuth: Vec<f64>,
    /// `solar.apparent_elevation` in degrees.
    pub apparent_elevation: Vec<f64>,
}

/// Returns the call of pvlib in `prediction/pvakkuadaptresponse.py:solar_basis`: the
/// position of the sun 7.5 minutes after each time of the index (shifted as whole time
/// stamps), at sea level with the defaults of `pvlib.solarposition.get_solarposition`.
///
/// # Errors
///
/// If a shifted time does not fit 64 bits of nanoseconds.
pub fn solar_basis_angles(
    index: &DatetimeIndex,
    latitude: f64,
    longitude: f64,
) -> Result<BasisAngles, TimeError> {
    let centers = index.shifted(Timedelta::seven_and_a_half_minutes())?;
    let solar = solarposition::get_solarposition(
        &centers,
        latitude,
        longitude,
        None,
        None,
        Numeric::Scalar(12.0),
    );
    Ok(BasisAngles {
        azimuth: solar.azimuth,
        apparent_elevation: solar.apparent_elevation,
    })
}
