//! The electricity fee providers: `prediction/elecfeeabc.py`, `prediction/elecfee.py` and
//! `prediction/elecfeefixed.py`.
//!
//! The settings models (`ElecFeeCommonSettings`, `ElecFeeFixedCommonSettings`) are those
//! of `eos-providersettings`; the provider reads its four time window sequences as the
//! plain [`ValueTimeWindowSequence`] of `eos-timewindow`.

use eos_data::sequence::DataSequence;
use eos_data::series::{Column, Series};
use eos_data::timestamp::instant_us;
use eos_pydantic::value::Value;
use eos_time::datetime::{DateTime, Units};
use eos_time::timedelta::Num;
use eos_timewindow::configabc::ValueTimeWindowSequence;

use crate::common::{Horizon, Result, duration_seconds};
use crate::timewindow_error;

/// `ElecFeeFixed.provider_id()`.
pub const ELEC_FEE_FIXED: &str = "ElecFeeFixed";
/// Fixed schedules inherit the prediction provider's zero-hour history requirement.
pub const HISTORIC_HOURS_MIN: i64 = 0;

/// The keys of `ElecFeeDataRecord`, in the order `ElecFeeFixed._update_data` writes them.
pub const ELEC_FEE_KEYS: [&str; 4] = [
    "elecfee_consumption_amt_wh",
    "elecfee_consumption_percent_amt",
    "elecfee_feedin_amt_wh",
    "elecfee_feedin_percent_amt",
];

/// `ElecFeeProvider.enabled()`: `provider_id() == config.elecfee.provider`.
#[must_use]
pub fn enabled(provider_id: &str, configured: Option<&str>) -> bool {
    configured == Some(provider_id)
}

/// What `ElecFeeFixed._update_data` reads from outside itself.
#[derive(Clone, Debug)]
pub struct ElecFeeFixedInputs {
    /// `config.elecfee.elecfeefixed`: `consumption_amt_kwh`, `consumption_percent_amt`,
    /// `feedin_amt_kwh`, `feedin_percent_amt`, in the order of [`ELEC_FEE_KEYS`].
    pub windows: [ValueTimeWindowSequence; 4],
    /// The start and horizon; the start must be set (the energy management sets it before
    /// it updates the predictions).
    pub horizon: Horizon,
}

/// `start_datetime.add(hours=total_hours)` of pendulum.
///
/// Only nonempty schedules expand the whole interval into quarter hours.
pub fn add_hours(start: &DateTime, hours: Option<i64>, expand: bool) -> Result<DateTime> {
    let Some(hours) = hours else {
        return Err(eos_data::DataError::type_error(
            "bad operand type for abs(): 'NoneType'",
        ));
    };
    if !(0..=87_840_000).contains(&hours) || (expand && hours > 8192) {
        return Err(eos_data::DataError::not_supported(
            "fixed schedule beyond 32768 slots",
        ));
    }
    Ok(start.add(&Units {
        hours: Num::Int(hours),
        ..Units::default()
    })?)
}

/// The start of the energy management, or the error of the reference without one.
pub(crate) fn ems_start(horizon: &Horizon) -> Result<&DateTime> {
    horizon.ems_start.as_ref().ok_or_else(|| {
        eos_data::DataError::new("AttributeError", "'NoneType' object has no attribute 'add'")
    })
}

/// `time_windows_seq.to_series(start, end, interval=to_duration(900), dropna=..., boundary=
/// "context", align_to_interval=True)` of the 15-minute grid over the horizon: instants
/// and values.
pub(crate) fn window_series(
    windows: &ValueTimeWindowSequence,
    start: &DateTime,
    end: &DateTime,
    dropna: bool,
) -> Result<(Vec<i64>, Vec<f64>)> {
    let interval = duration_seconds(900)?;
    let (dates, values) = windows
        .to_series(start, end, &interval, dropna, "context", true)
        .map_err(|e| timewindow_error(&e))?;
    let index = dates.iter().map(instant_us).collect::<Result<Vec<_>>>()?;
    Ok((index, values))
}

/// `ElecFeeFixed._update_data`: for each fee key, the value of its windows on the
/// 15-minute grid from the start of the energy management over `prediction.hours` (per Wh
/// for the `_wh` keys: the kWh value divided by 1000), or a single 0.0 at the start where
/// the key has no window.
///
/// # Errors
///
/// The errors of the time windows and of the records.
// WAITING (eos-data provider): `update(sequence, inputs)` of the provider trait.
pub fn update_elecfeefixed(sequence: &mut DataSequence, inputs: &ElecFeeFixedInputs) -> Result<()> {
    for (key, windows) in ELEC_FEE_KEYS.iter().zip(&inputs.windows) {
        if windows.windows.is_empty() {
            // update_value(None, ...) normalizes the date through to_datetime(None).
            let start = match &inputs.horizon.ems_start {
                Some(dt) => dt.clone(),
                None => crate::common::now_in(&eos_time::datetimeutil::Input::None)?,
            };
            sequence.update_value(&start, vec![((*key).to_owned(), Value::Float(0.0))])?;
            continue;
        }
        let start = ems_start(&inputs.horizon)?;
        let end = add_hours(start, inputs.horizon.hours, true)?;
        let (index, mut values) = window_series(windows, start, &end, true)?;
        if key.ends_with("_wh") {
            for value in &mut values {
                *value /= 1000.0;
            }
        }
        sequence.key_from_series(
            key,
            &Series::new(Some((*key).to_owned()), index, Column::Float(values)),
        )?;
    }
    Ok(())
}
