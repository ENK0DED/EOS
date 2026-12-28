//! Worker-owned providers from prediction/load*.py and prediction/pvforecast*.py.
//! The caller registers the shared local/remote Akkudoktor dispatcher separately.
mod adaptive;
mod feeds;
mod rest;

pub use adaptive::Archive;
pub use feeds::remote_akkudoktor;
pub use rest::{State, handle};

use eos_cache::cache_in_file::{CacheInFile, Control, Function, Signature};
use eos_config::config::ConfigEos;
use eos_coremodel::error::{PyError, class_name};
use eos_data::{DataError, Result};
use eos_loadfeed::{loadakkudoktor, loadvrm};
use eos_prediction::{Prediction, Update, cache_request};
use eos_pvadapt::provider;
use eos_pvfeed::{akkudoktor, forecastsolar, homeassistant, pvnode, solcast, vrm};
use eos_pydantic::value::{ModelInstance, Value};
use eos_requests::Transport;
use eos_time::datetime::DateTime;

/// Install the load, adaptive and standalone remote PV providers. Retain the
/// returned archive for the REST worker. Callbacks read solar data and HA state
/// from the installation on demand, using the current location and credentials.
pub fn register(
    prediction: &mut Prediction,
    sky: impl Fn(f64, f64) -> Result<[u8; 12]> + 'static,
    entity: impl Fn(&dyn Transport, Option<&str>, Option<&str>, &str) -> Result<Value> + 'static,
) -> Result<Archive> {
    for id in [loadakkudoktor::ID, loadakkudoktor::ADJUSTED_ID] {
        let mut reported = None;
        prediction.set_updater(id, move |u| feeds::profile(u, &mut reported))?;
    }
    for id in [loadvrm::ID, vrm::ID] {
        prediction.set_updater(id, feeds::victron)?;
    }
    for id in [forecastsolar::ID, pvnode::ID, solcast::ID] {
        prediction.set_updater(id, feeds::site)?;
    }
    prediction.set_updater(homeassistant::ID, move |u| {
        feeds::home_assistant(u, &entity)
    })?;
    let archive = Archive::default();
    let shared = archive.clone();
    prediction.set_updater(provider::PROVIDER_ID, move |u| {
        adaptive::update(u, &shared, &sky)
    })?;
    Ok(archive)
}

fn settings<'a>(config: &'a ConfigEos, name: &str) -> Result<&'a ModelInstance> {
    match config.section(name) {
        Some(Value::Model(model)) => Ok(model),
        _ => Err(DataError::value(format!("Missing {name} settings"))),
    }
}

fn start<'a>(u: &Update<'_, 'a>) -> Result<&'a DateTime> {
    u.inputs
        .start
        .ok_or_else(|| DataError::runtime("Missing EMS start datetime"))
}

fn hours(u: &Update<'_, '_>) -> Result<i64> {
    u.window
        .hours
        .filter(|h| (0..=8192).contains(h))
        .ok_or_else(|| DataError::value("Missing or excessive prediction horizon"))
}

/// Version of the cached answers of a provider, in place of the hash that upstream takes
/// of the request's code. Raise it whenever the request, its validation or its parsing
/// changes: an answer that the former code cached is then requested again, instead of
/// being taken for a checked one after an update.
fn request_version(id: &str) -> u32 {
    match id {
        // Same request and validation since the first version.
        akkudoktor::ID => 1,
        // 2: answers without values are refused, adaptive PV asks for more forecast days.
        _ => 2,
    }
}

/// predictionabc.py:cache_request. All requests are parameterless methods.
fn request_cache(u: &Update<'_, '_>, paths: &[&str]) -> Result<CacheInFile> {
    let name = if u.id == provider::PROVIDER_ID {
        "_request_local_forecast"
    } else {
        "_request_forecast"
    };
    let qualname = format!("{}.{name}", u.id);
    cache_request(
        u.inputs.config,
        paths,
        Function {
            name: name.into(),
            code_hash: format!("{qualname}:{}", request_version(u.id)),
            qualname,
            signature: Signature(vec![]),
        },
        None,
    )
}

fn cached(
    u: &Update<'_, '_>,
    paths: &[&str],
    fetch: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    fetch_cached(
        request_cache(u, paths)?,
        u.inputs.cache,
        u.force_update,
        fetch,
    )
}

fn fetch_cached(
    request: CacheInFile,
    cache: &eos_cache::coreabc::Registry,
    force: bool,
    fetch: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let control = Control {
        force_update: Some(force),
        ..Default::default()
    };
    request
        .call(cache, &[], &[], &control, |_, _| {
            fetch().map_err(|e| PyError::new(class_name(&e.class), e.message))
        })
        .map_err(DataError::from_core)
}
