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
        key_from_price_series(sequence, RAW_KEY, &series)?;
        state.highest_orig_datetime = Some(last.clone());
        Ok(
            if energy_charts || instant_us(first)? < instant_us(start)? {
                first.clone()
            } else {
                start.clone()
            },
        )
    };
    match store() {
        Err(e) if e.class != "NotSupported" && state.highest_orig_datetime.is_some() => {
            Ok(start.clone())
        }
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
    let query = SeriesQuery {
        end: Some(last.clone()),
        interval: Some(duration_seconds(seconds)?),
        fill_method: Some("linear".into()),
        ..SeriesQuery::default()
    };
    eos_pricefeed::priceabc::check_span(sequence, &query)?;
    let history = sequence.key_to_array(RAW_KEY, &query)?.as_floats();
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
            "tariff forecast exceeds slot limit",
        ));
    }
    let values = match market {
        Market::Tibber => crate::tibber::predict_missing_prices(&history, needed)?,
        _ => predict(&history, needed, per_hour)?,
    };
    let index = (1..=needed).map(|i| last_us + i * step).collect();
    eos_pricefeed::priceabc::write_series(
        sequence,
        RAW_KEY,
        &Series::new(None, index, Column::Float(values)),
    )?;
    let end = last.plus_duration(&duration_seconds(needed * seconds)?)?;
    store_gross(sequence, fees, first, &end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::feed_in_tariff_record;
    use eos_data::timestamp::datetime_utc;

    #[test]
    fn rejected_write_keeps_previous_publication_and_propagates_limit() -> Result<()> {
        let mut sequence = DataSequence::new(feed_in_tariff_record(), "test");
        let mut state = ProviderState::default();
        let start = datetime_utc(0)?;
        let series = |offset: i64| -> Result<_> {
            let mut rows = PriceSeries::default();
            for i in 0..3000 {
                rows.set(datetime_utc((i * 900 + offset) * US_PER_SECOND)?, 0.0001)?;
            }
            Ok(rows)
        };
        accept(&mut sequence, &mut state, &start, series(0), true)?;
        accept(&mut sequence, &mut state, &start, series(450), true)?;
        let previous = instant_us(state.highest_orig_datetime.as_ref().unwrap())?;
        let error = accept(
            &mut sequence,
            &mut state,
            &start,
            Err(DataError::not_supported("input too large")),
            true,
        )
        .expect_err("a provider limit must propagate");
        assert_eq!(error.class, "NotSupported");
        assert_eq!(
            instant_us(state.highest_orig_datetime.as_ref().unwrap())?,
            previous
        );
        assert_eq!(sequence.len(), 6000);
        Ok(())
    }
}
