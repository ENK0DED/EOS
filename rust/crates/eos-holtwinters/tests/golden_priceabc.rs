//! Replays the golden cases of `akkudoktoreos.prediction.priceabc`
//! (`holtwinters/priceabc/*`): the clipping of outliers, the forecast, and the forecast
//! step by step.

use eos_holtwinters::model::ExponentialSmoothing;
use eos_holtwinters::priceabc;
use eos_parity::{Case, Error, Report, Value};

/// Returns a count as the recorded Python int.
fn int(count: usize) -> Value {
    Value::from(i64::try_from(count).expect("a small count"))
}

#[test]
fn cap_outliers() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/priceabc/cap_outliers")?.calls {
        let sigma = i32::try_from(call.arg("sigma")?.as_i64()?).expect("a small sigma");
        let capped = priceabc::cap_outliers(&call.arg("data")?.to_f64s()?, sigma);
        report.add(call.compare_result(capped));
    }
    report.finish();
    Ok(())
}

#[test]
fn predict_ets() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/priceabc/predict_ets")?.calls {
        let outcome = priceabc::predict_ets(
            &call.arg("history")?.to_f64s()?,
            call.arg("seasonal_periods")?.as_i64()?,
            call.arg("hours")?.as_i64()?,
        );
        if let (Err(error), Some(raised)) = (&outcome, call.raised()) {
            assert_eq!(error.to_string(), raised.message, "{}", call.place());
        }
        report.add(call.compare_outcome(outcome.map_err(|error| error.name())));
    }
    report.finish();
    Ok(())
}

/// The forecast with every step of the fit: where a difference to the reference starts
/// tells which part of the port is off.
#[test]
fn fit_trace() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/priceabc/fit_trace")?.calls {
        let history = call.arg("history")?.to_f64s()?;
        let seasonal_periods = call.arg("seasonal_periods")?.as_i64()?;
        let hours = call.arg("hours")?.as_i64()?;
        let model =
            ExponentialSmoothing::new(&priceabc::cap_outliers(&history, 2), seasonal_periods)
                .expect("the recorded histories are long enough");
        let fitted = priceabc::fit_ets(&history, seasonal_periods).expect("the recorded fits run");
        let forecast = fitted
            .forecast(hours)
            .expect("the recorded forecasts have steps");
        assert_eq!(
            forecast
                .iter()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>(),
            priceabc::predict_ets(&history, seasonal_periods, hours)
                .expect("the same forecast")
                .iter()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>(),
            "{}",
            call.place()
        );
        let details = &fitted.details;
        report.add(call.compare_result(Value::map([
            ("initial_level", Value::from(model.initial().level)),
            (
                "initial_seasonal",
                Value::from(model.initial().seasonal.clone()),
            ),
            ("start", Value::from(details.start.clone())),
            ("parameters", Value::from(details.parameters.clone())),
            (
                "start_objective",
                Value::from(model.objective(&details.start)),
            ),
            ("optimum", Value::from(details.optimum.x.clone())),
            ("objective", Value::from(details.optimum.fun)),
            // The fit has free variables: the result has `nit` and `status`.
            ("nit", int(details.optimum.nit.expect("iterations"))),
            ("nfev", int(details.optimum.nfev)),
            (
                "status",
                Value::from(i64::from(details.optimum.status.expect("a status"))),
            ),
            ("message", Value::from(details.optimum.message.as_str())),
            (
                "iteration_objectives",
                Value::from(details.iteration_objectives.clone()),
            ),
            ("smoothing_level", Value::from(fitted.smoothing_level)),
            ("smoothing_seasonal", Value::from(fitted.smoothing_seasonal)),
            ("level", Value::from(fitted.initial_level)),
            ("seasons", Value::from(fitted.initial_seasons.clone())),
            ("forecast", Value::from(forecast)),
        ])));
    }
    report.finish();
    Ok(())
}
