//! `prediction/feedintariffakkudoktor.py`: hourly market prices in EUR/MWh.

use eos_data::sequence::DataSequence;
use eos_requests::{Arguments, Seconds, Timeout, Transport};
use eos_time::datetimeutil::Input;

use crate::answers::{AkkudoktorValue, validate_akkudoktor};
use crate::common::{
    Horizon, PriceSeries, Result, Sleep, date_text, datetime_of, duration_text, get_with_retries,
    now_in,
};
use crate::feedintariff::ProviderState;
use crate::forecast::{self, Market};

/// Provider id.
pub const PROVIDER_ID: &str = "FeedInTariffAkkudoktor";
/// Five weeks of source history.
pub const HISTORIC_HOURS_MIN: i64 = 24 * 35;

/// The provider reads no additional settings.
pub type AkkudoktorInputs = Horizon;

/// Fetch and validate the hourly prices, with retries on transient failures.
pub fn request_forecast(
    inputs: &AkkudoktorInputs,
    state: &mut ProviderState,
    transport: &dyn Transport,
    sleep: Sleep<'_>,
) -> Result<Vec<AkkudoktorValue>> {
    let start = forecast::start(inputs)?.minus_duration(&duration_text("35 days")?)?;
    let timezone = inputs.timezone.as_deref().unwrap_or("None");
    let url = format!(
        "https://api.akkudoktor.net/prices?start={}&end={}&tz={timezone}",
        date_text(Some(&start))?,
        date_text(inputs.end_datetime()?.as_ref())?
    );
    let arguments = Arguments {
        timeout: Timeout::pair(Some(Seconds::Int(5)), Some(Seconds::Int(20))),
        ..Arguments::default()
    };
    let values = get_with_retries(transport, &url, &arguments, sleep, |response| {
        validate_akkudoktor(&response.content)
    })?;
    state.update_datetime = Some(now_in(&inputs.zone_input())?);
    Ok(values)
}

/// The API's `start` text is authoritative even when the numeric timestamp differs.
pub fn parse_data(values: &[AkkudoktorValue], inputs: &Horizon) -> Result<PriceSeries> {
    let mut series = PriceSeries::default();
    let zone = inputs.zone_input();
    for point in values {
        let date = datetime_of(&Input::Str(point.start.clone()), &zone)?;
        series.set(date, point.marketprice / 1_000_000.0)?;
    }
    Ok(series)
}

/// Store the published and extrapolated prices and subtract feed-in fees.
// WAITING (eos-data provider)
pub fn update_akkudoktor(
    sequence: &mut DataSequence,
    inputs: &AkkudoktorInputs,
    state: &mut ProviderState,
    transport: &dyn Transport,
    sleep: Sleep<'_>,
    fees: Option<&mut DataSequence>,
) -> Result<()> {
    let start = forecast::start(inputs)?;
    let fetched = request_forecast(inputs, state, transport, sleep)
        .and_then(|values| parse_data(&values, inputs));
    let first = forecast::accept(sequence, state, start, fetched, false)?;
    forecast::finish(sequence, fees, inputs, state, &first, Market::Akkudoktor)
}
