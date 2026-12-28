//! Exercise the actual prediction registry with isolated configuration and offline HTTP.
#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use eos_cache::{coreabc::Registry, filestore::set_tempdir};
use eos_config::config::ConfigEos;
use eos_coremodel::pyjson;
use eos_data::{
    Result,
    measurement::Measurement,
    timestamp::{datetime_in, datetime_utc, instant_us},
};
use eos_prediction::{Inputs, Prediction};
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Fixture, Fixtures};
use eos_solar::{register, register_akkudoktor, register_with_status};
use eos_time::{
    context::{Clock, Context, Environ, with_context},
    tzdb::TzSource,
};
use support::World;

const START: i64 = 1_718_928_000_000_000;
const HOUR: i64 = 3_600_000_000;
const URL: &str = "https://api.open-meteo.com/v1/forecast";
const LOCAL: &str = "PVForecastAkkudoktor";

fn config(w: &World, settings: &str) -> ConfigEos {
    let mut c = w
        .config(
            vec![
                ("EOS_DIR".into(), w.text.clone()),
                ("EOS_CONFIG_DIR".into(), w.text.clone()),
            ],
            Dict::new(),
            &Dict::new(),
        )
        .unwrap();
    let Value::Dict(values) = pyjson::loads(settings).unwrap() else {
        panic!("expected settings")
    };
    c.merge_settings_from_dict(&values).unwrap();
    c
}

fn cache(w: &World) -> Registry {
    let cache = Registry::new();
    set_tempdir(&cache, Some(w.root.clone()));
    cache
}

fn frozen<T>(now: i64, run: impl FnOnce() -> T) -> T {
    with_context(
        Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(now)),
        run,
    )
}

#[test]
fn partial_weather_failure_keeps_history_but_publishes_neither_rows_nor_time() -> Result<()> {
    let w = World::new("weather-failure");
    let c = config(
        &w,
        r#"{"general":{"latitude":52.52,"longitude":13.405,"timezone_override":"UTC"},
        "prediction":{"hours":13,"historic_hours":1},"weather":{"provider":"OpenMeteo"}}"#,
    );
    let mut p = Prediction::new(&c)?;
    let status = register_with_status(&mut p)?;
    let id = "OpenMeteo";
    for i in [-14, 0, 1, 2] {
        p.provider_by_id(id)?.sequence.update_value(
            &datetime_utc(START - i * HOUR)?,
            vec![("weather_temp_air".into(), 11.0.into())],
        )?;
    }
    let mut measurement = Measurement::new(c.section("measurement").unwrap(), &[])?;
    let cache = cache(&w);
    let t = Fixtures::new(vec![Fixture::reply(
        "GET",
        URL,
        200,
        br#"{"hourly":{"time":["2024-06-21T00:00","2024-06-21T01:00"],"temperature_2m":[20]}}"#,
    )]);
    let start = datetime_utc(START)?;
    let mut inputs = Inputs::new(&c, &mut measurement, Some(&start), &cache, &t);
    p.update_provider("BrightSky", &mut inputs, false, true)?;
    assert!(t.outgoing().is_empty());
    let error = frozen(START, || p.update_provider(id, &mut inputs, false, true)).unwrap_err();
    assert!(error.message.contains("OpenMeteo"));
    assert_eq!(status.summary(&c)["state"], "error");
    assert!(p.provider_by_id(id)?.update_datetime.is_none());
    let series = p.key_to_raw_series(&c, "weather_temp_air", None, None, true)?;
    assert_eq!(series.index, [START - HOUR]);
    assert_eq!(series.values.as_floats(), [11.]);
    Ok(())
}

#[test]
fn shared_id_dispatch_uses_live_settings_and_checks_planes() -> Result<()> {
    let w = World::new("dispatch");
    let mut c = config(&w, r#"{"pvforecast":{"provider":"PVForecastAkkudoktor"}}"#);
    let mut p = Prediction::new(&c)?;
    register_akkudoktor(&mut p, |_| Err(eos_data::DataError::runtime("remote")))?;
    let request = |p: &mut Prediction, c: &ConfigEos| -> Result<()> {
        p.update_provider(
            LOCAL,
            &mut Inputs::new(
                c,
                &mut Measurement::new(c.section("measurement").unwrap(), &[])?,
                Some(&datetime_utc(START)?),
                &cache(&w),
                &Fixtures::new(vec![]),
            ),
            false,
            false,
        )
    };
    // The local backend is the default.
    assert_eq!(
        request(&mut p, &c).unwrap_err().message,
        "Requested PV forecast, but no planes configured."
    );
    c.set_nested_value("pvforecast/akkudoktor/backend", &Value::from("remote"))
        .unwrap();
    assert_eq!(request(&mut p, &c).unwrap_err().message, "remote");
    Ok(())
}

mod weather {
    use super::*;
    use serde_json::json;

    const PRIMARY: &str = "OpenMeteo";

    fn response(first: i64, hours: i64) -> Result<serde_json::Value> {
        let times = (0..hours)
            .map(|h| Ok(datetime_utc(first + h * HOUR)?.to_iso8601_string()?))
            .collect::<Result<Vec<_>>>()?;
        Ok(json!({"hourly":{"time":times, "temperature_2m":vec![21; hours as usize]}}))
    }

    fn meteo(body: serde_json::Value) -> Fixtures {
        Fixtures::new(vec![Fixture::reply(
            "GET",
            URL,
            200,
            body.to_string().as_bytes(),
        )])
    }

    #[test]
    fn invalid_optional_weather_codes_leave_the_forecast_intact() -> Result<()> {
        let w = World::new("weather-codes");
        let c = config(
            &w,
            r#"{"weather":{"provider":"OpenMeteo"},"general":{"latitude":50,"longitude":10,"timezone_override":"UTC"},"prediction":{"hours":5}}"#,
        );
        let mut p = Prediction::new(&c)?;
        register(&mut p)?;
        let mut body = response(START, 5)?;
        body["hourly"]["weather_code"] = json!([null, "rain", 101, 2.5, 65]);
        let t = meteo(body);
        let mut m = Measurement::new(c.section("measurement").unwrap(), &[])?;
        let cache = cache(&w);
        let mut inputs = Inputs::new(&c, &mut m, None, &cache, &t);
        frozen(START, || {
            p.update_provider(PRIMARY, &mut inputs, false, false)
        })?;
        let temp = p.key_to_raw_series(&c, "weather_temp_air", None, None, true)?;
        assert_eq!(temp.values.as_floats(), &[21.; 5]);
        let codes = p.key_to_raw_series(&c, "weather_condition", None, None, true)?;
        // Raw series omit missing observations. The only recognised code
        // belongs to the fifth hour, with all temperature rows still present.
        assert_eq!(codes.index, &temp.index[4..]);
        assert_eq!(
            codes.values.get(0).as_ref().and_then(Value::as_str_like),
            Some("wmo:65")
        );
        Ok(())
    }

    #[test]
    fn before_first_ems_run_fallback_uses_the_current_hour_and_checks_the_bound() -> Result<()> {
        let w = World::new("weather-startup");
        let mut c = config(
            &w,
            r#"{"weather":{"provider":"ClearOutside"},
            "general":{"latitude":50,"longitude":10,"timezone_override":"UTC"},
            "prediction":{"hours":2,"weather_fallback_providers":["OpenMeteo"]}}"#,
        );
        let mut p = Prediction::new(&c)?;
        let status = register_with_status(&mut p)?;
        let cache = cache(&w);
        let mut m = Measurement::new(c.section("measurement").unwrap(), &[])?;
        let t = meteo(response(START, 2)?);
        let mut inputs = Inputs::new(&c, &mut m, None, &cache, &t);
        frozen(START + HOUR / 2, || {
            p.update_provider("ClearOutside", &mut inputs, false, false)
        })?;
        assert_eq!(status.summary(&c)["state"], "fallback");
        assert_eq!(status.summary(&c)["active_provider"], PRIMARY);
        assert!(p.provider_by_id(PRIMARY)?.sequence.records()?.is_empty());
        assert_eq!(
            p.provider_by_id("ClearOutside")?.sequence.records()?.len(),
            2
        );

        c.assign("prediction", "hours", Value::from(8785_i64))
            .unwrap();
        let empty = Fixtures::new(vec![]);
        let mut inputs = Inputs::new(&c, &mut m, None, &cache, &empty);
        let error = p
            .update_provider("ClearOutside", &mut inputs, false, true)
            .unwrap_err();
        assert!(error.message.contains("8784"));
        assert!(empty.outgoing().is_empty());
        assert_eq!(status.summary(&c)["state"], "error");
        Ok(())
    }

    #[test]
    fn disabled_and_import_ignore_online_fallbacks_even_when_forced() -> Result<()> {
        let w = World::new("weather-off");
        let mut c = config(
            &w,
            r#"{"prediction":{"weather_fallback_providers":["OpenMeteo"]}}"#,
        );
        let mut p = Prediction::new(&c)?;
        let status = register_with_status(&mut p)?;
        let cache = cache(&w);
        let t = meteo(response(START, 48)?);
        let mut m = Measurement::new(c.section("measurement").unwrap(), &[])?;
        for (provider, state) in [
            (Value::None, "disabled"),
            (Value::from("WeatherImport"), "import"),
        ] {
            c.assign("weather", "provider", provider).unwrap();
            let start = datetime_utc(START)?;
            let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
            for id in [PRIMARY, "ClearOutside", "BrightSky"] {
                p.update_provider(id, &mut inputs, true, true)?;
                assert!(p.provider_by_id(id)?.sequence.records()?.is_empty());
            }
            assert!(t.outgoing().is_empty());
            assert_eq!(status.summary(&c)["state"], state);
            assert!(status.summary(&c)["active_provider"].is_null());
        }
        Ok(())
    }

    #[test]
    fn stale_reuse_is_bounded_by_original_fetch_and_never_extends_coverage() -> Result<()> {
        let w = World::new("weather-stale");
        let c = config(
            &w,
            r#"{"weather":{"provider":"OpenMeteo"},
            "general":{"timezone_override":"UTC"},
            "prediction":{"hours":2,"historic_hours":0,"weather_max_age_hours":2}}"#,
        );
        let mut p = Prediction::new(&c)?;
        let status = register_with_status(&mut p)?;
        assert_eq!(status.summary(&c)["state"], "waiting");
        let cache = cache(&w);
        let success = meteo(response(START, 4)?);
        let outage = meteo(json!({"private": "https://example.invalid/?password=secret"}));
        let mut m = Measurement::new(c.section("measurement").unwrap(), &[])?;
        let start = datetime_utc(START)?;
        let later = datetime_utc(START + HOUR)?;
        let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &success);
        for at in [START, START + HOUR / 2] {
            frozen(at, || p.update_provider(PRIMARY, &mut inputs, false, false))?;
            assert_eq!(status.summary(&c)["state"], "ready");
        }
        assert_eq!(success.outgoing().len(), 1);
        // Neither the cache hit nor a modification to published rows can
        // change the original snapshot used after a forced refresh fails.
        p.provider_by_id(PRIMARY)?
            .sequence
            .update_value(&later, vec![("weather_temp_air".into(), 99.0.into())])?;
        inputs.transport = &outage;
        inputs.start = Some(&later);
        for at in [START + HOUR, START + 2 * HOUR] {
            frozen(at, || p.update_provider(PRIMARY, &mut inputs, false, true))?;
            let summary = frozen(at, || status.summary(&c));
            assert_eq!(summary["state"], "stale");
            assert_eq!(
                instant_us(p.provider_by_id(PRIMARY)?.update_datetime.as_ref().unwrap())?,
                START
            );
            assert_eq!(summary["last_success_at"], "2024-06-21T00:00:00Z");
            assert_eq!(summary["active_provider"], PRIMARY);
            assert_eq!(summary["coverage_end"], "2024-06-21T04:00:00Z");
            assert_eq!(
                summary["remaining_hours"],
                (START + 4 * HOUR - at) as f64 / HOUR as f64
            );
            assert!(!summary.to_string().contains("secret"));
            let temp = p.key_to_raw_series(&c, "weather_temp_air", None, None, true)?;
            assert_eq!(temp.values.as_floats(), [21., 21., 21.]);
        }
        let expired = frozen(START + 2 * HOUR + 1, || {
            p.update_provider(PRIMARY, &mut inputs, false, false)
        })
        .unwrap_err();
        assert!(expired.message.contains("age"));
        assert!(!expired.message.contains("secret"));
        assert_eq!(status.summary(&c)["state"], "error");
        assert!(status.summary(&c)["active_provider"].is_null());
        assert!(p.provider_by_id(PRIMARY)?.sequence.records()?.is_empty());
        Ok(())
    }

    #[test]
    fn a_shifted_window_needs_a_fresh_tail_and_settings_changes_forbid_reuse() -> Result<()> {
        let w = World::new("weather-context");
        let mut c = config(
            &w,
            r#"{"weather":{"provider":"OpenMeteo"},
            "general":{"latitude":52.52,"longitude":13.405,"timezone_override":"UTC"},
            "prediction":{"hours":2,"weather_max_age_hours":24}}"#,
        );
        let mut p = Prediction::new(&c)?;
        let status = register_with_status(&mut p)?;
        let cache = cache(&w);
        let success = meteo(response(START, 2)?);
        let outage = Fixtures::new(vec![]);
        let mut m = Measurement::new(c.section("measurement").unwrap(), &[])?;
        let mut run = |c: &ConfigEos, first, t: &Fixtures| -> Result<()> {
            let start = datetime_utc(first)?;
            let mut inputs = Inputs::new(c, &mut m, Some(&start), &cache, t);
            frozen(START, || {
                p.update_provider(PRIMARY, &mut inputs, false, false)
            })
        };
        run(&c, START, &success)?;
        assert!(
            run(&c, START + HOUR / 4, &outage)
                .unwrap_err()
                .message
                .contains("horizon")
        );
        for latitude in [52.53, 52.54] {
            c.assign("general", "latitude", Value::Float(latitude))
                .unwrap();
            assert_eq!(status.summary(&c)["state"], "waiting");
            assert!(run(&c, START, &outage).is_err());
            assert!(status.summary(&c)["last_success_at"].is_null());
            run(&c, START, &success)?;
        }
        c.assign(
            "prediction",
            "weather_fallback_providers",
            Value::List(vec![Value::from("BrightSky")]),
        )
        .unwrap();
        assert!(run(&c, START, &outage).is_err());
        assert!(status.summary(&c)["last_success_at"].is_null());
        assert_eq!(success.outgoing().len(), 3);
        Ok(())
    }

    #[test]
    fn raw_hourly_coverage_includes_the_repeated_hour_and_skips_the_spring_gap() -> Result<()> {
        let w = World::new("weather-dst");
        let c = config(
            &w,
            r#"{"weather":{"provider":"OpenMeteo"},
            "general":{"timezone_override":"Europe/Berlin"},"prediction":{"hours":4}}"#,
        );
        let mut p = Prediction::new(&c)?;
        let status = register_with_status(&mut p)?;
        let cache = cache(&w);
        let mut m = Measurement::new(c.section("measurement").unwrap(), &[])?;
        for (first, count) in [(1_711_839_600_000_000, 3), (1_729_980_000_000_000, 5)] {
            let start = datetime_in(first, "Europe/Berlin")?;
            let mut gap = response(first, count)?;
            gap["hourly"]["temperature_2m"][1] = json!(null);
            for (body, expected) in [
                (response(first, count)?, true),
                (gap, false),
                (response(first, count - 1)?, false),
                (response(first + HOUR, count)?, false),
            ] {
                let t = meteo(body);
                let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
                let result = frozen(first, || {
                    p.update_provider(PRIMARY, &mut inputs, false, true)
                });
                assert_eq!(result.is_ok(), expected, "{result:?}");
                if expected {
                    assert_eq!(
                        frozen(first, || status.summary(&c))["remaining_hours"],
                        count as f64
                    );
                } else {
                    assert!(p.provider_by_id(PRIMARY)?.sequence.records()?.is_empty());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn missing_solar_fields_block_pvlib_and_clear_prior_forecasts() -> Result<()> {
        let w = World::new("weather-solar");
        let c = config(
            &w,
            r#"{"weather":{"provider":"OpenMeteo"},
            "pvforecast":{"provider":"PVForecastPVLib"},
            "general":{"timezone_override":"UTC"},"prediction":{"hours":2}}"#,
        );
        let mut p = Prediction::new(&c)?;
        register(&mut p)?;
        let cache = cache(&w);
        let mut m = Measurement::new(c.section("measurement").unwrap(), &[])?;
        let start = datetime_utc(START)?;
        let pv = "PVForecastPVLib";
        p.provider_by_id(pv)?
            .sequence
            .update_value(&start, vec![("pvforecast_ac_power".into(), 500.0.into())])?;
        let mut valid = response(START, 2)?;
        let vars = [
            "wind_speed_10m",
            "shortwave_radiation_instant",
            "diffuse_radiation_instant",
            "direct_normal_irradiance_instant",
        ];
        for key in vars {
            valid["hourly"][key] = json!([1, 0]);
        }
        let t = meteo(valid.clone());
        let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
        frozen(START, || {
            p.update_provider(PRIMARY, &mut inputs, false, true)
        })?;
        for key in vars {
            let mut invalid = valid.clone();
            invalid["hourly"][key][1] = json!(null);
            let t = meteo(invalid);
            let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
            assert!(
                frozen(START, || p.update_provider(
                    PRIMARY,
                    &mut inputs,
                    false,
                    true
                ))
                .is_err()
            );
            assert!(p.provider_by_id(pv)?.sequence.records()?.is_empty());
            assert!(
                p.update_provider(pv, &mut inputs, false, true)
                    .unwrap_err()
                    .message
                    .contains("complete weather")
            );
        }
        Ok(())
    }

    #[cfg(feature = "packaged-data")]
    #[test]
    fn distinct_fallbacks_publish_only_under_the_selected_id_and_primary_recovers() -> Result<()> {
        let w = World::new("weather-order");
        let c = config(
            &w,
            r#"{"weather":{"provider":"OpenMeteo"},
            "general":{"latitude":50,"longitude":10,"timezone_override":"Europe/Berlin"},
            "prediction":{"hours":4,"weather_max_age_hours":4,
                "weather_fallback_providers":["ClearOutside","OpenMeteo","BrightSky"]}}"#,
        );
        let first = 1_729_893_600_000_000;
        let start = datetime_in(first, "Europe/Berlin")?;
        let mut p = Prediction::new(&c)?;
        let status = register_with_status(&mut p)?;
        let cache = cache(&w);
        let mut m = Measurement::new(c.section("measurement").unwrap(), &[])?;
        let clear = "https://clearoutside.com/forecast/50.0/10.0";
        let bright = "https://api.brightsky.dev/weather";
        let mut incomplete = response(first, 4)?;
        incomplete["hourly"]["temperature_2m"] = json!([42]);
        let mut backup: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../../tests/testdata/weatherforecast_brightsky_1.json"
        ))
        .unwrap();
        backup["weather"][0]["condition"] = json!(null);
        backup["weather"][1]["condition"] = json!("   ");
        let fallbacks = Fixtures::new(vec![
            Fixture::reply("GET", URL, 200, incomplete.to_string().as_bytes()),
            Fixture::reply("GET", clear, 503, b""),
            Fixture::reply("GET", bright, 200, backup.to_string().as_bytes()),
        ]);
        let outage = Fixtures::new(vec![]);
        let recovered = meteo(response(first, 4)?);
        let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &fallbacks);
        let (updated, messages) = eos_log::capture(eos_log::Level::Warning, || {
            frozen(first, || {
                p.update_provider(PRIMARY, &mut inputs, false, false)
            })
        });
        updated?;
        let causes: Vec<_> = messages
            .iter()
            .filter(|e| e.module == "prediction.weatherabc")
            .map(|e| e.message.as_str())
            .collect();
        assert_eq!(causes.len(), 2, "{messages:?}");
        for (cause, source) in causes.iter().zip(["OpenMeteo", "ClearOutside"]) {
            assert!(cause.starts_with(&format!("{source} request or response failed: ")));
        }
        let requests = fallbacks.outgoing();
        assert_eq!(requests.len(), 3);
        for (request, url) in requests.iter().zip([URL, clear, bright]) {
            assert!(request.starts_with(&format!("GET {url}")));
        }
        let summary = status.summary(&c);
        assert_eq!(summary["state"], "fallback");
        assert_eq!(summary["provider"], PRIMARY);
        assert_eq!(summary["active_provider"], "BrightSky");
        assert!(!summary["reason"].as_str().unwrap().contains("https"));
        assert!(
            p.provider_by_id("BrightSky")?
                .sequence
                .records()?
                .is_empty()
        );
        let temp = p.key_to_raw_series(&c, "weather_temp_air", None, None, true)?;
        assert_eq!(temp.values.as_floats()[0], 6.2);
        assert_eq!(temp.index.len(), 50);
        let labels = p.key_to_raw_series(&c, "weather_condition", None, None, true)?;
        for i in 0..2 {
            assert_eq!(
                labels.values.get(i).as_ref().and_then(Value::as_str_like),
                Some("cloudy")
            );
        }

        inputs.transport = &outage;
        frozen(first + HOUR, || {
            p.update_provider(PRIMARY, &mut inputs, false, true)
        })?;
        assert_eq!(outage.outgoing().len(), 3);
        assert_eq!(status.summary(&c)["state"], "stale");
        assert_eq!(status.summary(&c)["active_provider"], "BrightSky");
        inputs.transport = &recovered;
        frozen(first + 2 * HOUR, || {
            p.update_provider(PRIMARY, &mut inputs, false, false)
        })?;
        assert_eq!(recovered.outgoing().len(), 1);
        assert_eq!(status.summary(&c)["state"], "ready");
        assert!(status.summary(&c)["reason"].is_null());
        let temp = p.key_to_raw_series(&c, "weather_temp_air", None, None, true)?;
        assert_eq!(temp.values.as_floats(), [21.; 4]);
        assert!(
            p.key_to_raw_series(&c, "weather_total_clouds", None, None, true)?
                .index
                .is_empty()
        );
        Ok(())
    }
}
mod production {
    use super::*;
    use eos_data::quality::{MeasurementSample, SampleQuality, SampleStatus};
    use eos_data::store::RecordStore;
    use eos_data::timestamp::{Bound, DbTimestamp};

    // The old load history predates the model. Only recent pending rows are
    // needed. Represent the lifetime count without allocating a million rows.
    struct OldLoadHistory {
        lookback_days: i64,
    }
    impl RecordStore for OldLoadHistory {
        fn count_records(&mut self, _: &str, _: Bound, _: Bound) -> Result<usize> {
            Ok(1_000_001)
        }

        fn load_range(
            &mut self,
            _: &str,
            start: Bound,
            end: Bound,
        ) -> Result<Vec<(DbTimestamp, Value)>> {
            // One extra day of energy conversion context.
            let earliest = START - (self.lookback_days + 1) * 24 * HOUR;
            let latest = START + (self.lookback_days + 2) * 24 * HOUR;
            assert!(start >= Bound::At(DbTimestamp::from_instant(earliest)));
            assert!(end <= Bound::At(DbTimestamp::from_instant(latest)));
            Ok(vec![])
        }

        fn save_records(&mut self, _: &str, _: Vec<(DbTimestamp, Value)>) -> Result<usize> {
            unreachable!()
        }
        fn delete_records(&mut self, _: &str, _: &[DbTimestamp]) -> Result<usize> {
            unreachable!()
        }
        fn metadata(&mut self, _: &str, _: &str) -> Result<Option<String>> {
            Ok(None)
        }
        fn set_metadata(&mut self, _: &str, _: &str, _: &str) -> Result<()> {
            unreachable!()
        }
        fn backend_name(&self) -> &str {
            "OldLoadHistory"
        }
    }

    #[test]
    fn calibration_still_needs_twelve_valid_hours_with_long_load_history() -> Result<()> {
        let w = World::new("calibration");
        let c = config(
            &w,
            r#"{
            "general":{"latitude":52.52,"longitude":13.405,"timezone_override":"UTC"},
            "prediction":{"hours":13,"historic_hours":0},
            "measurement":{"pv_production_emr_keys":["pv1","pv2"],"load_emr_keys":["load"]},
            "pvforecast":{"provider":"PVForecastAkkudoktor",
              "akkudoktor":{"backend":"local","weather_models":["icon_seamless"],
              "resolution_minutes":60,"snow_enabled":false,"calibration_enabled":true,
              "calibration_outage_filter_enabled":false,"calibration_azimuth_bin_degrees":0},
              "planes":[{"peakpower":5,"surface_tilt":30,"surface_azimuth":180}]}
        }"#,
        );
        let mut p = Prediction::new(&c)?;
        register_akkudoktor(&mut p, |_| panic!("remote provider"))?;
        let mut m = Measurement::new(c.section("measurement").unwrap(), &[])?;
        let mut samples = Vec::new();
        for i in 5..=17 {
            for (key, rate) in [("pv1", 1.0), ("pv2", 0.5)] {
                samples.push(MeasurementSample {
                    date_time: datetime_utc(START + i * HOUR)?,
                    key: key.into(),
                    value: Some(i as f64 * rate),
                    quality: SampleQuality::default(),
                });
            }
        }
        m.import_samples(&samples)?;
        m.sequence.update_value(
            &datetime_utc(START + 7 * HOUR / 2)?,
            vec![("load".into(), 330.0.into())],
        )?;
        m.sequence = m
            .sequence
            .with_store(Box::new(OldLoadHistory { lookback_days: 30 }));
        let times = (6..18)
            .map(|h| format!(r#""2024-06-21T{h:02}:00""#))
            .collect::<Vec<_>>()
            .join(",");
        let body = format!(
            r#"{{"elevation":54,"hourly":{{
            "time":[{times}],"temperature_2m":{:?},"relative_humidity_2m":{:?},
            "wind_speed_10m":{:?},"shortwave_radiation":{:?},
            "diffuse_radiation":{:?},"direct_normal_irradiance":{:?}
        }}}}"#,
            [25; 12], [50; 12], [3; 12], [800; 12], [100; 12], [750; 12]
        );
        let t = Fixtures::new(vec![Fixture::reply("GET", URL, 200, body.as_bytes())]);
        let cache = cache(&w);
        let start = datetime_utc(START)?;
        let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
        inputs.wait = &|_| panic!("unexpected retry");
        for (status, expected) in [
            (SampleStatus::Measured, 2021.6),
            (SampleStatus::Invalid, 3084.4),
        ] {
            let last = samples.last_mut().unwrap();
            last.quality.status = status;
            inputs
                .measurement
                .import_samples(std::slice::from_ref(last))?;
            frozen(START, || p.update_provider(LOCAL, &mut inputs, false, true))?;
            let series = p.key_to_raw_series(&c, "pvforecast_ac_power", None, None, true)?;
            assert_eq!(series.values.as_floats()[6], expected);
        }
        Ok(())
    }

    #[test]
    fn snow_feedback_uses_its_own_lookback_and_only_complete_meter_slots() -> Result<()> {
        let w = World::new("snow");
        let c = config(
            &w,
            r#"{
            "general":{"latitude":52.52,"longitude":13.405,"timezone_override":"UTC"},
            "prediction":{"hours":13,"historic_hours":0},
            "measurement":{"pv_production_emr_keys":["east","west"]},
            "pvforecast":{"provider":"PVForecastAkkudoktor",
              "akkudoktor":{"backend":"local","weather_models":["icon_seamless"],
              "resolution_minutes":60,"snow_enabled":true,"snow_feedback_enabled":true,
              "snow_lookback_days":2,"snow_feedback_gain":1.0,"calibration_enabled":false},
              "planes":[{"peakpower":5,"surface_tilt":30,"surface_azimuth":180}]}
        }"#,
        );
        let mut p = Prediction::new(&c)?;
        register_akkudoktor(&mut p, |_| panic!("remote provider"))?;
        let mut m = Measurement::new(c.section("measurement").unwrap(), &[])?;
        let first = datetime_utc(START + 11 * HOUR)?;
        let last = datetime_utc(START + 12 * HOUR)?;
        m.sequence.update_value(
            &first,
            vec![("east".into(), 5.0.into()), ("west".into(), 2.0.into())],
        )?;
        m.sequence
            .update_value(&last, vec![("east".into(), 5.0.into())])?;
        m.sequence = m
            .sequence
            .with_store(Box::new(OldLoadHistory { lookback_days: 2 }));
        let t = Fixtures::new(vec![Fixture::reply(
            "GET",
            URL,
            200,
            br#"{
            "elevation":54,"hourly":{"time":["2024-06-21T12:00","2024-06-21T13:00"],
            "temperature_2m":[-20,-20],"relative_humidity_2m":[50,50],"wind_speed_10m":[3,3],
            "shortwave_radiation":[800,800],"diffuse_radiation":[100,100],
            "direct_normal_irradiance":[750,750],"snowfall":[0,0],"snow_depth":[0.05,0.05]}}"#,
        )]);
        let cache = cache(&w);
        let start = datetime_utc(START)?;
        let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
        for complete in [false, true] {
            if complete {
                inputs
                    .measurement
                    .sequence
                    .update_value(&last, vec![("west".into(), 2.0.into())])?;
            }
            frozen(START, || p.update_provider(LOCAL, &mut inputs, false, true))?;
            let series = p.key_to_raw_series(&c, "pvforecast_ac_power", None, None, true)?;
            let ac = series.values.as_floats();
            // A complete zero-production slot confirms snow only for the next hour.
            assert!(ac[0] > 3000.0);
            assert_eq!(ac[1] == 0.0, complete);
        }
        Ok(())
    }
}

#[cfg(feature = "packaged-data")]
mod packaged {
    use super::*;

    #[test]
    fn upstream_weather_replies_use_configured_grid_cache_and_force() -> Result<()> {
        for (id, url, bytes, n, first, ghi) in [
            (
                "BrightSky",
                "https://api.brightsky.dev/weather",
                include_bytes!("../../../../tests/testdata/weatherforecast_brightsky_1.json")
                    .as_slice(),
                50,
                6.2,
                Some(134.28164939),
            ),
            (
                "ClearOutside",
                "https://clearoutside.com/forecast/50.0/10.0",
                include_bytes!("../../../../tests/testdata/weatherforecast_clearout_1.html")
                    .as_slice(),
                165,
                14.,
                Some(0.), // Twelve hours after the displayed 16:00 it is dark.
            ),
            (
                "OpenMeteo",
                URL,
                include_bytes!("../../../../tests/testdata/weatherforecast_openmeteo_1.json")
                    .as_slice(),
                72,
                3.2,
                None,
            ),
        ] {
            let w = World::new(id);
            let mut c = config(
                &w,
                r#"{"general":{"latitude":50,"longitude":10,"timezone_override":"Europe/Berlin"},"prediction":{"hours":48,"historic_hours":48}}"#,
            );
            c.assign("weather", "provider", Value::from(id)).unwrap();
            let mut p = Prediction::new(&c)?;
            register(&mut p)?;
            let mut m = Measurement::new(c.section("measurement").unwrap(), &[])?;
            let cache = cache(&w);
            let t = Fixtures::new(vec![Fixture::reply("GET", url, 200, bytes)]);
            // The Open-Meteo recording is for March 2026. A response for
            // those dates cannot satisfy the October 2024 test window.
            let first_hour = if id == "OpenMeteo" {
                1_772_406_000_000_000
            } else if id == "ClearOutside" {
                1_729_893_600_000_000 + 16 * HOUR
            } else {
                1_729_893_600_000_000
            };
            let start = datetime_in(first_hour, "Europe/Berlin")?;
            let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
            // Every request stages into an empty sequence, so the second
            // request already has the same cache key as the first.
            for (i, (force, expected)) in [(false, 0), (false, 0), (false, 0), (true, 3)]
                .into_iter()
                .enumerate()
            {
                frozen(START + i as i64 * 1_000_000, || {
                    p.update_provider(id, &mut inputs, false, force)
                })?;
                assert_eq!(
                    instant_us(p.provider_by_id(id)?.update_datetime.as_ref().unwrap())?,
                    START + expected * 1_000_000,
                    "{id}"
                );
            }
            assert_eq!(t.outgoing().len(), 2, "{id}");
            let temp = p.key_to_raw_series(&c, "weather_temp_air", None, None, true)?;
            assert_eq!(temp.index.len(), n, "{id}");
            assert_eq!(temp.index[0], first_hour, "{id}");
            assert_eq!(temp.values.as_floats()[0], first);
            let (key, expected) = match id {
                "ClearOutside" => ("weather_frost_chance", "No Frost"),
                "BrightSky" => ("weather_condition", "dry"),
                _ => ("weather_condition", "wmo:0"),
            };
            let conditions = p.key_to_raw_series(&c, key, None, None, true)?;
            assert_eq!(conditions.index, temp.index, "{id}");
            assert_eq!(
                conditions
                    .values
                    .get(0)
                    .as_ref()
                    .and_then(Value::as_str_like),
                Some(expected),
                "{id}"
            );
            if let Some(expected) = ghi {
                let actual = p
                    .key_to_raw_series(&c, "weather_ghi", None, None, true)?
                    .values
                    .as_floats()[12];
                assert!((actual - expected).abs() < 1e-8, "{id}: {actual}");
            }
        }
        Ok(())
    }

    #[test]
    fn pvlib_reads_imported_hourly_weather_up_to_its_end() -> Result<()> {
        // Quarter hours of the thirteen in the horizon that the imported hours cover.
        for (hours, rows) in [(13, 52), (2, 8)] {
            let w = World::new(&format!("pvlib-{hours}"));
            let weather = serde_json::json!({
                "weather_temp_air": vec![25; hours], "weather_wind_speed": vec![10.8; hours],
                "weather_ghi": vec![800; hours], "weather_dhi": vec![100; hours],
                "weather_dni": vec![750; hours],
            });
            let c = config(
                &w,
                &serde_json::json!({
                    "general": {"latitude": 52.52, "longitude": 13.405, "timezone_override": "UTC"},
                    "prediction": {"hours": 13},
                    "weather": {"provider": "WeatherImport",
                        "weatherimport": {"import_json": weather.to_string()}},
                    "pvforecast": {"provider": "PVForecastPVLib", "planes": [{
                        "surface_tilt": 7, "surface_azimuth": 170,
                        "module_model": "AXITEC_AC_410MH_144S",
                        "inverter_model": "Sungrow__SH25T", "inverter_paco": 10000,
                        "modules_per_string": 12, "strings_per_inverter": 1}]},
                })
                .to_string(),
            );
            let mut p = Prediction::new(&c)?;
            register(&mut p)?;
            let t = Fixtures::new(vec![]);
            p.update_data(
                &mut Inputs::new(
                    &c,
                    &mut Measurement::new(c.section("measurement").unwrap(), &[])?,
                    Some(&datetime_utc(START)?),
                    &cache(&w),
                    &t,
                ),
                false,
                false,
            )?;
            assert!(t.outgoing().is_empty());
            assert!(
                p.provider_by_id("PVForecastPVLib")?
                    .update_datetime
                    .is_none()
            );
            let series = p.key_to_raw_series(&c, "pvforecast_ac_power", None, None, true)?;
            assert_eq!(series.index.len(), rows);
            if rows < 48 {
                continue;
            }
            assert_eq!(series.index[48], START + 12 * HOUR);
            for (actual, expected) in series.values.as_floats()[48..].iter().zip([
                2806.50797437258,
                2777.1609358544174,
                2741.192998367607,
                2698.5945681794833,
            ]) {
                assert!(
                    (actual - expected).abs() <= expected * 1e-9,
                    "{actual} vs {expected}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn local_pv_recomputes_cached_weather_but_retains_forecast_on_outage() -> Result<()> {
        let w = World::new("local-pv");
        let c = config(
            &w,
            r#"{
            "general":{"latitude":52.52,"longitude":13.405,"timezone_override":"UTC"},
            "prediction":{"hours":13,"historic_hours":0},
            "pvforecast":{"provider":"PVForecastAkkudoktor","akkudoktor":{"backend":"local","weather_models":["icon_seamless"],"resolution_minutes":60,"snow_enabled":false,"calibration_enabled":false},
                "planes":[{"peakpower":5,"surface_tilt":30,"surface_azimuth":180}]}
        }"#,
        );
        let mut p = Prediction::new(&c)?;
        register_akkudoktor(&mut p, |_| panic!("remote provider"))?;
        let cache = cache(&w);
        let mut m = Measurement::new(c.section("measurement").unwrap(), &[])?;
        let start = datetime_utc(START)?;
        let t = Fixtures::new(vec![Fixture::reply("GET",URL,200,br#"{"hourly":{"time":["2024-06-21T12:00","2024-06-21T13:00"],"temperature_2m":[25,26],"relative_humidity_2m":[50,60],"wind_speed_10m":[3,4],"shortwave_radiation":[800,700],"diffuse_radiation":[100,110],"direct_normal_irradiance":[750,600]}}"#)]);
        let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
        inputs.wait = &|_| panic!("unexpected retry");
        for (i, force) in [false, false, false, true].into_iter().enumerate() {
            let now = START + i as i64 * 1_000_000;
            frozen(now, || p.update_provider(LOCAL, &mut inputs, false, force))?;
            assert_eq!(
                instant_us(p.provider_by_id(LOCAL)?.update_datetime.as_ref().unwrap())?,
                now
            );
        }
        assert_eq!(t.outgoing().len(), 2);
        assert!(t.outgoing()[0].ends_with("forecast_days=2&past_days=0&models=icon_seamless"));
        let error = Fixtures::new(vec![Fixture::reply("GET", URL, 400, b"")]);
        inputs.transport = &error;
        frozen(START + HOUR, || {
            p.update_provider(LOCAL, &mut inputs, false, true)
        })?;
        assert_eq!(
            instant_us(p.provider_by_id(LOCAL)?.update_datetime.as_ref().unwrap())?,
            START + 3_000_000
        );
        let series = p.key_to_raw_series(&c, "pvforecast_ac_power", None, None, true)?;
        assert_eq!(series.index, [START + 11 * HOUR, START + 12 * HOUR]);
        assert_eq!(series.values.as_floats(), [3084.4, 2583.6]);
        let after = datetime_utc(START + 13 * HOUR)?;
        inputs.start = Some(&after);
        let failed = p
            .update_provider(LOCAL, &mut inputs, false, true)
            .unwrap_err();
        assert_eq!(
            failed.message,
            "Failed to fetch weather from Open-Meteo API"
        );
        assert!(p.provider_by_id(LOCAL)?.sequence.records()?.is_empty());
        Ok(())
    }
}
