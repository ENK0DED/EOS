//! `prediction/elecpriceenergycharts.py`: published horizon and native-slot forecast.
use crate::{
    DataError, Result,
    elecpriceabc::*,
    priceabc::{MAX_SLOTS, US_PER_SECOND, optional_str, resolution_seconds, sorted_unique},
    service::*,
};
use eos_data::{
    sequence::DataSequence,
    series::Series,
    timestamp::{datetime_in, datetime_utc, instant_us, to_local},
};
use eos_pydantic::{
    schema::{Field, ModelBuilder, ModelClass, ModelValidatorFn, Type},
    value::{ModelInstance, Value},
};
use eos_requests::{Arguments, Seconds, Timeout, Transport};
use eos_time::{
    datetime::{DateTime, Units},
    datetimeutil::Input,
    timedelta::Num,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

/// Provider id in the prediction registry.
pub const PROVIDER_ID: &str = "ElecPriceEnergyCharts";
/// `historic_hours_min` for both day-ahead services.
pub const HISTORIC_HOURS_MIN: i64 = 840;

/// The Python module of the messages, also of the providers that inherit the update.
const MODULE: &str = "prediction.elecpriceenergycharts";

/// The validated prices used also by the residual-load engine.
pub struct EnergyChartsElecPrice {
    /// Source and licence.
    pub license_info: String,
    /// Interval starts.
    pub unix_seconds: Vec<i64>,
    /// EUR/MWh quotes.
    pub price: Vec<f64>,
    /// Unit supplied by the service.
    pub unit: String,
    /// Service deprecation notice.
    pub deprecated: bool,
}

/// `EnergyChartsElecPrice`, shared with the feed-in tariff provider.
#[must_use]
pub fn energy_charts_class() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        [
            ("license_info", Type::Str),
            ("unix_seconds", Type::list(Type::Int)),
            ("price", Type::list(Type::Float)),
            ("unit", Type::Str),
            ("deprecated", Type::Bool),
        ]
        .into_iter()
        .fold(
            ModelBuilder::new("EnergyChartsElecPrice"),
            |builder, (key, ty)| builder.field(key, ty, Field::required()),
        )
        .model_validator(
            "_drop_missing_prices",
            ModelValidatorFn::Before(Arc::new(|data: &Value, _| Ok(drop_missing_prices(data)))),
        )
        .build()
    })
}

/// `_validate_data`. The two arrays need not have the same length.
pub fn validate_data(body: &[u8]) -> Result<EnergyChartsElecPrice> {
    let data = validate(body, energy_charts_class(), Service::EnergyCharts)?;
    Ok(EnergyChartsElecPrice {
        license_info: field(&data, "license_info").str(),
        unix_seconds: list(field(&data, "unix_seconds"))
            .iter()
            .map(integer)
            .collect::<Result<_>>()?,
        price: list(field(&data, "price"))
            .iter()
            .map(number)
            .collect::<Result<_>>()?,
        unit: field(&data, "unit").str(),
        deprecated: matches!(field(&data, "deprecated"), Value::Bool(true)),
    })
}

/// `_drop_missing_prices`: a slot without a price is dropped, the others stay usable.
fn drop_missing_prices(data: &Value) -> Value {
    let mut data = data.clone();
    if let Value::Dict(fields) = &mut data
        && let (Some(Value::List(times)), Some(Value::List(prices))) =
            (fields.get_str("unix_seconds"), fields.get_str("price"))
        && prices.iter().any(|p| matches!(p, Value::None))
    {
        let (times, prices) = times
            .iter()
            .zip(prices)
            .filter(|(_, price)| !matches!(price, Value::None))
            .map(|(time, price)| (time.clone(), price.clone()))
            .unzip();
        fields.insert(Value::from("unix_seconds"), Value::List(times));
        fields.insert(Value::from("price"), Value::List(prices));
    }
    data
}

/// `_market()`: the bidding zone of Energy-Charts, the filter and region of SMARD.
#[must_use]
pub fn market(settings: &ModelInstance) -> String {
    let text = |key| settings.get(key).map(Value::str);
    match text("filter_id") {
        Some(filter) => format!("{filter}/{}", text("region").unwrap_or_else(|| "DE".into())),
        None => text("bidding_zone").unwrap_or_else(|| "DE-LU".into()),
    }
}

/// `_parse_data`: zip to the shorter length and convert EUR/MWh to EUR/Wh.
pub fn parse_data(data: &EnergyChartsElecPrice, zone: &str) -> Result<Series> {
    let mut points = BTreeMap::new();
    for (&stamp, &price) in data.unix_seconds.iter().zip(&data.price) {
        let dt = date(Input::Int(stamp), zone)?;
        points.insert(instant_us(&dt)?, price / 1e6);
    }
    Ok(series(points))
}

/// `_coverage_resolution_seconds`: four matching recent deltas override the median.
pub fn coverage_resolution_seconds(stamps: &[i64]) -> i64 {
    let index = sorted_unique(stamps);
    let Some(last) = index.last() else {
        return 3600;
    };
    let recent =
        &index[index.partition_point(|t| *t < last.saturating_sub(86400 * US_PER_SECOND))..];
    let deltas: Vec<_> = recent
        .windows(2)
        .rev()
        .take(5)
        .filter_map(|pair| match pair {
            [a, b] => Some(b - a),
            _ => None,
        })
        .collect();
    for d in &deltas {
        if *d >= US_PER_SECOND
            && 3600 * US_PER_SECOND % d == 0
            && deltas.iter().filter(|v| *v == d).count() >= 4
        {
            return d / US_PER_SECOND;
        }
    }
    resolution_seconds(recent)
}

/// `_has_complete_published_horizon`: before 14:00 only today is required.
pub fn complete(now: &DateTime, highest: i64, resolution: i64) -> Result<bool> {
    let days = if now.n.hour < 14 { 1 } else { 2 };
    let required = now.start_of("day")?.add(&Units {
        days: Num::Int(days),
        ..Units::default()
    })?;
    Ok(highest.saturating_add(resolution.saturating_mul(US_PER_SECOND)) >= instant_us(&required)?)
}

/// Fetch a validated forecast from Energy-Charts.
pub fn request_forecast(
    inputs: &mut PriceInputs<'_>,
    start_date: Option<&str>,
    transport: &dyn Transport,
) -> Result<EnergyChartsElecPrice> {
    let first = match start_date {
        Some(s) => s.to_owned(),
        None => to_local(&past(inputs.start_time()?)?)?.to_date_string()?,
    };
    let zone = inputs
        .settings
        .get("bidding_zone")
        .and_then(|v| v.as_str_like())
        .unwrap_or("DE-LU");
    let url = format!(
        "https://api.energy-charts.info/price?bzn={zone}&start={first}&end={}",
        inputs.end_date()?
    );
    let args = Arguments {
        timeout: Timeout::pair(Some(Seconds::Int(5)), Some(Seconds::Int(60))),
        ..Arguments::default()
    };
    cached(
        inputs,
        PROVIDER_ID,
        start_date,
        format!("{zone}:{:?}", inputs.hours),
        |inputs| {
            get(transport, &url, &args, inputs.wait, |attempt, error| {
                eos_log::warning!(
                    MODULE,
                    "Energy-Charts request attempt {attempt}/3 failed: {error}"
                );
            })
        },
        validate_data,
    )
}

/// Shared published-price update for Energy-Charts, SMARD and residual load.
pub fn update_from(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    transport: &dyn Transport,
    request: impl FnOnce(
        &mut PriceInputs<'_>,
        Option<&str>,
        &dyn Transport,
    ) -> Result<EnergyChartsElecPrice>,
) -> Result<()> {
    update_with_training(
        sequence,
        inputs,
        transport,
        request,
        &mut crate::training::Extrapolation::default(),
    )
}

/// Update with an explicit training window and retain diagnostics for the caller.
pub fn update_with_training(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    transport: &dyn Transport,
    request: impl FnOnce(
        &mut PriceInputs<'_>,
        Option<&str>,
        &dyn Transport,
    ) -> Result<EnergyChartsElecPrice>,
    training: &mut crate::training::Extrapolation,
) -> Result<()> {
    training.reset();
    let now = datetime_in(eos_time::context::now_us(), inputs.timezone)?;
    let market = market(inputs.settings);
    // Without a start nothing can be fetched, so the prices held stay.
    inputs.start_time()?;
    let state = &mut *inputs.state;
    let dropped =
        state
            .source
            .drop_other(&market, sequence, &KEYS, &mut state.highest_orig_datetime)?;
    inputs.force_update |= dropped;
    let start = inputs.start_time()?;
    let mut gross_start = instant_us(start)?;
    let past = past(start)?;
    let mut highest = inputs
        .state
        .highest_orig_datetime
        .as_ref()
        .map(instant_us)
        .transpose()?;
    let mut first = fetch_start(
        sequence,
        KEYS.raw,
        start,
        &past,
        &now,
        highest.filter(|_| !inputs.force_update),
    )?;
    if first.is_some()
        && !inputs.force_update
        && highest.is_some()
        && let Some(until) = inputs.state.source.paused()
    {
        eos_log::info!(
            MODULE,
            "ElecPriceEnergyCharts: the source did not answer, next request not before {}",
            to_local(&datetime_utc(until)?)?.str()?
        );
        first = None;
    }
    if let Some(first) = first {
        // An outage leaves days after the newest published price. Ask from there, so the
        // prices replace what was extrapolated for them.
        let first = match highest {
            Some(last) if last < instant_us(first)? => &datetime_utc(last)?,
            _ => first,
        };
        eos_log::info!(
            MODULE,
            "Update ElecPriceEnergyCharts is needed, last in history: {}, force_update={}, \
             start_datetime={}",
            optional_str(inputs.state.highest_orig_datetime.as_ref())?,
            if inputs.force_update { "True" } else { "False" },
            first.str()?
        );
        let day = to_local(first)?.to_date_string()?;
        inputs.state.source.paused_until_us = None;
        let fetched = request(inputs, Some(&day), transport)
            .and_then(|data| parse_data(&data, inputs.timezone))
            .and_then(|prices| {
                let Some((&from, &last)) = prices.index.first().zip(prices.index.last()) else {
                    return Err(DataError::value(
                        "No Energy-Charts electricity price data available",
                    ));
                };
                // Even at hourly resolution this span cannot fit the history.
                // Reject it before advancing the publication time or writing rows.
                if last.saturating_sub(from) > MAX_SLOTS as i64 * 3600 * US_PER_SECOND {
                    return Err(DataError::not_supported("sparse published price series"));
                }
                let latest = to_local(&datetime_utc(last)?)?;
                store(sequence, &prices, 0)?;
                inputs.state.highest_orig_datetime = Some(latest);
                inputs.state.source.updated(&market, true);
                highest = Some(last);
                gross_start = from;
                Ok(())
            });
        // A port limit must not silently turn a rejected write into a fresh forecast.
        if highest.is_none() || fetched.as_ref().is_err_and(|e| e.class == "NotSupported") {
            fetched?;
        } else if let Err(error) = &fetched {
            inputs.state.source.pause(error);
            eos_log::warning!(
                MODULE,
                "Energy-Charts electricity price update failed ({}); keeping existing history \
                 until {} and extrapolating the remaining slots via ETS.",
                error.log_str(),
                optional_str(inputs.state.highest_orig_datetime.as_ref())?
            );
        }
    } else {
        eos_log::info!(
            MODULE,
            "No Update ElecPriceEnergyCharts is needed, last in history: {}",
            optional_str(inputs.state.highest_orig_datetime.as_ref())?
        );
    }
    let last =
        highest.ok_or_else(|| DataError::value("Highest original datetime not available: None"))?;
    let source = recent_prices(sequence, KEYS.raw, last)?;
    finish(
        sequence,
        inputs,
        &Published {
            gross_start,
            highest: last,
            resolution: resolution_seconds(&source),
            market: crate::training::Market::Exchange,
            store,
            covered: |slots| {
                eos_log::warning!(
                    MODULE,
                    "No electricity price prediction needed. needed_slots={}, hours={}, \
                     resolution_seconds={}, highest_orig_datetime={}, start_datetime={}",
                    slots.needed,
                    slots.hours,
                    slots.resolution,
                    slots.highest,
                    slots.start
                );
            },
        },
        training,
    )
}

/// Refresh the published horizon if needed and extrapolate through the EMS window.
pub fn update(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    transport: &dyn Transport,
) -> Result<()> {
    update_from(sequence, inputs, transport, request_forecast)
}

/// The instants of the published prices the slot size is inferred from: those of the last 96
/// hours, or the last 97 if there are fewer in that time, however old they are.
pub fn recent_prices(sequence: &mut DataSequence, key: &str, last: i64) -> Result<Vec<i64>> {
    let Some(first) = sequence.min_datetime()? else {
        return Ok(Vec::new());
    };
    let first = instant_us(&first)?.min(last);
    let end = datetime_utc(last + US_PER_SECOND)?;
    let mut span = 96 * 3600 * US_PER_SECOND;
    loop {
        // Do not load years of prices to find the last ones.
        let from = last.saturating_sub(span).max(first);
        let index = sequence
            .key_to_raw_series(key, Some(&datetime_utc(from)?), Some(&end), true)?
            .index;
        if index.len() > 96 || from == first {
            return Ok(index);
        }
        span = span.saturating_mul(8);
    }
}

/// Select the normal backfill request, a horizon refresh or no request.
/// The provider's fixed bootstrap period is independent of ETS lookback.
pub fn fetch_start<'a>(
    sequence: &mut DataSequence,
    key: &str,
    start: &'a DateTime,
    past: &'a DateTime,
    now: &DateTime,
    highest: Option<i64>,
) -> Result<Option<&'a DateTime>> {
    let Some(last) = highest else {
        return Ok(Some(past));
    };
    let history = sequence
        .key_to_raw_series(key, Some(past), Some(start), true)?
        .index;
    // A short history is requested again, also if the published prices cover the horizon.
    let threshold = 336 * (3600 / resolution_seconds(&history));
    if history.len() as i64 <= threshold {
        return Ok(Some(past));
    }
    let source = recent_prices(sequence, key, last)?;
    let published = complete(now, last, coverage_resolution_seconds(&source))?;
    Ok((!published).then_some(start))
}
