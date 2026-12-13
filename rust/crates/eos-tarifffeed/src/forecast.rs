//! Raw history and forecasting shared by the three market price providers.

use eos_data::DataError;
use eos_data::sequence::{DataSequence, SeriesQuery};
use eos_data::series::{Column, Series};
use eos_data::timestamp::{floor_div, instant_us};
use eos_pricefeed::priceabc::{MAX_SLOTS, predict};
use eos_time::datetime::DateTime;

use crate::common::{Horizon, PriceSeries, Result, US_PER_SECOND, duration_seconds};
use crate::feedintariff::{ProviderState, RAW_KEY, store_gross};
use crate::store::key_from_price_series;

pub(crate) fn start(horizon: &Horizon) -> Result<&DateTime> {
    horizon
        .ems_start
        .as_ref()
        .ok_or_else(|| DataError::value("Start DateTime not set: None"))
}

/// Publish a successful fetch and widen the fee window. An outage retains the old
/// high-water mark, so the caller can still extrapolate from the existing records.
pub(crate) fn accept(
    sequence: &mut DataSequence,
    state: &mut ProviderState,
    start: &DateTime,
    fetched: Result<PriceSeries>,
    energy_charts: bool,
) -> Result<DateTime> {
    let store = || -> Result<DateTime> {
        let series = fetched?;
        let (Some(first), Some(last)) = (series.min_date(), series.max_date()) else {
            return Err(DataError::value(if energy_charts {
                "No Energy-Charts feed-in tariff data available"
            } else {
                "No Akkudoktor feed-in tariff data available"
            }));
        };
        state.highest_orig_datetime = Some(last.clone());
        key_from_price_series(sequence, RAW_KEY, &series)?;
        Ok(
            if energy_charts || instant_us(first)? < instant_us(start)? {
                first.clone()
            } else {
                start.clone()
            },
        )
    };
    match store() {
        Err(_) if state.highest_orig_datetime.is_some() => Ok(start.clone()),
        result => result,
    }
}

pub(crate) enum Market {
    Akkudoktor,
    Tibber,
    EnergyCharts(i64),
}

pub(crate) fn finish(
    sequence: &mut DataSequence,
    fees: Option<&mut DataSequence>,
    horizon: &Horizon,
    state: &ProviderState,
    first: &DateTime,
    market: Market,
) -> Result<()> {
    let last = state
        .highest_orig_datetime
        .as_ref()
        .ok_or_else(|| DataError::value("Highest original datetime not available"))?;
    let seconds = match market {
        Market::Akkudoktor => 3600,
        Market::Tibber => 900,
        Market::EnergyCharts(seconds) => seconds,
    };
    if seconds <= 0 || 3600 % seconds != 0 {
        return Err(DataError::not_supported("invalid market cadence"));
    }
    let per_hour = 3600 / seconds;
    let step = seconds * US_PER_SECOND;
    let last_us = instant_us(last)?;
    // key_to_array includes a context point beyond its exclusive upper bound.
    let lower = sequence
        .min_datetime()?
        .as_ref()
        .map(instant_us)
        .transpose()?
        .unwrap_or(last_us);
    let upper = sequence
        .max_datetime()?
        .as_ref()
        .map(instant_us)
        .transpose()?
        .unwrap_or(last_us);
    if (upper.max(last_us) - lower.min(last_us)) / step >= MAX_SLOTS as i64 {
        return Err(DataError::not_supported(
            "tariff history beyond 32768 slots",
        ));
    }
    let history = sequence
        .key_to_array(
            RAW_KEY,
            &SeriesQuery {
                end: Some(last.clone()),
                interval: Some(duration_seconds(seconds)?),
                fill_method: Some("linear".into()),
                ..SeriesQuery::default()
            },
        )?
        .as_floats();
    let delta = floor_div(last_us - instant_us(start(horizon)?)?, step);
    let covered = match market {
        Market::EnergyCharts(_) => delta,
        _ => (delta + 1).max(0),
    };
    let hours = horizon.hours.ok_or_else(|| {
        DataError::type_error(match market {
            Market::Akkudoktor => "unsupported operand type(s) for -: 'NoneType' and 'int'",
            _ => "unsupported operand type(s) for *: 'NoneType' and 'int'",
        })
    })?;
    let needed = hours.saturating_mul(per_hour).saturating_sub(covered);
    if needed <= 0 {
        return store_gross(sequence, fees, first, last);
    }
    if needed > MAX_SLOTS as i64 {
        return Err(DataError::not_supported(
            "tariff forecast beyond 32768 slots",
        ));
    }
    let values = match market {
        Market::Tibber => crate::tibber::predict_missing_prices(&history, needed)?,
        _ => predict(&history, needed, per_hour)?,
    };
    let index = (1..=needed).map(|i| last_us + i * step).collect();
    sequence.key_from_series(RAW_KEY, &Series::new(None, index, Column::Float(values)))?;
    let end = last.plus_duration(&duration_seconds(needed * seconds)?)?;
    store_gross(sequence, fees, first, &end)
}
