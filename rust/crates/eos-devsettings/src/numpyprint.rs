//! `numpy/_core/arrayprint.py` of numpy 2.4 for the one-dimensional float64 arrays that
//! `validate_and_sort_charge_rates` returns: `repr(arr)` and `str(arr)` with the default
//! print options (`precision=8`, `floatmode='maxprec'`, `linewidth=75`, `threshold=1000`,
//! `edgeitems=3`, `sign='-'`, `legacy=False`), and the array as an object of `eos-pydantic`.
//!
//! The digits are those of `dragon4_positional` and `dragon4_scientific` with
//! `unique=True` and a precision of 8: the shortest text that reads back as the float,
//! rounded half to even at the eighth digit after the point where it is longer (the
//! rounding of `format!("{:.8}")` and `format!("{:.8e}")` of the exact value). Of two
//! equally short texts equally near the float, dragon4 takes the even last digit and Rust's
//! `{:e}` the larger one, so [`shortest_e`] writes the digits again correctly rounded.

use std::any::Any;
use std::sync::Arc;

use eos_pydantic::value::{ExtObject, ExtValue, Value};

/// `linewidth`.
const LINE_WIDTH: usize = 75;
/// `threshold`: a larger array is summarised.
const THRESHOLD: usize = 1000;
/// `edgeitems`: the items a summarised array shows at each end.
const EDGE_ITEMS: usize = 3;
/// `precision`.
const PRECISION: usize = 8;

/// A one-dimensional float64 `numpy.ndarray`, as a value of `eos-pydantic`.
///
/// pydantic-core's lax validation of a list iterates it (its items are the floats), the
/// strict one refuses it with the array as input; an error shows `repr(arr)`, and
/// `ValidationError.json()` writes `str(arr)`.
#[derive(Debug, Clone, PartialEq)]
pub struct NdArrayObject(pub Vec<f64>);

impl NdArrayObject {
    /// The array as a value.
    #[must_use]
    pub fn value(data: Vec<f64>) -> Value {
        Value::Ext(ExtValue(Arc::new(Self(data))))
    }
}

impl ExtObject for NdArrayObject {
    fn type_name(&self) -> &str {
        "ndarray"
    }

    fn repr(&self) -> String {
        array_repr(&self.0)
    }

    fn str(&self) -> String {
        array_str(&self.0)
    }

    /// No two arrays are taken for one object: the port has no identity, and `==` of
    /// numpy compares element by element.
    fn equals(&self, _other: &dyn ExtObject) -> bool {
        false
    }

    fn is_instance_of(&self, class: &str) -> bool {
        class == "ndarray"
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    /// pydantic-core's inference knows no array (`ObType::Unknown`).
    fn json_str(&self) -> Option<String> {
        None
    }

    fn class_repr(&self) -> String {
        "<class 'numpy.ndarray'>".to_owned()
    }

    fn sequence_items(&self) -> Option<Vec<Value>> {
        Some(self.0.iter().copied().map(Value::Float).collect())
    }
}

/// `repr(arr)`: `array([...])`, with `shape=(n,)` after a summarised array.
#[must_use]
pub fn array_repr(data: &[f64]) -> String {
    let prefix = "array(";
    // `array2string(..., prefix="array(", suffix=")")`: the suffix shortens the lines.
    let body = array2string(data, ", ", prefix.len(), LINE_WIDTH - ")".len());
    if data.len() <= THRESHOLD {
        return format!("{prefix}{body})");
    }
    let start = format!("{prefix}{body},");
    let extra = format!("shape=({},))", data.len());
    let last_line = start.len() - start.rfind('\n').map_or(0, |at| at + 1);
    let spacer = if last_line + extra.len() + 1 > LINE_WIDTH {
        format!("\n{}", " ".repeat(prefix.len()))
    } else {
        " ".to_owned()
    };
    format!("{start}{spacer}{extra}")
}

/// `str(arr)`: `[...]` with the items separated by a space.
#[must_use]
pub fn array_str(data: &[f64]) -> String {
    array2string(data, " ", 0, LINE_WIDTH)
}

/// `array2string` of a one-dimensional array: `_formatArray` with the hanging indent of
/// the prefix and the bracket, the lines wrapped at `line_width`.
fn array2string(data: &[f64], separator: &str, prefix_len: usize, line_width: usize) -> String {
    let summary = data.len() > THRESHOLD;
    let shown: Vec<f64> = if summary {
        data[..EDGE_ITEMS]
            .iter()
            .chain(&data[data.len() - EDGE_ITEMS..])
            .copied()
            .collect()
    } else {
        data.to_vec()
    };
    let format = FloatFormat::new(&shown);
    let hanging = " ".repeat(1 + prefix_len);
    // The width up to the separator or the closing bracket.
    let elem_width = line_width - separator.trim_end().len().max("]".len());
    let mut text = String::new();
    let mut line = hanging.clone();
    let mut words: Vec<String> = Vec::with_capacity(shown.len() + 1);
    if summary {
        words.extend(shown[..EDGE_ITEMS].iter().map(|x| format.format(*x)));
        words.push("...".to_owned());
        words.extend(shown[EDGE_ITEMS..].iter().map(|x| format.format(*x)));
    } else {
        words.extend(shown.iter().map(|x| format.format(*x)));
    }
    let count = words.len();
    for (index, word) in words.into_iter().enumerate() {
        // `_extendLine`: no wrap where it would not help.
        let needs_wrap = line.len() + word.len() > elem_width && line.len() > hanging.len();
        if needs_wrap {
            text.push_str(line.trim_end());
            text.push('\n');
            line.clone_from(&hanging);
        }
        line.push_str(&word);
        if index + 1 < count {
            line.push_str(separator);
        }
    }
    text.push_str(&line);
    format!("[{}]", &text[hanging.len()..])
}

/// `FloatingFormat` of the shown items, `floatmode='maxprec'`.
struct FloatFormat {
    /// Scientific notation.
    exp: bool,
    /// The width of the integer part with its sign.
    pad_left: usize,
    /// The width of the fractional part (positional), or what the scientific form takes
    /// after the point and the integer digit (for `nan`).
    pad_right: usize,
    /// The digits after the point of the scientific form, each padded with zeros to it.
    precision: usize,
    /// The digits of the exponent.
    exp_size: usize,
}

impl FloatFormat {
    /// `fillFormat`.
    fn new(data: &[f64]) -> Self {
        let finite: Vec<f64> = data.iter().copied().filter(|x| x.is_finite()).collect();
        let mut format = Self {
            exp: false,
            pad_left: 0,
            pad_right: 0,
            precision: PRECISION,
            exp_size: 0,
        };
        let non_zero: Vec<f64> = finite
            .iter()
            .filter(|x| **x != 0.0)
            .map(|x| x.abs())
            .collect();
        // `np.max` and `np.min` of finite magnitudes: no NaN to propagate.
        let larger = |a: f64, b: f64| if b > a { b } else { a };
        let smaller = |a: f64, b: f64| if b < a { b } else { a };
        if let (Some(max), Some(min)) = (
            non_zero.iter().copied().reduce(larger),
            non_zero.iter().copied().reduce(smaller),
        ) {
            format.exp = max >= 1.0e8 || min < 0.0001 || max / min > 1000.0;
        }
        if finite.is_empty() {
            // pad_left and pad_right 0.
        } else if format.exp {
            let parts: Vec<(String, String, i32)> = finite.iter().map(|x| scientific(*x)).collect();
            format.precision = parts
                .iter()
                .map(|(_, frac, _)| frac.len())
                .max()
                .unwrap_or(0);
            format.exp_size = parts
                .iter()
                .map(|(_, _, exponent)| exponent_digits(*exponent).len())
                .max()
                .unwrap_or(2);
            format.pad_left = parts.iter().map(|(int, _, _)| int.len()).max().unwrap_or(0);
            format.pad_right = format.exp_size + 2 + format.precision;
        } else {
            let parts: Vec<(String, String)> = finite.iter().map(|x| positional(*x)).collect();
            format.pad_left = parts.iter().map(|(int, _)| int.len()).max().unwrap_or(0);
            format.pad_right = parts.iter().map(|(_, frac)| frac.len()).max().unwrap_or(0);
        }
        if finite.len() != data.len() {
            // Room for `nan` (`inf` and `-inf` do not pass the validator's bounds; they
            // would take the same room, `-inf` one more).
            let negative_inf = usize::from(data.contains(&f64::NEG_INFINITY));
            let offset = format.pad_right + 1;
            format.pad_left = format
                .pad_left
                .max("nan".len().saturating_sub(offset))
                .max(("inf".len() + negative_inf).saturating_sub(offset));
        }
        format
    }

    /// `FloatingFormat.__call__`.
    fn format(&self, x: f64) -> String {
        if !x.is_finite() {
            let text = if x.is_nan() {
                "nan"
            } else if x < 0.0 {
                "-inf"
            } else {
                "inf"
            };
            let width = self.pad_left + self.pad_right + 1;
            return format!("{text:>width$}");
        }
        let pad_left = self.pad_left;
        if self.exp {
            let (int, frac, exponent) = scientific(x);
            let precision = self.precision;
            let sign = if exponent < 0 { '-' } else { '+' };
            let digits = exponent_digits(exponent);
            let exp_size = self.exp_size;
            format!("{int:>pad_left$}.{frac:0<precision$}e{sign}{digits:0>exp_size$}")
        } else {
            let (int, frac) = positional(x);
            let pad_right = self.pad_right;
            format!("{int:>pad_left$}.{frac:<pad_right$}")
        }
    }
}

/// The shortest text of `x` in the form `d.ddde<exponent>` that reads back as `x`, of
/// two equally near the even one (`unique=True`, as Python's `repr`).
///
/// Rust's `{:e}` gives the shortest digits but takes the larger of two equally near
/// candidates (`67108864.001953125` is `6.710886400195313e7`, numpy writes
/// `67108864.00195312`): its digit count is written again with `{:.*e}`, which rounds the
/// exact value half to even, and kept where it reads back as `x`.
fn shortest_e(x: f64) -> String {
    let shortest = format!("{x:e}");
    let count = shortest.split_once('e').map_or(0, |(mantissa, _)| {
        mantissa.bytes().filter(u8::is_ascii_digit).count()
    });
    let rounded = format!("{:.*e}", count.saturating_sub(1), x);
    if rounded.parse::<f64>() == Ok(x) {
        rounded
    } else {
        shortest
    }
}

/// `d.ddde<exponent>` as the integer digit with its sign, the digits after the point and
/// the exponent.
fn split_e(text: &str) -> (String, String, i32) {
    let (mantissa, exponent) = text.split_once('e').unwrap_or((text, "0"));
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    (
        int.to_owned(),
        frac.to_owned(),
        exponent.parse().unwrap_or(0),
    )
}

/// `dragon4_positional(x, precision=8, unique=True, fractional=True, trim='.')` as the
/// integer part with its sign and the digits after the point (none for `1.`).
fn positional(x: f64) -> (String, String) {
    let (int, frac, exponent) = split_e(&shortest_e(x));
    let (sign, first) = match int.strip_prefix('-') {
        Some(first) => ("-", first.to_owned()),
        None => ("", int),
    };
    let digits = first + &frac;
    // x = 0.digits × 10^point
    let point = i64::from(exponent) + 1;
    let zeros = |count: i64| "0".repeat(usize::try_from(count).unwrap_or(0));
    let length = i64::try_from(digits.len()).unwrap_or(i64::MAX);
    let (int, frac) = if point <= 0 {
        ("0".to_owned(), zeros(-point) + &digits)
    } else if point >= length {
        (digits + &zeros(point - length), String::new())
    } else {
        let (int, frac) = digits.split_at(usize::try_from(point).unwrap_or(0));
        (int.to_owned(), frac.to_owned())
    };
    if frac.len() <= PRECISION {
        return (format!("{sign}{int}"), frac);
    }
    let rounded = format!("{x:.PRECISION$}");
    let (int, frac) = rounded.split_once('.').unwrap_or((rounded.as_str(), ""));
    (int.to_owned(), frac.trim_end_matches('0').to_owned())
}

/// `dragon4_scientific(x, precision=8, unique=True, trim='.')` as the integer digit with
/// its sign, the digits after the point and the exponent.
fn scientific(x: f64) -> (String, String, i32) {
    let shortest = split_e(&shortest_e(x));
    if shortest.1.len() <= PRECISION {
        return shortest;
    }
    let (int, frac, exponent) = split_e(&format!("{x:.PRECISION$e}"));
    (int, frac.trim_end_matches('0').to_owned(), exponent)
}

/// The digits of an exponent, at least two.
fn exponent_digits(exponent: i32) -> String {
    format!("{:02}", exponent.unsigned_abs())
}

#[cfg(test)]
mod tests {
    use super::{positional, scientific};

    /// The digits of `numpy.format_float_positional(x, precision=8, unique=True)` (numpy
    /// 2.4), split at the point.
    #[test]
    fn positional_takes_the_even_digit_of_a_tie() {
        let pair = |int: &str, frac: &str| (int.to_owned(), frac.to_owned());
        assert_eq!(
            positional(67_108_864.0 + 1.0 / 512.0),
            pair("67108864", "00195312")
        );
        assert_eq!(
            positional(99_999_999.0 + 5.0 / 512.0),
            pair("99999999", "00976562")
        );
        assert_eq!(
            positional(-(67_108_864.0 + 7.0 / 512.0)),
            pair("-67108864", "01367188")
        );
        assert_eq!(positional(0.001_953_125), pair("0", "00195312"));
        assert_eq!(positional(0.000_1), pair("0", "0001"));
        assert_eq!(positional(1.0e20), pair("100000000000000000000", ""));
        assert_eq!(positional(-0.0), pair("-0", ""));
        assert_eq!(positional(1.5), pair("1", "5"));
    }

    /// The digits of `numpy.format_float_scientific(x, precision=8, unique=True)`.
    #[test]
    fn scientific_digits() {
        let triple =
            |int: &str, frac: &str, exponent: i32| (int.to_owned(), frac.to_owned(), exponent);
        assert_eq!(scientific(1.5e-5), triple("1", "5", -5));
        assert_eq!(scientific(0.001_953_125), triple("1", "953125", -3));
        assert_eq!(scientific(1.0 / 3.0), triple("3", "33333333", -1));
    }
}
