//! prediction/pvforecastvrm.py. The request and validation are shared with loadvrm.
use eos_data::{Result, sequence::DataSequence};
pub use eos_loadfeed::loadvrm::VrmInputs;
use eos_loadfeed::{
    loadvrm::{forecast, timestamp},
    support::datetime,
};
use eos_numeric::py;
use eos_requests::Transport;
use eos_time::{datetime::DateTime, datetimeutil::Input};
/// PVForecastVrm.provider_id.
pub const ID: &str = "PVForecastVrm";
/// VRM DC and AC watts. Apply efficiency after rounding the DC value.
pub fn powers(value: f64) -> (f64, f64) {
    let dc = py::round_digits(value, 2);
    (dc, py::round_digits(dc * 0.96, 2))
}
// WAITING (eos-data provider)
/// Update the VRM solar forecast and return the time of the refresh.
pub fn update(seq: &mut DataSequence, i: &VrmInputs<'_>, t: &dyn Transport) -> Result<DateTime> {
    for (ms, power) in forecast(
        i,
        t,
        "solar_yield_forecast",
        "Failed to fetch pvforecast from VRM API",
    )? {
        let (dc, ac) = powers(power);
        crate::write(seq, &timestamp(ms, i.zone)?, dc, ac)?;
    }
    datetime(Input::None, i.zone)
}
