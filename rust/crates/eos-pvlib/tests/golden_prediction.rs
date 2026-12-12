//! Replays the pvlib call sites of `prediction/weatherabc.py`, `pvakkuadapt.py`,
//! `pvakkuadaptresponse.py` and `pvforecastakkudoktorlocal.py`.

mod common;

use common::{
    array, clear_sky_columns, columns, digests, entry, float, floats, index_of, number,
    plane_setting, solar_position_columns, solar_positions, stream, sweep, sweep_times, turbidity,
};
use eos_parity::{Call, Case, Error, Exception, Report, Value};
use eos_pvlib::irradiance::SkyDiffuseModel;
use eos_pvlib::location::Location;
use eos_pvlib::prediction::pvakkuadapt::physical_geometry;
use eos_pvlib::prediction::pvakkuadaptresponse::solar_basis_angles;
use eos_pvlib::prediction::pvforecastakkudoktorlocal::{
    Geometry, Plane, PlanePower, Settings, Weather, forecast_geometry, horizon_elevation,
    plane_power_and_poa, tracked_orientation,
};
use eos_pvlib::prediction::weatherabc::{
    estimate_irradiance_from_cloud_cover, estimate_preciptable_water,
};
use eos_pvlib::times::TimeError;

#[test]
fn irradiance_from_cloud_cover() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/estimate_irradiance_from_cloud_cover")?.calls {
        let estimate = estimate_irradiance_from_cloud_cover(
            float(call, "lat")?,
            float(call, "lon")?,
            &index_of(call)?,
            &floats(call, "cloud_cover")?,
            number(call.arg("offset")?)?,
            u8::try_from(call.arg("altitude_raw")?.as_i64()?).expect("a byte"),
            &turbidity(call)?,
        )
        .expect("inside the grids");
        report.add(call.compare_result(columns([
            ("ghi", estimate.ghi.as_slice()),
            ("dni", estimate.dni.as_slice()),
            ("dhi", estimate.dhi.as_slice()),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn preciptable_water() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/estimate_preciptable_water")?.calls {
        let humidity = floats(call, "relative_humidity")?;
        let actual: Vec<f64> = floats(call, "temperature_")?
            .iter()
            .zip(&humidity)
            .map(|(&temperature, &humidity)| estimate_preciptable_water(temperature, humidity))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn basis_angles() -> Result<(), Error> {
    let mut report = Report::new();
    for name in [
        "pvlib/eos/solar_basis_angles",
        "pvlib/eos/solar_basis_angles_of_time_stamps",
    ] {
        replay_basis_angles(&mut report, name)?;
    }
    report.finish();
    Ok(())
}

/// Replays a case of `solar_basis_angles`.
fn replay_basis_angles(report: &mut Report, name: &str) -> Result<(), Error> {
    for call in &Case::load(name)?.calls {
        match solar_basis_angles(
            &index_of(call)?,
            float(call, "latitude")?,
            float(call, "longitude")?,
        ) {
            Ok(angles) => report.add(call.compare_result(columns([
                ("azimuth", angles.azimuth.as_slice()),
                ("apparent_elevation", angles.apparent_elevation.as_slice()),
            ]))),
            Err(error) => compare_time_error(report, call, &error),
        }
    }
    Ok(())
}

/// Compares an error of shifted times with the exception the call recorded.
fn compare_time_error(report: &mut Report, call: &Call, error: &TimeError) {
    report.add(call.compare_raised(&Exception::new(
        error.kind().expect("an error of pandas"),
        error.to_string(),
    )));
}

/// Returns the location of a call.
fn place(call: &Call) -> Result<Location, Error> {
    Ok(Location {
        latitude: float(call, "latitude")?,
        longitude: float(call, "longitude")?,
        altitude: number(call.arg("altitude")?)?,
    })
}

/// Returns a geometry as the entries of the dict the target records.
fn geometry_entries(geometry: &Geometry) -> Vec<(&'static str, Value)> {
    vec![
        (
            "solar_position",
            solar_position_columns(&geometry.solar_position),
        ),
        ("dni_extra", array(&geometry.dni_extra)),
        ("airmass_relative", array(&geometry.airmass_relative)),
    ]
}

#[test]
fn geometry_of_the_forecast() -> Result<(), Error> {
    let mut report = Report::new();
    for name in [
        "pvlib/eos/forecast_geometry",
        "pvlib/eos/forecast_geometry_of_time_stamps",
    ] {
        for call in &Case::load(name)?.calls {
            match forecast_geometry(
                &index_of(call)?,
                call.arg("resolution_minutes")?.as_i64()?,
                &place(call)?,
            ) {
                Ok(geometry) => {
                    report.add(call.compare_result(Value::map(geometry_entries(&geometry))));
                }
                Err(error) => compare_time_error(&mut report, call, &error),
            }
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn geometry_of_the_adaptation() -> Result<(), Error> {
    let mut report = Report::new();
    for name in [
        "pvlib/eos/physical_geometry",
        "pvlib/eos/physical_geometry_of_time_stamps",
    ] {
        for call in &Case::load(name)?.calls {
            match physical_geometry(&index_of(call)?, &place(call)?, &turbidity(call)?) {
                Ok((geometry, clearsky)) => {
                    let mut entries = geometry_entries(&geometry);
                    entries.push(("clearsky", clear_sky_columns(&clearsky)));
                    report.add(call.compare_result(Value::map(entries)));
                }
                Err(error) => compare_time_error(&mut report, call, &error),
            }
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn horizon() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/horizon_elevation")?.calls {
        let userhorizon: Vec<f64> = call
            .arg("userhorizon")?
            .as_list()?
            .iter()
            .map(number)
            .collect::<Result<_, _>>()?;
        let actual: Vec<f64> = floats(call, "solar_azimuth")?
            .into_iter()
            .map(|azimuth| horizon_elevation(&userhorizon, azimuth))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

/// Returns a plane of a call: the settings that differ from the defaults of
/// `PVForecastPlaneSetting`, which [`Plane::default`] holds.
fn plane(recorded: &Value) -> Result<Plane, Error> {
    let base = Plane::default();
    let text = |value: &Value| Ok(value.as_str()?.to_owned());
    Ok(Plane {
        surface_tilt: plane_setting(recorded, "surface_tilt", base.surface_tilt, number)?,
        surface_azimuth: plane_setting(recorded, "surface_azimuth", base.surface_azimuth, number)?,
        trackingtype: plane_setting(recorded, "trackingtype", base.trackingtype, Value::as_i64)?,
        peakpower: plane_setting(recorded, "peakpower", base.peakpower, number)?,
        userhorizon: plane_setting(recorded, "userhorizon", base.userhorizon, |horizon| {
            horizon.as_list()?.iter().map(number).collect()
        })?,
        albedo: plane_setting(recorded, "albedo", base.albedo, number)?,
        mountingplace: plane_setting(recorded, "mountingplace", base.mountingplace, text)?,
        loss: plane_setting(recorded, "loss", base.loss, number)?,
        inverter_paco: plane_setting(recorded, "inverter_paco", base.inverter_paco, number)?,
    })
}

#[test]
fn orientation_of_a_tracker() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/tracked_orientation")?.calls {
        let solpos = solar_positions(call.arg("solpos")?)?;
        let (tilt, azimuth) = tracked_orientation(&plane(call.arg("plane")?)?, &solpos);
        report.add(call.compare_result(columns([
            ("surface_tilt", tilt.as_slice()),
            ("surface_azimuth", azimuth.as_slice()),
        ])));
    }
    report.finish();
    Ok(())
}

/// Returns the settings of the provider of a call.
fn settings(call: &Call) -> Result<Settings, Error> {
    let recorded = call.arg("settings")?;
    Ok(Settings {
        albedo: number(recorded.get("albedo")?)?,
        transposition_model: SkyDiffuseModel::from_name(
            recorded.get("transposition_model")?.as_str()?,
        )
        .expect("a model of the reference"),
        apply_iam: recorded.get("apply_iam")?.as_bool()?,
        temperature_coefficient: number(recorded.get("temperature_coefficient")?)?,
        inverter_efficiency: number(recorded.get("inverter_efficiency")?)?,
    })
}

/// Returns the three series of the power of a plane as the dict the target records.
fn power_columns(power: &PlanePower) -> Value {
    columns([
        ("dc_power", power.dc_power.as_slice()),
        ("ac_power", power.ac_power.as_slice()),
        ("poa_global", power.poa_global.as_slice()),
    ])
}

#[test]
fn power_of_a_plane_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/sweep/sweep_plane_power_and_poa")?.calls {
        let (seed, count) = sweep(call)?;
        let geometry = forecast_geometry(&sweep_times(seed, count), 15, &place(call)?)
            .expect("times that fit");
        let power = plane_power_and_poa(
            &settings(call)?,
            &plane(call.arg("plane")?)?,
            &Weather {
                shortwave_radiation: &stream(seed + 1, count, 0.0, 1100.0),
                diffuse_radiation: &stream(seed + 2, count, 0.0, 500.0),
                direct_normal_irradiance: &stream(seed + 3, count, 0.0, 950.0),
                temperature_2m: &stream(seed + 4, count, -15.0, 38.0),
                wind_speed_10m: &stream(seed + 5, count, 0.0, 14.0),
            },
            &geometry.solar_position,
            &geometry.dni_extra,
            &geometry.airmass_relative,
        );
        report.add(call.compare_result(digests(&power_columns(&power))));
    }
    report.finish();
    Ok(())
}

#[test]
fn irradiance_from_cloud_cover_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/sweep/sweep_irradiance_from_cloud_cover")?.calls {
        let (seed, count) = sweep(call)?;
        let estimate = estimate_irradiance_from_cloud_cover(
            float(call, "lat")?,
            float(call, "lon")?,
            &sweep_times(seed, count),
            &stream(seed + 1, count, 0.0, 100.0),
            number(call.arg("offset")?)?,
            u8::try_from(call.arg("altitude_raw")?.as_i64()?).expect("a byte"),
            &turbidity(call)?,
        )
        .expect("inside the grids");
        report.add(call.compare_result(digests(&columns([
            ("ghi", estimate.ghi.as_slice()),
            ("dni", estimate.dni.as_slice()),
            ("dhi", estimate.dhi.as_slice()),
        ]))));
    }
    report.finish();
    Ok(())
}

/// The plane of the review of the port, a peak power and else the defaults of EOS, gives
/// the DC power of the reference with [`Plane::default`].
#[test]
fn default_plane_is_the_default_of_eos() -> Result<(), Error> {
    let case = Case::load("pvlib/eos/plane_power_and_poa")?;
    let label = "defaults of the settings, sun overhead";
    for other in case.calls.iter().filter(|call| call.label != label) {
        other.skip("power_of_a_plane compares every call");
    }
    let call = case
        .calls
        .iter()
        .find(|call| call.label == label)
        .expect("the call of the review");
    let weather = call.arg("weather")?;
    let power = plane_power_and_poa(
        &settings(call)?,
        &Plane {
            peakpower: Some(0.35),
            ..Plane::default()
        },
        &Weather {
            shortwave_radiation: &entry(weather, "shortwave_radiation")?,
            diffuse_radiation: &entry(weather, "diffuse_radiation")?,
            direct_normal_irradiance: &entry(weather, "direct_normal_irradiance")?,
            temperature_2m: &entry(weather, "temperature_2m")?,
            wind_speed_10m: &entry(weather, "wind_speed_10m")?,
        },
        &solar_positions(call.arg("solpos")?)?,
        &floats(call, "dni_extra")?,
        &floats(call, "airmass")?,
    );
    assert_eq!(power.dc_power[0].to_bits(), 0x406b_a9a8_ac92_0285);
    let mut report = Report::new();
    report.add(call.compare_result(power_columns(&power)));
    report.finish();
    Ok(())
}

#[test]
fn power_of_a_plane() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/plane_power_and_poa")?.calls {
        let settings = settings(call)?;
        let weather = call.arg("weather")?;
        let shortwave_radiation = entry(weather, "shortwave_radiation")?;
        let diffuse_radiation = entry(weather, "diffuse_radiation")?;
        let direct_normal_irradiance = entry(weather, "direct_normal_irradiance")?;
        let temperature_2m = entry(weather, "temperature_2m")?;
        let wind_speed_10m = entry(weather, "wind_speed_10m")?;
        let power = plane_power_and_poa(
            &settings,
            &plane(call.arg("plane")?)?,
            &Weather {
                shortwave_radiation: &shortwave_radiation,
                diffuse_radiation: &diffuse_radiation,
                direct_normal_irradiance: &direct_normal_irradiance,
                temperature_2m: &temperature_2m,
                wind_speed_10m: &wind_speed_10m,
            },
            &solar_positions(call.arg("solpos")?)?,
            &floats(call, "dni_extra")?,
            &floats(call, "airmass")?,
        );
        report.add(call.compare_result(power_columns(&power)));
    }
    report.finish();
    Ok(())
}
