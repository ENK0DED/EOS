//! The double nearest to a decimal number of any length, which `float(str)` of Python
//! (`_Py_dg_strtod`) and the number parser of pandas (`fast_float`) both return.
//!
//! Rust's `str::parse::<f64>` is correctly rounded too, but stops counting the exponent
//! at 65536: a mantissa of a million digits whose exponent brings it back to an ordinary
//! number (`"410" + "0" * 1000000 + "e-1000000"`) parses as infinity there. This module
//! reduces a number to at most [`KEPT_DIGITS`] significant digits and a small exponent
//! before Rust parses it.

/// The significant digits kept of a longer mantissa. A double and the halfway point
/// between two doubles have at most 767 significant digits, so a mantissa cut after 800
/// digits, with a digit 1 appended when a cut digit is not zero, lies strictly between the
/// same two halfway points as the full one and rounds to the same double.
const KEPT_DIGITS: usize = 800;

/// Returns the double nearest to `±(integer.fraction) × 10^exponent`, ties to even.
///
/// `integer` and `fraction` are ASCII digits, either may be empty. Every exponent and
/// every number of digits is allowed: beyond the range of a double the result is an
/// infinity or a zero of the sign.
pub(crate) fn correctly_rounded(
    negative: bool,
    integer: &[u8],
    fraction: &[u8],
    exponent: i64,
) -> f64 {
    let digit = |position: usize| {
        if position < integer.len() {
            integer[position]
        } else {
            fraction[position - integer.len()]
        }
    };
    let count = integer.len() + fraction.len();
    let signed = |value: f64| if negative { -value } else { value };
    let Some(first) = (0..count).find(|&position| digit(position) != b'0') else {
        return signed(0.0);
    };
    let last = (first..count)
        .rev()
        .find(|&position| digit(position) != b'0')
        .unwrap_or(first);
    // The value is 0.d[first]...d[last] × 10^point.
    let whole = i128::try_from(integer.len()).unwrap_or(i128::MAX);
    let first_position = i128::try_from(first).unwrap_or(i128::MAX);
    let point = whole - first_position + i128::from(exponent);
    // 0.1 × 10^310 is beyond the largest double, 0.999... × 10^-324 rounds to zero.
    if point > 310 {
        return signed(f64::INFINITY);
    }
    if point < -324 {
        return signed(0.0);
    }
    let significant = last - first + 1;
    let kept = significant.min(KEPT_DIGITS);
    let mut text = String::with_capacity(kept + 16);
    text.push_str("0.");
    text.extend((first..first + kept).map(|position| char::from(digit(position))));
    if kept < significant {
        // A cut digit that is not zero: the last one of all is not.
        text.push('1');
    }
    text.push_str(&format!("e{point}"));
    signed(text.parse::<f64>().unwrap_or(f64::NAN))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_long_mantissas() {
        let zeros = "0".repeat(1000);
        let value = |integer: &str, fraction: &str, exponent: i64| {
            correctly_rounded(false, integer.as_bytes(), fraction.as_bytes(), exponent)
        };
        assert_eq!(value(&format!("410{zeros}"), "", -1000), 410.0);
        assert_eq!(value("", &format!("{zeros}1"), 1000), 0.1);
        assert_eq!(value("", "", 5), 0.0);
        assert!(correctly_rounded(true, b"0", b"", 0).is_sign_negative());
        // 2**53 + 1 is halfway between two doubles: ties to even, any digit beyond goes up.
        assert_eq!(
            value(&format!("9007199254740993{zeros}"), "", -1000),
            9_007_199_254_740_992.0
        );
        assert_eq!(
            value("9007199254740993", &format!("{zeros}1"), 0),
            9_007_199_254_740_994.0
        );
        assert_eq!(value("1", "", i64::MAX), f64::INFINITY);
        assert_eq!(value("1", "", i64::MIN), 0.0);
        assert_eq!(value("17976931348623157", "", 292), f64::MAX);
        assert_eq!(value("5", "", -324), 5e-324);
        assert_eq!(value("2", "", -324), 0.0);
    }
}
