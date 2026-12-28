//! prediction/pvforecasthomeassistant.py. Entity state to AC power.
use super::*;
use eos_data::{foreign::Skipped, pyjson, timestamp::instant_us};
use eos_numeric::py;
use eos_requests::Transport;
/// PVForecastHomeAssistant.provider_id.
pub const ID: &str = "PVForecastHomeAssistant";
const MODULE: &str = "prediction.pvforecasthomeassistant";
/// An error of the settings or the entity, logged and raised with the same text.
fn unusable(text: String) -> DataError {
    eos_log::error!(MODULE, "{text}");
    DataError::value(text)
}
/// Inputs for a Home Assistant refresh.
pub struct HomeAssistantInputs<'a> {
    /// Validated PVForecastCommonSettings.
    pub settings: &'a ModelInstance,
    /// Optional start of the EMS window.
    pub start: Option<&'a DateTime>,
    /// Prediction hours.
    pub hours: i64,
    /// Location zone.
    pub zone: Option<&'a str>,
    /// SUPERVISOR_TOKEN when deployed as an add-on.
    pub supervisor_token: Option<&'a str>,
    // WAITING (adapter)
    /// State supplied by the adapter. Otherwise use the provider's REST request.
    pub entity_state: Option<&'a Value>,
}
fn fetch(i: &HomeAssistantInputs<'_>, settings: &Value, t: &dyn Transport) -> Result<Value> {
    let base = text(settings, "base_url");
    let (api, token) = if base.is_empty() {
        (
            "http://supervisor/core/api".into(),
            i.supervisor_token.unwrap_or(""),
        )
    } else {
        (
            format!("{}/api", base.trim_end_matches('/')),
            text(settings, "token"),
        )
    };
    if token.is_empty() {
        return Err(DataError::runtime(
            "No Home Assistant access token available. Set 'pvforecast.homeassistant.token' (and 'base_url') when EOS is not running as a Home Assistant add-on.",
        ));
    }
    let entity = text(settings, "entity_id");
    let url = format!("{api}/states/{entity}");
    let headers = [
        ("Authorization", &*format!("Bearer {token}")),
        ("Content-Type", "application/json"),
    ];
    let failure = Failure {
        module: MODULE,
        message: &format!("Failed to fetch pvforecast entity '{entity}'"),
        error: &format!("Failed to fetch pvforecast entity '{entity}' from Home Assistant"),
    };
    request_logged(t, &url, &headers, 30, None, &failure)?
        .json()
        .map_err(http_error)
}
/// Read all usable entries before deleting any old values.
pub fn parse(data: &Value, settings: &Value, zone: Option<&str>) -> Result<Vec<(DateTime, f64)>> {
    let attr = text(settings, "attribute");
    let entity = text(settings, "entity_id");
    let attrs = object(data, "get")?.get(&"attributes".into());
    let forecast = if let Some(v) = attrs {
        object(v, "get")?;
        field(v, attr)
    } else {
        &Value::None
    };
    if !truth(forecast) {
        return Err(unusable(format!(
            "Entity '{entity}' has no '{attr}' attribute or it is empty."
        )));
    }
    let factor = if text(settings, "value_unit") == "kW" {
        1000.
    } else {
        1.
    };
    let mut parsed = vec![];
    let time_key = text(settings, "datetime_key");
    let power_key = text(settings, "value_key");
    let row = |entry: &Value| -> Result<(DateTime, f64)> {
        let dt = date(pyjson::item(entry, time_key)?, zone)?;
        let watts = pyjson::float(pyjson::item(entry, power_key)?)?;
        Ok((dt, py::round_digits(watts * factor, 2)))
    };
    let mut skipped = Skipped::new(
        eos_log::Level::Error,
        MODULE,
        "Skipping malformed forecast entry",
    );
    let mut read = |(index, entry): (usize, &Value)| {
        match row(entry) {
            Ok(values) => parsed.push(values),
            Err(e) if e.is_value_error() || e.is_type_error() || e.is_key_error() => {
                skipped.entry(index, entry, &e);
            }
            Err(e) => return Err(e),
        }
        Ok(())
    };
    // Python iterates the keys of an object and the characters of a text. Neither is ever
    // an entry, so their number needs no limit.
    match forecast {
        Value::Dict(object) => object
            .iter()
            .map(|(key, _)| key)
            .enumerate()
            .try_for_each(&mut read)?,
        Value::Str(text) => text
            .chars()
            .map(|c| Value::from(c.to_string()))
            .enumerate()
            .try_for_each(|(index, c)| read((index, &c)))?,
        _ => rows(forecast)?.iter().enumerate().try_for_each(&mut read)?,
    }
    drop(skipped);
    if parsed.is_empty() {
        return Err(unusable(format!(
            "Entity '{entity}' attribute '{attr}' contained no usable forecast entries."
        )));
    }
    Ok(parsed)
}
// WAITING (eos-data provider)
/// Refresh only the active AC window, retaining historical values and other keys.
pub fn update(
    seq: &mut DataSequence,
    i: &HomeAssistantInputs<'_>,
    t: &dyn Transport,
) -> Result<DateTime> {
    let settings = section(i.settings, "homeassistant")?;
    let body;
    let data = if let Some(v) = i.entity_state {
        v
    } else {
        body = fetch(i, settings, t)?;
        &body
    };
    let parsed = parse(data, settings, i.zone)?;
    let start = i.start.filter(|_| i.hours != 0).ok_or_else(|| {
        DataError::runtime("Cannot update PV forecast without a valid prediction window")
    })?;
    let end = hours(start, i.hours)?;
    let shift = (end.offset()?.unwrap_or_default() - start.offset()?.unwrap_or_default()) / 3600;
    let end = hours(&end, -shift)?;
    let times = parsed
        .iter()
        .map(|(dt, _)| instant_us(dt))
        .collect::<Result<Vec<_>>>()?;
    records::drop_off_grid_records(seq, &times)?;
    seq.key_delete_by_datetime(AC, Some(start), Some(&end))?;
    for (dt, w) in parsed {
        seq.update_value(&dt, vec![(AC.into(), w.into())])?
    }
    datetime(Input::None, i.zone)
}
