//! `prediction/elecpricetibber.py`: GraphQL fallback and native-resolution prices.
use crate::{
    DataError, Result,
    elecpriceabc::*,
    priceabc::{MAX_SLOTS, US_PER_SECOND, resolution_seconds},
    service::*,
};
use eos_data::{
    foreign,
    sequence::DataSequence,
    series::Series,
    timestamp::{datetime_utc, floor_div, instant_us},
};
use eos_pydantic::{
    schema::{Field, ModelBuilder, Type},
    value::{Dict, Value},
};
use eos_requests::{Arguments, Seconds, Timeout, Transport};
use std::collections::BTreeMap;

/// Provider id in the prediction registry.
pub const PROVIDER_ID: &str = "ElecPriceTibber";
const MODULE: &str = "prediction.elecpricetibber";
/// Minimum history retained for weekly extrapolation.
pub const HISTORIC_HOURS_MIN: i64 = 840;
/// Endpoint for both requests.
pub const URL: &str = "https://api.tibber.com/v1-beta/gql";
/// Hourly fallback query.
pub const QUERY: &str = "
query TibberPriceInfo {
  viewer {
    homes {
      id
      currentSubscription {
        priceInfo {
          today {
            startsAt
            total
            energy
          }
          tomorrow {
            startsAt
            total
            energy
          }
        }
        priceInfoRange(resolution: QUARTER_HOURLY, last: 672) {
          nodes {
            startsAt
            total
            energy
          }
        }
      }
    }
  }
}
";

fn points(name: &str, keys: &[&str], ty: &Type) -> Type {
    Type::Model(
        keys.iter()
            .fold(ModelBuilder::new(name), |builder, key| {
                builder.field(
                    key,
                    Type::list(ty.clone()),
                    Field::factory("list", || Value::List(Vec::new())),
                )
            })
            .build(),
    )
}

/// Validate all homes before checking for GraphQL errors. An error passes on the plain words
/// of the service, without the access `token` of the request.
pub fn validate_data(body: &[u8], token: &str) -> Result<Value> {
    let point = Type::Model(
        ModelBuilder::new("TibberPricePoint")
            .field("startsAt", Type::Str, Field::required())
            .field("total", Type::Float, Field::required())
            .field(
                "energy",
                Type::optional(Type::Float),
                Field::default(Value::None),
            )
            .build(),
    );
    let info = points("TibberPriceInfo", &["today", "tomorrow"], &point);
    let range = points("TibberPriceConnection", &["nodes"], &point);
    let sub = ModelBuilder::new("TibberSubscription")
        .field(
            "priceInfo",
            Type::optional(info),
            Field::default(Value::None),
        )
        .field(
            "priceInfoRange",
            Type::optional(range),
            Field::default(Value::None),
        )
        .build();
    let home = ModelBuilder::new("TibberHome")
        .field("id", Type::Str, Field::required())
        .field(
            "currentSubscription",
            Type::optional(Type::Model(sub)),
            Field::default(Value::None),
        )
        .build();
    let viewer = points("TibberViewer", &["homes"], &Type::Model(home));
    let data = required("TibberData", [("viewer", viewer)]);
    let error = required("TibberGraphQLError", [("message", Type::Str)]);
    let class = ModelBuilder::new("TibberGraphQLResponse")
        .field(
            "data",
            Type::optional(Type::Model(data)),
            Field::default(Value::None),
        )
        .field(
            "errors",
            Type::optional(Type::list(Type::Model(error))),
            Field::default(Value::None),
        )
        .build();
    let response = validate(body, &class, Service::Tibber)?;
    let errors = list(field(&response, "errors"));
    if !errors.is_empty() {
        let messages = errors
            .iter()
            .map(|e| field(e, "message").str())
            .collect::<Vec<_>>()
            .join("; ");
        let text = format!(
            "Tibber GraphQL error: {}",
            foreign::plain(&messages, &[token])
        );
        eos_log::error!(MODULE, "{text}");
        return Err(DataError::value(text));
    }
    Ok(response)
}

/// `_select_home(response).currentSubscription`.
fn subscription<'a>(response: &'a Value, home_id: Option<&str>) -> Result<&'a Value> {
    let data = field(response, "data");
    if matches!(data, Value::None) {
        return Err(DataError::value("Tibber response does not contain data"));
    }
    let id = home_id.filter(|s| !s.is_empty());
    for home in list(field(field(data, "viewer"), "homes")) {
        if let Some(id) = id
            && field(home, "id").as_str_like() != Some(id)
        {
            continue;
        }
        let sub = field(home, "currentSubscription");
        if matches!(sub, Value::None) {
            if let Some(id) = id {
                return Err(DataError::value(format!(
                    "Tibber home '{id}' has no current subscription"
                )));
            }
            continue;
        }
        return Ok(sub);
    }
    Err(DataError::value(if id.is_some() {
        "Tibber home_id not found"
    } else {
        "No Tibber home with a current subscription found"
    }))
}

/// The selected subscription's history, today and tomorrow lists, in overwrite order.
pub fn price_groups<'a>(response: &'a Value, home_id: Option<&str>) -> Result<[&'a [Value]; 3]> {
    let sub = subscription(response, home_id)?;
    let info = field(sub, "priceInfo");
    Ok([
        list(field(field(sub, "priceInfoRange"), "nodes")),
        list(field(info, "today")),
        list(field(info, "tomorrow")),
    ])
}

/// Parse and normalize prices. The initial assignments already collapse duplicate instants.
pub fn parse_data(response: &Value, home_id: Option<&str>, zone: &str) -> Result<Series> {
    let groups = price_groups(response, home_id)?;
    let info = field(subscription(response, home_id)?, "priceInfo");
    if !matches!(info, Value::None) && groups[2].is_empty() {
        eos_log::warning!(MODULE, "Tibber tomorrow prices not available yet");
    }
    let mut prices = BTreeMap::new();
    for (index, row) in groups.into_iter().flatten().enumerate() {
        let dt = stamp(row, "startsAt", index, zone)?;
        prices.insert(instant_us(&dt)?, number(field(row, "total"))? / 1000.0);
        if prices.len() > MAX_SLOTS {
            return Err(DataError::not_supported("too many Tibber prices"));
        }
    }
    if prices.is_empty() {
        return Err(DataError::value("Tibber response contains no price points"));
    }
    prices.retain(|_, price| !price.is_nan());
    if prices.is_empty() {
        return Err(DataError::value(
            "Tibber response contains no usable price points",
        ));
    }
    Ok(series(prices))
}

/// `_published_resolution_seconds`: the slot size of the prices of today and tomorrow.
/// The hourly fallback query still returns a quarter-hourly history, so the slot size of
/// the whole series may differ.
pub fn published_resolution_seconds(
    response: &Value,
    home_id: Option<&str>,
    prices: &Series,
) -> Result<i64> {
    let [_, today, tomorrow] = price_groups(response, home_id)?;
    if today.len() + tomorrow.len() < 2 {
        return Ok(resolution_seconds(&prices.index));
    }
    let index = today
        .iter()
        .chain(tomorrow)
        .enumerate()
        .map(|(index, row)| instant_us(&stamp(row, "startsAt", index, "UTC")?))
        .collect::<Result<Vec<_>>>()?;
    Ok(resolution_seconds(&index))
}

/// `_store_raw_prices`: stores the prices and drops the older ones within their slots.
/// After a change from quarter-hourly to hourly prices, those of an earlier update would
/// otherwise stay between the new ones. Older prices in a gap of the series stay.
fn store_raw_prices(sequence: &mut DataSequence, prices: &Series, seconds: i64) -> Result<()> {
    let slot = seconds * US_PER_SECOND;
    let (Some(&first), Some(&last)) = (prices.index.first(), prices.index.last()) else {
        return Ok(());
    };
    let stored = sequence
        .key_to_raw_series(
            KEYS.raw,
            Some(&datetime_utc(first)?),
            Some(&datetime_utc(last + slot)?),
            true,
        )?
        .index;
    let mut superseded: Vec<i64> = stored
        .into_iter()
        .filter_map(|stamp| {
            let after = prices.index.partition_point(|t| *t <= stamp);
            let start = *prices.index.get(after.checked_sub(1)?)?;
            (start < stamp && stamp < start + slot).then_some(start)
        })
        .collect();
    superseded.dedup();
    for start in superseded {
        sequence.key_delete_by_datetime(
            KEYS.raw,
            Some(&datetime_utc(start + US_PER_SECOND)?),
            Some(&datetime_utc(start + slot)?),
        )?;
    }
    store(sequence, prices, seconds)
}

/// Tibber uses strict thresholds of seven and thirty-five days, ignoring non-finite prices.
pub fn predict_missing_prices(history: &[f64], slots: i64, rate: i64) -> Result<Vec<f64>> {
    if history.len() > MAX_SLOTS
        || !(0..=MAX_SLOTS as i64).contains(&slots)
        || !(1..=3600).contains(&rate)
    {
        return Err(DataError::not_supported("Tibber history or forecast size"));
    }
    let history: Vec<_> = history.iter().copied().filter(|v| v.is_finite()).collect();
    crate::training::estimate(
        &history,
        slots,
        rate,
        crate::training::Market::Tibber(None),
        false,
    )
    .map(|fit| fit.values)
}

/// Request quarter-hourly prices, retrying with the older query on rejection.
pub fn request_forecast(inputs: &mut PriceInputs<'_>, transport: &dyn Transport) -> Result<Value> {
    let context = inputs
        .settings
        .get("access_token")
        .map_or(String::new(), Value::repr);
    let token = access_token(inputs).unwrap_or_default().to_owned();
    cached(
        inputs,
        PROVIDER_ID,
        None,
        context,
        |inputs| fetch(inputs, transport),
        |body| validate_data(body, &token),
    )
}

fn access_token<'a>(inputs: &PriceInputs<'a>) -> Option<&'a str> {
    inputs.settings.get("access_token")?.as_str_like()
}

/// What Tibber says of a rejected query: the plain words of its own error messages. The
/// reference quotes the answer, which can hold prices, the id and the address of the home.
fn rejection(body: &[u8], token: &str) -> String {
    let answer = bounded(body)
        .ok()
        .and_then(|text| eos_coremodel::pyjson::loads(text).ok());
    let errors = match &answer {
        Some(Value::Dict(answer)) => answer.get_str("errors").map_or(&[][..], list),
        _ => &[],
    };
    let messages: Vec<&str> = errors
        .iter()
        .filter_map(|error| match error {
            Value::Dict(error) => error.get_str("message")?.as_str_like(),
            _ => None,
        })
        .collect();
    if messages.is_empty() {
        return format!("an answer of {} bytes without an error message", body.len());
    }
    foreign::plain(&messages.join("; "), &[token])
}

fn fetch(inputs: &PriceInputs<'_>, transport: &dyn Transport) -> Result<Vec<u8>> {
    let token = access_token(inputs)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| DataError::value("Tibber access_token is required"))?;
    if token.len() > 8192 {
        return Err(DataError::not_supported("Tibber header too large"));
    }
    let quarter = QUERY.replace("priceInfo {", "priceInfo(resolution: QUARTER_HOURLY) {");
    for (i, query) in [quarter.as_str(), QUERY].into_iter().enumerate() {
        let args = Arguments {
            headers: Some(vec![
                ("Authorization".into(), Some(format!("Bearer {token}"))),
                ("Content-Type".into(), Some("application/json".into())),
            ]),
            json: Some(Value::Dict(Dict::from_str_pairs(vec![(
                "query".into(),
                Value::from(query),
            )]))),
            timeout: Timeout::both(Seconds::Int(30)),
            ..Arguments::default()
        };
        let response = eos_requests::post(transport, URL, &args).map_err(http)?;
        if i == 0 && (!response.ok() || response.content.windows(8).any(|s| s == b"\"errors\"")) {
            eos_log::info!(
                MODULE,
                "Tibber rejected the quarter-hourly priceInfo query (HTTP {}): {} - falling back \
                 to hourly today/tomorrow prices.",
                response.status_code,
                rejection(&response.content, token)
            );
            continue;
        }
        response.raise_for_status().map_err(http)?;
        return Ok(response.content);
    }
    Err(DataError::runtime("No Tibber GraphQL query was attempted"))
}

/// Fetch and extend the total price before applying configured consumption fees.
pub fn update(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    transport: &dyn Transport,
) -> Result<()> {
    update_with_training(
        sequence,
        inputs,
        transport,
        &mut crate::training::Extrapolation::default(),
    )
}

/// Update with an explicit training window and retain diagnostics for the caller.
pub fn update_with_training(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    transport: &dyn Transport,
    training: &mut crate::training::Extrapolation,
) -> Result<()> {
    training.reset();
    let response = request_forecast(inputs, transport)?;
    let start = instant_us(inputs.start_time()?)?;
    let home_id = inputs.settings.get("home_id").and_then(Value::as_str_like);
    let counts = price_groups(&response, home_id)?.map(<[Value]>::len);
    let prices = parse_data(&response, home_id, inputs.timezone)?;
    let resolution = published_resolution_seconds(&response, home_id, &prices)?;
    // A quarter-hourly history may reach into the last hourly slot: the forecast starts
    // after it.
    let slot = resolution * US_PER_SECOND;
    let highest = prices
        .index
        .last()
        .map(|last| floor_div(*last, slot) * slot)
        .ok_or_else(|| DataError::value("Highest original datetime not available: None"))?;
    let gross_start = start.min(prices.index.first().copied().unwrap_or(start));
    store_raw_prices(sequence, &prices, resolution)?;
    finish(
        sequence,
        inputs,
        &Published {
            gross_start,
            highest,
            resolution,
            market: crate::training::Market::Tibber(Some(counts)),
            store: store_raw_prices,
            covered: |slots| {
                eos_log::warning!(
                    MODULE,
                    "No prediction needed. needed_slots={}, hours={}, slots_per_hour={}, \
                     highest_orig_datetime={}, start_datetime={}",
                    slots.needed,
                    slots.hours,
                    3600 / slots.resolution,
                    slots.highest,
                    slots.start
                );
            },
        },
        training,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rejection_passes_on_plain_words_only() {
        let token = "geheimnis";
        for (body, said) in [
            (
                r#"{"errors":[{"message":"No access for \u0067eheimnis"},{"message":"at 4.8137154e1"}]}"#,
                "No access for … at …",
            ),
            (
                r#"{"errors":[]}"#,
                "an answer of 13 bytes without an error message",
            ),
        ] {
            assert_eq!(rejection(body.as_bytes(), token), said);
        }
        let body = br#"{"errors":[{"message":"No access for example%2BPriva, ToKeN A1B2C3D4"}]}"#;
        let (error, logged) =
            eos_log::capture(eos_log::Level::Debug, || validate_data(body, token).err());
        let said = "Tibber GraphQL error: No access for … ToKeN …";
        assert_eq!(error, Some(DataError::value(said)));
        assert_eq!(logged[0].message, said);
    }
}
