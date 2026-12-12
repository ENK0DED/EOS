//! The pvlib computations of `prediction/pvforecastpvlib.py`.

use eos_numeric::py;

use crate::Numeric;
use crate::inverter::SandiaInverter;
use crate::location::{self, Location};
use crate::modelchain::{self, ModelChainResults, PvSystem, Weather};
use crate::prediction::py_repr;
use crate::pvsystem::CecModule;
use crate::sam::{SamDatabase, SamError, SamModel};
use crate::solarposition;
use crate::temperature;
use crate::times::DatetimeIndex;
use crate::tools::OutOfRange;

/// The kind of device a database holds, `DeviceType` of the reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceType {
    /// A PV module: its power is `STC`.
    Module,
    /// An inverter: its power is `Paco`.
    Inverter,
}

/// Returns `prediction/pvforecastpvlib.py:_update_cec_database` for one kind of device:
/// the database the reference stores in its data folder, built the way of EMHASS.
///
/// - `sam` is the current library of SAM (`data/cec_modules.csv` or
///   `data/cec_inverters.csv`); of products with the same name the first one counts,
/// - `pvlib` is the library bundled with pvlib (`retrieve_sam("CECMod")` or
///   `retrieve_sam("cecinverter")`), from which the products come that SAM dropped,
/// - `emhass` holds the products EMHASS added (`data/emhass_modules.csv` or
///   `data/emhass_inverters.csv`).
///
/// # Errors
///
/// If a file cannot be read as a SAM library.
pub fn update_cec_database(sam: &str, pvlib: &str, emhass: &str) -> Result<SamDatabase, SamError> {
    let cec_old = SamDatabase::parse(pvlib)?;
    let cec = SamDatabase::parse(sam)?.without_duplicated_names();
    let cec_emhass = SamDatabase::parse(emhass)?;
    let (cec, _copied_old) = cec.with_missing_from(&cec_old);
    let (cec, _copied_emhass) = cec.with_missing_from(&cec_emhass);
    Ok(cec)
}

/// Returns `PVForecastPVLib._get_model_power`: the power rating of a product in W.
#[must_use]
pub fn get_model_power(params: &SamModel<'_>, device_type: DeviceType) -> Option<f64> {
    let number = |parameter: &str| {
        params
            .get(parameter)
            .map(|value| value.number().unwrap_or(f64::NAN))
    };
    match device_type {
        DeviceType::Module => {
            if let Some(stc) = number("STC") {
                return Some(stc);
            }
            match (number("I_mp_ref"), number("V_mp_ref")) {
                (Some(current), Some(voltage)) => Some(current * voltage),
                _ => None,
            }
        }
        DeviceType::Inverter => number("Paco").or_else(|| number("Pdco")),
    }
}

/// Returns `PVForecastPVLib._find_closest_model`: the first product whose power rating is
/// closest to `target_power`, `None` if no product has a rating to compare with.
#[must_use]
pub fn find_closest_model(
    target_power: f64,
    database: &SamDatabase,
    device_type: DeviceType,
) -> Option<SamModel<'_>> {
    let mut closest_model = None;
    let mut min_diff = f64::INFINITY;
    for params in database.models() {
        if let Some(power) = get_model_power(&params, device_type) {
            let diff = (power - target_power).abs();
            if diff < min_diff {
                min_diff = diff;
                closest_model = Some(params);
            }
        }
    }
    closest_model
}

/// How a plane names its module or inverter: `module_model` and `inverter_model`.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelSpec {
    /// A string: the name of a product, or a power rating as text.
    Name(String),
    /// An int or a float: a power rating in W.
    Power(f64),
}

/// Returns `float(text)` of Python for the texts a power rating is written as: blanks
/// around, underscores between digits, `inf` and `nan`.
fn py_float(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    let characters: Vec<char> = trimmed.chars().collect();
    let mut plain = String::with_capacity(trimmed.len());
    for (position, &character) in characters.iter().enumerate() {
        if character == '_' {
            let digit_before = position > 0 && characters[position - 1].is_ascii_digit();
            let digit_after = characters
                .get(position + 1)
                .is_some_and(char::is_ascii_digit);
            if !(digit_before && digit_after) {
                return None;
            }
        } else {
            plain.push(character);
        }
    }
    plain.parse().ok()
}

/// The `KeyError` of `database[model_spec]` for a name the database does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownModel(pub String);

impl std::fmt::Display for UnknownModel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&py_repr(&self.0))
    }
}

impl std::error::Error for UnknownModel {}

/// Returns `PVForecastPVLib._get_model`: a product by name, or the one closest to a power
/// rating given as a number or as the text of a number.
///
/// # Errors
///
/// For a text that is neither a name of the database nor a number.
pub fn get_model<'a>(
    model_spec: &ModelSpec,
    database: &'a SamDatabase,
    device_type: DeviceType,
) -> Result<Option<SamModel<'a>>, UnknownModel> {
    match model_spec {
        // If it's a string, try to find it by name
        ModelSpec::Name(name) => {
            if let Some(model) = database.get(name) {
                return Ok(Some(model));
            }
            // If not found by name, check if it is a number string (e.g., "300")
            match py_float(name) {
                Some(target_power) => Ok(find_closest_model(target_power, database, device_type)),
                // Not a number, fallback to original behavior (raises KeyError)
                None => Err(UnknownModel(name.clone())),
            }
        }
        // If it's a number (int or float), find closest by power
        ModelSpec::Power(power) => Ok(find_closest_model(*power, database, device_type)),
    }
}

/// The configuration of a PV plane that the provider reads (`PVForecastPlaneSetting`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plane {
    /// Tilt from horizontal in degrees.
    pub surface_tilt: Option<f64>,
    /// Azimuth clockwise from north in degrees.
    pub surface_azimuth: Option<f64>,
    /// The module: a name of the database or a power rating.
    pub module_model: Option<ModelSpec>,
    /// The inverter: a name of the database or a power rating.
    pub inverter_model: Option<ModelSpec>,
    /// Modules in series of a string.
    pub modules_per_string: Option<i64>,
    /// Strings in parallel at the inverter.
    pub strings_per_inverter: Option<i64>,
    /// `building`, `free` or none (free), in any case.
    pub mountingplace: Option<String>,
    /// Ground reflectance; 0.2 if it is not configured.
    pub albedo: Option<f64>,
    /// System losses in percent.
    pub loss: Option<f64>,
    /// AC rating in W of the inverter the plane feeds. Planes with the same rating share
    /// one inverter.
    pub inverter_paco: Option<f64>,
}

/// The errors of [`calculate_pvlib_power`]. `Display` is the message of the Python
/// exception; all are `ValueError` except [`PvlibPowerError::UnknownModel`], a `KeyError`.
#[derive(Debug, Clone, PartialEq)]
pub enum PvlibPowerError {
    /// A column of the weather holds NaN. The columns in the order of the check.
    NanWeather(Vec<&'static str>),
    /// The location is outside the altitude grid of pvlib.
    Location(OutOfRange),
    /// A plane misses a setting.
    NotConfigured {
        /// Index of the plane.
        plane: usize,
        /// Name of the setting.
        setting: &'static str,
    },
    /// A plane names a mounting place that is neither `building` nor `free`.
    Mountingplace {
        /// Index of the plane.
        plane: usize,
        /// The configured value.
        value: String,
    },
    /// A module or inverter name that the database does not hold (`KeyError`).
    UnknownModel(UnknownModel),
    /// No module has a power rating to compare a number with, so pvlib has no module
    /// parameters to infer the DC model from.
    NoDcModel,
    /// No inverter has a power rating to compare a number with, so pvlib has no inverter
    /// parameters to infer the AC model from.
    NoAcModel,
}

impl PvlibPowerError {
    /// Returns the name of the Python exception class.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::UnknownModel(_) => "KeyError",
            _ => "ValueError",
        }
    }
}

impl std::fmt::Display for PvlibPowerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NanWeather(columns) => {
                let names: Vec<String> = columns.iter().map(|name| py_repr(name)).collect();
                write!(
                    formatter,
                    "PV weather contains NaN values: [{}]",
                    names.join(", ")
                )
            }
            Self::Location(error) => error.fmt(formatter),
            Self::NotConfigured { plane, setting } => {
                write!(formatter, "Plane {plane}: {setting} must be configured.")
            }
            Self::Mountingplace { plane, value } => {
                write!(formatter, "Plane {plane}: mountingplace '{value}' invalid.")
            }
            Self::UnknownModel(error) => error.fmt(formatter),
            Self::NoDcModel => formatter.write_str(
                "Could not infer DC model from the module_parameters attributes of \
                 system.arrays. Check the module_parameters attributes or explicitly set \
                 the model with the dc_model keyword argument.",
            ),
            Self::NoAcModel => formatter.write_str(
                "could not infer AC model from system.inverter_parameters. Check \
                 system.inverter_parameters or explicitly set the model with the ac_model \
                 kwarg.",
            ),
        }
    }
}

impl std::error::Error for PvlibPowerError {}

/// Returns the single diode parameters pvlib reads from a module of the database.
#[must_use]
pub fn cec_module(module: &SamModel<'_>) -> CecModule {
    CecModule {
        alpha_sc: module.number("alpha_sc"),
        a_ref: module.number("a_ref"),
        i_l_ref: module.number("I_L_ref"),
        i_o_ref: module.number("I_o_ref"),
        r_sh_ref: module.number("R_sh_ref"),
        r_s: module.number("R_s"),
        adjust: module.number("Adjust"),
    }
}

/// Returns the Sandia parameters pvlib reads from an inverter of the database.
#[must_use]
pub fn sandia_inverter(inverter: &SamModel<'_>) -> SandiaInverter {
    SandiaInverter {
        paco: inverter.number("Paco"),
        pdco: inverter.number("Pdco"),
        vdco: inverter.number("Vdco"),
        pso: inverter.number("Pso"),
        c0: inverter.number("C0"),
        c1: inverter.number("C1"),
        c2: inverter.number("C2"),
        c3: inverter.number("C3"),
        pnt: inverter.number("Pnt"),
    }
}

/// The weather columns `_calculate_pvlib_power` passes to pvlib, one value per time.
#[derive(Debug, Clone, Copy)]
pub struct PvWeather<'a> {
    /// The index of the frame.
    pub index: &'a DatetimeIndex,
    /// Air temperature in degrees Celsius.
    pub temp_air: &'a [f64],
    /// Wind speed in m/s.
    pub wind_speed: &'a [f64],
    /// Global horizontal irradiance in W/m².
    pub ghi: &'a [f64],
    /// Direct normal irradiance in W/m².
    pub dni: &'a [f64],
    /// Diffuse horizontal irradiance in W/m².
    pub dhi: &'a [f64],
}

/// The frame `_calculate_pvlib_power` returns, one value per time.
#[derive(Debug, Clone, PartialEq)]
pub struct PvPower {
    /// DC power of all planes in W.
    pub pv_dc_power: Vec<f64>,
    /// AC power of all inverters in W.
    pub ac_power: Vec<f64>,
}

/// Returns the model chain of one plane, `run_single_config` of
/// `PVForecastPVLib._calculate_pvlib_power`.
///
/// # Errors
///
/// See [`PvlibPowerError`]; the checks run in the order of the reference.
pub fn run_single_config(
    plane_idx: usize,
    plane: &Plane,
    weather: &PvWeather<'_>,
    location: &Location,
    modules: &SamDatabase,
    inverters: &SamDatabase,
) -> Result<ModelChainResults, PvlibPowerError> {
    let missing = |setting| PvlibPowerError::NotConfigured {
        plane: plane_idx,
        setting,
    };
    // - mandatory parameters
    let surface_tilt = plane.surface_tilt.ok_or(missing("surface_tilt"))?;
    let surface_azimuth = plane.surface_azimuth.ok_or(missing("surface_azimuth"))?;
    let module_model = plane.module_model.as_ref().ok_or(missing("module_model"))?;
    let module = get_model(module_model, modules, DeviceType::Module)
        .map_err(PvlibPowerError::UnknownModel)?;

    let inverter_model = plane
        .inverter_model
        .as_ref()
        .ok_or(missing("inverter_model"))?;
    let inverter = get_model(inverter_model, inverters, DeviceType::Inverter)
        .map_err(PvlibPowerError::UnknownModel)?;

    let modules_per_string = plane
        .modules_per_string
        .ok_or(missing("modules_per_string"))?;
    let strings_per_inverter = plane
        .strings_per_inverter
        .ok_or(missing("strings_per_inverter"))?;

    let mountingplace = plane
        .mountingplace
        .as_ref()
        .map(|place| place.to_lowercase());
    let temp_params = match mountingplace.as_deref() {
        Some("building") => temperature::CLOSE_MOUNT_GLASS_GLASS,
        Some("free") | None => temperature::OPEN_RACK_GLASS_GLASS,
        Some(_) => {
            return Err(PvlibPowerError::Mountingplace {
                plane: plane_idx,
                value: plane.mountingplace.clone().unwrap_or_default(),
            });
        }
    };
    // Take a default
    let albedo = plane.albedo.unwrap_or(0.2);

    // ModelChain infers its models from the parameters; without any it raises.
    let module = module.ok_or(PvlibPowerError::NoDcModel)?;
    let inverter = inverter.ok_or(PvlibPowerError::NoAcModel)?;
    #[expect(
        clippy::cast_precision_loss,
        reason = "counts of modules and strings are small"
    )]
    let system = PvSystem {
        surface_tilt,
        surface_azimuth,
        module: cec_module(&module),
        inverter: sandia_inverter(&inverter),
        temperature: temp_params,
        modules_per_string: modules_per_string as f64,
        strings_per_inverter: strings_per_inverter as f64,
    };
    let weather = Weather {
        index: weather.index,
        ghi: weather.ghi,
        dni: weather.dni,
        dhi: weather.dhi,
        temp_air: weather.temp_air,
        wind_speed: Some(weather.wind_speed),
        albedo,
    };
    Ok(modelchain::run_model(&system, location, &weather))
}

/// Returns `PVForecastPVLib._calculate_pvlib_power`: DC and AC power of the planes of a
/// PV plant from the weather.
///
/// Planes with the same `inverter_paco` feed one inverter: their AC power together is
/// limited to that rating. `altitude_raw` is the value of pvlib's `Altitude.h5` at
/// [`location::grid_cell`] of the place.
///
/// The warnings the reference logs once (settings it does not support, the default
/// albedo) are not part of this function.
///
/// # Errors
///
/// See [`PvlibPowerError`].
///
/// # Panics
///
/// If the columns of the weather do not have the length of its times.
pub fn calculate_pvlib_power(
    weather: &PvWeather<'_>,
    latitude: f64,
    longitude: f64,
    altitude_raw: u8,
    planes: &[Plane],
    modules: &SamDatabase,
    inverters: &SamDatabase,
) -> Result<PvPower, PvlibPowerError> {
    // Validate weather data
    let required = [
        ("temp_air", weather.temp_air),
        ("ghi", weather.ghi),
        ("dni", weather.dni),
        ("dhi", weather.dhi),
    ];
    let missing: Vec<&'static str> = required
        .iter()
        .filter(|(_, column)| column.iter().any(|value| value.is_nan()))
        .map(|(name, _)| *name)
        .collect();
    if !missing.is_empty() {
        return Err(PvlibPowerError::NanWeather(missing));
    }

    // Setting the main parameters of the PV plant
    location::grid_cell(latitude, longitude).map_err(PvlibPowerError::Location)?;
    let location = Location {
        latitude,
        longitude,
        altitude: location::lookup_altitude(altitude_raw),
    };

    let count = weather.index.len();
    let mut pv_dc_power = vec![0.0; count];
    let mut ac_power = vec![0.0; count];
    // Planes sharing the same inverter_paco feed one physical inverter:
    // their combined AC output must not exceed that rating. Planes with
    // distinct ratings have their own inverter; planes without a rating
    // are not clipped.
    let mut ac_by_inverter: Vec<(Option<f64>, Vec<f64>)> = Vec::new();
    for (plane_idx, plane) in planes.iter().enumerate() {
        let result = run_single_config(plane_idx, plane, weather, &location, modules, inverters)?;
        let loss = plane.loss.unwrap_or(0.0);
        let loss_factor = py::max(0.0, 1.0 - loss / 100.0);
        let fillna = |value: f64| if value.is_nan() { 0.0 } else { value };
        for (total, dc) in pv_dc_power.iter_mut().zip(&result.dc) {
            *total += fillna(dc.p_mp) * loss_factor;
        }
        let ac: Vec<f64> = result
            .ac
            .iter()
            .map(|&ac| fillna(ac) * loss_factor)
            .collect();
        let paco = plane.inverter_paco;
        match ac_by_inverter.iter_mut().find(|(key, _)| *key == paco) {
            Some((_, sum)) => {
                for (sum, ac) in sum.iter_mut().zip(&ac) {
                    *sum += ac;
                }
            }
            None => ac_by_inverter.push((paco, ac)),
        }
    }
    for (paco, ac_sum) in &ac_by_inverter {
        for (total, &ac) in ac_power.iter_mut().zip(ac_sum) {
            let ac = match paco {
                Some(paco) if ac > *paco => *paco,
                _ => ac,
            };
            *total += ac;
        }
    }

    // replace any negative PV values with zero
    let clip = |value: &mut f64| {
        if *value < 0.0 {
            *value = 0.0;
        }
    };
    pv_dc_power.iter_mut().for_each(clip);
    ac_power.iter_mut().for_each(clip);

    Ok(PvPower {
        pv_dc_power,
        ac_power,
    })
}

/// The columns `PVForecastPVLib.compute_solar_angles` adds to a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct SolarAngles {
    /// `solar_elevation` in degrees, without refraction.
    pub solar_elevation: Vec<f64>,
    /// `solar_azimuth` in degrees clockwise from north.
    pub solar_azimuth: Vec<f64>,
}

/// Returns `PVForecastPVLib.compute_solar_angles`: elevation and azimuth of the sun at
/// times of the index of a frame, at sea level.
#[must_use]
pub fn compute_solar_angles(index: &DatetimeIndex, latitude: f64, longitude: f64) -> SolarAngles {
    let solpos = solarposition::get_solarposition(
        index,
        latitude,
        longitude,
        None,
        None,
        Numeric::Scalar(12.0),
    );
    SolarAngles {
        solar_elevation: solpos.elevation,
        solar_azimuth: solpos.azimuth,
    }
}
