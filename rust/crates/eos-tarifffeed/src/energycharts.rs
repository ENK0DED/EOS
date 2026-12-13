//! `prediction/feedintariffenergycharts.py`: exchange prices and direct marketing.

use eos_data::DataError;
use eos_data::timestamp::{datetime_utc, instant_us, to_local};
use eos_data::{sequence::DataSequence, series::Series};
use eos_pricefeed::RequestCache;
use eos_pricefeed::priceabc::{resolution_seconds, sorted_unique};
use eos_requests::{Arguments, Seconds, Timeout, Transport};
use eos_time::datetime::{DateTime, Units};
use eos_time::datetimeutil::Input;
use eos_time::timedelta::Num;

use crate::answers::{EnergyChartsElecPrice, UnixSeconds, validate_energy_charts};
use crate::common::{
    Horizon, PriceSeries, Result, Sleep, US_PER_SECOND, date_text, datetime_of, duration_seconds,
    duration_text, get_with_retries, now_in,
};
use crate::feedintariff::{ProviderState, RAW_KEY, store_gross};
use crate::forecast::{self, Market};

/// Provider id.
pub const PROVIDER_ID: &str = "FeedInTariffEnergyCharts";
/// Five weeks of history.
pub const HISTORIC_HOURS_MIN: i64 = 24 * 35;

/// Settings used by Energy-Charts, including the active purchase price provider.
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
    /// Force the full five-week request even when stored coverage is sufficient.
    pub force_update: bool,
}

impl EnergyChartsInputs {
    fn zone(&self) -> &str {
        self.bidding_zone.as_deref().unwrap_or("DE-LU")
    }

    /// The day-ahead zone of a provider eligible for mirroring.
    #[must_use]
    pub fn purchase_zone(&self) -> Option<&str> {
        match self.elecprice_provider.as_deref()? {
            "ElecPriceEnergyCharts" => Some(&self.elecprice_zone),
            "ElecPriceSMARD" | "ElecPriceResidualLoad" => Some(if self.smard_region == "DE" {
                "DE-LU"
            } else {
                &self.smard_region
            }),
            "ElecPriceAkkudoktor" => Some("DE-LU"),
            _ => None,
        }
    }
}

/// Four matching spacings among the last five override the 24-hour median.
#[must_use]
pub fn coverage_resolution_seconds(index: &[i64]) -> i64 {
    let sorted = sorted_unique(index);
    let Some(last) = sorted.last() else {
        return 3600;
    };
    let pos = sorted.partition_point(|t| *t < last.saturating_sub(86400 * US_PER_SECOND));
    let recent = sorted.get(pos..).unwrap_or_default();
    let deltas: Vec<_> = recent
        .windows(2)
        .rev()
        .take(5)
        .filter_map(|pair| match pair {
            [a, b] => Some(b - a),
            _ => None,
        })
        .collect();
    for &step in &deltas {
        if step >= US_PER_SECOND
            && 3_600_000_000 % step == 0
            && deltas.iter().filter(|d| **d == step).count() >= 4
        {
            return step / US_PER_SECOND;
        }
    }
    resolution_seconds(recent)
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
    let required = now.start_of("day")?.add(&Units {
        days: Num::Int(if now.n.hour < 14 { 1 } else { 2 }),
        ..Units::default()
    })?;
    Ok(
        instant_us(last)?.saturating_add(seconds.saturating_mul(US_PER_SECOND))
            >= instant_us(&required)?,
    )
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
            get_with_retries(transport, &url, &arguments, sleep, |response| {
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

/// Mirror matching purchase prices only when their end is within two slots of the horizon.
pub fn mirror_prices(
    inputs: &EnergyChartsInputs,
    purchase: Option<&mut DataSequence>,
) -> Result<Option<Series>> {
    let start = forecast::start(&inputs.horizon)?;
    if !inputs.direct_marketing_enabled || inputs.purchase_zone() != Some(inputs.zone()) {
        return Ok(None);
    }
    let from = start.minus_duration(&duration_text("48 hours")?)?;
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
    if raw.len() < 2
        || last < instant_us(&end)? - 2 * resolution_seconds(&raw.index) * US_PER_SECOND
    {
        return Ok(None);
    }
    Ok(Some(raw))
}

/// Decide whether to request all history, just the horizon, or nothing.
/// Ignore the predicted tail when inferring the current publication cadence.
fn fetch_start(
    inputs: &EnergyChartsInputs,
    start: &DateTime,
    now: &DateTime,
    highest: Option<&DateTime>,
    index: &[i64],
) -> Result<Option<DateTime>> {
    let past = start.minus_duration(&duration_text("35 days")?)?;
    let Some(last) = highest else {
        return Ok(Some(past));
    };
    let lower = instant_us(&past)?;
    let upper = instant_us(start)?;
    let history: Vec<_> = index
        .iter()
        .copied()
        .filter(|t| *t >= lower && *t < upper)
        .collect();
    let slots_per_hour = 3600 / resolution_seconds(&history);
    if inputs.force_update || history.len() <= (336 * slots_per_hour) as usize {
        return Ok(Some(past));
    }
    let last_us = instant_us(last)?;
    let source: Vec<_> = index.iter().copied().filter(|t| *t <= last_us).collect();
    Ok(
        (!has_complete_published_horizon(now, highest, coverage_resolution_seconds(&source))?)
            .then(|| start.clone()),
    )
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
    let mirror = mirror_prices(inputs, purchase)?;
    update_from(sequence, inputs, state, fees, mirror, |from, state| {
        let values = request_forecast(inputs, from, state, transport, sleep)?;
        parse_data(&values, &inputs.horizon)
    })
}

/// Shared update for Energy-Charts and its SMARD subclass. Read any mirrored
/// purchase series before borrowing fees from the same prediction registry.
pub fn update_from(
    sequence: &mut DataSequence,
    inputs: &EnergyChartsInputs,
    state: &mut ProviderState,
    fees: Option<&mut DataSequence>,
    mirror: Option<Series>,
    fetch: impl FnOnce(&DateTime, &mut ProviderState) -> Result<PriceSeries>,
) -> Result<()> {
    let now = now_in(&inputs.horizon.zone_input())?;
    let start = forecast::start(&inputs.horizon)?;
    if let Some(raw) = mirror
        && let (Some(&first), Some(&last)) = (raw.index.first(), raw.index.last())
    {
        eos_pricefeed::priceabc::write_series(sequence, RAW_KEY, &raw)?;
        return store_gross(sequence, fees, &datetime_utc(first)?, &datetime_utc(last)?);
    }
    let index = if let Some(last) = &state.highest_orig_datetime {
        let until = last.plus_duration(&duration_seconds(1)?)?;
        let end = if instant_us(start)? > instant_us(&until)? {
            start
        } else {
            &until
        };
        sequence
            .key_to_raw_series(RAW_KEY, None, Some(end), true)?
            .index
    } else {
        vec![]
    };
    let mut first = start.clone();
    if let Some(from) = fetch_start(
        inputs,
        start,
        &now,
        state.highest_orig_datetime.as_ref(),
        &index,
    )? {
        let fetched = fetch(&from, state);
        first = forecast::accept(sequence, state, start, fetched, true)?;
    }
    let last = state
        .highest_orig_datetime
        .as_ref()
        .ok_or_else(|| DataError::value("Highest original datetime not available: None"))?;
    let last = to_local(last)?;
    let end = last.plus_duration(&duration_seconds(1)?)?;
    state.highest_orig_datetime = Some(last);
    let source = sequence.key_to_raw_series(RAW_KEY, None, Some(&end), true)?;
    forecast::finish(
        sequence,
        fees,
        &inputs.horizon,
        state,
        &first,
        Market::EnergyCharts(resolution_seconds(&source.index)),
    )
}
