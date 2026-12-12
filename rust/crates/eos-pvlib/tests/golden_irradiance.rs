//! Replays `pvlib/irradiance`.

mod common;

use common::{Recorded, array, columns, entry, float, floats, index, message};
use eos_parity::{Call, Case, Error, Report};
use eos_pvlib::irradiance::{self, Irradiance, SkyDiffuseModel};
use eos_pvlib::times;

/// The sun positions and irradiances of a `sky` argument.
struct Sky {
    solar_zenith: Vec<f64>,
    solar_azimuth: Vec<f64>,
    dni: Vec<f64>,
    ghi: Vec<f64>,
    dhi: Vec<f64>,
    dni_extra: Vec<f64>,
    airmass: Vec<f64>,
}

impl Sky {
    fn read(call: &Call) -> Result<Self, Error> {
        let sky = call.arg("sky")?;
        Ok(Self {
            solar_zenith: entry(sky, "solar_zenith")?,
            solar_azimuth: entry(sky, "solar_azimuth")?,
            dni: entry(sky, "dni")?,
            ghi: entry(sky, "ghi")?,
            dhi: entry(sky, "dhi")?,
            dni_extra: entry(sky, "dni_extra")?,
            airmass: entry(sky, "airmass")?,
        })
    }

    fn irradiance(&self, index: usize) -> Irradiance {
        Irradiance {
            dni: self.dni[index],
            ghi: self.ghi[index],
            dhi: self.dhi[index],
        }
    }
}

#[test]
fn get_extra_radiation() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/irradiance/get_extra_radiation")?.calls {
        let solar_constant = float(call, "solar_constant")?;
        let actual: Vec<f64> = index(call, "unix_seconds")?
            .nanoseconds()
            .iter()
            .map(|&time| irradiance::get_extra_radiation(times::day_of_year(time), solar_constant))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn aoi() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/irradiance/aoi")?.calls {
        let tilt = Recorded::read(call.arg("surface_tilt")?)?;
        let azimuth = Recorded::read(call.arg("surface_azimuth")?)?;
        let solar_zenith = floats(call, "solar_zenith")?;
        let solar_azimuth = floats(call, "solar_azimuth")?;
        let (tilt, azimuth) = (tilt.numeric(), azimuth.numeric());
        let mut aoi = Vec::new();
        let mut projection = Vec::new();
        for index in 0..solar_zenith.len() {
            let arguments = (
                tilt.at(index),
                azimuth.at(index),
                solar_zenith[index],
                solar_azimuth[index],
            );
            aoi.push(irradiance::aoi(
                arguments.0,
                arguments.1,
                arguments.2,
                arguments.3,
            ));
            projection.push(irradiance::aoi_projection(
                arguments.0,
                arguments.1,
                arguments.2,
                arguments.3,
            ));
        }
        report.add(call.compare_result(columns([
            ("aoi", aoi.as_slice()),
            ("aoi_projection", projection.as_slice()),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_ground_diffuse() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/irradiance/get_ground_diffuse")?.calls {
        let tilt = Recorded::read(call.arg("surface_tilt")?)?;
        let albedo = Recorded::read(call.arg("albedo")?)?;
        let ghi = floats(call, "ghi")?;
        let actual: Vec<f64> = (0..ghi.len())
            .map(|index| {
                irradiance::get_ground_diffuse(
                    tilt.numeric().at(index),
                    ghi[index],
                    albedo.numeric().at(index),
                )
            })
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_sky_diffuse() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/irradiance/get_sky_diffuse")?.calls {
        let tilt = Recorded::read(call.arg("surface_tilt")?)?;
        let azimuth = Recorded::read(call.arg("surface_azimuth")?)?;
        let sky = Sky::read(call)?;
        let model = match SkyDiffuseModel::from_name(call.arg("model")?.as_str()?) {
            Ok(model) => model,
            Err(error) => {
                report.add(call.compare_raised("ValueError"));
                assert_eq!(error.to_string(), message(call), "{}", call.place());
                continue;
            }
        };
        let actual: Vec<f64> = (0..sky.dni.len())
            .map(|index| {
                irradiance::get_sky_diffuse(
                    tilt.numeric().at(index),
                    azimuth.numeric().at(index),
                    sky.solar_zenith[index],
                    sky.solar_azimuth[index],
                    sky.irradiance(index),
                    sky.dni_extra[index],
                    sky.airmass[index],
                    model,
                )
            })
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_total_irradiance() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/irradiance/get_total_irradiance")?.calls {
        let tilt = Recorded::read(call.arg("surface_tilt")?)?;
        let azimuth = Recorded::read(call.arg("surface_azimuth")?)?;
        let albedo = Recorded::read(call.arg("albedo")?)?;
        let sky = Sky::read(call)?;
        let model = SkyDiffuseModel::from_name(call.arg("model")?.as_str()?)
            .expect("the case holds ported models only");
        let poa: Vec<irradiance::PoaComponents> = (0..sky.dni.len())
            .map(|index| {
                irradiance::get_total_irradiance(
                    tilt.numeric().at(index),
                    azimuth.numeric().at(index),
                    sky.solar_zenith[index],
                    sky.solar_azimuth[index],
                    sky.irradiance(index),
                    sky.dni_extra[index],
                    sky.airmass[index],
                    albedo.numeric().at(index),
                    model,
                )
            })
            .collect();
        report.add(call.compare_result(poa_columns(&poa)));
    }
    report.finish();
    Ok(())
}

/// Returns the columns of `poa_components` as a result value.
fn poa_columns(poa: &[irradiance::PoaComponents]) -> eos_parity::Value {
    let column = |pick: fn(&irradiance::PoaComponents) -> f64| -> Vec<f64> {
        poa.iter().map(pick).collect()
    };
    let global = column(|row| row.poa_global);
    let direct = column(|row| row.poa_direct);
    let diffuse = column(|row| row.poa_diffuse);
    let sky = column(|row| row.poa_sky_diffuse);
    let ground = column(|row| row.poa_ground_diffuse);
    columns([
        ("poa_global", global.as_slice()),
        ("poa_direct", direct.as_slice()),
        ("poa_diffuse", diffuse.as_slice()),
        ("poa_sky_diffuse", sky.as_slice()),
        ("poa_ground_diffuse", ground.as_slice()),
    ])
}

#[test]
fn poa_components() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/irradiance/poa_components")?.calls {
        let aoi = floats(call, "aoi_")?;
        let dni = floats(call, "dni")?;
        let sky = floats(call, "poa_sky_diffuse")?;
        let ground = floats(call, "poa_ground_diffuse")?;
        let poa: Vec<irradiance::PoaComponents> = (0..aoi.len())
            .map(|index| {
                irradiance::poa_components(aoi[index], dni[index], sky[index], ground[index])
            })
            .collect();
        report.add(call.compare_result(poa_columns(&poa)));
    }
    report.finish();
    Ok(())
}

#[test]
fn clearness_index() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/irradiance/clearness_index")?.calls {
        let ghi = floats(call, "ghi")?;
        let zenith = floats(call, "solar_zenith")?;
        let extra = floats(call, "extra_radiation")?;
        let min_cos_zenith = float(call, "min_cos_zenith")?;
        let max_clearness_index = float(call, "max_clearness_index")?;
        let actual: Vec<f64> = (0..ghi.len())
            .map(|index| {
                irradiance::clearness_index(
                    ghi[index],
                    zenith[index],
                    extra[index],
                    min_cos_zenith,
                    max_clearness_index,
                )
            })
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn disc_kn() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/irradiance/_disc_kn")?.calls {
        let clearness = floats(call, "clearness")?;
        let airmass = floats(call, "airmass")?;
        let max_airmass = float(call, "max_airmass")?;
        let (kn, limited): (Vec<f64>, Vec<f64>) = clearness
            .iter()
            .zip(&airmass)
            .map(|(&kt, &am)| irradiance::disc_kn(kt, am, max_airmass))
            .unzip();
        report.add(call.compare_result(columns([
            ("kn", kn.as_slice()),
            ("airmass", limited.as_slice()),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn disc() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/irradiance/disc")?.calls {
        let ghi = floats(call, "ghi")?;
        let zenith = floats(call, "solar_zenith")?;
        let time = index(call, "unix_seconds")?;
        let pressure = float(call, "pressure")?;
        let rows: Vec<irradiance::Disc> = (0..ghi.len())
            .map(|index| {
                irradiance::disc(
                    ghi[index],
                    zenith[index],
                    times::day_of_year(time.nanoseconds()[index]),
                    pressure,
                )
            })
            .collect();
        let dni: Vec<f64> = rows.iter().map(|row| row.dni).collect();
        let kt: Vec<f64> = rows.iter().map(|row| row.kt).collect();
        let airmass: Vec<f64> = rows.iter().map(|row| row.airmass).collect();
        report.add(call.compare_result(columns([
            ("dni", dni.as_slice()),
            ("kt", kt.as_slice()),
            ("airmass", airmass.as_slice()),
        ])));
    }
    report.finish();
    Ok(())
}
