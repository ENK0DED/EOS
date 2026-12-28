//! Replays the golden cases of `optimization/request/grid.py` and
//! `optimization/forecast.py` (`parity/targets/optimizationgrid.py`).

mod dates;

use dates::{context, datetime, encode_datetime, py};
use eos_optimization::forecast::{
    ForecastCoverageWindow, PredictionSource, RawSeries, bounded_forecast_array, validity_seconds,
};
use eos_optimization::grid::{
    Forecasts, GridSizes, TimeGrid, build_time_grid, finite_prefix, read_series, slice_forecasts,
};
use eos_optimization::{Error as OptError, Result as OptResult};
use eos_parity::{Call, Case, Error, Report, Value};
use eos_time::context::with_context;

/// The sizes of a recorded `sizes` dict.
fn sizes(value: &Value) -> Result<GridSizes, Error> {
    Ok(GridSizes {
        interval_seconds: value.get("interval_seconds")?.as_i64()?,
        horizon_hours: value.get("horizon_hours")?.as_i64()?,
        tail_horizon_hours: value.get("tail_horizon_hours")?.as_i64()?,
        prediction_hours: match value.get("prediction_hours")? {
            Value::Null => None,
            hours => Some(hours.as_i64()?),
        },
    })
}

/// The grid of a grid descriptor.
fn grid(value: &Value) -> Result<OptResult<TimeGrid>, Error> {
    Ok(build_time_grid(
        &sizes(value.get("sizes")?)?,
        &datetime(value.get("start")?)?,
        &datetime(value.get("observation")?)?,
    ))
}

fn grid_of(value: &Value) -> Result<TimeGrid, Error> {
    grid(value)?.map_err(|e| Error::Value(format!("grid: {e}")))
}

/// The summary of a grid as the target records it.
fn summary(grid: &TimeGrid) -> OptResult<Value> {
    let enc = |dt| encode_datetime(dt).map_err(OptError::from);
    Ok(Value::map([
        ("interval_seconds", Value::Int(grid.interval_seconds)),
        ("start", enc(&grid.start)?),
        ("observation", enc(&grid.observation)?),
        ("origin", enc(&grid.origin)?),
        ("first", Value::Int(grid.first)),
        ("control_slots", Value::Int(grid.control_slots)),
        (
            "requested_tail_slots",
            Value::Int(grid.requested_tail_slots),
        ),
        ("prediction_hours", Value::Int(grid.prediction_hours)),
        (
            "configured_tail_slots",
            Value::Int(grid.configured_tail_slots),
        ),
        ("slot_duration_h", Value::Float(grid.slot_duration_h())),
        ("slots_per_hour", Value::Int(grid.slots_per_hour())),
        (
            "first_slot_fraction",
            Value::Float(grid.first_slot_fraction()?),
        ),
    ]))
}

/// The floats of a recorded list or array.
fn floats(value: &Value) -> Result<Vec<f64>, Error> {
    match value {
        Value::Array(_) => Ok(value.to_ndarray_f64()?.as_slice().to_vec()),
        _ => value.as_list()?.iter().map(Value::as_f64).collect(),
    }
}

/// The records of a raw series, `None` for an unknown key. A value is read as
/// `pd.to_numeric(errors="coerce")` reads it: `None` and a text that is no number are NaN.
fn records(value: &Value) -> Result<Option<RawSeries>, Error> {
    if value.is_null() {
        return Ok(None);
    }
    let records = value
        .as_list()?
        .iter()
        .map(|record| {
            let [time, value] = record.as_list()? else {
                return Err(Error::Value("a record is a pair".into()));
            };
            let time = time.as_i64()?;
            let number = match value {
                Value::Null => f64::NAN,
                Value::Str(text) => text.parse::<f64>().unwrap_or(f64::NAN),
                Value::Int(i) => *i as f64,
                other => other.as_f64()?,
            };
            Ok((time, number))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(Some(RawSeries { records }))
}

/// A store of one raw series that counts its updates.
struct Store {
    series: Option<RawSeries>,
    updates: i64,
}

impl PredictionSource for Store {
    fn update_data(&mut self) -> OptResult<()> {
        self.updates += 1;
        Ok(())
    }

    fn key_to_raw_series(&mut self, _key: &str) -> OptResult<Option<RawSeries>> {
        Ok(self.series.clone())
    }
}

/// Runs a replay in the context of its call.
///
/// The recorded aliases are the zone descriptors that the date-times of a call share, and
/// a zone is no object in Rust,
/// so the aliases are read and not replayed.
fn in_context<T>(call: &Call, f: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    let _ = call.aliases();
    let (ctx, _files) = context(call)?;
    with_context(ctx, f)
}

#[test]
fn build_time_grid_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/grid/build_time_grid")?.calls {
        let outcome = in_context(call, || {
            let built = build_time_grid(
                &sizes(call.arg("sizes")?)?,
                &datetime(call.arg("start")?)?,
                &datetime(call.arg("observation")?)?,
            );
            Ok(built.and_then(|grid| summary(&grid)))
        })?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn slot_of_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/grid/slot_of")?.calls {
        let outcome = in_context(call, || {
            let built = grid_of(call.arg("grid")?)?;
            let round_up = call.arg("round_up")?.as_bool()?;
            let moments = call
                .arg("moments")?
                .as_list()?
                .iter()
                .map(datetime)
                .collect::<Result<Vec<_>, Error>>()?;
            Ok(moments
                .iter()
                .map(|moment| built.slot_of(moment, round_up).map(Value::Int))
                .collect::<OptResult<Vec<_>>>()
                .map(Value::List))
        })?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn slot_start_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/grid/slot_start")?.calls {
        let outcome = in_context(call, || {
            let built = grid_of(call.arg("grid")?)?;
            let slots = call.arg("slots")?.as_list()?;
            let mut out = Vec::new();
            for slot in slots {
                let start = built
                    .slot_start(slot.as_i64()?)
                    .map_err(|e| Error::Value(e.to_string()))?;
                out.push(encode_datetime(&start).map_err(py)?);
            }
            Ok(Value::List(out))
        })?;
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn bounded_forecast_array_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/grid/bounded_forecast_array")?.calls {
        let outcome = in_context(call, || {
            let series = records(call.arg("records")?)?;
            let start = datetime(call.arg("start")?)?.timestamp().map_err(py)?;
            let end = datetime(call.arg("end")?)?.timestamp().map_err(py)?;
            let seconds = call.arg("seconds")?.as_i64()?;
            Ok(bounded_forecast_array(series.as_ref(), start, end, seconds))
        })?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn finite_prefix_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/grid/finite_prefix")?.calls {
        let values = floats(call.arg("values")?)?;
        let result = finite_prefix(
            &values,
            call.arg("start")?.as_i64()?,
            call.arg("limit")?.as_i64()?,
            call.arg("nonnegative")?.as_bool()?,
        );
        report.add(call.compare_result(Value::Int(result)));
    }
    report.finish();
    Ok(())
}

#[test]
fn read_series_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/grid/read_series")?.calls {
        let outcome = in_context(call, || {
            let built = grid_of(call.arg("grid")?)?;
            let supplied = match call.arg("supplied")? {
                Value::Null => None,
                values => Some(floats(values)?),
            };
            let mut store = Store {
                series: records(call.arg("records")?)?,
                updates: 0,
            };
            let values = read_series(
                &mut store,
                &built,
                "loadforecast_power_w",
                call.arg("energy")?.as_bool()?,
                supplied.as_deref(),
            );
            Ok(values.map(|values| {
                Value::map([
                    ("values", Value::from(values)),
                    ("updates", Value::Int(store.updates)),
                ])
            }))
        })?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn validity_seconds_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/grid/validity_seconds")?.calls {
        // Where the reference gets one array for both, the same slice is handed over twice.
        let stamps = floats(call.arg("stamps")?)?;
        let own = floats(call.arg("record_stamps")?)?;
        let shared = call
            .aliases()
            .before
            .iter()
            .any(|alias| matches!(alias, eos_parity::Alias::Same { .. }));
        let result = validity_seconds(&stamps, if shared { &stamps } else { &own });
        report.add(call.compare_result(Value::from(result)));
    }
    report.finish();
    Ok(())
}

/// A coverage window as the recorder writes it.
fn window_value(window: &ForecastCoverageWindow) -> Value {
    Value::map([
        ("requested_slots", Value::Int(window.requested_slots)),
        ("pv", Value::Int(window.pv)),
        ("load", Value::Int(window.load)),
        ("import_price", Value::Int(window.import_price)),
        ("feed_in_tariff", Value::Int(window.feed_in_tariff)),
    ])
}

#[test]
fn forecast_coverage_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/grid/forecast_coverage")?.calls {
        let outcome = in_context(call, || {
            let built = grid_of(call.arg("grid")?)?;
            let series = ["pv", "load", "prices", "tariffs"]
                .iter()
                .map(|name| floats(call.arg(name)?))
                .collect::<Result<Vec<_>, Error>>()?;
            Ok(
                match slice_forecasts(&built, &series[0], &series[1], &series[2], &series[3]) {
                    Ok(_) => Value::Null,
                    Err(error) => {
                        let coverage = error
                            .coverage
                            .as_ref()
                            .ok_or_else(|| Error::Value(format!("no coverage: {error}")))?;
                        Value::map([
                            ("type", Value::from(error.class)),
                            ("is_value_error", Value::Bool(error.is_value_error())),
                            ("message", Value::from(error.message.as_str())),
                            ("control", window_value(&coverage.control)),
                            ("tail", window_value(&coverage.tail)),
                        ])
                    }
                },
            )
        })?;
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

/// The `Forecasts` dataclass as the recorder writes it.
fn forecasts_value(forecasts: &Forecasts) -> Value {
    Value::map([
        ("pv_wh", Value::from(forecasts.pv_wh.clone())),
        ("load_wh", Value::from(forecasts.load_wh.clone())),
        ("price_per_wh", Value::from(forecasts.price_per_wh.clone())),
        (
            "tariff_per_wh",
            Value::from(forecasts.tariff_per_wh.clone()),
        ),
        ("control_slots", Value::Int(forecasts.control_slots as i64)),
        (
            "midnight_series",
            forecasts
                .midnight_series
                .as_ref()
                .map_or(Value::Null, |series| {
                    Value::List(series.iter().map(|s| Value::from(s.clone())).collect())
                }),
        ),
        (
            "tail_limited_by",
            Value::List(
                forecasts
                    .tail_limited_by
                    .iter()
                    .map(|name| Value::from(name.as_str()))
                    .collect(),
            ),
        ),
        ("display_temperatures", Value::Null),
    ])
}

#[test]
fn slice_forecasts_cases() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/grid/slice_forecasts")?.calls {
        let outcome = in_context(call, || {
            let built = grid_of(call.arg("grid")?)?;
            let series = ["pv", "load", "prices", "tariffs"]
                .iter()
                .map(|name| floats(call.arg(name)?))
                .collect::<Result<Vec<_>, Error>>()?;
            Ok(
                slice_forecasts(&built, &series[0], &series[1], &series[2], &series[3])
                    .map(|f| forecasts_value(&f)),
            )
        })?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}
