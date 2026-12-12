//! The pvlib computation of `prediction/pvakkuadaptresponse.py`.

use crate::Numeric;
use crate::solarposition;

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
/// position of the sun 7.5 minutes after each time of the index (seconds since 1970 UTC),
/// at sea level with the defaults of `pvlib.solarposition.get_solarposition`.
#[must_use]
pub fn solar_basis_angles(index: &[f64], latitude: f64, longitude: f64) -> BasisAngles {
    let centers: Vec<f64> = index.iter().map(|time| time + 450.0).collect();
    let solar = solarposition::get_solarposition(
        &centers,
        latitude,
        longitude,
        None,
        None,
        Numeric::Scalar(12.0),
    );
    BasisAngles {
        azimuth: solar.azimuth,
        apparent_elevation: solar.apparent_elevation,
    }
}
