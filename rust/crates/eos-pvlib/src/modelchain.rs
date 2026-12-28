//! The model chain of pvlib as the reference configures it, `pvlib/modelchain.py`.
//!
//! `prediction/pvforecastpvlib.py` builds `ModelChain(system, location,
//! aoi_model="physical")` for a system with one array on a fixed mount, a module of the CEC
//! database, an inverter with Sandia parameters and the SAPM temperature model. pvlib
//! infers the remaining models from that; [`run_model`] is the chain that results:
//!
//! | step | model |
//! |---|---|
//! | solar position | `nrel_numpy` with the air temperature of the weather |
//! | air mass | `kastenyoung1989` |
//! | transposition | `haydavies` |
//! | incidence angle | `physical` |
//! | spectrum | none: the reference passes no `spectral_model`, and pvlib takes `None` as `no_spectral_loss` |
//! | cell temperature | `sapm` |
//! | DC | `cec`: `calcparams_cec` and the single diode equation |
//! | DC ohmic losses, other losses | none |
//! | AC | `sandia` |

use crate::Numeric;
use crate::iam;
use crate::inverter::{self, SandiaInverter};
use crate::irradiance::{self, Irradiance, PoaComponents, SkyDiffuseModel};
use crate::location::{Airmass, Location};
use crate::pvsystem::{self, CecModule};
use crate::singlediode::{DiodeParameters, IvPoints};
use crate::solarposition::SolarPositions;
use crate::temperature::{self, SapmParameters};
use crate::times::{self, DatetimeIndex};

/// The system of the model chain: `PVSystem` with one array on a fixed mount.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PvSystem {
    /// Tilt of the modules from horizontal in degrees.
    pub surface_tilt: f64,
    /// Azimuth of the modules in degrees clockwise from north.
    pub surface_azimuth: f64,
    /// The single diode parameters of the module.
    pub module: CecModule,
    /// The Sandia parameters of the inverter.
    pub inverter: SandiaInverter,
    /// The parameters of the SAPM temperature model.
    pub temperature: SapmParameters,
    /// Modules in series of a string.
    pub modules_per_string: f64,
    /// Strings in parallel at the inverter.
    pub strings_per_inverter: f64,
}

/// The columns of the weather frame that the model chain reads, one value per time.
///
/// The weather frame itself, which the provider builds and `ModelChain.run_model` checks,
/// is not ported: the provider port will build it. With the frame, the reference
/// (pvlib 0.16.2, pandas 3.1.2) gives these outcomes, which this struct cannot express:
///
/// - a wind speed of NaN gives DC and AC power 0 at that time, as `wind_speed` with NaN
///   does here; a frame without the column is the same as wind speed 0;
/// - a frame without `ghi` raises `KeyError: "['ghi'] not in index"`;
/// - a temperature that pandas cannot cast to float, such as the text `q`, raises
///   `ValueError: could not convert string to float: 'q'`;
/// - the reference appends the column `albedo` with one value.
#[derive(Debug, Clone, Copy)]
pub struct Weather<'a> {
    /// The index of the frame.
    pub index: &'a DatetimeIndex,
    /// Global horizontal irradiance in W/m².
    pub ghi: &'a [f64],
    /// Direct normal irradiance in W/m².
    pub dni: &'a [f64],
    /// Diffuse horizontal irradiance in W/m².
    pub dhi: &'a [f64],
    /// Air temperature in degrees Celsius.
    pub temp_air: &'a [f64],
    /// Wind speed in m/s; without the column pvlib takes 0.
    pub wind_speed: Option<&'a [f64]>,
    /// Ground reflectance, the column `albedo` that the reference fills with one value.
    pub albedo: f64,
}

/// The results of the model chain, `ModelChain.results`: one entry per time.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelChainResults {
    /// `results.solar_position`.
    pub solar_position: SolarPositions,
    /// `results.airmass`.
    pub airmass: Vec<Airmass>,
    /// `results.aoi`: angle of incidence in degrees.
    pub aoi: Vec<f64>,
    /// `results.total_irrad`: irradiance in the plane of the array.
    pub total_irrad: Vec<PoaComponents>,
    /// `results.aoi_modifier`.
    pub aoi_modifier: Vec<f64>,
    /// `results.effective_irradiance` in W/m².
    pub effective_irradiance: Vec<f64>,
    /// `results.cell_temperature` in degrees Celsius.
    pub cell_temperature: Vec<f64>,
    /// `results.diode_params`.
    pub diode_params: Vec<DiodeParameters>,
    /// `results.dc`: the points of the IV curve of the array, NaN replaced by 0.
    pub dc: Vec<IvPoints>,
    /// `results.ac`: AC power in W.
    pub ac: Vec<f64>,
}

/// Returns `value.fillna(0)` for one element.
fn fillna0(value: f64) -> f64 {
    if value.is_nan() { 0.0 } else { value }
}

/// Returns `ModelChain(system, location, aoi_model="physical").run_model(weather).results`
/// for the systems of the reference (see the module documentation).
///
/// # Panics
///
/// If the columns of the weather do not have the length of its times.
#[must_use]
pub fn run_model(
    system: &PvSystem,
    location: &Location,
    weather: &Weather<'_>,
) -> ModelChainResults {
    let count = weather.index.len();
    assert!(
        [weather.ghi, weather.dni, weather.dhi, weather.temp_air]
            .iter()
            .chain(weather.wind_speed.iter())
            .all(|column| column.len() == count),
        "every column of the weather has one value per time"
    );

    // ModelChain._prep_inputs_solar_pos: the pressure is the one of the altitude.
    let solar_position =
        location.get_solarposition(weather.index, None, Numeric::Array(weather.temp_air));

    let mut results = ModelChainResults {
        solar_position,
        airmass: Vec::with_capacity(count),
        aoi: Vec::with_capacity(count),
        total_irrad: Vec::with_capacity(count),
        aoi_modifier: Vec::with_capacity(count),
        effective_irradiance: Vec::with_capacity(count),
        cell_temperature: Vec::with_capacity(count),
        diode_params: Vec::with_capacity(count),
        dc: Vec::with_capacity(count),
        ac: Vec::with_capacity(count),
    };

    for index in 0..count {
        let apparent_zenith = results.solar_position.apparent_zenith[index];
        let azimuth = results.solar_position.azimuth[index];

        // ModelChain._prep_inputs_airmass
        let airmass = location.get_airmass(apparent_zenith);

        // ModelChain._prep_inputs_fixed
        let aoi = irradiance::aoi(
            system.surface_tilt,
            system.surface_azimuth,
            apparent_zenith,
            azimuth,
        );

        // Array.get_irradiance: the extraterrestrial radiation of the day of the index.
        let dni_extra = irradiance::get_extra_radiation(
            times::day_of_year(weather.index.nanoseconds()[index]),
            irradiance::SOLAR_CONSTANT,
        );
        let total_irrad = irradiance::get_total_irradiance(
            system.surface_tilt,
            system.surface_azimuth,
            apparent_zenith,
            azimuth,
            Irradiance {
                dni: weather.dni[index],
                ghi: weather.ghi[index],
                dhi: weather.dhi[index],
            },
            dni_extra,
            airmass.airmass_relative,
            weather.albedo,
            SkyDiffuseModel::HayDavies,
        );

        // ModelChain.physical_aoi_loss, no_spectral_loss, effective_irradiance_model
        let aoi_modifier = iam::physical(aoi);
        let spectral_modifier = 1.0;
        let fd = 1.0;
        let effective_irradiance = spectral_modifier
            * (total_irrad.poa_direct * aoi_modifier + fd * total_irrad.poa_diffuse);

        // ModelChain.sapm_temp
        let wind_speed = weather.wind_speed.map_or(0.0, |column| column[index]);
        let cell_temperature = temperature::sapm_cell(
            total_irrad.poa_global,
            weather.temp_air[index],
            wind_speed,
            &system.temperature,
        );

        // ModelChain.cec
        let diode_params =
            pvsystem::calcparams_cec(effective_irradiance, cell_temperature, &system.module);
        let dc = pvsystem::singlediode(&diode_params);
        let dc = pvsystem::scale_voltage_current_power(
            &dc,
            system.modules_per_string,
            system.strings_per_inverter,
        );
        let dc = IvPoints {
            i_sc: fillna0(dc.i_sc),
            v_oc: fillna0(dc.v_oc),
            i_mp: fillna0(dc.i_mp),
            v_mp: fillna0(dc.v_mp),
            p_mp: fillna0(dc.p_mp),
            i_x: fillna0(dc.i_x),
            i_xx: fillna0(dc.i_xx),
        };

        // ModelChain.sandia_inverter
        let ac = inverter::sandia(dc.v_mp, dc.p_mp, &system.inverter);

        results.airmass.push(airmass);
        results.aoi.push(aoi);
        results.total_irrad.push(total_irrad);
        results.aoi_modifier.push(aoi_modifier);
        results.effective_irradiance.push(effective_irradiance);
        results.cell_temperature.push(cell_temperature);
        results.diode_params.push(diode_params);
        results.dc.push(dc);
        results.ac.push(ac);
    }
    results
}
