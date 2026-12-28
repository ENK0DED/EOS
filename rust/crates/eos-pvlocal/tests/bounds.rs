//! Boundary checks for values arriving from the configuration, weather and meter stores.

use eos_coremodel::pyjson::loads;
use eos_providersettings::prediction::{
    pvforecast::pv_forecast_plane_setting,
    pvforecastakkudoktorlocal::pv_forecast_akkudoktor_local_common_settings,
};
use eos_pvlocal::{
    Settings,
    calibration::{
        Measurements, Meter, Window, fit_azimuth_factors, fit_calibration, meter_totals,
        slot_window,
    },
    local::{Frame, LocalInputs},
    local_plane, pvlib_plane,
    weather::{Site, horizon_days, request_local_forecast, weather_frame},
};
use eos_pydantic::model::model_validate;
use eos_requests::{Fixture, Fixtures};

#[test]
fn accepts_the_settings_models_of_the_configuration() {
    let settings = model_validate(
        &pv_forecast_akkudoktor_local_common_settings(),
        &loads(r#"{"past_days":4}"#).unwrap(),
        None,
    )
    .unwrap();
    let plane = model_validate(
        &pv_forecast_plane_setting(),
        &loads(r#"{"peakpower":5.7}"#).unwrap(),
        None,
    )
    .unwrap();
    assert_eq!(
        horizon_days(&Settings::new(&settings).unwrap(), &Site::default()),
        (4, 4)
    );
    assert_eq!(local_plane(&plane).unwrap().peakpower, Some(5.7));
    assert_eq!(pvlib_plane(&plane).unwrap().surface_tilt, Some(30.0));
}

#[test]
fn bad_time_axes_are_rejected_without_resampling() {
    let settings = Settings::new(&loads(r#"{"resolution_minutes":60}"#).unwrap()).unwrap();
    for axis in [
        r#"["2026-03-02","2026-03-01"]"#,
        r#"["2026-03-01","2026-03-01"]"#,
        r#"["0001-01-01","9999-12-31"]"#,
        r#"[{}]"#,
        "null",
        r#"["P2D"]"#,
    ] {
        let data = loads(&format!(
            r#"{{"hourly":{{"time":{axis},"temperature_2m":2,"relative_humidity_2m":3,
                "wind_speed_10m":1,"shortwave_radiation":0,"diffuse_radiation":0,
                "direct_normal_irradiance":0}}}}"#
        ))
        .unwrap();
        assert!(weather_frame(&settings, &data).is_err(), "{axis}");
    }
}

#[test]
fn malformed_weather_answers_are_not_retried() {
    let settings = Settings::new(&loads(r#"{"resolution_minutes":60}"#).unwrap()).unwrap();
    let site = Site {
        latitude: Some(52.52),
        longitude: Some(13.405),
        ..Site::default()
    };
    for times in [r#"[[null]]"#, r#"{"bad":true}"#, r#"["bad"]"#] {
        let body = format!(r#"{{"hourly":{{"time":{times}}}}}"#);
        let transport = Fixtures::new(vec![Fixture::reply(
            "GET",
            "https://api.open-meteo.com/v1/forecast",
            200,
            body.as_bytes(),
        )]);
        let result = request_local_forecast(&settings, &site, &transport, &|_| {
            panic!("a bad payload should not be retried")
        })
        .and_then(|data| weather_frame(&settings, &data));
        assert!(result.is_err());
    }
}

#[test]
fn meter_boundaries_and_extreme_grids() {
    let meter = Meter {
        key: "pv".into(),
        readings: vec![(5, 0.0), (15, 2.0), (25, 3.0)],
    };
    let values = meter_totals(
        &[meter],
        Window {
            start: 0,
            end: 30,
            step: 10,
        },
    )
    .unwrap();
    assert!(values[0].is_nan() && values[2].is_nan());
    assert_eq!(values[1], 1.5);
    assert!(slot_window(i64::MAX, 0, 10, &[]).is_none());
    assert!(
        meter_totals(
            &[],
            Window {
                start: i64::MIN,
                end: i64::MAX,
                step: 1
            }
        )
        .is_err()
    );
    assert!(
        meter_totals(
            &[],
            Window {
                start: 0,
                end: i64::MAX,
                step: 1
            }
        )
        .is_err()
    );
}

#[test]
fn azimuth_fit_keeps_clamps_and_total_energy_at_bin_centres() {
    let settings = Settings::new(
        &loads(r#"{"calibration_azimuth_bin_degrees":180,"calibration_prior_kwh":0.0}"#).unwrap(),
    )
    .unwrap();
    // Two equally productive bins with opposite errors. Both factors must clip
    // exactly and the weighted total must still match the global factor.
    let model = [0.25, 0.75, 1.0];
    let factors = fit_azimuth_factors(
        &settings,
        &model,
        &[0.0, 0.0, 2.0],
        &[90.0, 450.0, -90.0],
        1.0,
    )
    .unwrap();
    assert_eq!(factors, [0.5, 1.5]);
    assert_eq!(
        (model[0] + model[1]) * factors[0] + model[2] * factors[1],
        2.0
    );
}

#[test]
fn fit_never_expands_a_centuries_long_gap() {
    let settings = Settings::new(&loads(r#"{"calibration_enabled":true}"#).unwrap()).unwrap();
    let frame = Frame {
        times: vec![-9_000_000_000_000_000, 9_000_000_000_000_000],
        ac: vec![1000.0; 2],
        azimuth: vec![180.0; 2],
        ..Default::default()
    };
    let meters = Measurements {
        meters: &[Meter {
            key: "pv".into(),
            readings: vec![(0, 1.0), (86_400_000_000, 10.0)],
        }],
        convert: &meter_totals,
        notify: &|_| {},
    };
    let inputs = LocalInputs {
        settings: &settings,
        planes: &[local_plane(&loads(r#"{"peakpower":5}"#).unwrap()).unwrap()],
        site: &Site::default(),
        start: 0,
        measurements: meters,
        delay: &|_| {},
        reported: &Default::default(),
    };
    assert!(fit_calibration(&inputs, &frame).unwrap().is_none());
}
