//! `prediction/feedintariffabc.py`, `prediction/feedintariff.py` and
//! `prediction/feedintarifffixed.py`.
//!
//! The settings models (`FeedInTariffCommonSettings` and the settings of each provider)
//! are those of `eos-providersettings`. The shared price base applies the feed-in hooks.

use eos_data::sequence::DataSequence;
use eos_data::series::{Column, Series};
use eos_pricefeed::priceabc::{PriceKeys, store_gross_series};
use eos_pydantic::value::Value;
use eos_time::datetime::DateTime;
use eos_timewindow::configabc::ValueTimeWindowSequence;

use crate::common::{Horizon, Result, datetime_at, duration_seconds};
use crate::elecfee::{add_hours, ems_start, window_series};

/// The record key of the fee-free series (`_raw_key`).
pub const RAW_KEY: &str = "feed_in_tariff_raw_wh";
/// The record key of the series with fees (`_gross_key`).
pub const GROSS_KEY: &str = "feed_in_tariff_wh";
/// The fee keys the gross series reads (`_fee_keys`).
pub const FEE_KEYS: [&str; 2] = ["elecfee_feedin_amt_wh", "elecfee_feedin_percent_amt"];

/// `FeedInTariffFixed.provider_id()`.
pub const FEED_IN_TARIFF_FIXED: &str = "FeedInTariffFixed";
/// Fixed schedules inherit the prediction provider's zero-hour history requirement.
pub const HISTORIC_HOURS_MIN: i64 = 0;

/// `FeedInTariffProvider.enabled()`: `provider_id() == config.feedintariff.provider`.
#[must_use]
pub fn enabled(provider_id: &str, configured: Option<&str>) -> bool {
    configured == Some(provider_id)
}

/// Price hooks of `FeedInTariffProvider`. Deduct the percentage before the fixed fee.
pub const KEYS: PriceKeys = PriceKeys {
    raw: RAW_KEY,
    gross: GROSS_KEY,
    fees: &FEE_KEYS,
    compute_gross: |raw, fees| match fees {
        [amount, percent] => raw * (100.0 - percent) / 100.0 - amount,
        _ => f64::NAN,
    },
};

/// Recompute gross prices through the last slot, inclusively.
pub(crate) fn store_gross(
    sequence: &mut DataSequence,
    fees: Option<&mut DataSequence>,
    first: &DateTime,
    last: &DateTime,
) -> Result<()> {
    let end = last.plus_duration(&duration_seconds(1)?)?;
    store_gross_series(sequence, &KEYS, fees, Some(first), Some(&end))
}

/// The state a provider keeps on its singleton between two updates.
#[derive(Clone, Debug, Default)]
pub struct ProviderState {
    /// `self.highest_orig_datetime`: the latest time stamp the service delivered.
    pub highest_orig_datetime: Option<DateTime>,
    /// `self.update_datetime`: when the last request succeeded.
    pub update_datetime: Option<DateTime>,
}

/// What `FeedInTariffFixed._update_data` reads from outside itself.
#[derive(Clone, Debug)]
pub struct FeedInTariffFixedInputs {
    /// `config.feedintariff.feedintarifffixed.feed_in_tariff_amt_kwh`.
    pub windows: ValueTimeWindowSequence,
    /// The start and horizon.
    pub horizon: Horizon,
}

/// Store the fixed tariff on the quarter-hour grid, or two zeros without windows.
///
/// # Errors
///
/// The errors of the time windows and of the records.
// WAITING (eos-data provider): `update(sequence, inputs)` of the provider trait.
pub fn update_feedintarifffixed(
    sequence: &mut DataSequence,
    inputs: &FeedInTariffFixedInputs,
    state: &mut ProviderState,
    fees: Option<&mut DataSequence>,
) -> Result<()> {
    let start = ems_start(&inputs.horizon)?;
    let end = add_hours(
        start,
        inputs.horizon.hours,
        !inputs.windows.windows.is_empty(),
    )?;
    if inputs.windows.windows.is_empty() {
        let end = start.plus_duration(&duration_seconds(900)?)?;
        sequence.update_value(start, vec![(RAW_KEY.to_owned(), Value::Float(0.0))])?;
        sequence.update_value(&end, vec![(RAW_KEY.to_owned(), Value::Float(0.0))])?;
        state.highest_orig_datetime = Some(end.clone());
        return store_gross(sequence, fees, start, &end);
    }
    let (index, mut values) = window_series(&inputs.windows, start, &end, false)?;
    for value in &mut values {
        *value /= 1000.0;
    }
    let (Some(&first), Some(&last)) = (index.iter().min(), index.iter().max()) else {
        return Err(eos_data::DataError::type_error(
            "'float' object cannot be interpreted as an integer",
        ));
    };
    sequence.key_from_series(
        RAW_KEY,
        &Series::new(Some(RAW_KEY.to_owned()), index, Column::Float(values)),
    )?;
    let zone = start.timezone_name();
    let highest = datetime_at(last, zone.as_deref())?;
    state.highest_orig_datetime = Some(highest.clone());
    store_gross(
        sequence,
        fees,
        &datetime_at(first, zone.as_deref())?,
        &highest,
    )
}
