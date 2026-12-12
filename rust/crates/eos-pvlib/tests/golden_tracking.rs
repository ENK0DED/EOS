//! Replays `pvlib/tracking` and `pvlib/shading`.

mod common;

use common::{array, columns, float, floats, number};
use eos_parity::{Case, Error, Report};
use eos_pvlib::tracking;

#[test]
fn projected_solar_zenith_angle() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/shading/projected_solar_zenith_angle")?.calls {
        let zenith = floats(call, "solar_zenith")?;
        let azimuth = floats(call, "solar_azimuth")?;
        let axis_tilt = float(call, "axis_tilt")?;
        let axis_azimuth = float(call, "axis_azimuth")?;
        let actual: Vec<f64> = zenith
            .iter()
            .zip(&azimuth)
            .map(|(&zenith, &azimuth)| {
                tracking::projected_solar_zenith_angle(zenith, azimuth, axis_tilt, axis_azimuth)
            })
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn calc_surface_orientation() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/tracking/calc_surface_orientation")?.calls {
        let axis_tilt = float(call, "axis_tilt")?;
        let axis_azimuth = float(call, "axis_azimuth")?;
        let (tilt, azimuth): (Vec<f64>, Vec<f64>) = floats(call, "tracker_theta")?
            .into_iter()
            .map(|theta| tracking::calc_surface_orientation(theta, axis_tilt, axis_azimuth))
            .unzip();
        report.add(call.compare_result(columns([
            ("surface_tilt", tilt.as_slice()),
            ("surface_azimuth", azimuth.as_slice()),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn singleaxis() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/tracking/singleaxis")?.calls {
        let zenith = floats(call, "apparent_zenith")?;
        let azimuth = floats(call, "solar_azimuth")?;
        let axis_tilt = float(call, "axis_tilt")?;
        let axis_azimuth = float(call, "axis_azimuth")?;
        let max_angle = number(call.arg("max_angle")?)?;
        let rows: Vec<tracking::Tracking> = zenith
            .iter()
            .zip(&azimuth)
            .map(|(&zenith, &azimuth)| {
                tracking::singleaxis(zenith, azimuth, axis_tilt, axis_azimuth, max_angle)
            })
            .collect();
        let column =
            |pick: fn(&tracking::Tracking) -> f64| -> Vec<f64> { rows.iter().map(pick).collect() };
        let theta = column(|row| row.tracker_theta);
        let aoi = column(|row| row.aoi);
        let surface_azimuth = column(|row| row.surface_azimuth);
        let surface_tilt = column(|row| row.surface_tilt);
        report.add(call.compare_result(columns([
            ("tracker_theta", theta.as_slice()),
            ("aoi", aoi.as_slice()),
            ("surface_azimuth", surface_azimuth.as_slice()),
            ("surface_tilt", surface_tilt.as_slice()),
        ])));
    }
    report.finish();
    Ok(())
}
