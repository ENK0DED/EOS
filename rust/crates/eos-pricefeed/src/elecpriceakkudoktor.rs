//! `prediction/elecpriceakkudoktor.py`: cent/kWh quotes and hourly prediction.
use crate::{DataError, Result, elecpriceabc::*, service::*};
use eos_data::{
    sequence::DataSequence,
    series::Series,
    timestamp::{instant_us, to_local},
};
use eos_pydantic::schema::Type;
use eos_requests::{Arguments, Seconds, Timeout, Transport};
use eos_time::{datetime::DateTime, datetimeutil::Input};
use std::collections::BTreeMap;

/// Provider id in the prediction registry.
pub const PROVIDER_ID: &str = "ElecPriceAkkudoktor";

/// Validate the response and collect prices. The original maximum uses wall-clock
/// comparison even when two local hours repeat.
pub fn validate_data(body: &[u8]) -> Result<eos_pydantic::value::Value> {
    let meta = required(
        "AkkudoktorElecPriceMeta",
        ["start_timestamp", "end_timestamp", "start", "end"].map(|key| (key, Type::Str)),
    );
    let item = required(
        "AkkudoktorElecPriceValue",
        [
            ("start_timestamp", Type::Int),
            ("end_timestamp", Type::Int),
            ("start", Type::Str),
            ("end", Type::Str),
            ("marketprice", Type::Float),
            ("unit", Type::Str),
            ("marketpriceEurocentPerKWh", Type::Float),
        ],
    );
    let schema = required(
        "AkkudoktorElecPrice",
        [
            ("meta", Type::Model(meta)),
            ("values", Type::list(Type::Model(item))),
        ],
    );
    validate(body, &schema, Service::Akkudoktor)
}

/// Collect converted prices and the maximum local timestamp.
pub fn parse_data(response: &eos_pydantic::value::Value, zone: &str) -> Result<(Series, DateTime)> {
    let mut highest: Option<DateTime> = None;
    let mut points = BTreeMap::new();
    for row in list(field(response, "values")) {
        let dt = date(Input::Str(field(row, "start").str()), zone)?;
        if match &highest {
            None => true,
            Some(previous) => dt.py_cmp(previous)?.is_gt(),
        } {
            highest = Some(dt.clone());
        }
        points.insert(
            instant_us(&dt)?,
            number(field(row, "marketpriceEurocentPerKWh"))? / 100_000.0,
        );
    }
    Ok((
        series(points),
        highest.ok_or_else(|| {
            let text = "Highest original datetime not available: None";
            eos_log::error!("prediction.elecpriceakkudoktor", "{text}");
            DataError::value(text)
        })?,
    ))
}

/// Fetch, store and extend the price series, then recompute fees.
pub fn update(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    transport: &dyn Transport,
) -> Result<()> {
    update_with_timezone(sequence, inputs, transport, Some(inputs.timezone))
}

/// Use the configured timezone in the request and its cache key. The service
/// expects the literal "None" when the location has no zone, even when the
/// caller uses UTC for timestamp conversion.
pub fn update_with_timezone(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    transport: &dyn Transport,
    configured_zone: Option<&str>,
) -> Result<()> {
    update_with_training(
        sequence,
        inputs,
        transport,
        configured_zone,
        &mut crate::training::Extrapolation::default(),
    )
}

/// Update with an explicit training window and retain diagnostics for the caller.
pub fn update_with_training(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    transport: &dyn Transport,
    configured_zone: Option<&str>,
    training: &mut crate::training::Extrapolation,
) -> Result<()> {
    training.reset();
    let timezone = configured_zone.unwrap_or("None");
    let start = inputs.start_time()?;
    let start_us = instant_us(start)?;
    let first = to_local(&past(start)?)?.to_date_string()?;
    let url = format!(
        "https://api.akkudoktor.net/prices?start={first}&end={}&tz={}",
        inputs.end_date()?,
        timezone
    );
    let data = cached(
        inputs,
        PROVIDER_ID,
        None,
        format!("{timezone:?}:{:?}", inputs.hours),
        |_| {
            let response = eos_requests::get(
                transport,
                &url,
                &Arguments {
                    timeout: Timeout::both(Seconds::Int(10)),
                    ..Arguments::default()
                },
            )
            .map_err(http)?;
            response.raise_for_status().map_err(http)?;
            Ok(response.content)
        },
        validate_data,
    )?;
    let (prices, highest) = parse_data(&data, inputs.timezone)?;
    let end = instant_us(&highest)?;
    let gross_start = start_us.min(prices.index.first().copied().unwrap_or(start_us));
    store(sequence, &prices, 3600)?;
    inputs.state.highest_orig_datetime = Some(highest);
    finish(
        sequence,
        inputs,
        &Published {
            gross_start,
            highest: end,
            resolution: 3600,
            market: crate::training::Market::Exchange,
            store,
            covered: |slots| {
                eos_log::warning!(
                    "prediction.elecpriceakkudoktor",
                    "No prediction needed. needed_hours={}, hours={}, highest_orig_datetime {}, \
                     start_datetime {}",
                    slots.needed,
                    slots.hours,
                    slots.highest,
                    slots.start
                );
            },
        },
        training,
    )
}
