//! Raw history and forecasting shared by the three market price providers.

use eos_data::DataError;
use eos_data::sequence::DataSequence;
use eos_data::series::{Column, Series};
use eos_data::timestamp::{floor_div, instant_us, to_local};
use eos_pricefeed::priceabc::optional_str;
use eos_pricefeed::training::Extrapolation;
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

/// The provider of a fetch, for its messages.
pub(crate) enum Source<'a> {
    Akkudoktor,
    Tibber,
    /// Energy-Charts and SMARD, with the market of the prices.
    EnergyCharts(&'a str),
}

/// Publish a successful fetch and widen the fee window. An outage retains the old
/// high-water mark, so the caller can still extrapolate from the existing records.
/// Energy-Charts and SMARD remember the market of the prices and pause the
/// requests after an outage.
pub(crate) fn accept(
    sequence: &mut DataSequence,
    state: &mut ProviderState,
    start: &DateTime,
    fetched: Result<PriceSeries>,
    source: Source<'_>,
) -> Result<DateTime> {
    let market = match source {
        Source::EnergyCharts(market) => Some(market),
        _ => None,
    };
    let store = || -> Result<DateTime> {
        let series = fetched?;
        let (Some(first), Some(last)) = (series.min_date(), series.max_date()) else {
            return Err(DataError::value(if market.is_some() {
                "No Energy-Charts feed-in tariff data available"
            } else {
                "No Akkudoktor feed-in tariff data available"
            }));
        };
        key_from_price_series(sequence, RAW_KEY, &series)?;
        if instant_us(last)? - instant_us(first)?
            > eos_pricefeed::priceabc::MAX_SLOTS as i64 * 3600 * US_PER_SECOND
        {
            return Err(DataError::not_supported("sparse published tariff series"));
        }
        state.highest_orig_datetime = Some(match source {
            Source::EnergyCharts(_) => to_local(last)?,
            _ => last.clone(),
        });
        if let Some(market) = market {
            state.source.updated(market, true);
        }
        Ok(
            if market.is_some() || instant_us(first)? < instant_us(start)? {
                first.clone()
            } else {
                start.clone()
            },
        )
    };
    match store() {
        Err(e) if e.class != "NotSupported" && state.highest_orig_datetime.is_some() => {
            let error = e.log_str();
            match source {
                Source::Akkudoktor => eos_log::warning!(
                    "prediction.feedintariffakkudoktor",
                    "Akkudoktor feed-in tariff update failed ({error}); retaining existing data."
                ),
                Source::Tibber => eos_log::warning!(
                    "prediction.feedintarifftibber",
                    "Tibber feed-in tariff update failed ({error}); retaining existing 15-minute \
                     data."
                ),
                Source::EnergyCharts(_) => {
                    state.source.pause(&e);
                    eos_log::warning!(
                        "prediction.feedintariffenergycharts",
                        "Energy-Charts feed-in tariff update failed ({error}); keeping existing \
                         history until {} and extrapolating the remaining slots via ETS.",
                        optional_str(state.highest_orig_datetime.as_ref())?
                    );
                }
            }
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
    training: &mut Extrapolation,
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
    let delta = floor_div(last_us - instant_us(start(horizon)?)?, step);
    let covered = match market {
        Market::EnergyCharts(_) => delta,
        // Negative after an outage: the forecast also has to bridge the slots between the
        // last known price and the start.
        _ => delta + 1,
    };
    let hours = horizon.hours.ok_or_else(|| {
        DataError::type_error(match market {
            Market::Akkudoktor => "unsupported operand type(s) for -: 'NoneType' and 'int'",
            _ => "unsupported operand type(s) for *: 'NoneType' and 'int'",
        })
    })?;
    let needed = hours.saturating_mul(per_hour).saturating_sub(covered);
    if needed <= 0 {
        if let Market::EnergyCharts(_) = market {
            eos_log::warning!(
                "prediction.feedintariffenergycharts",
                "No feed-in tariff prediction needed. needed_slots={needed}, hours={hours}, \
                 resolution_seconds={seconds}, highest_orig_datetime={}, start_datetime={}",
                last.str()?,
                start(horizon)?.str()?
            );
        }
        return store_gross(sequence, fees, first, last);
    }
    let values = training.forecast(
        sequence,
        RAW_KEY,
        last_us,
        seconds,
        needed,
        if matches!(market, Market::Tibber) {
            eos_pricefeed::training::Market::Tibber(None)
        } else {
            eos_pricefeed::training::Market::Exchange
        },
    )?;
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
        accept(
            &mut sequence,
            &mut state,
            &start,
            series(0),
            Source::EnergyCharts("DE-LU"),
        )?;
        accept(
            &mut sequence,
            &mut state,
            &start,
            series(450),
            Source::EnergyCharts("DE-LU"),
        )?;
        let previous = instant_us(state.highest_orig_datetime.as_ref().unwrap())?;
        let error = accept(
            &mut sequence,
            &mut state,
            &start,
            Err(DataError::not_supported("input too large")),
            Source::EnergyCharts("DE-LU"),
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
