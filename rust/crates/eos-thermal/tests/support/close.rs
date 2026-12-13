//! BAR2 for new targets. The shared compare_result_close only accepts four older
//! case prefixes. Compare finite numbers here and keep the ordinary replay accounting
//! for structure, types, non-finite values and every discrete result.
use eos_parity::{Array, Value};

fn checked(expected: f64, actual: f64) -> f64 {
    if expected.is_finite()
        && actual.is_finite()
        && (expected - actual).abs()
            <= eos_numeric::py::max(
                1e-12,
                1e-9 * eos_numeric::py::max(expected.abs(), actual.abs()),
            )
    {
        expected
    } else {
        actual
    }
}

pub fn within_bar(expected: Option<&Value>, actual: Value) -> Value {
    match (expected, actual) {
        (Some(Value::Float(x)), Value::Float(y)) => Value::Float(checked(*x, y)),
        (Some(Value::List(xs)), Value::List(ys)) => Value::list(
            ys.into_iter()
                .enumerate()
                .map(|(i, y)| within_bar(xs.get(i), y)),
        ),
        (Some(Value::Map(xs)), Value::Map(ys)) => Value::map(ys.iter().map(|(key, y)| {
            // Only the logistic fit and the steady-state solve use a different reduction
            // order. In particular, comfort and support are exact even as float channels.
            let fitted = matches!(
                key.as_str(),
                "probability"
                    | "historical_probability"
                    | "probability_upper"
                    | "reference_temperature_c"
                    | "reference_heat_w"
                    | "writes"
                    | "estimates"
            ) || [
                "presence_probability_",
                "presence_baseline_",
                "presence_upper_",
            ]
            .iter()
            .any(|p| key.starts_with(p));
            let actual = if fitted {
                within_bar(xs.get(key), y.clone())
            } else {
                y.clone()
            };
            (key.clone(), actual)
        })),
        (Some(Value::Array(x)), Value::Array(y))
            if x.shape() == y.shape()
                && x.layout() == y.layout()
                && x.is_read_only() == y.is_read_only() =>
        {
            if let (Ok(xs), Ok(ys)) = (x.to_f64(), y.to_f64()) {
                let data = xs
                    .into_iter()
                    .zip(ys)
                    .map(|(x, y)| checked(x, y))
                    .collect::<Vec<_>>();
                Value::Array(Array::from_f64(y.shape(), &data).as_recorded(&y))
            } else {
                Value::Array(y)
            }
        }
        (_, y) => y,
    }
}
