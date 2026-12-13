//! Time bounds and configuration-sensitive request caching of `predictionabc.py`.

use eos_cache::{
    cache_in_file::{CacheInFile, Function, Options},
    digest::Md5,
    filestore::Validity,
};
use eos_config::{base::attr, config::ConfigEos};
use eos_coremodel::pyjson::{self, DumpsOptions, JsonDefault};
use eos_data::{DataError, Result, timestamp::instant_us};
use eos_pydantic::value::{Dict, Value};
use eos_tarifffeed::common::{Horizon, duration_text};
use eos_time::{datetime::DateTime, datetimeutil::Input};
use std::sync::Arc;

pub(crate) fn integer(config: &ConfigEos, section: &str, key: &str) -> Result<Option<i64>> {
    match config.section(section).and_then(|v| attr(v, key)) {
        Some(Value::Int(n)) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| DataError::not_supported(format!("{section}/{key} out of range"))),
        Some(Value::None) | None => Ok(None),
        _ => Err(DataError::type_error(format!(
            "Expected integer for {section}/{key}"
        ))),
    }
}

/// `PredictionStartEndKeepMixin`. The forecast end follows wall time across DST,
/// whereas the lookback counts elapsed hours.
#[derive(Clone, Debug)]
pub struct Window {
    /// Configured forecast hours before DST correction.
    pub hours: Option<i64>,
    /// Exclusive end.
    pub end_datetime: Option<DateTime>,
    /// First instant to retain.
    pub keep_datetime: Option<DateTime>,
    /// Actual elapsed forecast hours.
    pub total_hours: Option<i64>,
    /// Actual elapsed lookback hours.
    pub keep_hours: Option<i64>,
}

impl Window {
    /// Compute the window for the container (minimum 0) or a specific provider.
    pub fn new(config: &ConfigEos, start: Option<&DateTime>, minimum: i64) -> Result<Self> {
        let hours = integer(config, "prediction", "hours")?;
        let history = integer(config, "prediction", "historic_hours")?
            .unwrap_or(0)
            .max(minimum);
        if start.is_some()
            && (hours.is_some_and(|h| !(0..=87_840_000).contains(&h))
                || !(0..=87_840_000).contains(&history))
        {
            return Err(DataError::not_supported(
                "Prediction window outside calendar range",
            ));
        }
        let end_datetime = Horizon {
            ems_start: start.cloned(),
            hours,
            timezone: None,
        }
        .end_datetime()?;
        let keep_datetime = start
            .map(|s| {
                s.minus_duration(&duration_text(&format!("{history} hours"))?)
                    .map_err(DataError::from)
            })
            .transpose()?;
        let total_hours = match (start, &end_datetime) {
            (Some(s), Some(e)) => Some((instant_us(e)? - instant_us(s)?) / 3_600_000_000),
            _ => None,
        };
        Ok(Self {
            hours,
            end_datetime,
            keep_datetime,
            total_hours,
            keep_hours: start.map(|_| history),
        })
    }
}

/// MD5 of the sorted JSON of just the settings used by the request.
/// Recompute for each new request wrapper so no config reference or identity is retained.
pub fn request_config_context(config: &ConfigEos, paths: &[&str]) -> Result<String> {
    if paths.is_empty() {
        return Err(DataError::value(
            "A request cache context needs at least one configuration path.",
        ));
    }
    let mut values = Dict::new();
    for &path in paths {
        let v = config
            .get_nested_value(path)
            .map_err(DataError::from_model)?;
        values.insert(
            Value::from(path),
            config.value_json_data(&v).map_err(DataError::from_model)?,
        );
    }
    let text = pyjson::dumps(
        &Value::Dict(values),
        &DumpsOptions {
            sort_keys: true,
            default: JsonDefault::Str,
            ..Default::default()
        },
    )
    .map_err(DataError::from_core)?;
    let mut digest = Md5::new();
    digest.update(text.as_bytes());
    Ok(digest.hexdigest())
}

/// `cache_request`. Construct per call, reuse the registry. Pass force_update in
/// `Control` when invoking the result. A settings switch holds for one TTL.
pub fn cache_request(
    config: &ConfigEos,
    paths: &[&str],
    function: Function,
    ttl: Option<Input>,
) -> Result<CacheInFile> {
    let context = request_config_context(config, paths)?;
    let ttl = match ttl {
        None | Some(Input::None) => Input::Str("1 hour".into()),
        Some(ttl) => ttl,
    };
    CacheInFile::new(
        function,
        Options {
            validity: Validity {
                with_ttl: ttl.clone(),
                ..Default::default()
            },
            key_context_hold: ttl,
            key_context: Some(Arc::new(move |_, _| Ok(context.clone()))),
            ..Default::default()
        },
    )
    .map_err(DataError::from_core)
}
