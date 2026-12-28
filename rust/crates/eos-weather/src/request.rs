//! The shared `predictionabc.py:cache_request` and weather response boundaries.

use crate::weatherabc::{FIELDS, HOUR, MAX_HOURS, WeatherInputs, datetime};
use eos_cache::cache_in_file::{CacheInFile, Control, Function, Options, Signature};
use eos_cache::digest::Md5;
use eos_cache::filestore::Validity;
use eos_coremodel::error::{PyError, PyResult};
use eos_coremodel::pyjson;
use eos_data::record::{DataRecord, RecordClass};
use eos_data::sequence::DataSequence;
use eos_data::timestamp::instant_us;
use eos_data::{DataError, Result, foreign};
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Arguments, Params, Seconds, Timeout, Transport};
use eos_time::datetimeutil::Input;
use std::sync::Arc;

pub(crate) const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy)]
pub(crate) enum Source {
    BrightSky,
    OpenMeteo,
    ClearOutside,
}

impl Source {
    fn class(self) -> &'static str {
        match self {
            Self::BrightSky => "WeatherBrightSky",
            Self::OpenMeteo => "WeatherOpenMeteo",
            Self::ClearOutside => "WeatherClearOutside",
        }
    }
    fn context(self, inputs: &WeatherInputs<'_>) -> PyResult<String> {
        let mut fields = vec![
            (
                "general/latitude".into(),
                inputs.latitude.map_or(Value::None, Value::Float),
            ),
            (
                "general/longitude".into(),
                inputs.longitude.map_or(Value::None, Value::Float),
            ),
        ];
        if !matches!(self, Self::ClearOutside) {
            fields.push((
                "general/timezone".into(),
                inputs.timezone.map_or(Value::None, Value::from),
            ));
            fields.push((
                "prediction/hours".into(),
                inputs.hours.map_or(Value::None, Value::from),
            ));
        }
        let text = pyjson::dumps(
            &Value::Dict(Dict::from_str_pairs(fields)),
            &pyjson::DumpsOptions::default(),
        )?;
        let mut digest = Md5::new();
        digest.update(text.as_bytes());
        Ok(digest.hexdigest())
    }
}

fn http(error: eos_requests::Error) -> PyError {
    PyError::new(error.class().name(), error.told())
}

// The provider itself, with its records, is not part of the key.
fn cached(inputs: &WeatherInputs<'_>, source: Source) -> Result<CacheInFile> {
    let class = source.class();
    let context = source.context(inputs).map_err(DataError::from_core)?;
    let ttl = Input::Str("1 hour".into());
    CacheInFile::new(
        Function {
            name: "_request_forecast".into(),
            qualname: format!("{class}._request_forecast"),
            signature: Signature(vec![]),
            // Raise the version whenever the request, its validation or its parsing changes.
            // v1 could contain HTTP successes that failed during row parsing. The entries of
            // releases before the horizon reserve have a digest of the records behind v2.
            code_hash: format!("{class}-v2"),
        },
        Options {
            validity: Validity {
                with_ttl: ttl.clone(),
                ..Validity::default()
            },
            key_context_hold: ttl,
            key_context: Some(Arc::new(move |_, _| Ok(context.clone()))),
            ..Options::default()
        },
    )
    .map_err(DataError::from_core)
}

// Reject non-finite weather measurements even where the model accepts NaN.
// Empty BrightSky replies and null timestamps have direct Python semantics
// (no rows and a synthesized "now", respectively) but must never be reused.
fn reusable(data: &Value, rows: &[DataRecord]) -> Result<bool> {
    // Open-Meteo's direct call ignores trailing values beyond its time
    // column. Do not retain such a misaligned response in the file cache.
    let aligned = !matches!(data, Value::Dict(hourly) if hourly.iter().any(|(_, value)|
        matches!(value, Value::List(values) if values.len() != rows.len())));
    let mut previous = None;
    let mut first = None;
    let mut ordered = true;
    let mut measured = false;
    for row in rows {
        if let Some(dt) = row.date_time() {
            let time = instant_us(dt)?;
            if time.abs_diff(*first.get_or_insert(time)) > ((MAX_HOURS + 24) * HOUR) as u64 {
                return Err(DataError::not_supported(
                    "Weather time span exceeds one year",
                ));
            }
            if previous.is_some_and(|prev| time <= prev) {
                ordered = false;
            }
            previous = Some(time);
        } else {
            ordered = false;
        }
        let model = row
            .model()
            .ok_or_else(|| DataError::value("Missing weather record"))?;
        for &(key, _) in FIELDS {
            if let Some(Value::Float(x)) = model.get(key) {
                if !x.is_finite() {
                    return Err(DataError::value(format!("Non-finite {key}")));
                }
                match key {
                    "weather_total_clouds"
                    | "weather_low_clouds"
                    | "weather_medium_clouds"
                    | "weather_high_clouds"
                    | "weather_relative_humidity"
                    | "weather_fog"
                    | "weather_precip_prob"
                        if !(0.0..=100.0).contains(x) =>
                    {
                        return Err(DataError::value(format!("Invalid percentage for {key}")));
                    }
                    "weather_wind_direction" if !(0.0..=360.0).contains(x) => {
                        return Err(DataError::value("Invalid wind direction"));
                    }
                    _ => {}
                }
                measured = true;
            }
        }
    }
    if !rows.is_empty() && !measured {
        return Err(DataError::value(
            "Weather response contains no measurements",
        ));
    }
    Ok(aligned && ordered && measured)
}

// A fresh partial reply is observable on direct calls in the reference. Never
// let its prefix overwrite an earlier forecast covering the same range.
fn append_prefix(seq: &mut DataSequence, rows: Vec<DataRecord>) -> Result<()> {
    if let Some(last) = seq.db_timestamp_range()?.1 {
        for row in &rows {
            let Some(dt) = row.date_time() else {
                return Ok(());
            };
            if instant_us(dt)? <= last.instant() {
                return Ok(());
            }
        }
    }
    for row in rows {
        seq.insert_by_datetime(row)?;
    }
    Ok(())
}

/// Stage provider records before either replacing the forecast or caching its
/// bytes. Revalidate hits and retry a corrupt entry once without publishing it.
pub(crate) fn forecast<T>(
    seq: &mut DataSequence,
    inputs: &WeatherInputs<'_>,
    transport: &dyn Transport,
    source: Source,
    url: &str,
    params: Option<Params>,
    parse: impl Fn(&Value, &mut Vec<DataRecord>) -> Result<T>,
) -> Result<(T, Vec<DataRecord>)> {
    let cache = cached(inputs, source)?;
    let arguments = Arguments {
        params,
        timeout: Timeout::both(Seconds::Int(10)),
        ..Arguments::default()
    };
    let decode_body = |bytes: &[u8]| match source {
        Source::ClearOutside if bytes.len() <= MAX_BYTES => Ok(Value::Bytes(bytes.to_vec())),
        _ => decode(source, bytes),
    };
    for force in [inputs.force_update, true] {
        let control = Control {
            force_update: Some(force),
            ..Control::default()
        };
        let mut rows = Vec::new();
        let mut fresh = None;
        let result = cache.call(inputs.registry, &[], &[], &control, |_, _| {
            let response = eos_requests::get(transport, url, &arguments).map_err(http)?;
            response.raise_for_status().map_err(http)?;
            if response.content.len() > MAX_BYTES {
                return Err(PyError::value("Weather response exceeds 2 MiB"));
            }
            let bytes = match source {
                Source::OpenMeteo => response.text().map_err(http)?.into_bytes(),
                _ => response.content,
            };
            let data = decode_body(&bytes)?;
            let now =
                datetime(&Value::None, inputs.timezone).map_err(|e| PyError::value(e.message))?;
            inputs.update_datetime.set(Some(now));
            let parsed = parse(&data, &mut rows);
            let prepared = match reusable(&data, &rows) {
                Ok(reuse) => parsed.map(|value| (value, reuse)),
                Err(error) => {
                    rows.clear();
                    Err(error)
                }
            };
            let reuse = matches!(&prepared, Ok((_, true)));
            fresh = Some(prepared);
            if !reuse {
                // CacheInFile writes only when its body succeeds. Preserve the
                // original provider result below, including its exception class.
                return Err(PyError::value("Weather response is not reusable"));
            }
            Ok(Value::Bytes(bytes))
        });
        if let Some(parsed) = fresh {
            return match parsed {
                Err(error) => {
                    // ClearOutside stores nothing before the page is complete.
                    if !matches!(source, Source::ClearOutside) {
                        append_prefix(seq, rows)?;
                    }
                    Err(error)
                }
                Ok((value, reuse)) => {
                    if reuse {
                        result.map_err(DataError::from_core)?;
                    }
                    Ok((value, rows))
                }
            };
        }
        if let Value::Bytes(bytes) = result.map_err(DataError::from_core)?
            && let Ok(data) = decode_body(&bytes)
            && let Ok(value) = parse(&data, &mut rows)
            && matches!(reusable(&data, &rows), Ok(true))
        {
            return Ok((value, rows));
        }
    }
    Err(DataError::value("Invalid weather cache entry"))
}

// Bound nesting, object widths (insertion-ordered Python dicts) and total
// container entries before building a Value, also for cached service answers.
fn check_json(bytes: &[u8]) -> PyResult<()> {
    let mut widths = Vec::new();
    let (mut quoted, mut escaped, mut entries) = (false, false, 0);
    for &byte in bytes {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'{' | b'[' => {
                widths.push(0);
                entries += 1;
            }
            b'}' | b']' => {
                widths.pop();
            }
            b',' => entries += 1,
            b':' => {
                if let Some(count) = widths.last_mut() {
                    *count += 1;
                    if *count > 256 {
                        return Err(PyError::value("Weather object exceeds 256 fields"));
                    }
                }
            }
            _ => {}
        }
        if widths.len() > 16 || entries > 131_072 {
            return Err(PyError::value("Weather JSON exceeds structural limits"));
        }
    }
    Ok(())
}

pub(crate) fn decode(source: Source, bytes: &[u8]) -> PyResult<Value> {
    if bytes.len() > MAX_BYTES {
        return Err(PyError::value("Weather response exceeds 2 MiB"));
    }
    check_json(bytes)?;
    let text = std::str::from_utf8(bytes)
        .map_err(|e| PyError::new("UnicodeDecodeError", e.to_string()))?;
    let data = pyjson::loads(text.trim_start_matches('\u{feff}'))?;
    let (module, key, message) = match source {
        Source::BrightSky => (
            "prediction.weatherbrightsky",
            "weather",
            "BrightSky schema change. `wheather`expected to be part of BrightSky data",
        ),
        Source::OpenMeteo => (
            "prediction.weatheropenmeteo",
            "hourly",
            "Open-Meteo schema change. `hourly` expected to be part of Open-Meteo data",
        ),
        Source::ClearOutside => return Err(PyError::value("Expected JSON weather source")),
    };
    match data {
        Value::Dict(mut dict) if dict.get_str(key).is_some() => dict
            .remove(&Value::from(key))
            .ok_or_else(|| PyError::value("Missing weather data")),
        Value::Dict(_) | Value::List(_) | Value::Str(_) => {
            let text = format!("{message}: {}.", foreign::kind(&data));
            eos_log::error!(module, "{text}");
            Err(PyError::value(text))
        }
        _ => Err(PyError::type_error(format!(
            "argument of type '{}' is not iterable",
            data.type_name()
        ))),
    }
}

pub(crate) fn object(value: &Value) -> Result<&Dict> {
    match value {
        Value::Dict(d) => Ok(d),
        Value::List(_) => Err(DataError::type_error(
            "list indices must be integers or slices, not str",
        )),
        Value::Str(_) => Err(DataError::type_error(
            "string indices must be integers, not 'str'",
        )),
        _ => Err(DataError::type_error(format!(
            "'{}' object is not subscriptable",
            value.type_name()
        ))),
    }
}

/// Apply the correction before the assignment validator. A factor of 1 in
/// Python preserves numeric strings, but a float factor rejects strings.
/// Sets a field of a record to a value of the answer, which its error does not quote.
pub(crate) fn set(
    class: &RecordClass,
    record: &mut DataRecord,
    key: &str,
    value: Value,
) -> Result<()> {
    class
        .set(record, key, value.clone())
        .map_err(|e| foreign::unread(format_args!("`{key}`"), &value, e))
}

pub(crate) fn scaled(value: &Value, factor: f64) -> Result<Value> {
    if matches!(value, Value::None) || factor == 1.0 {
        return Ok(value.clone());
    }
    let number = match value {
        Value::Float(x) => *x,
        Value::Int(i) => i
            .to_f64()
            .ok_or_else(|| DataError::new("OverflowError", "int too large to convert to float"))?,
        Value::Bool(b) => f64::from(*b),
        Value::Str(_) | Value::List(_) => {
            return Err(DataError::type_error(
                "can't multiply sequence by non-int of type 'float'",
            ));
        }
        _ => {
            return Err(DataError::type_error(format!(
                "unsupported operand type(s) for *: '{}' and 'float'",
                value.type_name()
            )));
        }
    };
    Ok(Value::Float(number * factor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        weatherabc::{SkyData, record_class},
        weatherbrightsky, weatherclearoutside, weatheropenmeteo,
    };
    use eos_cache::{
        coreabc::{ConfigInit, Global, Registry},
        filestore,
    };
    use eos_data::timestamp::datetime_utc;
    use eos_requests::{Fixture, Fixtures};
    use eos_time::{
        context::{Clock, Context, Environ, with_context},
        tzdb::TzSource,
    };
    use std::cell::Cell;

    const NOW: i64 = 1_729_850_400_000_000;
    const CLEAR: &str = "https://clearoutside.com/forecast/50.0/10.0";
    const PAGE: &str = include_str!("../../../../tests/testdata/weatherforecast_clearout_1.html");

    fn at<T>(time: i64, run: impl FnOnce() -> T) -> T {
        let zone = std::env::var("TZ").unwrap_or_else(|_| "UTC".into());
        with_context(
            Context::new(TzSource::Bundled, Environ::tz(&zone), Clock::Frozen(time)),
            run,
        )
    }

    fn with_cache(name: &str, run: impl FnOnce(&mut WeatherInputs<'_>)) {
        let registry = Registry::new();
        let root = std::env::temp_dir().join(format!("eos-weather-{}-{name}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        registry.register(Global::Config, Arc::new(|_| Ok(Arc::new(()))));
        registry.get_config(&ConfigInit::Bool(true)).unwrap();
        let path = root.clone();
        filestore::register_cache_path(&registry, Arc::new(move |_| Ok(Some(path.clone()))));
        at(NOW, || {
            run(&mut WeatherInputs {
                latitude: Some(50.0),
                longitude: Some(10.0),
                timezone: Some("Europe/Berlin"),
                start: datetime_utc(NOW).unwrap(),
                hours: Some(48),
                registry: &registry,
                force_update: false,
                update_datetime: &Cell::new(None),
                sky: Some(SkyData {
                    altitude: 26,
                    turbidity: [72, 74, 85, 88, 90, 90, 85, 91, 85, 71, 68, 71],
                }),
            })
        });
        drop(registry);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn reply(url: &str, bytes: &[u8]) -> Fixtures {
        Fixtures::new(vec![Fixture::reply("GET", url, 200, bytes)])
    }

    fn empty() -> DataSequence {
        DataSequence::new(record_class(), "weather")
    }

    #[test]
    fn json_limits_precede_deserialization_and_ignore_quoted_delimiters() {
        assert!(check_json(br#"{"message":"\":{[[]]}"}"#).is_ok());
        assert!(check_json(b"[[[[[[[[[[[[[[[[[").is_err());
        assert!(decode(Source::OpenMeteo, b"\xff").is_err());
        let wide = format!("{{{}null}}", r#""a":1,"#.repeat(257));
        assert!(check_json(wide.as_bytes()).is_err());
    }

    #[test]
    fn failed_refresh_preserves_the_page_and_a_hit_does_not_refresh_its_time() {
        with_cache("expiry", |inputs| {
            let good = reply(CLEAR, PAGE.as_bytes());
            let mut seq = empty();
            weatherclearoutside::update(&mut seq, inputs, &good).unwrap();
            assert_eq!(
                instant_us(&inputs.update_datetime.take().unwrap()).unwrap(),
                NOW
            );
            assert_eq!(seq.len(), 165);
            let final_day = PAGE.find("id=\"day_6\"").unwrap();
            let broken = format!(
                "{}{}",
                &PAGE[..final_day],
                PAGE[final_day..].replacen("Relative Humidity (%)", "Humidity", 1)
            );
            let bad = reply(CLEAR, broken.as_bytes());
            inputs.force_update = true;
            at(NOW + HOUR / 3, || {
                // Both the existing sequence and the originally empty cache key.
                assert!(weatherclearoutside::update(&mut seq, inputs, &bad).is_err());
                assert_eq!(seq.len(), 165);
                assert!(weatherclearoutside::update(&mut empty(), inputs, &bad).is_err());
            });
            inputs.update_datetime.take();
            inputs.force_update = false;
            at(NOW + HOUR / 2, || {
                let mut hit = empty();
                weatherclearoutside::update(&mut hit, inputs, &good).unwrap();
                assert_eq!(hit.len(), 165);
                assert!(inputs.update_datetime.take().is_none());
                assert_eq!(good.outgoing().len(), 1);
            });
            at(NOW + HOUR + 1_000_000, || {
                weatherclearoutside::update(&mut empty(), inputs, &good).unwrap();
                assert_eq!(good.outgoing().len(), 2);
                assert_eq!(
                    instant_us(&inputs.update_datetime.take().unwrap()).unwrap(),
                    NOW + HOUR + 1_000_000
                );
            });
        });
    }

    #[test]
    fn invalid_cache_hit_and_invalid_new_bodies_do_not_delay_recovery() {
        with_cache("recover", |inputs| {
            let cache = cached(inputs, Source::ClearOutside).unwrap();
            cache
                .call(inputs.registry, &[], &[], &Control::default(), |_, _| {
                    Ok(Value::Bytes(b"<html>maintenance</html>".to_vec()))
                })
                .unwrap();
            for body in ["NaN", "101", "bad"] {
                let page = PAGE.replacen(">76</li>", &format!(">{body}</li>"), 1);
                let bad = reply(CLEAR, page.as_bytes());
                assert!(weatherclearoutside::update(&mut empty(), inputs, &bad).is_err());
                assert_eq!(bad.outgoing().len(), 1);
            }
            let extra = r#"<div class=fc_detail_row><span class=fc_detail_label>Astronomy</span><ul><li>info</li></ul></div>"#;
            let page = PAGE.replacen(
                "<div class=\"fc_detail_row\">",
                &format!("{extra}<div class=\"fc_detail_row\">"),
                1,
            );
            let good = reply(CLEAR, page.as_bytes());
            weatherclearoutside::update(&mut empty(), inputs, &good).unwrap();
            weatherclearoutside::update(&mut empty(), inputs, &good).unwrap();
            assert_eq!(good.outgoing().len(), 1);
        });
    }

    #[test]
    fn malformed_structured_responses_are_not_cached() {
        with_cache("structured", |inputs| {
            let url = "https://api.open-meteo.com/v1/forecast";
            for body in [
                r#"{"hourly":{"time":["2024-10-25T01:00"]}}"#,
                r#"{"hourly":{"time":["2024-10-25T01:00"],"temperature_2m":["NaN"]}}"#,
                r#"{"hourly":{"time":["2024-10-25T01:00","2024-10-25T02:00"],"temperature_2m":[1]}}"#,
            ] {
                let bad = reply(url, body.as_bytes());
                assert!(weatheropenmeteo::update(&mut empty(), inputs, &bad).is_err());
                assert_eq!(bad.outgoing().len(), 1);
            }
            let long = reply(
                url,
                br#"{"hourly":{"time":["2024-10-25T01:00"],"temperature_2m":[1,2]}}"#,
            );
            weatheropenmeteo::update(&mut empty(), inputs, &long).unwrap();
            let good = reply(
                url,
                br#"{"hourly":{"time":["2024-10-25T01:00"],"temperature_2m":[5]}}"#,
            );
            weatheropenmeteo::update(&mut empty(), inputs, &good).unwrap();
            weatheropenmeteo::update(&mut empty(), inputs, &good).unwrap();
            assert_eq!(good.outgoing().len(), 1);
            let url = "https://api.brightsky.dev/weather";
            let bad = reply(url, br#"{"weather":[{"timestamp":"2024-10-26T01:00"}]}"#);
            for _ in 0..2 {
                assert!(weatherbrightsky::update(&mut empty(), inputs, &bad).is_err());
            }
            assert_eq!(bad.outgoing().len(), 2);
        });
    }

    #[test]
    fn rolling_forecast_handles_an_empty_final_day_and_half_hour_zone() {
        // The published New Delhi heading uses decimal UTC+5.50. Keep the
        // fixture's 16:00 first hour but model the empty final block from Exeter.
        let (prefix, last) = PAGE.split_once("id=\"day_6\"").unwrap();
        let lists = regex::Regex::new(r"(?s)<ul>.*?</ul>").unwrap();
        let last = lists.replace_all(last, "<ul></ul>");
        let html = format!("{prefix}id=\"day_6\"{last}").replace("UTC+2.00", "UTC+5.50");
        with_cache("rolling", |inputs| {
            inputs.latitude = Some(28.61);
            inputs.longitude = Some(77.21);
            inputs.timezone = Some("Asia/Kolkata");
            let fixture = reply(
                "https://clearoutside.com/forecast/28.61/77.21",
                html.as_bytes(),
            );
            let mut seq = empty();
            weatherclearoutside::update_rolling(&mut seq, inputs, &fixture).unwrap();
            let rows = seq.records().unwrap();
            assert_eq!(rows.len(), 144);
            assert_eq!(
                eos_data::timestamp::instant_us(rows[0].date_time().unwrap()).unwrap(),
                1_729_938_600_000_000
            );
        });
    }

    #[test]
    #[ignore = "set EOS_CLEAROUTSIDE_PAGE to the saved 14 Dec 2026 forecast for Exeter"]
    fn saved_forecast_with_an_empty_seventh_day() {
        let page = std::fs::read(std::env::var_os("EOS_CLEAROUTSIDE_PAGE").unwrap()).unwrap();
        with_cache("public", |inputs| {
            inputs.latitude = Some(50.70);
            inputs.longitude = Some(-3.52);
            inputs.timezone = Some("Europe/London");
            let fixture = reply("https://clearoutside.com/forecast/50.7/-3.52", &page);
            let mut seq = empty();
            weatherclearoutside::update_rolling(&mut seq, inputs, &fixture).unwrap();
            let rows = seq.records().unwrap();
            assert_eq!(rows.len(), 144);
            // 14 December 2026 at 04:00 UTC, irrespective of the host's zone.
            assert_eq!(
                eos_data::timestamp::instant_us(rows[0].date_time().unwrap()).unwrap(),
                1_797_220_800_000_000
            );
            assert!(matches!(
                rows[0].model().unwrap().get("weather_total_clouds"),
                Some(Value::Float(95.0))
            ));
        });
    }
}
