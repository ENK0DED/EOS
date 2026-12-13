//! Exercise the actual prediction registry with isolated configuration and offline HTTP.
#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use eos_cache::{coreabc::Registry, filestore::set_tempdir};
use eos_config::config::ConfigEos;
use eos_coremodel::pyjson;
use eos_data::{
    Result,
    measurement::Measurement,
    timestamp::{datetime_utc, instant_us},
};
use eos_prediction::{Inputs, Prediction};
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Fixture, Fixtures};
use eos_solar::{register, register_akkudoktor};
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
fn weather_partial_failure_preserves_fresh_time_and_retention() -> Result<()> {
    let w = World::new("weather-failure");
    let c = config(
        &w,
        r#"{"general":{"latitude":52.52,"longitude":13.405,"timezone_override":"UTC"},
        "prediction":{"hours":13,"historic_hours":1},"weather":{"provider":"OpenMeteo"}}"#,
    );
    let mut p = Prediction::new(&c)?;
    register(&mut p)?;
    let id = "OpenMeteo";
    for i in [1, 2] {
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
    assert_eq!(error.class, "IndexError");
    assert_eq!(
        instant_us(p.provider_by_id(id)?.update_datetime.as_ref().unwrap())?,
        START
    );
    let series = p.key_to_raw_series(&c, "weather_temp_air", None, None, true)?;
    assert_eq!(series.index, [START - HOUR, START]);
    assert_eq!(series.values.as_floats(), [11., 20.]);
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
    assert_eq!(request(&mut p, &c).unwrap_err().message, "remote");
    c.set_nested_value("pvforecast/akkudoktor/backend", &Value::from("local"))
        .unwrap();
    assert_eq!(
        request(&mut p, &c).unwrap_err().message,
        "Requested PV forecast, but no planes configured."
    );
    Ok(())
}

#[cfg(feature = "packaged-data")]
mod packaged {
    use super::*;
    use eos_data::quality::{MeasurementSample, SampleQuality, SampleStatus};
    use eos_data::timestamp::datetime_in;

    #[test]
    fn calibration_needs_twelve_hours_of_valid_production_on_both_meters() -> Result<()> {
        let w = World::new("calibration");
        let c = config(
            &w,
            r#"{
            "general":{"latitude":52.52,"longitude":13.405,"timezone_override":"UTC"},
            "prediction":{"hours":13,"historic_hours":0},
            "measurement":{"pv_production_emr_keys":["pv1","pv2"]},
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
        let times = (6..18)
            .map(|h| format!(r#""2024-06-21T{h:02}:00""#))
            .collect::<Vec<_>>()
            .join(",");
        let body = format!(
            r#"{{"hourly":{{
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
                Some(146.75065969),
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
            let start = datetime_in(1_729_893_600_000_000, "Europe/Berlin")?;
            let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
            for (i, (force, expected)) in [(false, 0), (false, 1), (false, 1), (true, 3)]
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
            assert_eq!(t.outgoing().len(), 3, "{id}");
            let temp = p.key_to_raw_series(&c, "weather_temp_air", None, None, true)?;
            assert_eq!(temp.index.len(), n, "{id}");
            assert_eq!(temp.values.as_floats()[0], first);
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
    fn pvlib_reads_imported_hourly_weather_and_runs_the_current_cec_models() -> Result<()> {
        let w = World::new("pvlib");
        let c = config(
            &w,
            r#"{
            "general":{"latitude":52.52,"longitude":13.405,"timezone_override":"UTC"},
            "prediction":{"hours":13},
            "weather":{"provider":"WeatherImport","weatherimport":{"import_json":"{\"weather_temp_air\":[25,25],\"weather_wind_speed\":[3,3],\"weather_ghi\":[800,800],\"weather_dhi\":[100,100],\"weather_dni\":[750,750]}"}},
            "pvforecast":{"provider":"PVForecastPVLib","planes":[{"surface_tilt":7,"surface_azimuth":170,"module_model":"AXITEC_AC_410MH_144S","inverter_model":"Sungrow__SH25T","inverter_paco":10000,"modules_per_string":12,"strings_per_inverter":1}]}
        }"#,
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
        assert_eq!(series.index.len(), 52);
        assert_eq!(series.index[48], START + 12 * HOUR);
        for (actual, expected) in series.values.as_floats()[48..].iter().zip([
            8313.235346140627,
            8226.11597422671,
            8119.193507985071,
            7992.347351576687,
        ]) {
            assert!(
                (actual - expected).abs() <= expected * 1e-9,
                "{actual} vs {expected}"
            );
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
        assert_eq!(t.outgoing().len(), 3);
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
