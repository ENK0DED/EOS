//! The pvlib computations of `prediction/pvforecastpvlib.py`.

use std::collections::BTreeSet;

use eos_numeric::py;

use crate::Numeric;
use crate::inverter::SandiaInverter;
use crate::location::{self, Location};
use crate::modelchain::{self, ModelChainResults, PvSystem, Weather};
use crate::pvsystem::CecModule;
use crate::pystr;
use crate::sam::{SamDatabase, SamError, SamModel, SamValue};
use crate::solarposition;
use crate::temperature;
use crate::times::DatetimeIndex;
use crate::tools::OutOfRange;

/// Module of the messages, below `akkudoktoreos`.
const MODULE: &str = "prediction.pvforecastpvlib";

/// The kind of device a database holds, `DeviceType` of the reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceType {
    /// A PV module: its power is `STC`.
    Module,
    /// An inverter: its power is `Paco`.
    Inverter,
}

impl std::fmt::Display for DeviceType {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Module => "module",
            Self::Inverter => "inverter",
        })
    }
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

/// A number as Python holds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PyNumber {
    /// An int.
    Int(i64),
    /// A float.
    Float(f64),
}

impl PyNumber {
    #[expect(
        clippy::cast_precision_loss,
        reason = "float(int) of Python, correctly rounded"
    )]
    fn as_f64(self) -> f64 {
        match self {
            Self::Int(int) => int as f64,
            Self::Float(float) => float,
        }
    }

    fn type_name(self) -> &'static str {
        match self {
            Self::Int(_) => "int",
            Self::Float(_) => "float",
        }
    }
}

impl std::fmt::Display for PyNumber {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Int(int) => int.fmt(formatter),
            Self::Float(float) => formatter.write_str(&pystr::float_repr(*float)),
        }
    }
}

/// A power rating as `PVForecastPVLib._get_model_power` returns it, with its Python type:
/// a value of the series, or the product of two.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelPower {
    /// An int.
    Int(i64),
    /// A float.
    Float(f64),
    /// A bool.
    Bool(bool),
    /// A string: text in the database, or text repeated by an int.
    Str(String),
}

/// The errors of [`get_model_power`], [`find_closest_model`] and [`get_model`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    /// The `KeyError` of `database[model_spec]`.
    UnknownModel(UnknownModel),
    /// The `TypeError` of the arithmetic with a rating that is text.
    Type(String),
    /// A lookup or a rating the port does not compute: a name of several products, an
    /// int beyond 64 bits, a text repeated beyond 1 GiB.
    Unsupported(String),
}

impl ModelError {
    /// Returns the name of the Python exception class, `None` where the port stops.
    #[must_use]
    pub fn kind(&self) -> Option<&'static str> {
        match self {
            Self::UnknownModel(_) => Some("KeyError"),
            Self::Type(_) => Some("TypeError"),
            Self::Unsupported(_) => None,
        }
    }
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownModel(error) => error.fmt(formatter),
            Self::Type(message) => formatter.write_str(message),
            Self::Unsupported(reason) => write!(formatter, "not supported by eos-pvlib: {reason}"),
        }
    }
}

impl std::error::Error for ModelError {}

impl From<SamError> for ModelError {
    fn from(error: SamError) -> Self {
        Self::Unsupported(error.to_string())
    }
}

/// The longest text the port repeats.
const MAX_REPEATED_TEXT: usize = 1 << 30;

/// Returns the value of a series as `params[name]` returns it.
fn rating(value: &SamValue) -> ModelPower {
    match value {
        SamValue::Int(int) => ModelPower::Int(*int),
        SamValue::Float(float) => ModelPower::Float(*float),
        SamValue::Bool(flag) => ModelPower::Bool(*flag),
        SamValue::Str(text) => ModelPower::Str(text.to_string()),
    }
}

/// Returns `params["I_mp_ref"] * params["V_mp_ref"]`: numpy arithmetic for a series of
/// dtype int64 (wrapping), float64 or bool (`and`), Python arithmetic for object.
fn multiply(left: &SamValue, right: &SamValue, numpy: bool) -> Result<ModelPower, ModelError> {
    let int_like = |value: &SamValue| match value {
        SamValue::Int(int) => Some(*int),
        SamValue::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    };
    let sequence_error = |other: &str| {
        ModelError::Type(format!(
            "can't multiply sequence by non-int of type '{other}'"
        ))
    };
    match (left, right) {
        (SamValue::Int(a), SamValue::Int(b)) if numpy => Ok(ModelPower::Int(a.wrapping_mul(*b))),
        (SamValue::Bool(a), SamValue::Bool(b)) if numpy => Ok(ModelPower::Bool(*a && *b)),
        (SamValue::Float(a), SamValue::Float(b)) => Ok(ModelPower::Float(a * b)),
        (SamValue::Str(text), count) | (count, SamValue::Str(text)) => match count {
            SamValue::Str(_) => Err(sequence_error("str")),
            SamValue::Float(_) => Err(sequence_error("float")),
            _ => {
                let count = usize::try_from(int_like(count).unwrap_or(0)).unwrap_or(0);
                if text.len().saturating_mul(count) > MAX_REPEATED_TEXT {
                    return Err(ModelError::Unsupported(format!(
                        "{} repeated {count} times",
                        pystr::repr(text)
                    )));
                }
                Ok(ModelPower::Str(text.repeat(count)))
            }
        },
        _ => match (int_like(left), int_like(right)) {
            (Some(a), Some(b)) => a.checked_mul(b).map(ModelPower::Int).ok_or_else(|| {
                ModelError::Unsupported(format!("the int {a} * {b} beyond 64 bits"))
            }),
            _ => Ok(ModelPower::Float(
                left.number().unwrap_or(f64::NAN) * right.number().unwrap_or(f64::NAN),
            )),
        },
    }
}

/// Returns `PVForecastPVLib._get_model_power`: the power rating of a product in W, with
/// the Python type `params[...]` has in a series of the dtype of the product.
///
/// # Errors
///
/// [`ModelError::Type`] where Python cannot multiply the current with the voltage,
/// [`ModelError::Unsupported`] for a product the port does not compute.
pub fn get_model_power(
    params: &SamModel<'_>,
    device_type: DeviceType,
) -> Result<Option<ModelPower>, ModelError> {
    match device_type {
        DeviceType::Module => {
            if let Some(stc) = params.get("STC") {
                return Ok(Some(rating(stc)));
            }
            match (params.get("I_mp_ref"), params.get("V_mp_ref")) {
                (Some(current), Some(voltage)) => {
                    multiply(current, voltage, params.dtype().is_numpy()).map(Some)
                }
                _ => Ok(None),
            }
        }
        DeviceType::Inverter => Ok(params
            .get("Paco")
            .or_else(|| params.get("Pdco"))
            .map(rating)),
    }
}

/// `abs(power - target_power)` with the type Python gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Distance {
    /// A Python int.
    Int(i128),
    /// A numpy int64.
    NumpyInt(i64),
    /// A Python float.
    Float(f64),
    /// A numpy float64, which numpy compares with a Python int after converting the int
    /// to float64.
    NumpyFloat(f64),
}

/// Returns `abs(power - target)`.
fn distance(power: &ModelPower, numpy: bool, target: PyNumber) -> Result<Distance, ModelError> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "int to float as Python and numpy do"
    )]
    let float = |int: i64| int as f64;
    // A numpy scalar minus a Python number is a numpy scalar (NEP 50).
    let float_distance = |value: f64| {
        if numpy {
            Distance::NumpyFloat(value)
        } else {
            Distance::Float(value)
        }
    };
    match (power, target) {
        (ModelPower::Float(power), _) => Ok(float_distance((power - target.as_f64()).abs())),
        (ModelPower::Int(_) | ModelPower::Bool(_), PyNumber::Float(target)) => {
            let power = match power {
                ModelPower::Int(int) => float(*int),
                _ => float(i64::from(*power == ModelPower::Bool(true))),
            };
            Ok(float_distance((power - target).abs()))
        }
        (ModelPower::Int(_) | ModelPower::Bool(_), PyNumber::Int(target)) => {
            let power = match power {
                ModelPower::Int(int) => *int,
                _ => i64::from(*power == ModelPower::Bool(true)),
            };
            Ok(if numpy {
                Distance::NumpyInt(power.wrapping_sub(target).wrapping_abs())
            } else {
                Distance::Int((i128::from(power) - i128::from(target)).abs())
            })
        }
        (ModelPower::Str(_), _) => Err(ModelError::Type(format!(
            "unsupported operand type(s) for -: 'str' and '{}'",
            target.type_name()
        ))),
    }
}

/// Returns `int < float` exactly, as Python compares them.
fn int_less_than_float(int: i128, float: f64) -> bool {
    if float.is_nan() {
        return false;
    }
    let ceiling = float.ceil();
    #[expect(
        clippy::cast_precision_loss,
        reason = "a bound, exact as a power of two"
    )]
    let bound = i128::MAX as f64;
    if ceiling >= bound {
        return true;
    }
    if ceiling < -bound {
        return false;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "an integral float within i128"
    )]
    let ceiling = ceiling as i128;
    int < ceiling
}

/// Returns `float < int` exactly, as Python compares them.
fn float_less_than_int(float: f64, int: i128) -> bool {
    if float.is_nan() {
        return false;
    }
    let floor = float.floor();
    #[expect(
        clippy::cast_precision_loss,
        reason = "a bound, exact as a power of two"
    )]
    let bound = i128::MAX as f64;
    if floor >= bound {
        return false;
    }
    if floor < -bound {
        return true;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "an integral float within i128"
    )]
    let floor = floor as i128;
    floor < int
}

/// Returns `diff < min_diff` as Python and numpy compare them: Python ints and floats
/// exactly, numpy ints and floats with each other and with Python numbers as float64.
///
/// A Python int compared with a numpy float64 is converted to float64, rounded to the
/// nearest: `int.__lt__` leaves the comparison to `np.float64.__gt__`.
fn less(diff: Distance, min_diff: Distance) -> bool {
    #[expect(
        clippy::cast_precision_loss,
        reason = "numpy compares int64 with float64"
    )]
    let float = |int: i64| int as f64;
    #[expect(
        clippy::cast_precision_loss,
        reason = "numpy converts a Python int to float64, rounded to the nearest"
    )]
    let python_int = |int: i128| int as f64;
    match (diff, min_diff) {
        (Distance::Float(a) | Distance::NumpyFloat(a), Distance::NumpyFloat(b))
        | (Distance::NumpyFloat(a), Distance::Float(b)) => a < b,
        (Distance::NumpyFloat(a), Distance::Int(b)) => a < python_int(b),
        (Distance::Int(a), Distance::NumpyFloat(b)) => python_int(a) < b,
        (Distance::NumpyFloat(a), Distance::NumpyInt(b)) => a < float(b),
        (Distance::NumpyInt(a), Distance::NumpyFloat(b)) => float(a) < b,
        (Distance::Float(a), Distance::Float(b)) => a < b,
        (Distance::Int(a), Distance::Int(b)) => a < b,
        (Distance::NumpyInt(a), Distance::NumpyInt(b)) => a < b,
        (Distance::Int(a), Distance::NumpyInt(b)) => a < i128::from(b),
        (Distance::NumpyInt(a), Distance::Int(b)) => i128::from(a) < b,
        (Distance::Int(a), Distance::Float(b)) => int_less_than_float(a, b),
        (Distance::Float(a), Distance::Int(b)) => float_less_than_int(a, b),
        (Distance::NumpyInt(a), Distance::Float(b)) => float(a) < b,
        (Distance::Float(a), Distance::NumpyInt(b)) => a < float(b),
    }
}

/// Returns `PVForecastPVLib._find_closest_model`: the first product whose power rating is
/// closest to `target_power`, `None` if no product has a rating to compare with.
///
/// # Errors
///
/// The errors of [`get_model_power`], and [`ModelError::Type`] for a rating that is text.
pub fn find_closest_model(
    target_power: PyNumber,
    database: &SamDatabase,
    device_type: DeviceType,
) -> Result<Option<SamModel<'_>>, ModelError> {
    let mut closest_model = None;
    let mut min_diff = Distance::Float(f64::INFINITY);
    for params in database.models() {
        if let Some(power) = get_model_power(&params, device_type)? {
            let diff = distance(&power, params.dtype().is_numpy(), target_power)?;
            if less(diff, min_diff) {
                min_diff = diff;
                closest_model = Some(params);
            }
        }
    }
    match &closest_model {
        Some(model) => eos_log::info!(
            MODULE,
            "Closest {device_type} model to {target_power}W found: {}",
            model.name()
        ),
        None => eos_log::warning!(
            MODULE,
            "No suitable {device_type} model found close to {target_power}W"
        ),
    }
    Ok(closest_model)
}

/// How a plane names its module or inverter: `module_model` and `inverter_model`.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelSpec {
    /// A string: the name of a product, or a power rating as text.
    Name(String),
    /// An int or a float: a power rating in W.
    Power(PyNumber),
}

/// The `KeyError` of `database[model_spec]` for a name the database does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownModel(pub String);

impl std::fmt::Display for UnknownModel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&pystr::repr(&self.0))
    }
}

impl std::error::Error for UnknownModel {}

impl eos_numeric::PyException for UnknownModel {
    fn class_name(&self) -> &'static str {
        "KeyError"
    }
}

/// Returns `PVForecastPVLib._get_model`: a product by name, or the one closest to a power
/// rating given as a number or as the text of a number.
///
/// # Errors
///
/// [`ModelError::UnknownModel`] for a text that is neither a name of the database nor a
/// number, and the errors of [`find_closest_model`].
pub fn get_model<'a>(
    model_spec: &ModelSpec,
    database: &'a SamDatabase,
    device_type: DeviceType,
) -> Result<Option<SamModel<'a>>, ModelError> {
    match model_spec {
        // If it's a string, try to find it by name
        ModelSpec::Name(name) => {
            if let Some(model) = database.get(name)? {
                return Ok(Some(model));
            }
            // If not found by name, check if it is a number string (e.g., "300")
            match pystr::float(name) {
                Ok(target_power) => {
                    find_closest_model(PyNumber::Float(target_power), database, device_type)
                }
                // Not a number, fallback to original behavior (raises KeyError)
                Err(_) => {
                    eos_log::warning!(
                        MODULE,
                        "{device_type} model '{name}' not found in database."
                    );
                    Err(ModelError::UnknownModel(UnknownModel(name.clone())))
                }
            }
        }
        // If it's a number (int or float), find closest by power
        ModelSpec::Power(power) => find_closest_model(*power, database, device_type),
    }
}

/// The configuration of a PV plane that the provider reads (`PVForecastPlaneSetting`).
/// [`Plane::default`] is the default of the settings class.
#[derive(Debug, Clone, PartialEq)]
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
    /// A horizon is configured. The provider ignores it, with a warning.
    pub userhorizon: bool,
    /// The angles shall be optimized. The provider ignores it, with a warning.
    pub optimalangles: bool,
    /// The plane follows the sun. The provider ignores it, with a warning.
    pub tracked: bool,
}

impl Default for Plane {
    /// Returns the defaults of `PVForecastPlaneSetting`: tilt 30, azimuth 180, mounting
    /// place `building`, albedo 0.2, loss 14, the rest not configured.
    fn default() -> Self {
        Self {
            surface_tilt: Some(30.0),
            surface_azimuth: Some(180.0),
            module_model: None,
            inverter_model: None,
            modules_per_string: None,
            strings_per_inverter: None,
            mountingplace: Some("building".to_owned()),
            albedo: Some(0.2),
            loss: Some(14.0),
            inverter_paco: None,
            userhorizon: false,
            optimalangles: false,
            tracked: false,
        }
    }
}

/// The errors of [`calculate_pvlib_power`]. `Display` is the message of the Python
/// exception; all are `ValueError` except [`PvlibPowerError::Model`] (see [`ModelError`]).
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
    /// A module or inverter the database does not hold (`KeyError`), a rating Python
    /// cannot compare (`TypeError`), or one the port does not compute.
    Model(ModelError),
    /// No module has a power rating to compare a number with, so pvlib has no module
    /// parameters to infer the DC model from.
    NoDcModel,
    /// No inverter has a power rating to compare a number with, so pvlib has no inverter
    /// parameters to infer the AC model from.
    NoAcModel,
}

impl PvlibPowerError {
    /// Returns the name of the Python exception class, `None` where the port stops.
    #[must_use]
    pub fn kind(&self) -> Option<&'static str> {
        match self {
            Self::Model(error) => error.kind(),
            _ => Some("ValueError"),
        }
    }
}

impl std::fmt::Display for PvlibPowerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NanWeather(columns) => {
                let names: Vec<String> = columns.iter().map(|name| pystr::repr(name)).collect();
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
            Self::Model(error) => error.fmt(formatter),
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
/// `PVForecastPVLib._calculate_pvlib_power`. `warned` holds the features whose warning is
/// logged only once (`_warned_features`).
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
    warned: &mut BTreeSet<String>,
) -> Result<ModelChainResults, PvlibPowerError> {
    // - warnings
    for (feature, configured) in [
        ("userhorizon", plane.userhorizon),
        ("optimalangles", plane.optimalangles),
        ("trackingtype", plane.tracked),
    ] {
        if configured && warned.insert(feature.to_owned()) {
            eos_log::warning!(
                MODULE,
                "{feature} is currently not supported by the PVForecastPVLib provider."
            );
        }
    }
    let missing = |setting| PvlibPowerError::NotConfigured {
        plane: plane_idx,
        setting,
    };
    // - mandatory parameters
    let surface_tilt = plane.surface_tilt.ok_or(missing("surface_tilt"))?;
    let surface_azimuth = plane.surface_azimuth.ok_or(missing("surface_azimuth"))?;
    let module_model = plane.module_model.as_ref().ok_or(missing("module_model"))?;
    let module =
        get_model(module_model, modules, DeviceType::Module).map_err(PvlibPowerError::Model)?;

    let inverter_model = plane
        .inverter_model
        .as_ref()
        .ok_or(missing("inverter_model"))?;
    let inverter = get_model(inverter_model, inverters, DeviceType::Inverter)
        .map_err(PvlibPowerError::Model)?;

    let modules_per_string = plane
        .modules_per_string
        .ok_or(missing("modules_per_string"))?;
    let strings_per_inverter = plane
        .strings_per_inverter
        .ok_or(missing("strings_per_inverter"))?;

    let mountingplace = plane
        .mountingplace
        .as_ref()
        .map(|place| pystr::lower(place));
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
    if plane.albedo.is_none() && warned.insert(format!("Plane {plane_idx}: albedo")) {
        eos_log::warning!(MODULE, "Plane {plane_idx}: albedo set to 0.2 (was None).");
    }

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
/// `warned` holds what the provider warned about already: settings it does not support and
/// the default albedo.
///
/// # Errors
///
/// See [`PvlibPowerError`].
///
/// # Panics
///
/// If the columns of the weather do not have the length of its times.
#[allow(
    clippy::too_many_arguments,
    reason = "the location, both databases and the state of the provider"
)]
pub fn calculate_pvlib_power(
    weather: &PvWeather<'_>,
    latitude: f64,
    longitude: f64,
    altitude_raw: u8,
    planes: &[Plane],
    modules: &SamDatabase,
    inverters: &SamDatabase,
    warned: &mut BTreeSet<String>,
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
        let result = run_single_config(
            plane_idx, plane, weather, &location, modules, inverters, warned,
        )?;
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
