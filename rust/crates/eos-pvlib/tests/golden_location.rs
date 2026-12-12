//! Replays `pvlib/clearsky`, `pvlib/location` and the grid indexes of `pvlib/tools`.

mod common;

use common::{
    Recorded, array, clear_sky_columns, columns, float, floats, index, message, number,
    solar_position_columns, turbidity,
};
use eos_parity::{Case, Error, Report, Value};
use eos_pvlib::Numeric;
use eos_pvlib::clearsky::{self, ClearSky};
use eos_pvlib::location::{self, Location};
use eos_pvlib::npmath::Element;
use eos_pvlib::tools::{self, Coordinate};

/// Returns the axis of a name of pvlib.
fn coordinate(name: &str) -> Coordinate {
    match name {
        "latitude" => Coordinate::Latitude,
        "longitude" => Coordinate::Longitude,
        other => panic!("coordinate {other} is not known"),
    }
}

#[test]
fn degrees_to_index() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/tools/_degrees_to_index")?.calls {
        let axis = coordinate(call.arg("coordinate")?.as_str()?);
        let actual: Vec<i64> = floats(call, "degrees")?
            .into_iter()
            .map(|degrees| {
                let index = tools::degrees_to_index(degrees, axis).expect("inside the grid");
                i64::try_from(index).expect("a small index")
            })
            .collect();
        report.add(call.compare_result(Value::from(actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn degrees_to_index_errors() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/tools/_degrees_to_index_errors")?.calls {
        let axis = coordinate(call.arg("coordinate")?.as_str()?);
        match tools::degrees_to_index(float(call, "degrees")?, axis) {
            Ok(index) => {
                report.add(call.compare_result(i64::try_from(index).expect("a small index")));
            }
            Err(error) => {
                report.add(call.compare_raised("ValueError"));
                assert_eq!(error.to_string(), message(call), "{}", call.place());
            }
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn lookup_altitude() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/location/lookup_altitude")?.calls {
        location::grid_cell(float(call, "latitude")?, float(call, "longitude")?)
            .expect("inside the grid");
        let raw = u8::try_from(call.arg("raw")?.as_i64()?).expect("a byte");
        report.add(call.compare_result(location::lookup_altitude(raw)));
    }
    report.finish();
    Ok(())
}

#[test]
fn calendar_month_middles() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/clearsky/_calendar_month_middles")?.calls {
        let year = call.arg("year")?.as_i64()?;
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        report.add(call.compare_result(array(&clearsky::calendar_month_middles(leap))));
    }
    report.finish();
    Ok(())
}

#[test]
fn lookup_linke_turbidity() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/clearsky/lookup_linke_turbidity")?.calls {
        let raw = turbidity(call)?;
        let actual: Vec<f64> = index(call, "unix_seconds")?
            .nanoseconds()
            .iter()
            .map(|&time| clearsky::lookup_linke_turbidity(&raw, time))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn ineichen() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/clearsky/ineichen")?.calls {
        let zenith = floats(call, "apparent_zenith")?;
        let airmass = floats(call, "airmass_absolute")?;
        let turbidities = floats(call, "linke_turbidity")?;
        let altitude = number(call.arg("altitude")?)?;
        let extra = floats(call, "dni_extra")?;
        let length = zenith.len();
        let rows: Vec<ClearSky> = (0..length)
            .map(|index| {
                clearsky::ineichen(
                    zenith[index],
                    airmass[index],
                    turbidities[index],
                    altitude,
                    extra[index],
                    Element {
                        position: index,
                        length,
                    },
                )
            })
            .collect();
        report.add(call.compare_result(clear_sky_columns(&rows)));
    }
    report.finish();
    Ok(())
}

/// Returns the location of a call.
fn place(call: &eos_parity::Call) -> Result<Location, Error> {
    Ok(Location {
        latitude: float(call, "latitude")?,
        longitude: float(call, "longitude")?,
        altitude: number(call.arg("altitude")?)?,
    })
}

#[test]
fn get_solarposition() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/location/get_solarposition")?.calls {
        let times = index(call, "unix_seconds")?;
        let pressure = call.arg("pressure")?.as_optional_f64()?;
        let temperature = Recorded::read(call.arg("temperature")?)?;
        let positions = place(call)?.get_solarposition(&times, pressure, temperature.numeric());
        report.add(call.compare_result(solar_position_columns(&positions)));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_airmass() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/location/get_airmass")?.calls {
        let times = index(call, "unix_seconds")?;
        let place = place(call)?;
        let positions = place.get_solarposition(&times, None, Numeric::Scalar(12.0));
        let (relative, absolute): (Vec<f64>, Vec<f64>) = positions
            .apparent_zenith
            .iter()
            .map(|&zenith| {
                let airmass = place.get_airmass(zenith);
                (airmass.airmass_relative, airmass.airmass_absolute)
            })
            .unzip();
        report.add(call.compare_result(columns([
            ("airmass_relative", relative.as_slice()),
            ("airmass_absolute", absolute.as_slice()),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_clearsky() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/location/get_clearsky")?.calls {
        let times = index(call, "unix_seconds")?;
        let rows = place(call)?.get_clearsky(&times, &turbidity(call)?);
        report.add(call.compare_result(clear_sky_columns(&rows)));
    }
    report.finish();
    Ok(())
}
