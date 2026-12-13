//! `prediction/feedintarifftibber.py`: Tibber's native quarter-hour energy prices.

use eos_data::DataError;
use eos_data::sequence::DataSequence;
use eos_pricefeed::priceabc::{MAX_SLOTS, holtwinters_error, predict_median, resolution_seconds};
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Arguments, Seconds, Timeout, Transport};
use eos_time::datetimeutil::Input;

use crate::answers::{TibberPricePoint, TibberResponse, validate_tibber};
use crate::common::{Horizon, PriceSeries, Result, datetime_of, now_in, request_error};
use crate::feedintariff::ProviderState;
use crate::forecast::{self, Market};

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
    let response = eos_requests::post(transport, URL, &args).map_err(|e| request_error(&e))?;
    response.raise_for_status().map_err(|e| request_error(&e))?;
    let data = validate_tibber(&response.content)?;
    state.update_datetime = Some(now_in(&inputs.horizon.zone_input())?);
    Ok(data)
}

/// History, today and tomorrow for the requested or first subscribed home.
pub fn price_points<'a>(
    response: &'a TibberResponse,
    home_id: Option<&str>,
) -> Result<Vec<&'a TibberPricePoint>> {
    let homes = response
        .homes
        .as_ref()
        .ok_or_else(|| DataError::value("Tibber response does not contain data"))?;
    let subscription = if let Some(id) = home_id.filter(|s| !s.is_empty()) {
        homes
            .iter()
            .find(|h| h.id == id)
            .ok_or_else(|| DataError::value("Tibber home_id not found"))?
            .current_subscription
            .as_ref()
            .ok_or_else(|| {
                DataError::value(format!("Tibber home '{id}' has no current subscription"))
            })?
    } else {
        homes
            .iter()
            .find_map(|h| h.current_subscription.as_ref())
            .ok_or_else(|| DataError::value("No Tibber home with a current subscription found"))?
    };
    let mut points = Vec::new();
    if let Some(history) = &subscription.price_info_range {
        points.extend(history);
    }
    if let Some((today, tomorrow)) = &subscription.price_info {
        points.extend(today);
        points.extend(tomorrow);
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
        let dt = datetime_of(&Input::Str(point.starts_at.clone()), &zone)?;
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
// WAITING (eos-pricefeed): share the Tibber helper when the electricity provider lands.
pub fn predict_missing_prices(history: &[f64], slots: i64) -> Result<Vec<f64>> {
    if history.len() > 10_000 || !(0..=MAX_SLOTS as i64).contains(&slots) {
        return Err(DataError::not_supported("excessive Tibber fit or horizon"));
    }
    let history: Vec<_> = history.iter().copied().filter(|v| v.is_finite()).collect();
    let period = match history.len() {
        0 => return Err(DataError::value("No data available")),
        1..=672 => return predict_median(&history, slots as usize),
        673..=3360 => 96,
        _ => 672,
    };
    eos_holtwinters::priceabc::predict_ets(&history, period, slots)
        .map_err(|e| holtwinters_error(&e))
}

/// Require native quarter-hours before storing and extrapolating the series.
// WAITING (eos-data provider)
pub fn update_tibber(
    sequence: &mut DataSequence,
    inputs: &TibberInputs,
    state: &mut ProviderState,
    transport: &dyn Transport,
    fees: Option<&mut DataSequence>,
) -> Result<()> {
    let start = forecast::start(&inputs.horizon)?;
    let fetched = request_forecast(inputs, state, transport).and_then(|data| {
        let series = parse_data(&data, inputs)?;
        let seconds = resolution_seconds(&series.index);
        if seconds != 900 {
            return Err(DataError::value(format!("FeedInTariffTibber requires native 15-minute prices; received {seconds}-second intervals")));
        }
        Ok(series)
    });
    let first = forecast::accept(sequence, state, start, fetched, false)?;
    forecast::finish(
        sequence,
        fees,
        &inputs.horizon,
        state,
        &first,
        Market::Tibber,
    )
}
