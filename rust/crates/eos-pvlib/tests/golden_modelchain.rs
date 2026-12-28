//! Replays `pvlib/modelchain` and the call sites of `prediction/pvforecastpvlib.py`.

mod common;

use std::sync::LazyLock;

use common::sam::cec_database;
use common::{
    array, columns, digests, entry, entry_index, field, float, index, number, plane_setting,
    py_number, solar_position_columns, stream, sweep, sweep_times,
};
use eos_parity::{Call, Case, Error, Exception, Report, Value};
use eos_pvlib::location::Location;
use eos_pvlib::modelchain::{self, ModelChainResults, PvSystem, Weather};
use eos_pvlib::prediction::pvforecastpvlib::{
    ModelSpec, Plane, PvWeather, calculate_pvlib_power, cec_module, compute_solar_angles,
    sandia_inverter,
};
use eos_pvlib::sam::SamDatabase;
use eos_pvlib::temperature;
use eos_pvlib::times::DatetimeIndex;

/// The module database of the reference.
static MODULES: LazyLock<SamDatabase> = LazyLock::new(|| cec_database("module"));

/// The inverter database of the reference.
static INVERTERS: LazyLock<SamDatabase> = LazyLock::new(|| cec_database("inverter"));

/// The columns of the weather of a call.
struct Columns {
    index: DatetimeIndex,
    temp_air: Vec<f64>,
    wind_speed: Vec<f64>,
    ghi: Vec<f64>,
    dni: Vec<f64>,
    dhi: Vec<f64>,
}

impl Columns {
    fn read(call: &Call) -> Result<Self, Error> {
        let weather = call.arg("weather")?;
        Ok(Self {
            index: entry_index(weather, "unix_seconds")?,
            temp_air: entry(weather, "temp_air")?,
            wind_speed: entry(weather, "wind_speed")?,
            ghi: entry(weather, "ghi")?,
            dni: entry(weather, "dni")?,
            dhi: entry(weather, "dhi")?,
        })
    }
}

/// Returns the results of a model chain as the target records them.
fn chain_results(results: &ModelChainResults) -> Value {
    // The models pvlib infers for the systems of the reference: the port has no others.
    let models = Value::map([
        ("solar_position", "nrel_numpy"),
        ("airmass", "kastenyoung1989"),
        ("transposition", "haydavies"),
        ("aoi", "physical_aoi_loss"),
        ("spectral", "no_spectral_loss"),
        ("temperature", "sapm_temp"),
        ("dc", "cec"),
        ("dc_ohmic", "no_dc_ohmic_loss"),
        ("losses", "no_extra_losses"),
        ("ac", "sandia_inverter"),
    ]);
    Value::map([
        ("models", models),
        (
            "solar_position",
            solar_position_columns(&results.solar_position),
        ),
        (
            "airmass",
            Value::map([
                (
                    "airmass_relative",
                    field(&results.airmass, |row| row.airmass_relative),
                ),
                (
                    "airmass_absolute",
                    field(&results.airmass, |row| row.airmass_absolute),
                ),
            ]),
        ),
        ("aoi", array(&results.aoi)),
        (
            "total_irrad",
            Value::map([
                (
                    "poa_global",
                    field(&results.total_irrad, |row| row.poa_global),
                ),
                (
                    "poa_direct",
                    field(&results.total_irrad, |row| row.poa_direct),
                ),
                (
                    "poa_diffuse",
                    field(&results.total_irrad, |row| row.poa_diffuse),
                ),
                (
                    "poa_sky_diffuse",
                    field(&results.total_irrad, |row| row.poa_sky_diffuse),
                ),
                (
                    "poa_ground_diffuse",
                    field(&results.total_irrad, |row| row.poa_ground_diffuse),
                ),
            ]),
        ),
        ("aoi_modifier", array(&results.aoi_modifier)),
        ("effective_irradiance", array(&results.effective_irradiance)),
        ("cell_temperature", array(&results.cell_temperature)),
        (
            "diode_params",
            Value::map([
                ("I_L", field(&results.diode_params, |row| row.photocurrent)),
                (
                    "I_o",
                    field(&results.diode_params, |row| row.saturation_current),
                ),
                (
                    "R_s",
                    field(&results.diode_params, |row| row.resistance_series),
                ),
                (
                    "R_sh",
                    field(&results.diode_params, |row| row.resistance_shunt),
                ),
                ("nNsVth", field(&results.diode_params, |row| row.n_ns_vth)),
            ]),
        ),
        (
            "dc",
            Value::map([
                ("i_sc", field(&results.dc, |row| row.i_sc)),
                ("v_oc", field(&results.dc, |row| row.v_oc)),
                ("i_mp", field(&results.dc, |row| row.i_mp)),
                ("v_mp", field(&results.dc, |row| row.v_mp)),
                ("p_mp", field(&results.dc, |row| row.p_mp)),
                ("i_x", field(&results.dc, |row| row.i_x)),
                ("i_xx", field(&results.dc, |row| row.i_xx)),
            ]),
        ),
        ("ac", array(&results.ac)),
    ])
}

/// Returns the model chain results of a call for its system, location and the weather.
fn chain_of(call: &Call, weather: &Columns) -> Result<ModelChainResults, Error> {
    {
        let settings = call.arg("system")?;
        let module = MODULES
            .get(settings.get("module")?.as_str()?)
            .expect("a name of one module")
            .expect("a module");
        let inverter = INVERTERS
            .get(settings.get("inverter")?.as_str()?)
            .expect("a name of one inverter")
            .expect("an inverter");
        let system = PvSystem {
            surface_tilt: number(settings.get("surface_tilt")?)?,
            surface_azimuth: number(settings.get("surface_azimuth")?)?,
            module: cec_module(&module),
            inverter: sandia_inverter(&inverter),
            temperature: match settings.get("temperature")?.as_str()? {
                "open_rack_glass_glass" => temperature::OPEN_RACK_GLASS_GLASS,
                "close_mount_glass_glass" => temperature::CLOSE_MOUNT_GLASS_GLASS,
                other => panic!("temperature parameters {other} are not known"),
            },
            modules_per_string: number(settings.get("modules_per_string")?)?,
            strings_per_inverter: number(settings.get("strings_per_inverter")?)?,
        };
        let location = Location {
            latitude: float(call, "latitude")?,
            longitude: float(call, "longitude")?,
            altitude: number(call.arg("altitude")?)?,
        };
        Ok(modelchain::run_model(
            &system,
            &location,
            &Weather {
                index: &weather.index,
                ghi: &weather.ghi,
                dni: &weather.dni,
                dhi: &weather.dhi,
                temp_air: &weather.temp_air,
                wind_speed: Some(&weather.wind_speed),
                albedo: number(settings.get("albedo")?)?,
            },
        ))
    }
}

#[test]
fn run_model() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/modelchain/run_model")?.calls {
        let results = chain_of(call, &Columns::read(call)?)?;
        report.add(call.compare_result(chain_results(&results)));
    }
    report.finish();
    Ok(())
}

#[test]
fn run_model_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/sweep/sweep_run_model")?.calls {
        let (seed, count) = sweep(call)?;
        let weather = Columns {
            index: sweep_times(seed, count),
            temp_air: stream(seed + 1, count, -15.0, 38.0),
            wind_speed: stream(seed + 2, count, 0.0, 14.0),
            ghi: stream(seed + 3, count, 0.0, 1100.0),
            dni: stream(seed + 4, count, 0.0, 950.0),
            dhi: stream(seed + 5, count, 0.0, 500.0),
        };
        let results = chain_of(call, &weather)?;
        report.add(call.compare_result(digests(&chain_results(&results))));
    }
    report.finish();
    Ok(())
}

/// Returns how a plane names a product.
fn model_spec(value: &Value) -> Result<ModelSpec, Error> {
    Ok(match value {
        Value::Str(text) => ModelSpec::Name(text.clone()),
        other => ModelSpec::Power(py_number(other)?),
    })
}

/// Returns a plane of a call: the settings that differ from the defaults of
/// `PVForecastPlaneSetting`, which [`Plane::default`] holds.
fn plane(recorded: &Value) -> Result<Plane, Error> {
    let base = Plane::default();
    let text = |value: &Value| Ok(value.as_str()?.to_owned());
    Ok(Plane {
        surface_tilt: plane_setting(recorded, "surface_tilt", base.surface_tilt, number)?,
        surface_azimuth: plane_setting(recorded, "surface_azimuth", base.surface_azimuth, number)?,
        module_model: plane_setting(recorded, "module_model", base.module_model, model_spec)?,
        inverter_model: plane_setting(recorded, "inverter_model", base.inverter_model, model_spec)?,
        modules_per_string: plane_setting(
            recorded,
            "modules_per_string",
            base.modules_per_string,
            Value::as_i64,
        )?,
        strings_per_inverter: plane_setting(
            recorded,
            "strings_per_inverter",
            base.strings_per_inverter,
            Value::as_i64,
        )?,
        mountingplace: plane_setting(recorded, "mountingplace", base.mountingplace, text)?,
        albedo: plane_setting(recorded, "albedo", base.albedo, number)?,
        loss: plane_setting(recorded, "loss", base.loss, number)?,
        inverter_paco: plane_setting(recorded, "inverter_paco", base.inverter_paco, number)?,
        ..Plane::default()
    })
}

#[test]
fn pvlib_power() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/calculate_pvlib_power")?.calls {
        let weather = Columns::read(call)?;
        let planes: Vec<Plane> = call
            .arg("planes")?
            .as_list()?
            .iter()
            .map(plane)
            .collect::<Result<_, _>>()?;
        let outcome = calculate_pvlib_power(
            &PvWeather {
                index: &weather.index,
                temp_air: &weather.temp_air,
                wind_speed: &weather.wind_speed,
                ghi: &weather.ghi,
                dni: &weather.dni,
                dhi: &weather.dhi,
            },
            float(call, "latitude")?,
            float(call, "longitude")?,
            u8::try_from(call.arg("altitude_raw")?.as_i64()?).expect("a byte"),
            &planes,
            &MODULES,
            &INVERTERS,
            &mut Default::default(),
        );
        match outcome {
            Ok(power) => report.add(call.compare_result(columns([
                ("pv_dc_power", power.pv_dc_power.as_slice()),
                ("ac_power", power.ac_power.as_slice()),
            ]))),
            Err(error) => {
                report.add(call.compare_raised(&Exception::new(
                    error.kind().expect("an error of the reference"),
                    error.to_string(),
                )));
            }
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn solar_angles() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/compute_solar_angles")?.calls {
        let angles = compute_solar_angles(
            &index(call, "unix_seconds")?,
            float(call, "latitude")?,
            float(call, "longitude")?,
        );
        report.add(call.compare_result(columns([
            ("solar_elevation", angles.solar_elevation.as_slice()),
            ("solar_azimuth", angles.solar_azimuth.as_slice()),
        ])));
    }
    report.finish();
    Ok(())
}
