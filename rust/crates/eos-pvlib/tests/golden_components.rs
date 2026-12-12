//! Replays `pvlib/iam`, `pvlib/temperature`, `pvlib/inverter` and `pvlib/pvsystem/pvwatts_dc`.

mod common;

use common::{array, float, floats, number};
use eos_parity::{Case, Error, Report, Value};
use eos_pvlib::inverter::{self, SandiaInverter};
use eos_pvlib::temperature::{self, SapmParameters};
use eos_pvlib::{iam, pvsystem};

#[test]
fn iam_physical() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/iam/iam_physical")?.calls {
        let actual: Vec<f64> = floats(call, "aoi_")?
            .into_iter()
            .map(iam::physical)
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn iam_ashrae() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/iam/iam_ashrae")?.calls {
        let actual: Vec<f64> = floats(call, "aoi_")?.into_iter().map(iam::ashrae).collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

/// Returns the parameter set of a name of pvlib.
fn parameters(name: &str) -> SapmParameters {
    match name {
        "open_rack_glass_glass" => temperature::OPEN_RACK_GLASS_GLASS,
        "close_mount_glass_glass" => temperature::CLOSE_MOUNT_GLASS_GLASS,
        other => panic!("parameter set {other} is not ported"),
    }
}

#[test]
fn sapm_cell() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/temperature/sapm_cell")?.calls {
        let poa = floats(call, "poa_global")?;
        let air = floats(call, "temp_air")?;
        let wind = floats(call, "wind_speed")?;
        let set = parameters(call.arg("parameters")?.as_str()?);
        let actual: Vec<f64> = (0..poa.len())
            .map(|index| temperature::sapm_cell(poa[index], air[index], wind[index], &set))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn temperature_parameters() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/temperature/temperature_parameters")?.calls {
        let set = |name: &str| {
            let SapmParameters { a, b, delta_t } = parameters(name);
            (
                name.to_owned(),
                Value::map([("a", a), ("b", b), ("deltaT", delta_t)]),
            )
        };
        report.add(call.compare_result(Value::map([
            set("open_rack_glass_glass"),
            set("close_mount_glass_glass"),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn sandia() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/inverter/inverter_sandia")?.calls {
        let v_dc = floats(call, "v_dc")?;
        let p_dc = floats(call, "p_dc")?;
        let recorded = call.arg("parameters")?;
        let value = |name: &str| number(recorded.get(name)?);
        let parameters = SandiaInverter {
            paco: value("Paco")?,
            pdco: value("Pdco")?,
            vdco: value("Vdco")?,
            pso: value("Pso")?,
            c0: value("C0")?,
            c1: value("C1")?,
            c2: value("C2")?,
            c3: value("C3")?,
            pnt: value("Pnt")?,
        };
        let actual: Vec<f64> = v_dc
            .iter()
            .zip(&p_dc)
            .map(|(&voltage, &power)| inverter::sandia(voltage, power, &parameters))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn inverter_pvwatts() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/inverter/inverter_pvwatts")?.calls {
        let pdc0 = float(call, "pdc0")?;
        let eta_inv_nom = float(call, "eta_inv_nom")?;
        let actual: Vec<f64> = floats(call, "pdc")?
            .into_iter()
            .map(|pdc| inverter::pvwatts(pdc, pdc0, eta_inv_nom))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn pvwatts_dc() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/pvsystem/pvwatts_dc")?.calls {
        let irradiance = floats(call, "effective_irradiance")?;
        let cells = floats(call, "temp_cell")?;
        let pdc0 = float(call, "pdc0")?;
        let gamma_pdc = float(call, "gamma_pdc")?;
        let actual: Vec<f64> = irradiance
            .iter()
            .zip(&cells)
            .map(|(&irradiance, &cell)| pvsystem::pvwatts_dc(irradiance, cell, pdc0, gamma_pdc))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}
