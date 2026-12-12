//! The pvlib computations of `prediction/pvforecastakkudoktorlocal.py`.

use eos_numeric::np;

use crate::Numeric;
use crate::inverter;
use crate::irradiance::{self, Irradiance, SkyDiffuseModel};
use crate::location::Location;
use crate::npmath::remainder;
use crate::prediction::fillna0_clip0;
use crate::solarposition::SolarPositions;
use crate::temperature::{self, SapmParameters};
use crate::times::{self, DatetimeIndex, TimeError, Timedelta};
use crate::tracking;
use crate::{iam, pvsystem};

/// The settings of the provider that the PV model of a plane reads
/// (`PVForecastAkkudoktorLocalCommonSettings`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// Ground reflectance of planes that configure none.
    pub albedo: f64,
    /// `transposition_model`: the sky diffuse model.
    pub transposition_model: SkyDiffuseModel,
    /// `apply_iam`: whether the beam is reduced by the ASHRAE incidence angle modifier.
    pub apply_iam: bool,
    /// `temperature_coefficient` of the power in percent per kelvin.
    pub temperature_coefficient: f64,
    /// `inverter_efficiency`, nominal.
    pub inverter_efficiency: f64,
}

/// The configuration of a PV plane that the PV model reads (`PVForecastPlaneSetting`).
/// [`Plane::default`] is the default of the settings class.
#[derive(Debug, Clone, PartialEq)]
pub struct Plane {
    /// Tilt from horizontal in degrees; 30 if it is not configured.
    pub surface_tilt: Option<f64>,
    /// Azimuth clockwise from north in degrees; 180 if it is not configured.
    pub surface_azimuth: Option<f64>,
    /// 0 or none: fixed; 1: horizontal north-south axis; 2: two axes; 3: vertical axis;
    /// 4: horizontal east-west axis; 5: inclined north-south axis.
    pub trackingtype: Option<i64>,
    /// Nominal power in kW. A plane without it produces nothing.
    pub peakpower: Option<f64>,
    /// Elevation of the horizon in degrees at equally spaced azimuths from north.
    pub userhorizon: Option<Vec<f64>>,
    /// Ground reflectance.
    pub albedo: Option<f64>,
    /// `building` for the close mount temperature parameters, anything else is `free`.
    pub mountingplace: Option<String>,
    /// System losses in percent.
    pub loss: Option<f64>,
    /// AC rating of the inverter in W.
    pub inverter_paco: Option<f64>,
}

impl Default for Plane {
    /// Returns the defaults of `PVForecastPlaneSetting`: tilt 30, azimuth 180, albedo
    /// 0.2, mounting place `building`, loss 14, the rest not configured.
    fn default() -> Self {
        Self {
            surface_tilt: Some(30.0),
            surface_azimuth: Some(180.0),
            trackingtype: None,
            peakpower: None,
            userhorizon: None,
            albedo: Some(0.2),
            mountingplace: Some("building".to_owned()),
            loss: Some(14.0),
            inverter_paco: None,
        }
    }
}

/// The columns of the Open-Meteo weather frame that the PV model reads.
#[derive(Debug, Clone, Copy)]
pub struct Weather<'a> {
    /// Global horizontal irradiance in W/m².
    pub shortwave_radiation: &'a [f64],
    /// Diffuse horizontal irradiance in W/m².
    pub diffuse_radiation: &'a [f64],
    /// Direct normal irradiance in W/m².
    pub direct_normal_irradiance: &'a [f64],
    /// Air temperature in degrees Celsius.
    pub temperature_2m: &'a [f64],
    /// Wind speed in m/s.
    pub wind_speed_10m: &'a [f64],
}

/// The sun and atmosphere terms of the times of a forecast.
#[derive(Debug, Clone, PartialEq)]
pub struct Geometry {
    /// `location.get_solarposition(times)`.
    pub solar_position: SolarPositions,
    /// `pvlib.irradiance.get_extra_radiation(times)` in W/m².
    pub dni_extra: Vec<f64>,
    /// `location.get_airmass(times, solar_position)["airmass_relative"]`.
    pub airmass_relative: Vec<f64>,
}

/// Returns solar position, extraterrestrial radiation and relative air mass of a location
/// at the times of an index, as the forecast frames compute them.
#[must_use]
pub fn solar_geometry(time: &DatetimeIndex, location: &Location) -> Geometry {
    let solar_position = location.get_solarposition(time, None, Numeric::Scalar(12.0));
    let dni_extra = time
        .nanoseconds()
        .iter()
        .map(|&time| {
            irradiance::get_extra_radiation(times::day_of_year(time), irradiance::SOLAR_CONSTANT)
        })
        .collect();
    let airmass_relative = solar_position
        .apparent_zenith
        .iter()
        .map(|&zenith| location.get_airmass(zenith).airmass_relative)
        .collect();
    Geometry {
        solar_position,
        dni_extra,
        airmass_relative,
    }
}

/// Returns the geometry of
/// `prediction/pvforecastakkudoktorlocal.py:PVForecastAkkudoktorLocal._forecast_frame` for
/// the index of its weather frame: Open-Meteo stamps an interval mean with the end of the
/// interval, so the sun is taken half an interval earlier. The shift is applied to the
/// whole time stamps, as pandas does, before pvlib converts them to float seconds.
///
/// ```python
/// interval = pd.Timedelta(minutes=settings.resolution_minutes)
/// solar_times = pd.DatetimeIndex(weather.index) - interval / 2
/// solpos_solar = location.get_solarposition(solar_times)
/// dni_extra = pvlib.irradiance.get_extra_radiation(solar_times)
/// airmass = location.get_airmass(solar_times, solar_position=solpos_solar)["airmass_relative"]
/// ```
///
/// # Errors
///
/// If a shifted time does not fit 64 bits of nanoseconds.
pub fn forecast_geometry(
    index: &DatetimeIndex,
    resolution_minutes: i64,
    location: &Location,
) -> Result<Geometry, TimeError> {
    let interval = Timedelta::minutes(resolution_minutes)?;
    let solar_times = index.shifted(interval.halved().negated())?;
    Ok(solar_geometry(&solar_times, location))
}

/// Returns `PVForecastAkkudoktorLocal._horizon_elevation` for one solar azimuth: the
/// elevation of the horizon, interpolated between the entries of `userhorizon`.
///
/// # Panics
///
/// If `userhorizon` is empty; the reference only calls it with entries.
#[must_use]
pub fn horizon_elevation(userhorizon: &[f64], solar_azimuth: f64) -> f64 {
    let count = userhorizon.len();
    #[expect(clippy::cast_precision_loss, reason = "a horizon has few entries")]
    let step = 360.0 / count as f64;
    #[expect(clippy::cast_precision_loss, reason = "a horizon has few entries")]
    let mut azimuths: Vec<f64> = (0..count).map(|entry| entry as f64 * step).collect();
    azimuths.push(360.0);
    let mut horizon = userhorizon.to_vec();
    horizon.push(userhorizon[0]);
    np::interp(remainder(solar_azimuth, 360.0), &azimuths, &horizon)
}

/// Returns `PVForecastAkkudoktorLocal._tracked_orientation`: tilt and azimuth of the
/// surface of a plane at each time, following its tracking type.
///
/// A fixed plane has the same orientation at every time. A tracking type the reference
/// does not know is treated as fixed (the reference logs a warning).
#[must_use]
pub fn tracked_orientation(plane: &Plane, solpos: &SolarPositions) -> (Vec<f64>, Vec<f64>) {
    let count = solpos.len();
    let tilt = plane.surface_tilt.unwrap_or(30.0);
    let azimuth = plane.surface_azimuth.unwrap_or(180.0);
    let fixed = || (vec![tilt; count], vec![azimuth; count]);

    match plane.trackingtype {
        None | Some(0) => fixed(),
        Some(2) => {
            // Two-axis: the plane always faces the sun. Below the horizon the angles are
            // meaningless, so park the plane flat and let the zero irradiance do the rest.
            let tilts = solpos
                .apparent_zenith
                .iter()
                .map(|&zenith| np::clip(zenith, 0.0, 90.0))
                .collect();
            (tilts, solpos.azimuth.clone())
        }
        // Vertical axis: fixed tilt, azimuth follows the sun.
        Some(3) => (vec![tilt; count], solpos.azimuth.clone()),
        Some(tracking @ (1 | 4 | 5)) => {
            // Horizontal N-S (1), horizontal E-W (4), inclined N-S (5).
            let axis_tilt = if tracking == 5 { tilt } else { 0.0 };
            let axis_azimuth = if tracking == 4 { 90.0 } else { 0.0 };
            solpos
                .apparent_zenith
                .iter()
                .zip(&solpos.azimuth)
                .map(|(&zenith, &solar_azimuth)| {
                    let tracker =
                        tracking::singleaxis(zenith, solar_azimuth, axis_tilt, axis_azimuth, 90.0);
                    let fillna = |value: f64, fill: f64| if value.is_nan() { fill } else { value };
                    (
                        fillna(tracker.surface_tilt, axis_tilt),
                        fillna(tracker.surface_azimuth, axis_azimuth),
                    )
                })
                .unzip()
        }
        Some(_) => fixed(),
    }
}

/// The results of [`plane_power_and_poa`], one value per time.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanePower {
    /// DC power in W.
    pub dc_power: Vec<f64>,
    /// AC power in W.
    pub ac_power: Vec<f64>,
    /// Irradiance in the plane of the array in W/m².
    pub poa_global: Vec<f64>,
}

/// Returns `PVForecastAkkudoktorLocal._plane_power_and_poa`: the pvlib chain of one plane
/// (transposition, incidence angle, cell temperature, PVWatts DC and inverter).
///
/// `dni_extra` and `airmass` are the ones of [`Geometry`].
///
/// # Panics
///
/// If the columns do not all have the length of the solar positions.
#[must_use]
pub fn plane_power_and_poa(
    settings: &Settings,
    plane: &Plane,
    weather: &Weather<'_>,
    solpos: &SolarPositions,
    dni_extra: &[f64],
    airmass: &[f64],
) -> PlanePower {
    let count = solpos.len();
    assert!(
        [
            weather.shortwave_radiation,
            weather.diffuse_radiation,
            weather.direct_normal_irradiance,
            weather.temperature_2m,
            weather.wind_speed_10m,
            dni_extra,
            airmass,
        ]
        .iter()
        .all(|column| column.len() == count),
        "every column has one value per time"
    );

    let Some(peakpower_kw) = plane.peakpower else {
        // Plane without peakpower skipped by local pvforecast.
        let zero = vec![0.0; count];
        return PlanePower {
            dc_power: zero.clone(),
            ac_power: zero.clone(),
            poa_global: zero,
        };
    };
    let pdc0 = peakpower_kw * 1000.0;

    let (surface_tilt, surface_azimuth) = tracked_orientation(plane, solpos);
    let albedo = plane.albedo.unwrap_or(settings.albedo);

    let mounting = plane
        .mountingplace
        .as_deref()
        .filter(|name| !name.is_empty())
        .unwrap_or("free");
    let temperature_params: SapmParameters = match mounting {
        "building" => temperature::CLOSE_MOUNT_GLASS_GLASS,
        _ => temperature::OPEN_RACK_GLASS_GLASS,
    };
    // `loss` is the PVGIS-style lump of soiling, mismatch, wiring and ageing.
    let loss = plane.loss.unwrap_or(0.0);
    let eta = settings.inverter_efficiency;
    let userhorizon = plane
        .userhorizon
        .as_deref()
        .filter(|horizon| !horizon.is_empty());

    let mut result = PlanePower {
        dc_power: Vec::with_capacity(count),
        ac_power: Vec::with_capacity(count),
        poa_global: Vec::with_capacity(count),
    };
    for index in 0..count {
        let mut ghi = weather.shortwave_radiation[index];
        let dhi = weather.diffuse_radiation[index];
        let mut dni = weather.direct_normal_irradiance[index];
        let apparent_zenith = solpos.apparent_zenith[index];
        let solar_azimuth = solpos.azimuth[index];

        // Horizon shading kills the beam component; what is left of the global is the
        // diffuse. Do this before transposition so the sky model sees consistent inputs.
        if let Some(userhorizon) = userhorizon {
            let horizon = horizon_elevation(userhorizon, solar_azimuth);
            let shaded = solpos.apparent_elevation[index] < horizon;
            if shaded {
                dni = 0.0;
                ghi = dhi;
            }
        }

        let poa = irradiance::get_total_irradiance(
            surface_tilt[index],
            surface_azimuth[index],
            apparent_zenith,
            solar_azimuth,
            Irradiance { dni, ghi, dhi },
            dni_extra[index],
            airmass[index],
            albedo,
            settings.transposition_model,
        );
        let poa_global = fillna0_clip0(poa.poa_global);
        let poa_direct = fillna0_clip0(poa.poa_direct);
        let poa_diffuse = fillna0_clip0(poa.poa_diffuse);

        let effective_irradiance = if settings.apply_iam {
            let aoi = irradiance::aoi(
                surface_tilt[index],
                surface_azimuth[index],
                apparent_zenith,
                solar_azimuth,
            );
            let iam = iam::ashrae(aoi);
            let iam = if iam.is_nan() { 0.0 } else { iam };
            poa_direct * iam + poa_diffuse
        } else {
            poa_global
        };

        let temp_cell = temperature::sapm_cell(
            poa_global,
            weather.temperature_2m[index],
            weather.wind_speed_10m[index],
            &temperature_params,
        );

        let dc_power = pvsystem::pvwatts_dc(
            effective_irradiance,
            temp_cell,
            pdc0,
            settings.temperature_coefficient / 100.0,
        );
        let dc_power = fillna0_clip0(dc_power * (1.0 - loss / 100.0));

        let ac_power = match plane.inverter_paco {
            // No inverter rating configured: apply efficiency but do not clip.
            None => dc_power * eta,
            Some(paco) => inverter::pvwatts(dc_power, paco / eta, eta),
        };
        let ac_power = fillna0_clip0(ac_power);

        result.dc_power.push(dc_power);
        result.ac_power.push(ac_power);
        result.poa_global.push(poa_global);
    }
    result
}
