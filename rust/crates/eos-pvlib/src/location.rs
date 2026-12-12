//! A place on earth and what pvlib derives from it, `pvlib/location.py`.
//!
//! pvlib reads the altitude and the Linke turbidity of a place from two HDF5 files of its
//! `data` folder. This crate has no reader for HDF5: the functions here take the bytes of
//! the grid cell ([`grid_cell`]) as arguments.

use crate::Numeric;
use crate::atmosphere::{self, AirmassModel};
use crate::clearsky::{self, ClearSky};
use crate::irradiance;
use crate::npmath::Element;
use crate::solarposition::{self, SolarPositions};
use crate::times::{self, DatetimeIndex};
use crate::tools::{self, Coordinate, OutOfRange};

/// Returns row and column of a place in `Altitude.h5` and `LinkeTurbidities.h5`, the
/// indexes `pvlib/location.py:lookup_altitude` and
/// `pvlib/clearsky.py:lookup_linke_turbidity` read.
///
/// # Errors
///
/// If latitude or longitude are outside the grid; the latitude is checked first.
pub fn grid_cell(latitude: f64, longitude: f64) -> Result<(usize, usize), OutOfRange> {
    let latitude_index = tools::degrees_to_index(latitude, Coordinate::Latitude)?;
    let longitude_index = tools::degrees_to_index(longitude, Coordinate::Longitude)?;
    Ok((latitude_index, longitude_index))
}

/// Returns `pvlib/location.py:lookup_altitude` for the byte `raw` of `Altitude.h5` at the
/// grid cell of the place: the altitude in m.
#[must_use]
pub fn lookup_altitude(raw: u8) -> f64 {
    // 255 is a special value that means nodata. Fallback to 0 if nodata.
    if raw == 255 {
        return 0.0;
    }
    // Altitude is encoded in 28 meter steps from -450 meters: the bytes 0 to 254 give
    // -450 m to 6662 m (pvlib's comment says 6561 m), 255 is reserved for nodata. The
    // highest byte other than nodata in the data of pvlib 0.16.1 is 250, 6550 m.
    let mut alt = f64::from(raw);
    alt *= 28.0;
    alt -= 450.0;
    alt
}

/// A place on earth, `pvlib/location.py:Location`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Location {
    /// Degrees north of the equator.
    pub latitude: f64,
    /// Degrees east of the prime meridian.
    pub longitude: f64,
    /// Metres above sea level. pvlib looks it up ([`lookup_altitude`]) if it is not given.
    pub altitude: f64,
}

/// Relative and absolute air mass, the columns of `Location.get_airmass`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Airmass {
    /// Air mass at sea level.
    pub airmass_relative: f64,
    /// Air mass at the pressure of the altitude of the place.
    pub airmass_absolute: f64,
}

impl Location {
    /// Returns `Location.get_solarposition`: the sun positions at the times of an index.
    /// Without a pressure in pascal, the one of the altitude counts.
    #[must_use]
    pub fn get_solarposition(
        &self,
        time: &DatetimeIndex,
        pressure: Option<f64>,
        temperature: Numeric<'_>,
    ) -> SolarPositions {
        let pressure = pressure.unwrap_or_else(|| atmosphere::alt2pres(self.altitude));
        solarposition::get_solarposition(
            time,
            self.latitude,
            self.longitude,
            Some(self.altitude),
            Some(pressure),
            temperature,
        )
    }

    /// Returns `Location.get_airmass` with the model `kastenyoung1989` for one apparent
    /// zenith angle of a solar position.
    #[must_use]
    pub fn get_airmass(&self, apparent_zenith: f64) -> Airmass {
        let airmass_relative =
            atmosphere::get_relative_airmass(apparent_zenith, AirmassModel::KastenYoung1989);
        let pressure = atmosphere::alt2pres(self.altitude);
        let airmass_absolute = atmosphere::get_absolute_airmass(airmass_relative, pressure);
        Airmass {
            airmass_relative,
            airmass_absolute,
        }
    }

    /// Returns `Location.get_clearsky` with the model `ineichen` and everything else left
    /// to the function: the clear sky irradiance at the times of an index.
    ///
    /// `linke_turbidity` are the twelve values of `LinkeTurbidities.h5` at the grid cell of
    /// the place.
    #[must_use]
    pub fn get_clearsky(&self, time: &DatetimeIndex, linke_turbidity: &[u8; 12]) -> Vec<ClearSky> {
        let pressure = atmosphere::alt2pres(self.altitude);
        let solar_position = self.get_solarposition(time, Some(pressure), Numeric::Scalar(12.0));
        let length = time.len();
        time.nanoseconds()
            .iter()
            .zip(&solar_position.apparent_zenith)
            .enumerate()
            .map(|(position, (&time, &apparent_zenith))| {
                let dni_extra = irradiance::get_extra_radiation(
                    times::day_of_year(time),
                    irradiance::SOLAR_CONSTANT,
                );
                let turbidity = clearsky::lookup_linke_turbidity(linke_turbidity, time);
                let airmass_absolute = self.get_airmass(apparent_zenith).airmass_absolute;
                clearsky::ineichen(
                    apparent_zenith,
                    airmass_absolute,
                    turbidity,
                    self.altitude,
                    dni_extra,
                    Element { position, length },
                )
            })
            .collect()
    }
}
