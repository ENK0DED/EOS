//! Replays the single diode model: `pvlib/ivtools`, `pvlib/singlediode`, the minimizer of
//! scipy and the single diode functions of `pvlib/pvsystem`.

mod common;

use common::{array, entry, floats, number};
use eos_parity::{Call, Case, Error, Report, Value};
use eos_pvlib::chandrupatla::{self, Minimum};
use eos_pvlib::ivtools;
use eos_pvlib::pvsystem::{self, CecModule};
use eos_pvlib::singlediode::{self, DiodeParameters, IvPoints};

/// Returns the single diode parameters of each element of a dict argument.
fn diodes(value: &Value) -> Result<Vec<DiodeParameters>, Error> {
    let photocurrent = entry(value, "photocurrent")?;
    let saturation_current = entry(value, "saturation_current")?;
    let resistance_series = entry(value, "resistance_series")?;
    let resistance_shunt = entry(value, "resistance_shunt")?;
    let n_ns_vth = entry(value, "nNsVth")?;
    Ok((0..photocurrent.len())
        .map(|index| DiodeParameters {
            photocurrent: photocurrent[index],
            saturation_current: saturation_current[index],
            resistance_series: resistance_series[index],
            resistance_shunt: resistance_shunt[index],
            n_ns_vth: n_ns_vth[index],
        })
        .collect())
}

/// Returns single diode parameters as the dict of arrays of the reference.
fn diode_columns(rows: &[DiodeParameters]) -> Value {
    let column =
        |pick: fn(&DiodeParameters) -> f64| -> Vec<f64> { rows.iter().map(pick).collect() };
    Value::map([
        ("photocurrent", column(|row| row.photocurrent)),
        ("saturation_current", column(|row| row.saturation_current)),
        ("resistance_series", column(|row| row.resistance_series)),
        ("resistance_shunt", column(|row| row.resistance_shunt)),
        ("nNsVth", column(|row| row.n_ns_vth)),
    ])
}

/// Returns the points of IV curves as the columns of the reference.
fn point_columns(rows: &[IvPoints]) -> Value {
    let column = |pick: fn(&IvPoints) -> f64| -> Vec<f64> { rows.iter().map(pick).collect() };
    Value::map([
        ("i_sc", column(|row| row.i_sc)),
        ("v_oc", column(|row| row.v_oc)),
        ("i_mp", column(|row| row.i_mp)),
        ("v_mp", column(|row| row.v_mp)),
        ("p_mp", column(|row| row.p_mp)),
        ("i_x", column(|row| row.i_x)),
        ("i_xx", column(|row| row.i_xx)),
    ])
}

/// Returns the results of the minimizer as the dict of arrays of the reference.
fn minimum_columns(rows: &[Minimum]) -> Value {
    let x: Vec<f64> = rows.iter().map(|row| row.x).collect();
    let f_x: Vec<f64> = rows.iter().map(|row| row.f_x).collect();
    let nit: Vec<i64> = rows.iter().map(|row| i64::from(row.nit)).collect();
    let nfev: Vec<i64> = rows.iter().map(|row| i64::from(row.nfev)).collect();
    let status: Vec<i64> = rows.iter().map(|row| row.status.code()).collect();
    Value::map([
        ("x", Value::from(x)),
        ("f_x", Value::from(f_x)),
        ("nit", Value::from(nit)),
        ("nfev", Value::from(nfev)),
        ("status", Value::from(status)),
    ])
}

/// Returns the module parameters of a call.
fn module(call: &Call) -> Result<CecModule, Error> {
    let recorded = call.arg("module")?;
    let value = |name: &str| number(recorded.get(name)?);
    Ok(CecModule {
        alpha_sc: value("alpha_sc")?,
        a_ref: value("a_ref")?,
        i_l_ref: value("I_L_ref")?,
        i_o_ref: value("I_o_ref")?,
        r_sh_ref: value("R_sh_ref")?,
        r_s: value("R_s")?,
        adjust: value("Adjust")?,
    })
}

#[test]
fn lambertw_pvlib() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/ivtools/_lambertw_pvlib")?.calls {
        let actual: Vec<f64> = floats(call, "x")?
            .into_iter()
            .map(ivtools::lambertw_pvlib)
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn log_lambertw() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/ivtools/_log_lambertw")?.calls {
        let actual: Vec<f64> = floats(call, "logx")?
            .into_iter()
            .map(ivtools::log_lambertw)
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn calcparams_cec() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/pvsystem/calcparams_cec")?.calls {
        let irradiance = floats(call, "effective_irradiance")?;
        let cells = floats(call, "temp_cell")?;
        let module = module(call)?;
        let rows: Vec<DiodeParameters> = irradiance
            .iter()
            .zip(&cells)
            .map(|(&irradiance, &cell)| pvsystem::calcparams_cec(irradiance, cell, &module))
            .collect();
        report.add(call.compare_result(diode_columns(&rows)));
    }
    report.finish();
    Ok(())
}

#[test]
fn calcparams_desoto() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/pvsystem/calcparams_desoto")?.calls {
        let irradiance = floats(call, "effective_irradiance")?;
        let cells = floats(call, "temp_cell")?;
        let module = module(call)?;
        let rows: Vec<DiodeParameters> = irradiance
            .iter()
            .zip(&cells)
            .map(|(&irradiance, &cell)| {
                pvsystem::calcparams_desoto(
                    irradiance,
                    cell,
                    module.alpha_sc,
                    module.a_ref,
                    module.i_l_ref,
                    module.i_o_ref,
                    module.r_sh_ref,
                    module.r_s,
                )
            })
            .collect();
        report.add(call.compare_result(diode_columns(&rows)));
    }
    report.finish();
    Ok(())
}

#[test]
fn singlediode() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/pvsystem/singlediode")?.calls {
        let rows: Vec<IvPoints> = diodes(call.arg("diode")?)?
            .iter()
            .map(pvsystem::singlediode)
            .collect();
        report.add(call.compare_result(point_columns(&rows)));
    }
    report.finish();
    Ok(())
}

#[test]
fn find_maximum_power() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/singlediode/find_maximum_power")?.calls {
        let v_oc = floats(call, "v_oc")?;
        let rows: Vec<Minimum> = diodes(call.arg("diode")?)?
            .iter()
            .zip(&v_oc)
            .map(|(diode, &v_oc)| singlediode::find_maximum_power(v_oc, diode))
            .collect();
        report.add(call.compare_result(minimum_columns(&rows)));
    }
    report.finish();
    Ok(())
}

#[test]
fn lambertw_i_from_v() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/singlediode/_lambertw_i_from_v")?.calls {
        let voltage = floats(call, "voltage")?;
        let actual: Vec<f64> = diodes(call.arg("diode")?)?
            .iter()
            .zip(&voltage)
            .map(|(diode, &voltage)| singlediode::lambertw_i_from_v(voltage, diode))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn lambertw_v_from_i() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/singlediode/_lambertw_v_from_i")?.calls {
        let current = floats(call, "current")?;
        let actual: Vec<f64> = diodes(call.arg("diode")?)?
            .iter()
            .zip(&current)
            .map(|(diode, &current)| singlediode::lambertw_v_from_i(current, diode))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn scale_voltage_current_power() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/pvsystem/scale_voltage_current_power")?.calls {
        let data = call.arg("data")?;
        let column = |name: &str| entry(data, name);
        let (i_sc, v_oc, i_mp) = (column("i_sc")?, column("v_oc")?, column("i_mp")?);
        let (v_mp, p_mp, i_x, i_xx) = (
            column("v_mp")?,
            column("p_mp")?,
            column("i_x")?,
            column("i_xx")?,
        );
        let voltage = number(call.arg("voltage")?)?;
        let current = number(call.arg("current")?)?;
        let rows: Vec<IvPoints> = (0..i_sc.len())
            .map(|index| {
                let points = IvPoints {
                    i_sc: i_sc[index],
                    v_oc: v_oc[index],
                    i_mp: i_mp[index],
                    v_mp: v_mp[index],
                    p_mp: p_mp[index],
                    i_x: i_x[index],
                    i_xx: i_xx[index],
                };
                pvsystem::scale_voltage_current_power(&points, voltage, current)
            })
            .collect();
        report.add(call.compare_result(point_columns(&rows)));
    }
    report.finish();
    Ok(())
}

/// The test functions of `parity/targets/pvlibmodel.py:_objective`.
fn objective(kind: &str, x: f64, center: f64) -> f64 {
    match kind {
        "parabola" => (x - center) * (x - center),
        "absolute" => (x - center).abs(),
        "quartic" => ((x - center) * (x - center)) * ((x - center) * (x - center)) + 0.25 * x,
        "line" => x - center,
        "pole" => (x - center) * (x - center) + 1.0 / (x - center),
        other => panic!("test function {other} is not known"),
    }
}

#[test]
fn find_minimum() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/scipy/find_minimum")?.calls {
        let kind = call.arg("kind")?.as_str()?;
        let (x1, x2, x3) = (
            floats(call, "x1")?,
            floats(call, "x2")?,
            floats(call, "x3")?,
        );
        let center = floats(call, "center")?;
        let maxiter = u32::try_from(call.arg("maxiter")?.as_i64()?).expect("a small count");
        let rows: Vec<Minimum> = (0..center.len())
            .map(|index| {
                chandrupatla::find_minimum(
                    |x| objective(kind, x, center[index]),
                    (x1[index], x2[index], x3[index]),
                    maxiter,
                )
            })
            .collect();
        report.add(call.compare_result(minimum_columns(&rows)));
    }
    report.finish();
    Ok(())
}
