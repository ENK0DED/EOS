//! `server/rest/homeassistant.py` and `server/location.py`: the home coordinates of Home
//! Assistant as a suggestion for the settings. Reading them changes neither system.

use eos_config::config::ConfigEos;
use eos_devsettings::numpyarray::element_to_float;
use eos_http::{
    app::{HandlerResult, Reply},
    problem::{EosProblem, render_json},
    response::Response,
};
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Arguments, Seconds, Timeout, Transport};

/// `coordinates`: a complete pair in decimal degrees, or `None` where the reference raises.
#[must_use]
pub fn coordinates(latitude: &Value, longitude: &Value) -> Option<(f64, f64)> {
    let degrees = |value: &Value, limit: f64| match value {
        Value::Int(_) | Value::Float(_) | Value::Str(_) => element_to_float(value)
            .ok()
            .filter(|degrees| (-limit..=limit).contains(degrees)),
        _ => None,
    };
    Some((degrees(latitude, 90.0)?, degrees(longitude, 180.0)?))
}

/// `homeassistant_api(settings, "adapter.homeassistant")`: the REST API and its token. The
/// token of the Supervisor goes to the Supervisor alone, also if the settings have a
/// `base_url` without a token.
pub(crate) fn access(
    config: &ConfigEos,
    supervisor_token: Option<&str>,
) -> Option<(String, String)> {
    let setting = |name: &str| {
        let value = config
            .get_nested_value(&format!("adapter/homeassistant/{name}"))
            .ok()?;
        value
            .as_str_like()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let (api, token) = match setting("base_url") {
        Some(url) => (
            format!("{}/api", url.trim_end_matches('/')),
            setting("token"),
        ),
        None => (
            "http://supervisor/core/api".to_owned(),
            supervisor_token.map(str::to_owned),
        ),
    };
    Some((api, token.filter(|token| !token.is_empty())?))
}

/// The coordinates in `GET <api>/config`. `None` for every failure: the address, the token
/// and the answer are private.
#[must_use]
pub fn read_home(transport: &dyn Transport, api: &str, token: &str) -> Option<(f64, f64)> {
    let arguments = Arguments {
        headers: Some(vec![
            ("Authorization".into(), Some(format!("Bearer {token}"))),
            ("Content-Type".into(), Some("application/json".into())),
        ]),
        timeout: Timeout::both(Seconds::Int(5)),
        // The token must not follow to another address.
        allow_redirects: Some(false),
        ..Arguments::default()
    };
    let response = eos_requests::get(transport, &format!("{api}/config"), &arguments).ok()?;
    if response.status_code != 200 {
        return None;
    }
    eos_loadfeed::support::check_body(&response.content).ok()?;
    let Value::Dict(home) = response.json().ok()? else {
        return None;
    };
    coordinates(home.get_str("latitude")?, home.get_str("longitude")?)
}

/// `GET /v1/homeassistant/location` with the result of [`access`]. It waits for Home Assistant.
pub(crate) fn handle(access: Option<(String, String)>, transport: &dyn Transport) -> HandlerResult {
    let (api, token) = access.ok_or_else(|| {
        EosProblem::new(
            503,
            "Home Assistant access unavailable",
            "Configure Home Assistant access or run EOS as an add-on.",
        )
    })?;
    let (latitude, longitude) = read_home(transport, &api, &token).ok_or_else(|| {
        EosProblem::new(
            502,
            "Home Assistant location unavailable",
            "Could not read valid home coordinates from Home Assistant.",
        )
    })?;
    let body = render_json(&Value::Dict(Dict::from_str_pairs(vec![
        ("latitude".into(), latitude.into()),
        ("longitude".into(), longitude.into()),
    ])))?;
    Ok(Reply::Response(Response::json_bytes(
        200,
        body,
        &[("cache-control", "no-store")],
    )))
}
