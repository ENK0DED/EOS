//! Parser, coverage, forecast and resource bounds independent of the recorded updates.

use eos_data::DataError;
use eos_data::sequence::DataSequence;
use eos_data::timestamp::instant_us;
use eos_pydantic::value::Value;
use eos_requests::{Fixture, Fixtures};
use eos_tarifffeed::common::{Horizon, datetime_of};
use eos_tarifffeed::feedintariff::{GROSS_KEY, ProviderState, RAW_KEY};
use eos_tarifffeed::records::{elec_fee_record, feed_in_tariff_record};
use eos_tarifffeed::{Result, akkudoktor, answers, dvhubonline, energycharts, tibber};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::Input;

fn berlin(text: &str) -> Result<DateTime> {
    datetime_of(
        &Input::Str(text.into()),
        &Input::Str("Europe/Berlin".into()),
    )
}

fn horizon() -> Result<Horizon> {
    Ok(Horizon {
        ems_start: Some(berlin("2024-12-10T00:00:00")?),
        hours: Some(3),
        timezone: Some("Europe/Berlin".into()),
    })
}

fn energy_charts(horizon: Horizon) -> energycharts::EnergyChartsInputs {
    energycharts::EnergyChartsInputs {
        horizon,
        bidding_zone: None,
        direct_marketing_enabled: false,
        elecprice_provider: None,
        elecprice_zone: "DE-LU".into(),
        smard_region: "DE".into(),
        smard_filter_id: energycharts::SMARD_DAY_AHEAD_FILTER_ID,
        smard: false,
        purchase_holds_other_market: false,
        force_update: false,
    }
}

#[test]
fn recent_quarters_override_hourly_median_despite_one_gap() {
    let mut dates: Vec<i64> = (0..=12).map(|i| i * 3_600_000_000).collect();
    dates.extend([1, 2, 4, 5, 6].map(|i| 43_200_000_000 + i * 900_000_000));
    dates.reverse();
    dates.push(0);
    assert_eq!(energycharts::coverage_resolution_seconds(&dates), 900);
    assert_eq!(energycharts::coverage_resolution_seconds(&[]), 3600);
    assert_eq!(
        energycharts::coverage_resolution_seconds(&[0, 7_000_000]),
        3600
    );
}

#[test]
fn publication_uses_local_midnight_on_short_and_long_days() -> Result<()> {
    for day in ["2024-03-31", "2024-10-27"] {
        let early = berlin(&format!("{day}T13:59:59"))?;
        let late = berlin(&format!("{day}T14:00:00"))?;
        let last = berlin(&format!("{day}T23:45:00"))?;
        assert!(energycharts::has_complete_published_horizon(
            &early,
            Some(&last),
            900
        )?);
        assert!(!energycharts::has_complete_published_horizon(
            &late,
            Some(&last),
            900
        )?);
        assert!(!energycharts::has_complete_published_horizon(
            &early, None, 900
        )?);
    }
    Ok(())
}

#[test]
fn market_parsers_keep_the_last_assignment_and_the_first_position() -> Result<()> {
    let prices = answers::validate_energy_charts(br#"{"license_info":"","unit":"EUR/MWh","deprecated":false,"price":[1,2,-3],"unix_seconds":[3600,0,3600,7200]}"#)?;
    let series = energycharts::parse_data(&prices, &horizon()?)?;
    assert_eq!(series.index, [3_600_000_000, 0]);
    assert_eq!(series.values, [-0.000003, 0.000002]);
    let points = [answers::AkkudoktorValue {
        start: "2024-12-10T00:00:00+01:00".into(),
        marketprice: 91.25,
    }];
    let series = akkudoktor::parse_data(&points, &horizon()?)?;
    assert_eq!(series.index, [1_733_785_200_000_000]);
    assert_eq!(series.values, [0.00009125]);
    Ok(())
}

#[test]
fn tibber_normalizes_offsets_and_uses_energy() -> Result<()> {
    let inputs = tibber::TibberInputs {
        access_token: None,
        home_id: None,
        horizon: horizon()?,
    };
    let data = answers::validate_tibber(br#"{"data":{"viewer":{"homes":[{"id":"a","currentSubscription":{"priceInfoRange":{"nodes":[{"startsAt":"2024-10-27T02:00:00+01:00","total":1,"energy":0.1}]},"priceInfo":{"today":[{"startsAt":"2024-10-27T02:00:00+02:00","total":1,"energy":0.2},{"startsAt":"2024-10-27T01:00:00Z","total":1,"energy":0.3}]}}}]}}}"#, "")?;
    let series = tibber::parse_data(&data, &inputs)?;
    assert_eq!(series.index, [1_729_987_200_000_000, 1_729_990_800_000_000]);
    assert_eq!(series.values, [0.0002, 0.0003]);
    assert_eq!(
        tibber::predict_missing_prices(&[f64::NAN, 1.0, f64::INFINITY, 3.0], 2)?,
        [2.0, 2.0]
    );
    assert!(tibber::predict_missing_prices(&[f64::NAN], 1).is_err());
    Ok(())
}

#[test]
fn bounded_json_before_schema_validation() {
    for input in [
        "[".repeat(25),
        format!("[{}0]", "0,".repeat(8192)),
        "9".repeat(4301),
        format!("{{\"id\":\"{}\"}}", "x".repeat(8193)),
    ] {
        let error =
            answers::validate_tibber(input.as_bytes(), "").expect_err("outside response bounds");
        assert_eq!(error.class, "NotSupported");
    }
    assert!(answers::validate_akkudoktor(&[0xff]).is_err());
}

fn dvhub(body: &[u8], fees: Option<&mut DataSequence>) -> Result<Vec<f64>> {
    let inputs = dvhubonline::DvhubOnlineInputs {
        horizon: horizon()?,
        base_url: "https://dvhub.online".into(),
        zone: "DE-LU".into(),
    };
    let transport = Fixtures::new(vec![Fixture::reply(
        "GET",
        "https://dvhub.online/api/prices",
        200,
        body,
    )]);
    let mut state = ProviderState::default();
    let mut seq = DataSequence::new(feed_in_tariff_record(), "test");
    let result =
        dvhubonline::update_dvhubonline(&mut seq, &inputs, &mut state, &transport, &|_| {}, fees);
    assert_eq!(state.highest_orig_datetime.is_some(), result.is_ok());
    assert_eq!(
        seq.key_to_raw_series(RAW_KEY, None, None, true)?.len(),
        seq.len()
    );
    result?;
    Ok(seq
        .key_to_raw_series(GROSS_KEY, None, None, true)?
        .values
        .as_floats())
}

#[test]
fn sparse_twenty_eight_year_span_does_not_expand() {
    let err = dvhub(
        br#"{"data":[{"ts":0,"price":2},{"ts":900,"price":3},{"ts":883612800,"price":4}]}"#,
        None,
    )
    .expect_err("sparse grid");
    assert_eq!(err.class, "NotSupported");
}

#[test]
fn sparse_fee_context_cannot_expand_a_short_price_window() -> Result<()> {
    let mut fees = DataSequence::new(elec_fee_record(), "fees");
    let old = berlin("1996-12-10T00:00:00")?;
    assert!(instant_us(&old)? < 1_000_000_000_000_000);
    fees.update_value(
        &old,
        vec![("elecfee_feedin_amt_wh".into(), Value::Float(0.000001))],
    )?;
    let gross = dvhub(
        br#"{"data":[{"ts":1733785200,"price":2},{"ts":1733786100,"price":3}]}"#,
        Some(&mut fees),
    )?;
    assert_eq!(
        gross,
        [2.0_f64, 3.0].map(|price| (price / 1e6) * 100.0 / 100.0 - 0.000001)
    );
    Ok(())
}

/// `FeedInTariffEnergyCharts._update_data` checks the start before it drops the prices of
/// the former market.
#[test]
fn prices_of_another_market_stay_without_a_start() -> Result<()> {
    let mut seq = DataSequence::new(feed_in_tariff_record(), "test");
    seq.update_value(
        &berlin("2024-12-10 00:00:00")?,
        vec![(RAW_KEY.into(), Value::Float(1e-4))],
    )?;
    let mut state = ProviderState::default();
    state.source.updated("AT", true);
    let update = |seq: &mut _, state: &mut _, horizon| {
        energycharts::update_energycharts(
            seq,
            &energy_charts(horizon),
            state,
            &Fixtures::new(vec![]),
            &|_| {},
            None,
            None,
        )
        .expect_err("no start, or no answer")
    };
    let without = Horizon {
        ems_start: None,
        ..horizon()?
    };
    assert_eq!(update(&mut seq, &mut state, without).class, "ValueError");
    let held = |seq: &mut DataSequence| {
        seq.key_to_raw_series(RAW_KEY, None, None, true)
            .map(|series| series.len())
    };
    assert_eq!(held(&mut seq)?, 1);
    // With a start they go, also when the request fails.
    update(&mut seq, &mut state, horizon()?);
    assert_eq!(held(&mut seq)?, 0);
    Ok(())
}

#[test]
fn distant_history_is_refused_before_resampling() -> Result<()> {
    let mut seq = DataSequence::new(feed_in_tariff_record(), "test");
    let mut state = ProviderState::default();
    let transport = Fixtures::new(vec![Fixture::reply(
        "GET", "https://api.energy-charts.info/price", 200,
        br#"{"license_info":"","unit":"EUR/MWh","deprecated":false,"price":[1,2,3,4],"unix_seconds":[0,1733785200,1733786100,1733787000]}"#,
    )]);
    let inputs = energy_charts(horizon()?);
    let err = energycharts::update_energycharts(
        &mut seq,
        &inputs,
        &mut state,
        &transport,
        &|_| {},
        None,
        None,
    )
    .expect_err("history must not become a grid");
    assert_eq!(err.class, "NotSupported");
    assert_eq!(seq.len(), 4);
    Ok(())
}

#[test]
fn tibber_extends_long_quarter_hour_history_with_weekly_seasonality() -> Result<()> {
    // More than 2,600 retained hours. Weekends have a different price.
    let price = |slot: usize| {
        let weekday = (slot / 96) % 7;
        let high = (28..80).contains(&(slot % 96));
        if weekday >= 5 {
            0.00006
        } else if high {
            0.00012
        } else {
            0.00009
        }
    };
    let history: Vec<_> = (0..16 * 672).map(price).collect();
    let forecast = tibber::predict_missing_prices(&history, 192)?;
    assert_eq!(forecast.len(), 192);
    for (i, &v) in forecast.iter().enumerate() {
        assert!((v - price(i)).abs() < 1e-12, "{i} {v}");
    }
    Ok(())
}

#[test]
fn a_long_rejection_of_tibber_leaves_our_sentence_whole() -> Result<()> {
    let refused = |reason: &str| {
        let body = format!(r#"{{"errors":[{{"message":{reason:?}}}]}}"#);
        let mut state = ProviderState {
            highest_orig_datetime: Some(berlin("2024-12-10T00:00:00")?),
            ..ProviderState::default()
        };
        let inputs = tibber::TibberInputs {
            access_token: Some("example+Private".into()),
            home_id: None,
            horizon: horizon()?,
        };
        let transport = Fixtures::new(vec![Fixture::reply(
            "POST",
            "https://api.tibber.com/v1-beta/gql",
            200,
            body.as_bytes(),
        )]);
        let mut seq = DataSequence::new(feed_in_tariff_record(), "test");
        let start = berlin("2024-12-10T00:00:00")?;
        seq.update_value(&start, vec![(RAW_KEY.into(), Value::Float(0.0001))])?;
        let (result, logged) = eos_log::capture(eos_log::Level::Warning, || {
            tibber::update_tibber(&mut seq, &inputs, &mut state, &transport, None)
        });
        result?;
        let mut messages = logged.into_iter().map(|entry| entry.message);
        Ok::<_, DataError>(messages.find(|text| text.starts_with("Tibber feed-in")))
    };
    let message = |said: &str| {
        Some(format!(
            "Tibber feed-in tariff update failed (Tibber GraphQL error: {said}); retaining \
             existing 15-minute data."
        ))
    };
    let long = "word ".repeat(1000);
    assert_eq!(
        refused(&long)?,
        message(&format!("{}…", "word ".repeat(39)))
    );
    assert_eq!(
        refused("Not for example%2BPriva \\u0065xample ToKeN A1B2C3D4 at 4.8137154e1, sorry")?,
        message("Not for … … ToKeN … at … sorry")
    );
    Ok(())
}
