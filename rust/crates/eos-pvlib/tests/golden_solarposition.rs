//! Replays `pvlib/solarposition`.

mod common;

use common::{Recorded, columns, float, unixtime};
use eos_parity::{Case, Error, Report};
use eos_pvlib::solarposition::{self, SolarPositions};

/// Returns the positions as the recorded dict of columns.
pub fn frame(positions: &SolarPositions) -> eos_parity::Value {
    columns([
        ("apparent_zenith", &positions.apparent_zenith[..]),
        ("zenith", &positions.zenith[..]),
        ("apparent_elevation", &positions.apparent_elevation[..]),
        ("elevation", &positions.elevation[..]),
        ("azimuth", &positions.azimuth[..]),
        ("equation_of_time", &positions.equation_of_time[..]),
    ])
}

#[test]
fn get_solarposition() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/solarposition/get_solarposition")?.calls {
        let temperature = Recorded::read(call.arg("temperature")?)?;
        let positions = solarposition::get_solarposition(
            &unixtime(call, "unix_seconds")?,
            float(call, "latitude")?,
            float(call, "longitude")?,
            call.arg("altitude")?.as_optional_f64()?,
            call.arg("pressure")?.as_optional_f64()?,
            temperature.numeric(),
        );
        report.add(call.compare_result(frame(&positions)));
    }
    report.finish();
    Ok(())
}
