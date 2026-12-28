//! `prediction/feedintarifftibber.py`: Tibber's native quarter-hour energy prices.

use eos_data::DataError;
use eos_data::sequence::DataSequence;
use eos_data::timestamp::instant_us;
use eos_pricefeed::RequestCache;
use eos_pricefeed::priceabc::resolution_seconds;
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Arguments, Seconds, Timeout, Transport};
use eos_time::datetimeutil::Input;

use crate::answers::{TibberPricePoint, TibberResponse, TibberSubscription, validate_tibber};
use crate::common::{Horizon, PriceSeries, Result, now_in, request_error, stamp};
use crate::feedintariff::ProviderState;
use crate::forecast::{self, Market, Source};

/// Provider id.
pub const PROVIDER_ID: &str = "FeedInTariffTibber";
/// Five weeks of source history.
pub const HISTORIC_HOURS_MIN: i64 = 24 * 35;
const URL: &str = "https://api.tibber.com/v1-beta/gql";
const QUERY: &str = "
query TibberPriceInfo {
  viewer {
    homes {
      id
      currentSubscription {
        priceInfo(resolution: QUARTER_HOURLY) {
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

/// Shared electricity price authentication and the requested horizon.
pub struct TibberInputs {
    /// `elecprice.tibber.access_token`.
    pub access_token: Option<String>,
    /// `elecprice.tibber.home_id`.
    pub home_id: Option<String>,
    /// Start, forecast hours and time zone.
    pub horizon: Horizon,
}

/// Single GraphQL request. The feed-in provider has no hourly fallback.
pub fn request_forecast(
    inputs: &TibberInputs,
    state: &mut ProviderState,
    transport: &dyn Transport,
) -> Result<TibberResponse> {
    request_cached(inputs, state, transport, RequestCache::default())
}

/// Apply the provider request cache before parsing market slots.
pub fn request_cached(
    inputs: &TibberInputs,
    state: &mut ProviderState,
    transport: &dyn Transport,
    cache: RequestCache<'_>,
) -> Result<TibberResponse> {
    let (data, fresh) = cache.bytes(
        PROVIDER_ID,
        None,
        || {
            let token = inputs
                .access_token
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| DataError::value("Tibber access_token is required"))?;
            let args = Arguments {
                headers: Some(vec![
                    ("Authorization".into(), Some(format!("Bearer {token}"))),
                    ("Content-Type".into(), Some("application/json".into())),
                ]),
                json: Some(Value::Dict(Dict::from_str_pairs(vec![(
                    "query".into(),
                    Value::Str(QUERY.into()),
                )]))),
                timeout: Timeout::both(Seconds::Int(30)),
                ..Arguments::default()
            };
            let response =
                eos_requests::post(transport, URL, &args).map_err(|e| request_error(&e))?;
            response.raise_for_status().map_err(|e| request_error(&e))?;
            Ok(response.content)
        },
        |body| validate_tibber(body, inputs.access_token.as_deref().unwrap_or_default()),
    )?;
    if fresh {
        state.update_datetime = Some(now_in(&inputs.horizon.zone_input())?);
    }
    Ok(data)
}

fn select_subscription<'a>(
    response: &'a TibberResponse,
    home_id: Option<&str>,
) -> Result<&'a TibberSubscription> {
    let homes = response
        .homes
        .as_ref()
        .ok_or_else(|| DataError::value("Tibber response does not contain data"))?;
    if let Some(id) = home_id.filter(|s| !s.is_empty()) {
        homes
            .iter()
            .find(|h| h.id == id)
            .ok_or_else(|| DataError::value("Tibber home_id not found"))?
            .current_subscription
            .as_ref()
            .ok_or_else(|| {
                DataError::value(format!("Tibber home '{id}' has no current subscription"))
            })
    } else {
        homes
            .iter()
            .find_map(|h| h.current_subscription.as_ref())
            .ok_or_else(|| DataError::value("No Tibber home with a current subscription found"))
    }
}

/// `_check_resolution`: refuses a response whose current prices are not native quarter-hour
/// prices. Each published day is checked on its own: the history has many more points and
/// may have another resolution.
pub fn check_resolution(response: &TibberResponse, home_id: Option<&str>) -> Result<()> {
    let Some((today, tomorrow)) = &select_subscription(response, home_id)?.price_info else {
        return Ok(());
    };
    for points in [today, tomorrow] {
        if points.len() < 2 {
            continue;
        }
        let index = points
            .iter()
            .map(|point| {
                instant_us(&stamp(
                    &point.starts_at,
                    "startsAt",
                    &Input::Str("UTC".into()),
                )?)
            })
            .collect::<Result<Vec<_>>>()?;
        native_resolution(&index)?;
    }
    Ok(())
}

fn native_resolution(index: &[i64]) -> Result<()> {
    match resolution_seconds(index) {
        900 => Ok(()),
        seconds => Err(DataError::value(format!(
            "FeedInTariffTibber requires native 15-minute prices; received {seconds}-second \
             intervals"
        ))),
    }
}

/// History, today and tomorrow for the requested or first subscribed home.
pub fn price_points<'a>(
    response: &'a TibberResponse,
    home_id: Option<&str>,
) -> Result<Vec<&'a TibberPricePoint>> {
    let subscription = select_subscription(response, home_id)?;
    let mut points = Vec::new();
    if let Some(history) = &subscription.price_info_range {
        points.extend(history);
    }
    if let Some((today, tomorrow)) = &subscription.price_info {
        points.extend(today);
        points.extend(tomorrow);
        if tomorrow.is_empty() {
            eos_log::warning!(
                "prediction.feedintarifftibber",
                "Tibber tomorrow prices not available yet"
            );
        }
    }
    Ok(points)
}

/// Later assignments win before normalization sorts the index and drops NaNs.
pub fn parse_data(response: &TibberResponse, inputs: &TibberInputs) -> Result<PriceSeries> {
    let mut series = PriceSeries::default();
    let zone = inputs.horizon.zone_input();
    for point in price_points(response, inputs.home_id.as_deref())? {
        let energy = point.energy.ok_or_else(|| {
            DataError::value("Tibber response does not contain the energy price component")
        })?;
        let dt = stamp(&point.starts_at, "startsAt", &zone)?;
        series.set(dt, energy / 1000.0)?;
    }
    if series.is_empty() {
        return Err(DataError::value(
            "Tibber response contains no feed-in price points",
        ));
    }
    let mut sorted = PriceSeries::default();
    let mut rows: Vec<_> = series
        .index
        .into_iter()
        .zip(series.dates)
        .zip(series.values)
        .collect();
    rows.sort_unstable_by_key(|((stamp, _), _)| *stamp);
    for ((_, dt), price) in rows {
        if !price.is_nan() {
            sorted.set(dt, price)?;
        }
    }
    Ok(sorted)
}

/// `ElecPriceTibber._predict_missing_prices` for four slots per hour.
/// Tibber filters non-finite observations and has its own strict seasonal thresholds.
pub fn predict_missing_prices(history: &[f64], slots: i64) -> Result<Vec<f64>> {
    eos_pricefeed::elecpricetibber::predict_missing_prices(history, slots, 4)
}

/// Require native quarter-hours before storing and extrapolating the series.
pub fn update_tibber(
    sequence: &mut DataSequence,
    inputs: &TibberInputs,
    state: &mut ProviderState,
    transport: &dyn Transport,
    fees: Option<&mut DataSequence>,
) -> Result<()> {
    update_cached(
        sequence,
        inputs,
        state,
        transport,
        fees,
        RequestCache::default(),
    )
}

/// Update with the current request context and file cache.
pub fn update_cached(
    sequence: &mut DataSequence,
    inputs: &TibberInputs,
    state: &mut ProviderState,
    transport: &dyn Transport,
    fees: Option<&mut DataSequence>,
    cache: RequestCache<'_>,
) -> Result<()> {
    update_with_training(
        sequence,
        inputs,
        state,
        transport,
        fees,
        cache,
        &mut eos_pricefeed::training::Extrapolation::default(),
    )
}

/// Update with an explicit training window and retain diagnostics for the caller.
pub fn update_with_training(
    sequence: &mut DataSequence,
    inputs: &TibberInputs,
    state: &mut ProviderState,
    transport: &dyn Transport,
    fees: Option<&mut DataSequence>,
    cache: RequestCache<'_>,
    training: &mut eos_pricefeed::training::Extrapolation,
) -> Result<()> {
    training.reset();
    let start = forecast::start(&inputs.horizon)?;
    let fetched = request_cached(inputs, state, transport, cache).and_then(|data| {
        check_resolution(&data, inputs.home_id.as_deref())?;
        let series = parse_data(&data, inputs)?;
        native_resolution(&series.index)?;
        Ok(series)
    });
    let first = forecast::accept(sequence, state, start, fetched, Source::Tibber)?;
    forecast::finish(
        sequence,
        fees,
        &inputs.horizon,
        state,
        &first,
        Market::Tibber,
        training,
    )
}
