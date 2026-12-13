//! prediction/pvforecastvrm.py. The request and validation are shared with loadvrm.
use eos_data::{Result, sequence::DataSequence};
pub use eos_loadfeed::loadvrm::VrmInputs;
use eos_loadfeed::{
    loadvrm::{forecast_tracked, timestamp},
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
/// Update the VRM solar forecast and return the time of the refresh.
pub fn update(seq: &mut DataSequence, i: &VrmInputs<'_>, t: &dyn Transport) -> Result<DateTime> {
    update_tracked(seq, i, t, &mut None)
}

/// Report the HTTP receipt even if response validation or a later write fails.
pub fn update_tracked(
    seq: &mut DataSequence,
    i: &VrmInputs<'_>,
    t: &dyn Transport,
    received: &mut Option<DateTime>,
) -> Result<DateTime> {
    for (ms, power) in forecast_tracked(
        i,
        t,
        "solar_yield_forecast",
        "Failed to fetch pvforecast from VRM API",
        received,
    )? {
        let (dc, ac) = powers(power);
        crate::write(seq, &timestamp(ms, i.zone)?, dc, ac)?;
    }
    datetime(Input::None, i.zone)
}
