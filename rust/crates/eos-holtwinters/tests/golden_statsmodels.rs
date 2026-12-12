//! Replays the golden cases of the statsmodels and pandas parts
//! (`holtwinters/pandas/*`, `initialization/*`, `smoother/*`, `brute/*`,
//! `openblas/trend_design_pinv`).

use eos_holtwinters::initialization::{self, Initial, TREND_DESIGN_PINV};
use eos_holtwinters::smoothers::{self, Bounds, HoltWintersArgs};
use eos_holtwinters::{ValueError, model, rolling};
use eos_numeric::NdArray;
use eos_parity::{Call, Case, Error, Report, Value};

/// Compares the outcome of an initialization with the recorded one, message included.
fn compare_initial(
    call: &Call,
    outcome: Result<Initial, ValueError>,
) -> Result<(), eos_parity::Mismatch> {
    if let (Err(error), Some(raised)) = (&outcome, call.raised()) {
        assert_eq!(error.to_string(), raised.message, "{}", call.place());
    }
    call.compare_outcome(
        outcome
            .map(|initial| {
                Value::list([
                    Value::from(initial.level),
                    Value::Null,
                    Value::from(initial.seasonal),
                ])
            })
            .map_err(|_| "ValueError"),
    )
}

/// Returns the recorded bounds of the smoothing parameters.
fn bounds(value: &Value) -> Result<Bounds, Error> {
    let values = value.to_f64s()?;
    Ok([
        [values[0], values[1]],
        [values[2], values[3]],
        [values[4], values[5]],
    ])
}

#[test]
fn rolling_mean() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/pandas/rolling_mean")?.calls {
        let means = rolling::rolling_mean(
            &call.arg("values")?.to_f64s()?,
            call.arg("window")?.as_usize()?,
            call.arg("center")?.as_bool()?,
        );
        report.add(call.compare_result(means));
    }
    report.finish();
    Ok(())
}

#[test]
fn initialization_heuristic() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/initialization/heuristic")?.calls {
        assert_eq!(call.arg("seasonal")?.as_str()?, "add");
        assert!(!call.arg("trend")?.as_bool()?);
        let outcome = initialization::initialization_heuristic(
            &call.arg("endog")?.to_f64s()?,
            call.arg("seasonal_periods")?.as_usize()?,
        );
        report.add(compare_initial(call, outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn initialization_simple() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/initialization/simple")?.calls {
        assert_eq!(call.arg("seasonal")?.as_str()?, "add");
        assert!(!call.arg("trend")?.as_bool()?);
        let outcome = initialization::initialization_simple(
            &call.arg("endog")?.to_f64s()?,
            call.arg("seasonal_periods")?.as_usize()?,
        );
        report.add(compare_initial(call, outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn trend_design_pinv() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/openblas/trend_design_pinv")?.calls {
        let matrix = NdArray::from_vec(&[2, 10], TREND_DESIGN_PINV.to_vec()).expect("20 values");
        report.add(call.compare_result(&matrix));
    }
    report.finish();
    Ok(())
}

#[test]
fn holt_win_add() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/smoother/holt_win_add")?.calls {
        let xi = call
            .arg("xi")?
            .to_i64s()?
            .into_iter()
            .map(|flag| flag != 0)
            .collect();
        let y = call.arg("y")?.to_f64s()?;
        let mut hw_args = HoltWintersArgs::new(
            xi,
            call.arg("p")?.to_f64s()?,
            bounds(call.arg("bounds")?)?,
            &y,
            call.arg("m")?.as_usize()?,
            call.arg("transform")?.as_bool()?,
        );
        let x = call.arg("x")?.to_f64s()?;
        let err = smoothers::holt_win_add(&x, &mut hw_args);
        // The sum of squares is computed from a second run, like the minimizer gets it.
        let sse = smoothers::sum_of_squared_errors(&x, &mut hw_args);
        assert_eq!(
            call.changed().collect::<Vec<_>>(),
            ["p"],
            "{}",
            call.place()
        );
        report.add(call.compare_after("p", hw_args.p.clone()));
        report.add(call.compare_result(Value::list([Value::from(err), Value::from(sse)])));
    }
    report.finish();
    Ok(())
}

#[test]
fn setup_brute() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("holtwinters/brute/setup_brute")?.calls {
        let selected = call.arg("sel")?.as_array()?.to_bool()?;
        assert_eq!(selected[..3], [true, false, true], "{}", call.place());
        let points = model::setup_brute(&bounds(call.arg("bounds")?)?);
        let flat: Vec<f64> = points.iter().flatten().copied().collect();
        let grid = NdArray::from_vec(&[points.len(), 2], flat).expect("two columns");
        report.add(call.compare_result(&grid));
    }
    report.finish();
    Ok(())
}
