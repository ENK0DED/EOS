//! The pvlib computations of `prediction/pvakkuadapt.py`.

use crate::clearsky::ClearSky;
use crate::location::Location;
use crate::prediction::pvforecastakkudoktorlocal::{Geometry, solar_geometry};
use crate::times::{DatetimeIndex, TimeError, Timedelta};

/// The altitude `_physical_frames` takes when Open-Meteo reports none.
pub const DEFAULT_ALTITUDE: f64 = 200.0;

/// Returns the geometry and the clear sky irradiance that
/// `prediction/pvakkuadapt.py:PVForecastAkkudoktorAdapt._physical_frames` computes with
/// pvlib for the index of its weather frame: everything belongs to the time 7.5 minutes
/// before a time of the index, shifted as whole time stamps.
///
/// ```python
/// times = pd.DatetimeIndex(weather.index) - pd.Timedelta(minutes=7.5)
/// solar_native = location.get_solarposition(times)
/// extra = pvlib.irradiance.get_extra_radiation(times)
/// airmass = location.get_airmass(times, solar_position=solar_native).airmass_relative
/// clearsky = location.get_clearsky(times)
/// ```
///
/// `linke_turbidity` are the values of pvlib's `LinkeTurbidities.h5` at the grid cell of
/// the location.
///
/// # Errors
///
/// If a shifted time does not fit 64 bits of nanoseconds.
pub fn physical_geometry(
    index: &DatetimeIndex,
    location: &Location,
    linke_turbidity: &[u8; 12],
) -> Result<(Geometry, Vec<ClearSky>), TimeError> {
    let times = index.shifted(Timedelta::seven_and_a_half_minutes().negated())?;
    let geometry = solar_geometry(&times, location);
    let clearsky = location.get_clearsky(&times, linke_turbidity);
    Ok((geometry, clearsky))
}
