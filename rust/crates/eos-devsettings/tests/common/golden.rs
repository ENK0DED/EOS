//! Golden helpers shared by the tests of the settings: the curves of the cases (real curves
//! of `eos-profile`, and `RaisingCurve` of the inverter target), the plain documents and
//! values of the cases, and the measurement stub of the targets.

use std::sync::Arc;

use eos_devsettings::devicemeasurement::MeasurementSource;
use eos_devsettings::profile::{Curve, ProfileError};
use eos_parity::{Call, Value as Golden};
use eos_profile::profilecurve::{CurveInterpolation, OutOfRangeBehavior, PrecomputedCurve};
use eos_pydantic::value::{Dict, Value};

pub fn optional(golden: &Golden) -> Option<f64> {
    (!golden.is_null()).then(|| golden.as_f64().expect("a float"))
}

pub fn float(golden: &Golden, key: &str) -> f64 {
    golden.get(key).and_then(Golden::as_f64).expect("a float")
}

pub fn optional_at(golden: &Golden, key: &str) -> Option<f64> {
    optional(golden.get(key).expect("a key"))
}

pub fn floats_at(golden: &Golden, key: &str) -> Vec<f64> {
    golden
        .get(key)
        .and_then(Golden::as_list)
        .expect("a list")
        .iter()
        .map(|value| value.as_f64().expect("a float"))
        .collect()
}

/// `PrecomputedCurve.from_points(x, y, interpolation, out_of_range)` of `eos-profile`, as
/// `_precomputed` and `_efficiency_curve` of the targets build the curves of a case.
pub fn precomputed_curve(golden: &Golden) -> PrecomputedCurve {
    let text = |key: &str| golden.get(key).and_then(Golden::as_str).expect("a str");
    PrecomputedCurve::from_points(
        &floats_at(golden, "x"),
        &floats_at(golden, "y"),
        CurveInterpolation::from_value(text("interpolation")).expect("an interpolation"),
        OutOfRangeBehavior::from_value(text("out_of_range")).expect("an out-of-range behaviour"),
    )
    .expect("valid curve points")
}

/// `[class, message]` of the key `raises` of a curve of a case.
fn raises(golden: &Golden) -> Option<(String, String)> {
    golden.get("raises").ok().map(|raises| {
        let text = |index: usize| {
            raises.as_list().expect("[class, message]")[index]
                .as_str()
                .expect("a text")
                .to_owned()
        };
        (text(0), text(1))
    })
}

/// `RaisingCurve` of the inverter target: a precomputed curve whose `lookup` raises.
pub struct RaisingCurve {
    pub curve: PrecomputedCurve,
    pub raises: (String, String),
}

impl Curve for RaisingCurve {
    fn x(&self) -> &[f64] {
        &self.curve.x
    }

    fn y(&self) -> &[f64] {
        &self.curve.y
    }

    fn lookup(&self, _query: f64) -> Result<Option<f64>, ProfileError> {
        Err(ProfileError {
            class: self.raises.0.clone(),
            message: self.raises.1.clone(),
        })
    }

    fn with_efficiency_at(
        &self,
        reference: f64,
        efficiency: f64,
    ) -> Result<Arc<dyn Curve>, ProfileError> {
        Curve::with_efficiency_at(&self.curve, reference, efficiency)
    }
}

/// The curve of a case: a [`RaisingCurve`] where the case names an exception, the
/// precomputed curve otherwise.
pub fn target_curve(golden: &Golden) -> Arc<dyn Curve> {
    let curve = precomputed_curve(golden);
    match raises(golden) {
        Some(raises) => Arc::new(RaisingCurve { curve, raises }),
        None => Arc::new(curve),
    }
}

/// A precomputed curve in the form of the case.
pub fn curve_value(curve: &PrecomputedCurve) -> Golden {
    Golden::map([
        ("x", floats(&curve.x)),
        ("y", floats(&curve.y)),
        ("interpolation", Golden::from(curve.interpolation.value())),
        (
            "out_of_range",
            Golden::from(curve.out_of_range_behavior.value()),
        ),
    ])
}

/// The curve of a case as [`target_curve`] builds it, in the form of the case.
pub fn target_curve_value(golden: &Golden) -> Golden {
    let mut value = curve_value(&precomputed_curve(golden));
    if let (Golden::Map(map), Some((class, message))) = (&mut value, raises(golden)) {
        map.insert(
            "raises".to_owned(),
            Golden::List(vec![
                Golden::from(class.as_str()),
                Golden::from(message.as_str()),
            ]),
        );
    }
    value
}

/// A document of the function cases: plain JSON data, not the tagged form.
pub fn plain(golden: &Golden) -> Value {
    match golden {
        Golden::Null => Value::None,
        Golden::Bool(flag) => Value::Bool(*flag),
        Golden::Int(int) => Value::from(*int),
        Golden::Float(float) => Value::Float(*float),
        Golden::Str(text) => Value::from(text.as_str()),
        Golden::List(items) => Value::List(items.iter().map(plain).collect()),
        Golden::Map(map) => Value::Dict(Dict::from_str_pairs(
            map.iter()
                .map(|(key, value)| (key.clone(), plain(value)))
                .collect(),
        )),
        other => panic!("no document value {other:?}"),
    }
}

pub fn null_or(value: Option<f64>) -> Golden {
    value.map_or(Golden::Null, Golden::Float)
}

pub fn floats(values: &[f64]) -> Golden {
    Golden::List(values.iter().copied().map(Golden::Float).collect())
}

pub fn points(values: Option<&Vec<(f64, f64)>>) -> Golden {
    values.map_or(Golden::Null, |points| {
        Golden::List(
            points
                .iter()
                .map(|(a, b)| Golden::List(vec![Golden::Float(*a), Golden::Float(*b)]))
                .collect(),
        )
    })
}

pub fn strs(values: &[String]) -> Golden {
    Golden::List(values.iter().cloned().map(Golden::Str).collect())
}

/// `{"result": ..., "logs": [[level, message], ...]}` of a method.
pub fn method_value(result: Golden, warnings: &[String], errors: &[String]) -> Golden {
    let logs = warnings
        .iter()
        .map(|message| ("WARNING", message))
        .chain(errors.iter().map(|message| ("ERROR", message)))
        .map(|(level, message)| {
            Golden::List(vec![
                Golden::Str(level.into()),
                Golden::Str(message.clone()),
            ])
        })
        .collect();
    Golden::map([("result", result), ("logs", Golden::List(logs))])
}

pub fn int_arg(call: &Call, key: &str) -> i64 {
    call.arg(key).and_then(Golden::as_i64).expect("an int")
}

pub fn float_arg(call: &Call, key: &str) -> f64 {
    call.arg(key).and_then(Golden::as_f64).expect("a float")
}

pub fn bool_arg(call: &Call, key: &str) -> bool {
    call.arg(key).and_then(Golden::as_bool).expect("a bool")
}

/// The stub of `get_measurement().latest_reading` (`devicemeasurement.py`): a reading, none, or
/// the exception of the triple `["raise", class, message]` (`codec.raised_measurement` of the
/// targets).
pub struct StubMeasurement<'a>(pub &'a eos_parity::Map);

impl MeasurementSource for StubMeasurement<'_> {
    fn latest_reading(&self, key: &str) -> Result<Option<f64>, String> {
        match self.0.get(key) {
            None => Ok(None),
            Some(Golden::List(raised)) => {
                assert_eq!(raised[0].as_str().expect("a tag"), "raise");
                Err(raised[2].as_str().expect("a message").to_owned())
            }
            Some(value) => Ok(optional(value)),
        }
    }
}

/// `[isoformat(), timezone_name]` of a date time field, `None` where it is unset.
pub fn moment_value(value: &Value) -> Golden {
    eos_pydantic_time::objects::as_datetime(value).map_or(Golden::Null, |moment| {
        Golden::List(vec![
            Golden::Str(moment.isoformat('T').expect("an ISO text")),
            Golden::Str(moment.timezone_name().expect("a timezone")),
        ])
    })
}

/// The argument `timezone` of a call: `general.timezone`.
pub fn timezone(call: &Call) -> Option<&str> {
    let timezone = call.arg("timezone").expect("a timezone");
    (!timezone.is_null()).then(|| timezone.as_str().expect("a text"))
}

pub fn values(call: &Call) -> &eos_parity::Map {
    call.arg("values").and_then(Golden::as_map).expect("values")
}

/// Runs a call and checks that the `logs` of its result are what it wrote into the log.
pub fn with_logs<E>(run: impl FnOnce() -> Result<Golden, E>) -> Result<Golden, E> {
    let (result, messages) = eos_log::capture(eos_log::Level::Warning, run);
    let logs = result
        .as_ref()
        .ok()
        .and_then(|value| value.get("logs").ok());
    if let Some(logs) = logs {
        let messages = messages
            .into_iter()
            .map(|entry| {
                Golden::List(vec![
                    Golden::Str(entry.level.name().into()),
                    Golden::Str(entry.message),
                ])
            })
            .collect();
        assert_eq!(logs, &Golden::List(messages));
    }
    result
}
