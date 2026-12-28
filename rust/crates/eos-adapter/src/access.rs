//! `config/homeassistantaccess.py`: access to the REST API of Home Assistant, shared by the
//! adapter and the PV forecast provider.

use eos_config::config::ConfigEos;

use crate::{Error, Result};

/// `SUPERVISOR_API`: the endpoint inside a Home Assistant add-on.
pub const CORE_API: &str = "http://supervisor/core/api";

/// `homeassistant_api`: the base URL of the REST API and the access token.
///
/// A `base_url` addresses Home Assistant directly, always with the token of the settings:
/// the token of the Supervisor stays on the path of the Supervisor.
pub fn homeassistant_api<'a>(
    base_url: Option<&str>,
    token: Option<&'a str>,
    supervisor_token: Option<&'a str>,
    settings_name: &str,
) -> Result<(String, &'a str)> {
    let (api, token) = match base_url.filter(|url| !url.is_empty()) {
        Some(url) => (format!("{}/api", url.trim_end_matches('/')), token),
        None => (CORE_API.to_owned(), supervisor_token),
    };
    let token = token.filter(|token| !token.is_empty()).ok_or_else(|| {
        Error::runtime(format!(
            "No Home Assistant access token available. Set '{settings_name}.token' (and \
             'base_url') when EOS is not running as a Home Assistant add-on."
        ))
    })?;
    Ok((api, token))
}

/// `homeassistant_api(config.adapter.homeassistant, "adapter.homeassistant")`.
///
/// # Errors
///
/// `RuntimeError` if there is no token.
pub fn adapter_access(
    config: &ConfigEos,
    supervisor_token: Option<&str>,
) -> Result<(String, String)> {
    let (base_url, token) = crate::homeassistant::access(config);
    let (api, token) = homeassistant_api(
        base_url.as_deref(),
        token.as_deref(),
        supervisor_token,
        "adapter.homeassistant",
    )?;
    Ok((api, token.to_owned()))
}
