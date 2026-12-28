//! `prediction/feedintariffenergycharts.py`: exchange prices and direct marketing.

use std::borrow::Cow;

use eos_data::DataError;
use eos_data::timestamp::{datetime_utc, instant_us, to_local};
use eos_data::{
    sequence::DataSequence,
    series::{Column, Series},
};
use eos_pricefeed::RequestCache;
pub use eos_pricefeed::elecpriceenergycharts::coverage_resolution_seconds;
use eos_pricefeed::priceabc::{optional_str, resolution_seconds};
use eos_requests::{Arguments, Seconds, Timeout, Transport};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::Input;

use crate::answers::{EnergyChartsElecPrice, UnixSeconds, validate_energy_charts};
use crate::common::{
    Horizon, PriceSeries, Result, Sleep, US_PER_SECOND, date_text, datetime_of, duration_seconds,
    duration_text, get_with_retries, now_in,
};
use crate::feedintariff::{KEYS, ProviderState, RAW_KEY, store_gross};
use crate::forecast::{self, Market, Source};

/// The Python module of the messages, also of `FeedInTariffSMARD`.
const MODULE: &str = "prediction.feedintariffenergycharts";

/// Provider id.
pub const PROVIDER_ID: &str = "FeedInTariffEnergyCharts";
/// Five weeks of history.
pub const HISTORIC_HOURS_MIN: i64 = 24 * 35;

/// `SMARD_DAY_AHEAD_FILTER_ID`: the German day-ahead price.
pub const SMARD_DAY_AHEAD_FILTER_ID: i64 = 4169;
/// `MIRROR_HISTORY_HOURS`: the mirrored slots before the start that are always rewritten.
const MIRROR_HISTORY_HOURS: i64 = 48;

/// Settings used by Energy-Charts, including the active purchase price provider.
#[derive(Clone)]
pub struct EnergyChartsInputs {
    /// Start, forecast hours and time zone.
    pub horizon: Horizon,
    /// Feed-in bidding zone, default DE-LU.
    pub bidding_zone: Option<String>,
    /// Whether to try the purchase price series first.
    pub direct_marketing_enabled: bool,
    /// Active electricity price provider id.
    pub elecprice_provider: Option<String>,
    /// Electricity price Energy-Charts bidding zone.
    pub elecprice_zone: String,
    /// SMARD region, also used by the residual load provider.
    pub smard_region: String,
    /// SMARD filter; only [`SMARD_DAY_AHEAD_FILTER_ID`] is the German day-ahead price.
    pub smard_filter_id: i64,
    /// `FeedInTariffSMARD`: the prices come from SMARD, not from the bidding zone.
    pub smard: bool,
    /// Whether the purchase price provider still holds the prices of another market.
    pub purchase_holds_other_market: bool,
    /// Force the full five-week request even when stored coverage is sufficient.
    pub force_update: bool,
}

impl EnergyChartsInputs {
    /// `_bidding_zone()`: of the prices of this provider, also its market.
    fn zone(&self) -> Cow<'_, str> {
        if self.smard {
            self.smard_zone()
        } else {
            self.bidding_zone.as_deref().unwrap_or("DE-LU").into()
        }
    }

    /// `_smard_zone()`: the region, with the "DE" of SMARD as the DE-LU zone. Other filters
    /// than the German day-ahead price are other series, so they match no bidding zone.
    fn smard_zone(&self) -> Cow<'_, str> {
        if self.smard_filter_id != SMARD_DAY_AHEAD_FILTER_ID {
            format!("SMARD {}/{}", self.smard_filter_id, self.smard_region).into()
        } else if self.smard_region == "DE" {
            "DE-LU".into()
        } else {
            self.smard_region.as_str().into()
        }
    }

    /// The day-ahead zone of a provider eligible for mirroring.
    #[must_use]
    pub fn purchase_zone(&self) -> Option<Cow<'_, str>> {
        match self.elecprice_provider.as_deref()? {
            "ElecPriceEnergyCharts" => Some(self.elecprice_zone.as_str().into()),
            "ElecPriceSMARD" | "ElecPriceResidualLoad" => Some(self.smard_zone()),
            "ElecPriceAkkudoktor" => Some("DE-LU".into()),
            _ => None,
        }
    }
}

/// Coverage ends one source slot past the last published start. From 14:00 local
/// time the following calendar day must also be covered, including on DST days.
pub fn has_complete_published_horizon(
    now: &DateTime,
    highest: Option<&DateTime>,
    seconds: i64,
) -> Result<bool> {
    let Some(last) = highest else {
        return Ok(false);
    };
    eos_pricefeed::elecpriceenergycharts::complete(now, instant_us(last)?, seconds)
}

/// Fetch and validate prices from the selected start date through the horizon.
pub fn request_forecast(
    inputs: &EnergyChartsInputs,
    start: &DateTime,
    state: &mut ProviderState,
    transport: &dyn Transport,
    sleep: Sleep<'_>,
) -> Result<EnergyChartsElecPrice> {
    request_cached(
        inputs,
        start,
        state,
        transport,
        sleep,
        RequestCache::default(),
    )
}

/// Apply the provider request cache before parsing market slots.
pub fn request_cached(
    inputs: &EnergyChartsInputs,
    start: &DateTime,
    state: &mut ProviderState,
    transport: &dyn Transport,
    sleep: Sleep<'_>,
    cache: RequestCache<'_>,
) -> Result<EnergyChartsElecPrice> {
    let url = format!(
        "https://api.energy-charts.info/price?bzn={}&start={}&end={}",
        inputs.zone(),
        date_text(Some(start))?,
        date_text(inputs.horizon.end_datetime()?.as_ref())?
    );
    let arguments = Arguments {
        timeout: Timeout::pair(Some(Seconds::Int(5)), Some(Seconds::Int(60))),
        ..Arguments::default()
    };
    let (values, fresh) = cache.bytes(
        PROVIDER_ID,
        Some(&date_text(Some(start))?),
        || {
            let failed = |attempt, error: &str| {
                eos_log::warning!(
                    MODULE,
                    "Energy-Charts request attempt {attempt}/3 failed: {error}"
                );
            };
            get_with_retries(transport, &url, &arguments, sleep, failed, |response| {
                Ok(response.content.clone())
            })
        },
        validate_energy_charts,
    )?;
    if fresh {
        state.update_datetime = Some(now_in(&inputs.horizon.zone_input())?);
    }
    Ok(values)
}

/// Pair fields as Python's zip does and convert EUR/MWh to EUR/Wh.
pub fn parse_data(values: &EnergyChartsElecPrice, horizon: &Horizon) -> Result<PriceSeries> {
    let mut series = PriceSeries::default();
    let zone = horizon.zone_input();
    for (timestamp, price) in values.unix_seconds.iter().zip(&values.price) {
        let UnixSeconds::Int(seconds) = timestamp else {
            return Err(DataError::new(
                "OverflowError",
                "timestamp out of range for platform time_t",
            ));
        };
        let date = datetime_of(&Input::Int(*seconds), &zone)?;
        series.set(date, price / 1_000_000.0)?;
    }
    Ok(series)
}

/// Drop the prices of a previous market, which asks for a forced update, and mirror
/// matching purchase prices only when their end is within two slots of the horizon.
pub fn mirror_prices(
    sequence: &mut DataSequence,
    inputs: &mut EnergyChartsInputs,
    state: &mut ProviderState,
    purchase: Option<&mut DataSequence>,
) -> Result<Option<Series>> {
    // Without a start nothing can be fetched, so the prices held stay.
    let start = forecast::start(&inputs.horizon)?;
    inputs.force_update |= state.source.drop_other(
        &inputs.zone(),
        sequence,
        &KEYS,
        &mut state.highest_orig_datetime,
    )?;
    let Some(purchase_zone) = inputs
        .purchase_zone()
        .filter(|_| inputs.direct_marketing_enabled)
    else {
        return Ok(None);
    };
    if purchase_zone != inputs.zone() {
        if !state.source.zone_warned {
            state.source.zone_warned = true;
            eos_log::warning!(
                MODULE,
                "FeedInTariffEnergyCharts: the electricity price provider uses bidding zone \
                 {purchase_zone} but the feed-in provider uses {}; the feed-in market price is \
                 not mirrored",
                inputs.zone()
            );
        }
        return Ok(None);
    }
    if inputs.purchase_holds_other_market {
        eos_log::warning!(
            MODULE,
            "FeedInTariffEnergyCharts: the {} prices are not updated for bidding zone \
             {purchase_zone} yet; using the own market price series",
            inputs.elecprice_provider.as_deref().unwrap_or("None")
        );
        return Ok(None);
    }
    let from = start.minus_duration(&duration_seconds(HISTORIC_HOURS_MIN * 3600)?)?;
    let hours = inputs
        .horizon
        .hours
        .map_or_else(|| "None".to_owned(), |h| h.to_string());
    let end = start.plus_duration(&duration_text(&format!("{hours} hours"))?)?;
    let Some(purchase) = purchase else {
        return Ok(None);
    };
    let raw = match purchase.key_to_raw_series(
        "elecprice_marketprice_raw_wh",
        Some(&from),
        Some(&end),
        true,
    ) {
        Err(err) if err.is_key_error() => return Ok(None),
        result => result?,
    };
    let Some(&last) = raw.index.last() else {
        return Ok(None);
    };
    if raw.len() < 2 {
        return Ok(None);
    }
    if last < instant_us(&end)? - 2 * resolution_seconds(&raw.index) * US_PER_SECOND {
        eos_log::warning!(
            MODULE,
            "FeedInTariffEnergyCharts: the electricity price series ends at {} before the \
             horizon end {}; using the own market price series",
            to_local(&datetime_utc(last)?)?.str()?,
            end.str()?
        );
        return Ok(None);
    }
    Ok(Some(raw))
}

/// The mirrored prices to write. Rewriting all 35 days on every run is slow: slots older
/// than [`MIRROR_HISTORY_HOURS`] are only written when they differ from the held ones,
/// e.g. after an outage of the price source.
fn changed_prices(sequence: &mut DataSequence, raw: &Series, start: i64) -> Result<Series> {
    let (Some(&first), Some(&last)) = (raw.index.first(), raw.index.last()) else {
        return Ok(raw.clone());
    };
    let held = sequence.key_to_raw_series(
        RAW_KEY,
        Some(&datetime_utc(first)?),
        Some(&datetime_utc(last + US_PER_SECOND)?),
        true,
    )?;
    let old = held.values.as_floats();
    let values = raw.values.as_floats();
    // `np.isclose(raw, old, rtol=1e-9, atol=1e-12)`; a price that is not held differs.
    let differs = raw.index.iter().zip(&values).find(|(stamp, price)| {
        !held
            .index
            .binary_search(stamp)
            .ok()
            .and_then(|i| old.get(i))
            .is_some_and(|old| *price == old || (*price - old).abs() <= 1e-12 + 1e-9 * old.abs())
    });
    let recent = start - MIRROR_HISTORY_HOURS * 3600 * US_PER_SECOND;
    let from = differs.map_or(recent, |(stamp, _)| recent.min(*stamp));
    let skip = raw.index.partition_point(|stamp| *stamp < from);
    Ok(Series::new(
        raw.name.clone(),
        raw.index.iter().skip(skip).copied().collect(),
        Column::Float(values.into_iter().skip(skip).collect()),
    ))
}

/// Mirror or fetch prices, backfill signed gaps, extrapolate and apply fees.
pub fn update_energycharts(
    sequence: &mut DataSequence,
    inputs: &EnergyChartsInputs,
    state: &mut ProviderState,
    transport: &dyn Transport,
    sleep: Sleep<'_>,
    fees: Option<&mut DataSequence>,
    purchase: Option<&mut DataSequence>,
) -> Result<()> {
    let inputs = &mut inputs.clone();
    let mirror = mirror_prices(sequence, inputs, state, purchase)?;
    update_from(sequence, inputs, state, fees, mirror, |from, _, state| {
        let values = request_forecast(inputs, from, state, transport, sleep)?;
        parse_data(&values, &inputs.horizon)
    })
}

/// Shared update for Energy-Charts and its SMARD subclass. Call [`mirror_prices`] before,
/// also because it reads the purchase series of the registry the fees come from.
pub fn update_from(
    sequence: &mut DataSequence,
    inputs: &EnergyChartsInputs,
    state: &mut ProviderState,
    fees: Option<&mut DataSequence>,
    mirror: Option<Series>,
    fetch: impl FnOnce(&DateTime, bool, &mut ProviderState) -> Result<PriceSeries>,
) -> Result<()> {
    update_with_training(
        sequence,
        inputs,
        state,
        fees,
        mirror,
        fetch,
        &mut eos_pricefeed::training::Extrapolation::default(),
    )
}

/// Update with an explicit training window and retain diagnostics for the caller. The
/// request gets its first day and whether it has to bypass the cache.
pub fn update_with_training(
    sequence: &mut DataSequence,
    inputs: &EnergyChartsInputs,
    state: &mut ProviderState,
    fees: Option<&mut DataSequence>,
    mirror: Option<Series>,
    fetch: impl FnOnce(&DateTime, bool, &mut ProviderState) -> Result<PriceSeries>,
    training: &mut eos_pricefeed::training::Extrapolation,
) -> Result<()> {
    training.reset();
    let now = now_in(&inputs.horizon.zone_input())?;
    let start = forecast::start(&inputs.horizon)?;
    let market = inputs.zone();
    let force_update = inputs.force_update;
    if let Some(raw) = mirror {
        let raw = changed_prices(sequence, &raw, instant_us(start)?)?;
        if let (Some(&first), Some(&last)) = (raw.index.first(), raw.index.last()) {
            eos_pricefeed::priceabc::write_series(sequence, RAW_KEY, &raw)?;
            store_gross(sequence, fees, &datetime_utc(first)?, &datetime_utc(last)?)?;
            eos_log::info!(
                MODULE,
                "FeedInTariffEnergyCharts: feed-in market price mirrored from the {} series ({} \
                 slots up to {})",
                inputs.elecprice_provider.as_deref().unwrap_or("None"),
                raw.len(),
                to_local(&datetime_utc(last)?)?.str()?
            );
        }
        state.source.updated(&market, false);
        return Ok(());
    }
    let mut first = start.clone();
    let past = start.minus_duration(&duration_text("35 days")?)?;
    let highest = state
        .highest_orig_datetime
        .as_ref()
        .map(instant_us)
        .transpose()?;
    let mut from = eos_pricefeed::elecpriceenergycharts::fetch_start(
        sequence,
        RAW_KEY,
        start,
        &past,
        &now,
        highest.filter(|_| !force_update),
    )?;
    if from.is_some()
        && !force_update
        && highest.is_some()
        && let Some(until) = state.source.paused()
    {
        eos_log::info!(
            MODULE,
            "FeedInTariffEnergyCharts: the source did not answer, next request not before {}",
            to_local(&datetime_utc(until)?)?.str()?
        );
        from = None;
    }
    if let Some(from) = from {
        // An outage leaves days after the newest published price. Ask from there, so the
        // prices replace what was extrapolated for them.
        let from = match highest {
            Some(last) if last < instant_us(from)? => &datetime_utc(last)?,
            _ => from,
        };
        eos_log::info!(
            MODULE,
            "Update FeedInTariffEnergyCharts is needed, last in history: {}, force_update={}, \
             start_datetime={}",
            optional_str(state.highest_orig_datetime.as_ref())?,
            if force_update { "True" } else { "False" },
            from.str()?
        );
        state.source.paused_until_us = None;
        let fetched = fetch(from, force_update, state);
        first = forecast::accept(
            sequence,
            state,
            start,
            fetched,
            Source::EnergyCharts(&market),
        )?;
    } else {
        eos_log::info!(
            MODULE,
            "No update FeedInTariffEnergyCharts is needed, last in history: {}",
            optional_str(state.highest_orig_datetime.as_ref())?
        );
    }
    let last = state
        .highest_orig_datetime
        .as_ref()
        .ok_or_else(|| DataError::value("Highest original datetime not available: None"))?;
    let source =
        eos_pricefeed::elecpriceenergycharts::recent_prices(sequence, RAW_KEY, instant_us(last)?)?;
    forecast::finish(
        sequence,
        fees,
        &inputs.horizon,
        state,
        &first,
        Market::EnergyCharts(resolution_seconds(&source)),
        training,
    )
}
