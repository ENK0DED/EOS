//! Replays `pvlib/atmosphere`.

mod common;

use common::{array, float, floats};
use eos_parity::{Case, Error, Report};
use eos_pvlib::atmosphere::{self, AirmassModel};

#[test]
fn alt2pres() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/atmosphere/alt2pres_each")?.calls {
        let actual: Vec<f64> = floats(call, "altitude")?
            .into_iter()
            .map(atmosphere::alt2pres)
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn pres2alt() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/atmosphere/pres2alt_each")?.calls {
        let actual: Vec<f64> = floats(call, "pressure")?
            .into_iter()
            .map(atmosphere::pres2alt)
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_relative_airmass() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/atmosphere/get_relative_airmass")?.calls {
        let model = match call.arg("model")?.as_str()? {
            "kastenyoung1989" => AirmassModel::KastenYoung1989,
            "kasten1966" => AirmassModel::Kasten1966,
            other => panic!("model {other} is not ported"),
        };
        let actual: Vec<f64> = floats(call, "zenith")?
            .into_iter()
            .map(|zenith| atmosphere::get_relative_airmass(zenith, model))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_absolute_airmass() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/atmosphere/get_absolute_airmass")?.calls {
        let pressure = float(call, "pressure")?;
        let actual: Vec<f64> = floats(call, "airmass_relative")?
            .into_iter()
            .map(|airmass| atmosphere::get_absolute_airmass(airmass, pressure))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn gueymard94_pw() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/atmosphere/gueymard94_pw")?.calls {
        let temp_air = floats(call, "temp_air")?;
        let relative_humidity = floats(call, "relative_humidity")?;
        let actual: Vec<f64> = temp_air
            .iter()
            .zip(&relative_humidity)
            .map(|(&temperature, &humidity)| atmosphere::gueymard94_pw(temperature, humidity))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}
