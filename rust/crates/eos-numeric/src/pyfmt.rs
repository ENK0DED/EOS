//! Text of numbers as Python writes it.
//!
//! Messages of the reference hold floats and shapes (`f"... got {value}."`). An error
//! message is behavior, so the text must be Python's: `repr(1e-05)` is `1e-05` where Rust
//! writes `0.00001`, and a NaN is `nan`.
//!
//! Every function is replayed against golden cases in `tests/golden_pyfmt.rs`.

/// Returns the shortest decimal digits that give the positive or zero float `x` back, and
/// the decimal exponent of the first digit.
///
/// Rust and Python both write the shortest digits, and of several the ones closest to the
/// exact value. They differ when two are equally close: `1004307895972510.25` is
/// `...510.2` in Python (the exact value rounded half to even, as David Gay's `dtoa` does)
/// and `...510.3` in Rust. So the exact value is rounded half to even to the shortest
/// length here, and that is taken if it gives `x` back.
fn shortest_digits(x: f64) -> (String, i32) {
    let split = |text: &str| {
        let (mantissa, exponent) = text
            .split_once('e')
            .expect("the exponent form has an exponent");
        let digits: Vec<u8> = mantissa.bytes().filter(|&c| c != b'.').collect();
        let exponent: i32 = exponent.parse().expect("the exponent is an int");
        (digits, exponent)
    };
    let text = |digits: &[u8]| String::from_utf8(digits.to_vec()).expect("decimal digits");
    let (shortest, shortest_exponent) = split(&format!("{x:e}"));
    // A double has at most 767 significant decimal digits: this is its exact value.
    let (exact, exact_exponent) = split(&format!("{x:.767e}"));
    let length = shortest.len();
    let (head, tail) = exact.split_at(length);
    let mut rounded = head.to_vec();
    let mut exponent = exact_exponent;
    let half = tail[0] == b'5' && tail[1..].iter().all(|&digit| digit == b'0');
    let up = if half {
        (head[length - 1] - b'0') % 2 == 1
    } else {
        tail[0] >= b'5'
    };
    if up {
        let mut position = length;
        loop {
            if position == 0 {
                // All nines: 9.99 becomes 10.0, one decimal exponent higher.
                rounded.insert(0, b'1');
                rounded.pop();
                exponent += 1;
                break;
            }
            position -= 1;
            if rounded[position] == b'9' {
                rounded[position] = b'0';
            } else {
                rounded[position] += 1;
                break;
            }
        }
    }
    while rounded.len() > 1 && rounded.last() == Some(&b'0') {
        rounded.pop();
    }
    // The digits as a whole number times a power of ten: "100430789597251025e-2".
    let last_exponent = exponent - i32::try_from(rounded.len() - 1).expect("few digits");
    let scaled: f64 = format!("{}e{last_exponent}", text(&rounded))
        .parse()
        .expect("digits and an exponent are a float");
    if scaled.to_bits() == x.to_bits() {
        (text(&rounded), exponent)
    } else {
        (text(&shortest), shortest_exponent)
    }
}

/// Returns `repr(x)` of a Python float, which is also `str(x)` and `f"{x}"`.
///
/// The shortest digits that give `x` back, in fixed notation for exponents from -4 to 15
/// and with an exponent of at least two digits otherwise: `0.0001`, `1e-05`, `1e+16`,
/// `-0.0`, `nan`, `inf`.
#[must_use]
pub fn float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let (sign, magnitude) = if x.is_sign_negative() {
        ("-", -x)
    } else {
        ("", x)
    };
    let (digits, exponent) = shortest_digits(magnitude);
    if !(-4..16).contains(&exponent) {
        let (first, rest) = digits.split_at(1);
        let point = if rest.is_empty() { "" } else { "." };
        let exponent_sign = if exponent < 0 { '-' } else { '+' };
        return format!(
            "{sign}{first}{point}{rest}e{exponent_sign}{:02}",
            exponent.abs()
        );
    }
    if exponent < 0 {
        let zeros = "0".repeat(usize::try_from(-exponent - 1).expect("not negative"));
        return format!("{sign}0.{zeros}{digits}");
    }
    let whole = usize::try_from(exponent).expect("not negative") + 1;
    if digits.len() <= whole {
        let zeros = "0".repeat(whole - digits.len());
        format!("{sign}{digits}{zeros}.0")
    } else {
        let (integer, fraction) = digits.split_at(whole);
        format!("{sign}{integer}.{fraction}")
    }
}

/// Returns `f"{x:.{digits}f}"` of a Python float: fixed notation with `digits` decimals,
/// halves of the exact value to even, `nan` and `inf` in lower case.
#[must_use]
pub fn float_fixed(x: f64, digits: usize) -> String {
    if x.is_nan() {
        return "nan".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    format!("{x:.digits$}")
}

/// Returns `f"{x:g}"` of a Python float: six significant digits, halves of the exact value
/// to even, without trailing zeros, with an exponent below 1e-4 and from 1e6 on.
#[must_use]
pub fn float_general(x: f64) -> String {
    if x.is_nan() {
        return "nan".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let strip = |text: &str| -> String {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text.to_owned()
        }
    };
    let scientific = format!("{x:.5e}");
    let (mantissa, exponent) = scientific.split_once('e').expect("an exponent");
    let exponent: i32 = exponent.parse().expect("a whole exponent");
    if (-4..6).contains(&exponent) {
        let decimals = usize::try_from(5 - exponent).expect("at most five digits before");
        strip(&format!("{x:.decimals$}"))
    } else {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", strip(mantissa), exponent.abs())
    }
}

/// Returns `str(shape)` of a Python tuple of ints, as numpy shapes appear in messages:
/// `()`, `(3,)`, `(2, 48)`.
#[must_use]
pub fn shape_repr(shape: &[usize]) -> String {
    match shape {
        [] => "()".to_owned(),
        [length] => format!("({length},)"),
        _ => {
            let lengths: Vec<String> = shape.iter().map(ToString::to_string).collect();
            format!("({})", lengths.join(", "))
        }
    }
}
