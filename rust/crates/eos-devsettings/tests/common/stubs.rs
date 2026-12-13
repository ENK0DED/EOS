//! Stubs and golden helpers shared by the tests of the battery and inverter settings.
//!
//! [`StubCurve`] follows `PrecomputedCurve.from_points` and `lookup` of
//! `devices/profile/profilecurve.py` (a stand-in until `eos-profile` ports them).

use std::sync::Arc;

use eos_devsettings::devicemeasurement::MeasurementSource;
use eos_devsettings::profile::{Curve, CurveFactory, ProfileError};
use eos_parity::{Call, Value as Golden};
use eos_pydantic::value::{Dict, Value};

#[derive(Clone, Copy, PartialEq)]
pub enum Interpolation {
    Linear,
    Nearest,
    None,
}

/// `PrecomputedCurve.from_points` and `lookup`.
pub struct StubCurve {
    pub x: Vec<f64>,
    pub y: Vec<f64>,
    pub interpolation: Interpolation,
    pub reject: bool,
    /// `[class, message]` of the exception every lookup raises (`RaisingCurve` of the
    /// inverter target).
    pub raises: Option<(String, String)>,
    slopes: Vec<f64>,
    intercepts: Vec<f64>,
    midpoints: Vec<f64>,
}

impl StubCurve {
    pub fn from_points(
        x: Vec<f64>,
        y: Vec<f64>,
        interpolation: Interpolation,
        reject: bool,
    ) -> Self {
        let segments = x.len().min(y.len()).saturating_sub(1);
        let slopes: Vec<f64> = (0..segments)
            .map(|i| (y[i + 1] - y[i]) / (x[i + 1] - x[i]))
            .collect();
        let intercepts = (0..slopes.len()).map(|i| y[i] - slopes[i] * x[i]).collect();
        let midpoints = (0..segments).map(|i| (x[i] + x[i + 1]) / 2.0).collect();
        Self {
            x,
            y,
            interpolation,
            reject,
            raises: None,
            slopes,
            intercepts,
            midpoints,
        }
    }
}

/// `bisect_left` of a sorted slice.
pub fn bisect_left(values: &[f64], query: f64) -> usize {
    values.partition_point(|value| *value < query)
}

/// `bisect_right` of a sorted slice: the end for a NaN query, which is never below a value.
pub fn bisect_right(values: &[f64], query: f64) -> usize {
    let (mut low, mut high) = (0, values.len());
    while low < high {
        let middle = usize::midpoint(low, high);
        if query < values[middle] {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

impl Curve for StubCurve {
    fn x(&self) -> &[f64] {
        &self.x
    }

    fn y(&self) -> &[f64] {
        &self.y
    }

    fn lookup(&self, query: f64) -> Result<Option<f64>, ProfileError> {
        if let Some((class, message)) = &self.raises {
            return Err(ProfileError {
                class: class.clone(),
                message: message.clone(),
            });
        }
        let first = py_item(&self.x, 0)?;
        let last = py_item(&self.x, -1)?;
        if query < first {
            return if self.reject {
                Ok(None)
            } else {
                py_item(&self.y, 0).map(Some)
            };
        }
        if query > last {
            return if self.reject {
                Ok(None)
            } else {
                py_item(&self.y, -1).map(Some)
            };
        }
        match self.interpolation {
            Interpolation::None => {
                let index = bisect_left(&self.x, query);
                if index < self.x.len() && self.x[index] == query {
                    return py_item(&self.y, signed(index)).map(Some);
                }
                Ok(None)
            }
            Interpolation::Nearest => {
                py_item(&self.y, signed(bisect_left(&self.midpoints, query))).map(Some)
            }
            Interpolation::Linear => {
                if query == last {
                    return py_item(&self.y, -1).map(Some);
                }
                // bisect_right(x, query) - 1: a NaN query reads past the segments.
                let index = signed(bisect_right(&self.x, query)) - 1;
                let slope = py_item(&self.slopes, index)?;
                let intercept = py_item(&self.intercepts, index)?;
                Ok(Some(slope * query + intercept))
            }
        }
    }
}

/// An index of a tuple.
fn signed(index: usize) -> isize {
    isize::try_from(index).unwrap_or(isize::MAX)
}

/// `values[index]` of a tuple: negative indexes count from the end, `IndexError` outside.
fn py_item(values: &[f64], index: isize) -> Result<f64, ProfileError> {
    let position = if index < 0 {
        index + signed(values.len())
    } else {
        index
    };
    usize::try_from(position)
        .ok()
        .and_then(|position| values.get(position).copied())
        .ok_or_else(|| ProfileError {
            class: "IndexError".into(),
            message: "tuple index out of range".into(),
        })
}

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

pub fn stub_curve(golden: &Golden) -> StubCurve {
    let text = |key: &str| {
        golden
            .get(key)
            .and_then(Golden::as_str)
            .expect("a str")
            .to_owned()
    };
    let interpolation = match text("interpolation").as_str() {
        "linear" => Interpolation::Linear,
        "nearest" => Interpolation::Nearest,
        _ => Interpolation::None,
    };
    let mut curve = StubCurve::from_points(
        floats_at(golden, "x"),
        floats_at(golden, "y"),
        interpolation,
        text("out_of_range") == "reject",
    );
    curve.raises = golden.get("raises").ok().map(|raises| {
        let text = |index: usize| {
            raises.as_list().expect("[class, message]")[index]
                .as_str()
                .expect("a text")
                .to_owned()
        };
        (text(0), text(1))
    });
    curve
}

pub fn curve_value(curve: &StubCurve) -> Golden {
    let interpolation = match curve.interpolation {
        Interpolation::Linear => "linear",
        Interpolation::Nearest => "nearest",
        Interpolation::None => "none",
    };
    let mut entries = vec![
        ("x", floats(&curve.x)),
        ("y", floats(&curve.y)),
        ("interpolation", Golden::Str(interpolation.into())),
        (
            "out_of_range",
            Golden::Str(
                if curve.reject {
                    "reject"
                } else {
                    "clamp_to_nearest"
                }
                .into(),
            ),
        ),
    ];
    if let Some((class, message)) = &curve.raises {
        entries.push((
            "raises",
            Golden::List(vec![
                Golden::from(class.as_str()),
                Golden::from(message.as_str()),
            ]),
        ));
    }
    Golden::map(entries)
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

/// `PrecomputedCurve.from_points` with its defaults: linear, clamped to the nearest point.
///
/// The settings build curves only of validated points, so the errors of `from_points` are
/// not reproduced.
pub struct StubCurveFactory;

impl CurveFactory for StubCurveFactory {
    fn curve_from_points(&self, x: &[f64], y: &[f64]) -> Result<Arc<dyn Curve>, String> {
        Ok(Arc::new(StubCurve::from_points(
            x.to_vec(),
            y.to_vec(),
            Interpolation::Linear,
            false,
        )))
    }
}
