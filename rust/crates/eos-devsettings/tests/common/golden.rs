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

/// The classes a measurement sentinel may name: `EXCEPTIONS` of `parity/devsettingscodec.py`.
const SENTINEL_CLASSES: [&str; 10] = [
    "FileNotFoundError",
    "ValueError",
    "OSError",
    "RuntimeError",
    "TimeoutError",
    "BlockingIOError",
    "InterruptedError",
    "ConnectionResetError",
    "ProcessLookupError",
    "UnicodeError",
];

/// The stub of `get_measurement().key_to_value` followed by `float(value)`
/// (`devicemeasurement.py`): only the exact triple `["raise", class, message]`, with a class
/// of [`SENTINEL_CLASSES`] and a text message, raises (`codec.raised_measurement` of the
/// targets); every other value is converted as `float()` converts it, and a value `float()`
/// refuses gives its error.
pub struct StubMeasurement<'a>(pub &'a eos_parity::Map);

impl MeasurementSource for StubMeasurement<'_> {
    fn key_to_value(&self, key: &str) -> Result<Option<f64>, String> {
        match self.0.get(key) {
            None | Some(Golden::Null) => Ok(None),
            Some(Golden::Bool(value)) => Ok(Some(f64::from(u8::from(*value)))),
            Some(Golden::Float(value)) => Ok(Some(*value)),
            Some(Golden::Int(value)) => Ok(Some(*value as f64)),
            Some(Golden::Str(text)) => eos_pvlib::pystr::float(text)
                .map(Some)
                .map_err(|error| error.to_string()),
            Some(Golden::List(items)) => match items.as_slice() {
                [Golden::Str(tag), Golden::Str(class), Golden::Str(message)]
                    if tag == "raise" && SENTINEL_CLASSES.contains(&class.as_str()) =>
                {
                    Err(message.clone())
                }
                _ => Err(not_a_number("list")),
            },
            Some(Golden::Map(_)) => Err(not_a_number("dict")),
            Some(other) => Err(format!("no stub conversion of {other:?}")),
        }
    }
}

/// The `TypeError` of `float(value)` for a value that is neither a string nor a number.
fn not_a_number(type_name: &str) -> String {
    format!("float() argument must be a string or a real number, not '{type_name}'")
}

pub fn values(call: &Call) -> &eos_parity::Map {
    call.arg("values").and_then(Golden::as_map).expect("values")
}
