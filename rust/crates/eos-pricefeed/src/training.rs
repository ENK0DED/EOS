//! Bounded training shared by the purchase and feed-in providers.

use crate::{
    DataError, Result,
    priceabc::{MAX_SLOTS, US_PER_SECOND, duration_of_seconds, holtwinters_error, median},
};
use eos_data::{
    sequence::{DataSequence, SeriesQuery},
    timestamp::{DbTimestamp, datetime_utc, floor_div},
};
use eos_holtwinters::priceabc::{cap_outliers, fit_ets};

/// What the latest extrapolation actually used. Timestamps are UTC microseconds.
#[derive(Clone, Copy, Debug)]
pub struct TrainingWindow {
    /// Configured number of elapsed 24-hour days.
    pub lookback_days: i64,
    /// First training slot after clipping the available history.
    pub start_us: i64,
    /// Last published slot, included in the fit as in the reference.
    pub end_us: i64,
    /// Seconds per training and forecast slot.
    pub interval_seconds: i64,
    /// Resampled observations used, after any Tibber filtering.
    pub samples: usize,
    /// Number of extrapolated slots.
    pub forecast_slots: i64,
    /// Seasonal cycle in slots, or None for a median forecast.
    pub seasonal_period: Option<i64>,
    /// In-sample RMSE on clipped prices in currency/Wh, absent on nonconvergence.
    pub training_rmse_wh: Option<f64>,
}

/// Provider-specific treatment of the training observations.
#[derive(Clone, Copy)]
pub enum Market {
    /// Standard seasonal thresholds.
    Exchange,
    /// Tibber filters non-finite prices and needs longer seasons. The purchase provider
    /// logs how many prices the answer has: history, today and tomorrow.
    Tibber(Option<[usize; 3]>),
}

impl Market {
    /// The Python module that predicts the prices of this market.
    fn module(self) -> &'static str {
        match self {
            Self::Exchange => "prediction.priceabc",
            Self::Tibber(_) => "prediction.elecpricetibber",
        }
    }

    fn no_data(self) -> DataError {
        eos_log::error!(self.module(), "No data available for prediction");
        DataError::value("No data available")
    }
}

/// Per-update training policy and diagnostics, independent of history retention.
pub struct Extrapolation {
    lookback_days: i64,
    window: Option<TrainingWindow>,
}

impl Default for Extrapolation {
    fn default() -> Self {
        Self {
            lookback_days: 35,
            window: None,
        }
    }
}

impl Extrapolation {
    /// Validate the native prediction.price_lookback_days setting.
    pub fn new(lookback_days: i64) -> Result<Self> {
        if !(1..=365).contains(&lookback_days) {
            return Err(DataError::value(
                "prediction.price_lookback_days must be between 1 and 365",
            ));
        }
        Ok(Self {
            lookback_days,
            window: None,
        })
    }

    /// Maximum number of elapsed days in this provider's training window.
    pub fn lookback_days(&self) -> i64 {
        self.lookback_days
    }

    /// Clear a previous fit when reusing the policy for a new update.
    pub fn reset(&mut self) {
        self.window = None;
    }

    /// The window of the last fit in this update. None means no extrapolation.
    pub fn window(&self) -> Option<TrainingWindow> {
        self.window
    }

    /// Read only the usable history through the slot of the last publication. Never
    /// read the slots of a previous predicted tail.
    pub fn forecast(
        &mut self,
        sequence: &mut DataSequence,
        key: &str,
        highest: i64,
        seconds: i64,
        slots: i64,
        market: Market,
    ) -> Result<Vec<f64>> {
        self.window = None;
        if !(1..=MAX_SLOTS as i64).contains(&slots) || seconds <= 0 || 3600 % seconds != 0 {
            return Err(DataError::not_supported("price forecast size or cadence"));
        }
        let step = seconds * US_PER_SECOND;
        let end = highest.saturating_add(step);
        let lower = end.saturating_sub(self.lookback_days * 86_400 * US_PER_SECOND);
        let mut cursor = DbTimestamp(floor_div(lower, US_PER_SECOND) - 1);
        // Mixed-cadence repricing may have written gross-only records.
        // Never let one of those extend the actual training window.
        let first = loop {
            let Some(t) = sequence
                .db_next_timestamp(cursor)?
                .filter(|t| t.instant() < end)
            else {
                return Err(market.no_data());
            };
            if !eos_data::sequence::is_na(&sequence.key_to_value(key, &t.to_datetime()?, None)?) {
                break t.instant();
            }
            cursor = t;
        };
        if (end - first) / step > MAX_SLOTS as i64 {
            return Err(DataError::not_supported("price training grid too large"));
        }
        // The stored Tibber prices may start within a slot of the forecast.
        let from = match market {
            Market::Tibber(_) => floor_div(first, step) * step,
            Market::Exchange => first,
        };
        let query = SeriesQuery {
            start: Some(datetime_utc(from)?),
            end: Some(datetime_utc(end)?),
            interval: Some(duration_of_seconds(&seconds.to_string())?),
            boundary: "strict".into(),
            fill_method: Some("linear".into()),
            ..SeriesQuery::default()
        };
        let mut history = sequence.key_to_series(key, &query)?.values.as_floats();
        if let Market::Tibber(answer) = market {
            if let Some([past, today, tomorrow]) = answer {
                eos_log::info!(
                    market.module(),
                    "Tibber electricity price input: api_history={past}, api_today={today}, \
                     api_tomorrow={tomorrow}, resolution_seconds={seconds}, \
                     combined_history_slots={}, needed_forecast_slots={slots}.",
                    history.len()
                );
            }
            history.retain(|v| v.is_finite());
        }
        let fit = estimate(
            &history,
            slots,
            3600 / seconds,
            market,
            self.lookback_days == 35,
        )?;
        self.window = Some(TrainingWindow {
            lookback_days: self.lookback_days,
            start_us: first,
            end_us: highest,
            interval_seconds: seconds,
            samples: history.len(),
            forecast_slots: slots,
            seasonal_period: fit.period,
            training_rmse_wh: fit.rmse,
        });
        Ok(fit.values)
    }
}

pub(crate) struct Forecast {
    pub values: Vec<f64>,
    period: Option<i64>,
    rmse: Option<f64>,
}

/// Fit once and retain the optimizer's sum of squared errors. On a failed
/// line search it may refer to a discarded point, so omit that diagnostic.
pub(crate) fn estimate(
    history: &[f64],
    slots: i64,
    rate: i64,
    market: Market,
    five_week_cap: bool,
) -> Result<Forecast> {
    let count = history.len() as i128;
    let rate = i128::from(rate);
    let tibber = matches!(market, Market::Tibber(_));
    let period = if tibber {
        // A strict > 840 hours would never learn weekday/weekend differences
        // at the five-week cap. Unbounded reference calls remain strict.
        if count > 840 * rate || (five_week_cap && count == 840 * rate) {
            Some(168 * rate)
        } else if count > 168 * rate {
            Some(24 * rate)
        } else {
            None
        }
    } else if count >= 336 * rate {
        Some(168 * rate)
    } else if count >= 48 * rate {
        Some(24 * rate)
    } else {
        None
    };
    if history.len() > MAX_SLOTS || period.is_some_and(|p| p > 672) {
        return Err(DataError::not_supported(
            "price training grid or seasonal period too large",
        ));
    }
    let period = period
        .map(i64::try_from)
        .transpose()
        .map_err(|e| DataError::not_supported(e.to_string()))?;
    let (values, squared_error) = if let Some(period) = period {
        if tibber {
            eos_log::info!(
                market.module(),
                "Using {} seasonal ETS forecast for Tibber electricity prices with {count} \
                 historical values.",
                if i128::from(period) == 168 * rate {
                    "weekly"
                } else {
                    "daily"
                }
            );
        }
        let model = fit_ets(history, period).map_err(|e| holtwinters_error(&e))?;
        let optimum = &model.details.optimum;
        (
            model.forecast(slots).map_err(|e| holtwinters_error(&e))?,
            optimum.success.then_some(optimum.fun),
        )
    } else if history.is_empty() {
        return Err(market.no_data());
    } else {
        if tibber {
            eos_log::warning!(
                market.module(),
                "Using median fallback for Tibber electricity prices because only {count} \
                 historical values are available."
            );
        } else {
            eos_log::warning!(
                market.module(),
                "Using median fallback to predict prices with only {count} values."
            );
        }
        let slots = usize::try_from(slots)
            .map_err(|_| DataError::value("negative dimensions are not allowed"))?;
        let clean = cap_outliers(history, 2);
        let value = median(&clean);
        (
            vec![value; slots],
            Some(clean.iter().map(|x| (x - value) * (x - value)).sum()),
        )
    };
    Ok(Forecast {
        values,
        period,
        rmse: squared_error
            .map(|v| (v / history.len() as f64).sqrt())
            .filter(|v| v.is_finite()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elecpriceabc::{KEYS, record_class};
    use eos_data::series::{Column, Series};
    use eos_pydantic::value::Value;

    #[test]
    fn short_lookback_excludes_old_prices_and_prior_forecasts() -> Result<()> {
        let h = 3600 * US_PER_SECOND;
        let mut seq = DataSequence::new(record_class(), "Price");
        let index = vec![-100_000 * h, -24 * h, -23 * h, 0, h, 100_000 * h];
        let raw = Series::new(
            None,
            index,
            Column::Float(vec![500.0, 800.0, 1.0, 24.0, 40.0, 100.0]),
        );
        seq.key_from_series(KEYS.raw, &raw)?;
        let mut training = Extrapolation::new(1)?;
        let forecast = training.forecast(&mut seq, KEYS.raw, 0, 3600, 2, Market::Exchange)?;
        assert_eq!(forecast, [12.5; 2]);
        let fit = training.window().unwrap();
        assert_eq!(fit.start_us, -23 * h);
        assert_eq!(fit.samples, 24);
        assert_eq!(fit.seasonal_period, None);
        assert!((fit.training_rmse_wh.unwrap() - (575.0_f64 / 12.0).sqrt()).abs() < 1e-12);
        assert!(matches!(
            seq.key_to_value(KEYS.raw, &datetime_utc(-100_000 * h)?, None)?,
            Value::Float(500.0)
        ));
        assert_eq!(seq.len(), raw.len());
        for days in [0, 366] {
            assert!(Extrapolation::new(days).is_err());
        }
        Ok(())
    }

    #[test]
    fn tibber_learns_weekday_prices_at_the_five_week_cap() -> Result<()> {
        let q = 900 * US_PER_SECOND;
        let mut seq = DataSequence::new(record_class(), "Tibber");
        let price = |slot: i64| {
            if eos_numeric::py::modulo_int(slot, 672).unwrap() / 96 >= 5 {
                0.00006
            } else {
                0.00012
            }
        };
        let raw = Series::new(
            None,
            (-36 * 96..=0).map(|i| i * q).collect(),
            Column::Float((-36 * 96..=0).map(price).collect()),
        );
        seq.key_from_series(KEYS.raw, &raw)?;
        let mut training = Extrapolation::default();
        let forecast = training.forecast(&mut seq, KEYS.raw, 0, 900, 672, Market::Tibber(None))?;
        let fit = training.window().unwrap();
        assert_eq!(fit.samples, 35 * 96);
        assert_eq!(fit.seasonal_period, Some(672));
        for (i, &v) in forecast.iter().enumerate() {
            // The forecast starts after the newest published slot.
            assert!((v - price(i as i64 + 1)).abs() < 1e-12);
        }
        Ok(())
    }
}
