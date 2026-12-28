//! `prediction/elecpricesmard.py`: weekly chunks of German day-ahead prices.
use crate::{
    DataError, Result,
    elecpriceabc::*,
    elecpriceenergycharts::{self, EnergyChartsElecPrice},
    priceabc::{MAX_SLOTS, sorted_unique},
    service::*,
};
use eos_data::{
    sequence::DataSequence,
    timestamp::{floor_div, to_local},
};
use eos_pydantic::{schema::Type, value::Value};
use eos_requests::{Arguments, Seconds, Timeout, Transport};
use eos_time::datetimeutil::Input;
use std::collections::BTreeMap;

/// Provider id in the prediction registry.
pub const PROVIDER_ID: &str = "ElecPriceSMARD";
pub use elecpriceenergycharts::HISTORIC_HOURS_MIN;

/// Select chunks by overlap with the requested inclusive interval, in milliseconds.
pub fn chunk_timestamps(stamps: &[i64], start: i64, end: i64) -> Vec<i64> {
    let index = sorted_unique(stamps);
    index
        .iter()
        .enumerate()
        .filter_map(|(i, &t)| {
            (t <= end && index.get(i + 1).is_none_or(|next| *next > start)).then_some(t)
        })
        .collect()
}

/// Validate a chunk index.
pub fn validate_index(body: &[u8]) -> Result<Vec<i64>> {
    let class = required("SmardIndex", [("timestamps", Type::list(Type::Int))]);
    let index = validate(body, &class, Service::Smard("index"))?;
    list(field(&index, "timestamps"))
        .iter()
        .map(integer)
        .collect()
}

/// Creation time and price pairs of a validated SMARD chunk.
pub struct Chunk {
    /// Timestamp in milliseconds.
    pub created: i64,
    /// Nullable EUR/MWh quotes.
    pub series: Vec<(i64, Option<f64>)>,
}

/// Validate and decode a chunk.
pub fn validate_chunk(body: &[u8]) -> Result<Chunk> {
    let meta = required(
        "SmardChunkMetadata",
        [("version", Type::Int), ("created", Type::Int)],
    );
    let class = required(
        "SmardChunk",
        [
            ("meta_data", Type::Model(meta)),
            (
                "series",
                Type::list(Type::Tuple(vec![Type::Int, Type::optional(Type::Float)])),
            ),
        ],
    );
    let chunk = validate(body, &class, Service::Smard("price"))?;
    let mut series = Vec::new();
    for item in list(field(&chunk, "series")) {
        if let [t, p] = list(item) {
            series.push((
                integer(t)?,
                if matches!(p, Value::None) {
                    None
                } else {
                    Some(number(p)?)
                },
            ));
        }
    }
    Ok(Chunk {
        created: integer(field(field(&chunk, "meta_data"), "created"))?,
        series,
    })
}

/// Fetch and normalize SMARD prices for the Energy-Charts pipeline.
pub fn request_forecast(
    inputs: &mut PriceInputs<'_>,
    start_date: Option<&str>,
    transport: &dyn Transport,
) -> Result<EnergyChartsElecPrice> {
    let context = format!(
        "{:?}:{:?}:{}:{}",
        inputs.timezone,
        inputs.hours,
        inputs
            .settings
            .get("filter_id")
            .map_or(String::new(), Value::repr),
        inputs
            .settings
            .get("region")
            .map_or(String::new(), Value::repr)
    );
    cached(
        inputs,
        PROVIDER_ID,
        start_date,
        context,
        |inputs| {
            let data = fetch(inputs, start_date, transport)?;
            let prices: Vec<_> = data
                .price
                .iter()
                .map(|&price| {
                    if price.is_finite() {
                        serde_json::json!(price)
                    } else {
                        serde_json::json!(eos_numeric::pyfmt::float_repr(price))
                    }
                })
                .collect();
            Ok(serde_json::json!({"license_info":data.license_info,"price":prices,"unit":data.unit,"deprecated":false,"unix_seconds":data.unix_seconds}).to_string().into_bytes())
        },
        elecpriceenergycharts::validate_data,
    )
}

fn fetch(
    inputs: &mut PriceInputs<'_>,
    start_date: Option<&str>,
    transport: &dyn Transport,
) -> Result<EnergyChartsElecPrice> {
    let start = inputs.start_time()?;
    let first = match start_date {
        Some(s) => date(Input::Str(s.into()), inputs.timezone)?.start_of("day")?,
        None => past(start)?,
    };
    let end = to_local(&inputs.end()?)?.end_of("day")?;
    let from = (first.timestamp()? * 1000.0) as i64;
    let until = (end.timestamp()? * 1000.0) as i64;
    let id = inputs
        .settings
        .get("filter_id")
        .map_or("4169".into(), Value::str);
    let region = inputs
        .settings
        .get("region")
        .and_then(Value::as_str_like)
        .unwrap_or("DE");
    if region.len() > 128 {
        return Err(DataError::not_supported("SMARD region too long"));
    }
    let base = format!("https://www.smard.de/app/chart_data/{id}/{region}");
    let args = Arguments {
        headers: Some(vec![(
            "User-Agent".into(),
            Some("Akkudoktor-EOS/SMARD price provider".into()),
        )]),
        timeout: Timeout::pair(Some(Seconds::Int(5)), Some(Seconds::Int(30))),
        ..Arguments::default()
    };
    let fetch = |path: &str| {
        let url = format!("{base}/{path}.json");
        get(transport, &url, &args, inputs.wait, |attempt, error| {
            eos_log::warning!(
                "prediction.elecpricesmard",
                "SMARD request attempt {attempt}/3 failed for {}: {error}",
                eos_log::address(&url)
            );
        })
    };
    let index = validate_index(&fetch("index_quarterhour")?)?;
    let stamps = chunk_timestamps(&index, from, until);
    if stamps.is_empty() {
        return Err(DataError::value(
            "SMARD index contains no price chunks for the requested period",
        ));
    }
    if stamps.len() > 16 {
        return Err(DataError::not_supported("too many SMARD chunks"));
    }
    let mut prices = BTreeMap::new();
    let mut created = 0;
    for stamp in stamps {
        let chunk = validate_chunk(&fetch(&format!("{id}_{region}_quarterhour_{stamp}"))?)?;
        created = created.max(chunk.created);
        for (t, p) in chunk.series {
            if let Some(value) = p
                && (from..=until).contains(&t)
            {
                prices.insert(t, value);
                if prices.len() > MAX_SLOTS {
                    return Err(DataError::not_supported("too many SMARD prices"));
                }
            }
        }
    }
    if prices.is_empty() {
        return Err(DataError::value(
            "SMARD response contains no usable day-ahead prices",
        ));
    }
    inputs.state.update_datetime = Some(date(
        Input::Float(created as f64 / 1000.0),
        inputs.timezone,
    )?);
    let (unix_seconds, price) = prices
        .into_iter()
        .map(|(t, p)| (floor_div(t, 1000), p))
        .unzip();
    Ok(EnergyChartsElecPrice {
        license_info: "CC BY 4.0 Bundesnetzagentur | SMARD.de".into(),
        unix_seconds,
        price,
        unit: "EUR/MWh".into(),
        deprecated: false,
    })
}

/// Update the price sequence using SMARD as the day-ahead service.
pub fn update(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    transport: &dyn Transport,
) -> Result<()> {
    elecpriceenergycharts::update_from(sequence, inputs, transport, request_forecast)
}
