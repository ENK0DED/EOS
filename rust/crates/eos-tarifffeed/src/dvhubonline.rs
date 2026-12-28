//! `prediction/feedintariffdvhubonline.py`: day-ahead market prices of dvhub.online as
//! feed-in tariff.

use eos_data::DataError;
use eos_data::sequence::DataSequence;
use eos_data::series::{Column, Series};
use eos_pricefeed::RequestCache;
use eos_pricefeed::priceabc::{FEE_INTERVAL_US, PriceKeys};
use eos_pydantic::value::{Int, Value};
use eos_pydantic_time::value::to_input;
use eos_requests::{Arguments, Seconds, Timeout, Transport};
use eos_time::datetimeutil::Input;

use crate::common::{
    Horizon, PriceSeries, Result, Sleep, check_body, date_text, datetime_at, datetime_of,
    duration_text, get_with_retries, now_in, request_error,
};
use crate::feedintariff::{GROSS_KEY, ProviderState, RAW_KEY, store_gross_with};
use crate::store::key_from_price_series;

/// `FeedInTariffDvhubOnline.provider_id()`.
pub const PROVIDER_ID: &str = "FeedInTariffDvhubOnline";

/// `FeedInTariffDvhubOnline.historic_hours_min()`.
pub const HISTORIC_HOURS_MIN: i64 = 48;

/// What `FeedInTariffDvhubOnline._update_data` reads from outside itself.
#[derive(Clone, Debug)]
pub struct DvhubOnlineInputs {
    /// `config.feedintariff.dvhubonline.base_url`.
    pub base_url: String,
    /// `config.feedintariff.dvhubonline.zone`.
    pub zone: String,
    /// The start and horizon.
    pub horizon: Horizon,
}

/// The URL of `_request_forecast(start_date, end_date)`.
#[must_use]
pub fn request_url(inputs: &DvhubOnlineInputs, start_date: &str, end_date: &str) -> String {
    format!(
        "{}/api/prices?start={start_date}&end={end_date}&zone={}",
        inputs.base_url, inputs.zone
    )
}

/// `_request_forecast(start_date, end_date)` without the cache of `cache_request`
/// returning a dictionary whose `data` is a list.
///
/// # Errors
///
/// The errors of the request (three attempts on `Timeout` and `ConnectionError`), the
/// `JSONDecodeError` of the body, `ValueError("Unexpected dvhub.online price API response
/// shape from <url>")`.
pub fn request_forecast(
    transport: &dyn Transport,
    inputs: &DvhubOnlineInputs,
    start_date: &str,
    end_date: &str,
    sleep: Sleep<'_>,
    state: &mut ProviderState,
) -> Result<Value> {
    let url = request_url(inputs, start_date, end_date);
    let arguments = Arguments {
        headers: Some(vec![(
            "accept".to_owned(),
            Some("application/json".to_owned()),
        )]),
        timeout: Timeout::pair(Some(Seconds::Int(5)), Some(Seconds::Int(60))),
        ..Arguments::default()
    };
    let data = get_with_retries(transport, &url, &arguments, sleep, |response| {
        check_body(&response.content)?;
        let data = response.json().map_err(|e| request_error(&e))?;
        let shaped = match &data {
            Value::Dict(dict) => {
                matches!(dict.get(&Value::Str("data".into())), Some(Value::List(_)))
            }
            _ => false,
        };
        if !shaped {
            return Err(DataError::value(format!(
                "Unexpected dvhub.online price API response shape from {url}"
            )));
        }
        Ok(data)
    })?;
    state.update_datetime = Some(now_in(&inputs.horizon.zone_input())?);
    Ok(data)
}

/// `float(value)` of a JSON value: `None` for the `TypeError` and `ValueError` the provider
/// skips.
fn py_float(value: &Value) -> Result<Option<f64>> {
    Ok(match value {
        Value::Float(f) => Some(*f),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        #[allow(clippy::cast_precision_loss)]
        Value::Int(Int::Small(i)) => Some(*i as f64),
        Value::Int(Int::Big(big)) => {
            // Correctly rounded, as `float(int)`; beyond the floats an `OverflowError`.
            let f: f64 = big.to_string().parse().unwrap_or(f64::INFINITY);
            if f.is_infinite() {
                return Err(DataError::new(
                    "OverflowError",
                    "int too large to convert to float",
                ));
            }
            Some(f)
        }
        Value::Str(text) => eos_time::pystr::float(text).ok(),
        _ => None,
    })
}

/// The input of `to_datetime(entry["ts"])`. A list or dict is refused by `to_datetime`
/// with a `ValueError` whatever it holds, so its items are not converted.
fn ts_input(value: &Value) -> Input {
    match value {
        Value::List(_) | Value::Tuple(_) => Input::List(Vec::new()),
        Value::Dict(_) => Input::Dict(Vec::new()),
        other => to_input(other).unwrap_or(Input::List(Vec::new())),
    }
}

/// `_parse_data(dvhub_data)`: `{ts, price}` entries of `data` (EUR/MWh) as a series of
/// EUR/Wh; an entry that is no dict, lacks a key, or whose `ts` or `price` raises a
/// `TypeError` or `ValueError` is skipped.
///
/// # Errors
///
/// What `to_datetime` raises besides those (`OverflowError` of a time stamp out of range),
/// the `OverflowError` of a price beyond the floats.
pub fn parse_data(data: &Value, horizon: &Horizon) -> Result<PriceSeries> {
    let zone = horizon.zone_input();
    let mut series = PriceSeries::default();
    let entries: &[Value] = match data {
        Value::Dict(dict) => match dict.get(&Value::Str("data".into())) {
            Some(Value::List(items)) => items,
            _ => &[],
        },
        _ => &[],
    };
    for entry in entries {
        let Value::Dict(entry) = entry else {
            continue;
        };
        let Some(ts) = entry.get(&Value::Str("ts".into())) else {
            continue;
        };
        let orig_datetime = match datetime_of(&ts_input(ts), &zone) {
            Ok(dt) => dt,
            Err(error)
                if error.is_value_error() || error.is_type_error() || error.is_key_error() =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        let Some(price) = entry.get(&Value::Str("price".into())) else {
            continue;
        };
        let Some(price_eur_per_mwh) = py_float(price)? else {
            continue;
        };
        series.set(orig_datetime, price_eur_per_mwh / 1_000_000.0)?;
    }
    Ok(series)
}

/// The price hooks: this provider only serves published prices, so a missing slot has no
/// price with fees either.
pub const KEYS: PriceKeys = PriceKeys {
    fills_gaps: false,
    ..crate::feedintariff::KEYS
};

/// `FeedInTariffDvhubOnline._update_data`: requests two days
/// before the start up to the end of the horizon, replaces the stored slots from then on
/// by the published ones as `feed_in_tariff_raw_wh` and applies fees.
///
/// # Errors
///
/// `ValueError("Start DateTime not set: None")`, the errors of the request and of the
/// parse, `ValueError("No dvhub.online feed-in tariff data available")`.
pub fn update_dvhubonline(
    sequence: &mut DataSequence,
    inputs: &DvhubOnlineInputs,
    state: &mut ProviderState,
    transport: &dyn Transport,
    sleep: Sleep<'_>,
    fees: Option<&mut DataSequence>,
) -> Result<()> {
    update_cached(
        sequence,
        inputs,
        state,
        transport,
        sleep,
        fees,
        RequestCache::default(),
    )
}

/// Update with the current request context and file cache.
pub fn update_cached(
    sequence: &mut DataSequence,
    inputs: &DvhubOnlineInputs,
    state: &mut ProviderState,
    transport: &dyn Transport,
    sleep: Sleep<'_>,
    fees: Option<&mut DataSequence>,
    mut cache: RequestCache<'_>,
) -> Result<()> {
    let Some(start) = inputs.horizon.ems_start.as_ref() else {
        return Err(DataError::value("Start DateTime not set: None"));
    };
    let start_date = date_text(Some(&start.minus_duration(&duration_text("2 days")?)?))?;
    let end_date = date_text(inputs.horizon.end_datetime()?.as_ref())?;
    cache.force_update |= state.source.drop_other(
        &inputs.zone,
        sequence,
        &KEYS,
        &mut state.highest_orig_datetime,
    )?;
    let arguments = format!("{start_date}:{end_date}");
    let data = cache.value(PROVIDER_ID, Some(&arguments), || {
        request_forecast(transport, inputs, &start_date, &end_date, sleep, state)
    })?;
    let series = parse_data(&data, &inputs.horizon)?;
    let (Some(first), Some(last)) = (series.min_instant(), series.max_instant()) else {
        return Err(DataError::value(
            "No dvhub.online feed-in tariff data available",
        ));
    };
    // The response replaces the stored prices, slots it omits are withdrawn.
    let from = datetime_of(&Input::Str(start_date), &inputs.horizon.zone_input())?;
    for key in [RAW_KEY, GROSS_KEY] {
        sequence.key_delete_by_datetime(key, Some(&from), None)?;
    }
    key_from_price_series(sequence, RAW_KEY, &series)?;
    let zone = inputs.horizon.timezone.as_deref();
    let highest = datetime_at(last, zone)?;
    store_gross_with(sequence, &KEYS, fees, &datetime_at(first, zone)?, &highest)?;
    if first == last {
        // Without a second timestamp the planning takes the price for an hourly one.
        sequence.key_from_series(
            GROSS_KEY,
            &Series::new(
                None,
                vec![last + FEE_INTERVAL_US],
                Column::Float(vec![f64::NAN]),
            ),
        )?;
    }
    state.source.updated(&inputs.zone, true);
    state.highest_orig_datetime = Some(highest);
    Ok(())
}
