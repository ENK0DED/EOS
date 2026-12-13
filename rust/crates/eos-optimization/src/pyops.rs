//! Python conversions of floats to ints that return `None` where Python raises, and
//! `f"{x:g}"`. `min`, `max`, `repr` and `f"{x:.Nf}"` are those of `eos_numeric`.

/// `math.floor(x)` of a finite float as an int; `None` for NaN or infinity (Python raises).
#[must_use]
pub fn floor_int(x: f64) -> Option<i64> {
    let value = x.floor();
    // Dates of the grid lie within ±3.2e11 s: every finite slot index fits 64 bits.
    (value.is_finite() && value.abs() < 9.0e18).then_some(value as i64)
}

/// `math.ceil(x)` of a finite float as an int; `None` for NaN or infinity.
#[must_use]
pub fn ceil_int(x: f64) -> Option<i64> {
    let value = x.ceil();
    (value.is_finite() && value.abs() < 9.0e18).then_some(value as i64)
}

/// `int(x)` of a finite float (towards zero); `None` for NaN or infinity.
#[must_use]
pub fn trunc_int(x: f64) -> Option<i64> {
    let value = x.trunc();
    (value.is_finite() && value.abs() < 9.0e18).then_some(value as i64)
}

/// `f"{x:g}"` of Python: six significant digits, trailing zeros dropped, scientific
/// below 1e-4 and from 1e6 on.
#[must_use]
pub fn format_g(x: f64) -> String {
    if x.is_nan() {
        return "nan".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0" } else { "0" }.to_owned();
    }
    let sci = format!("{x:.5e}");
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((sci.as_str(), "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let strip = |text: String| -> String {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text
        }
    };
    if (-4..6).contains(&exponent) {
        let decimals = usize::try_from(5 - exponent).unwrap_or(0);
        strip(format!("{x:.decimals$}"))
    } else {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", strip(mantissa.to_owned()), exponent.abs())
    }
}
