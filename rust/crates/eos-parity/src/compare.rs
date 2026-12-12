//! Comparison of a result with the recorded one, and the report of differences.

use std::fmt;

use crate::{Array, DType, Value};

/// How many differences of one comparison are listed. All are counted.
const LISTED: usize = 8;

/// A named bound for results that need not be bit-identical.
///
/// The plan exempts four numeric parts of EOS from bit identity. Each comparison of such a
/// part names its tolerance, and the name appears in every report.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tolerance {
    /// What the tolerance is for, e.g. `"pvlib PV model"`.
    pub name: &'static str,
    /// The bound of `|actual - expected| / max(|actual|, |expected|)`.
    pub relative: f64,
    /// A bound of `|actual - expected|` that is also accepted, for results around 0.
    pub absolute: f64,
}

impl Tolerance {
    /// Returns a relative tolerance without absolute bound.
    #[must_use]
    pub const fn relative(name: &'static str, relative: f64) -> Self {
        Self {
            name,
            relative,
            absolute: 0.0,
        }
    }

    /// Returns whether `actual` is close enough to `expected`.
    ///
    /// Equal bits and two NaN are close. A NaN or an infinity is close to nothing else.
    #[must_use]
    pub fn accepts(&self, expected: f64, actual: f64) -> bool {
        if expected.to_bits() == actual.to_bits() || (expected.is_nan() && actual.is_nan()) {
            return true;
        }
        if !expected.is_finite() || !actual.is_finite() {
            return false;
        }
        let difference = (actual - expected).abs();
        let scale = if actual.abs() > expected.abs() {
            actual.abs()
        } else {
            expected.abs()
        };
        difference <= self.relative * scale || difference <= self.absolute
    }
}

/// One place where a result differs from the recorded one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    /// The path into the value, e.g. `.soc[3, 17]`, empty for the value itself.
    pub path: String,
    /// The recorded value, floats as decimal and as bits.
    pub expected: String,
    /// The value of the Rust code, floats as decimal and as bits.
    pub actual: String,
    /// The size of the difference of two floats, empty for other values.
    pub note: String,
}

/// The differences of one comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    /// What was compared: case, call and the part of it.
    pub what: String,
    /// The rule of the comparison: bit-identical, or the tolerance with its name.
    pub rule: String,
    /// The first differences.
    pub differences: Vec<Difference>,
    /// The number of all differences.
    pub total: usize,
}

impl Mismatch {
    /// Returns the mismatch of an outcome of another kind (a result where the reference
    /// raised, another exception, a missing argument).
    pub(crate) fn outcome(what: String, expected: String, actual: String) -> Self {
        let difference = Difference {
            path: String::new(),
            expected,
            actual,
            note: String::new(),
        };
        Self {
            what,
            rule: "same outcome".to_owned(),
            differences: vec![difference],
            total: 1,
        }
    }
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{} differs from the Python reference ({})",
            self.what, self.rule
        )?;
        for difference in &self.differences {
            if !difference.path.is_empty() {
                writeln!(f, "  at {}", difference.path)?;
            }
            writeln!(f, "    expected {}", difference.expected)?;
            writeln!(f, "    actual   {}{}", difference.actual, difference.note)?;
        }
        if self.total > self.differences.len() {
            writeln!(
                f,
                "  {} differences, the first {} are shown",
                self.total,
                self.differences.len()
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for Mismatch {}

/// The rule of a comparison.
#[derive(Clone, Copy)]
enum Rule<'a> {
    Identical,
    Close(&'a Tolerance),
}

impl Rule<'_> {
    fn accepts(self, expected: f64, actual: f64) -> bool {
        match self {
            Self::Identical => {
                expected.to_bits() == actual.to_bits() || (expected.is_nan() && actual.is_nan())
            }
            Self::Close(tolerance) => tolerance.accepts(expected, actual),
        }
    }

    fn describe(self) -> String {
        match self {
            Self::Identical => "bit-identical".to_owned(),
            Self::Close(tolerance) => format!(
                "tolerance {:?}: relative {:e}, absolute {:e}",
                tolerance.name, tolerance.relative, tolerance.absolute
            ),
        }
    }
}

/// Collects the differences of one comparison.
struct Differences<'a> {
    rule: Rule<'a>,
    listed: Vec<Difference>,
    total: usize,
}

/// Returns a float as decimal and as bits.
fn show_float(value: f64) -> String {
    format!("{value:?} (bits 0x{:016x})", value.to_bits())
}

/// Returns how far two different floats are apart.
fn float_note(expected: f64, actual: f64) -> String {
    if !expected.is_finite() || !actual.is_finite() {
        return String::new();
    }
    let relative = if expected == 0.0 && actual == 0.0 {
        0.0
    } else {
        let scale = if actual.abs() > expected.abs() {
            actual.abs()
        } else {
            expected.abs()
        };
        (actual - expected).abs() / scale
    };
    // Floats of one sign are ordered like their bits, so the distance of the bits counts
    // the floats in between.
    if expected.is_sign_negative() == actual.is_sign_negative() {
        let steps = expected.to_bits().abs_diff(actual.to_bits());
        format!("  [{steps} ulp apart, relative {relative:.3e}]")
    } else {
        format!("  [other sign, relative {relative:.3e}]")
    }
}

/// Returns the index of an element of the C order as numpy writes it, e.g. `[2, 5]`.
fn array_index(shape: &[usize], mut position: usize) -> String {
    let mut index = vec![0; shape.len()];
    for (slot, &length) in index.iter_mut().zip(shape).rev() {
        *slot = position % length;
        position /= length;
    }
    let parts: Vec<String> = index.iter().map(ToString::to_string).collect();
    format!("[{}]", parts.join(", "))
}

/// Returns an element that is not a float as text.
fn show_element(dtype: DType, bytes: &[u8]) -> String {
    let mut wide = [0_u8; 8];
    wide[..bytes.len()].copy_from_slice(bytes);
    let unsigned = u64::from_le_bytes(wide);
    match dtype {
        DType::Bool => format!("{} (byte 0x{:02x})", bytes[0] != 0, bytes[0]),
        DType::U8 | DType::U16 | DType::U32 | DType::U64 => unsigned.to_string(),
        DType::I8 | DType::I16 | DType::I32 | DType::I64 => {
            // Extend the sign of the narrower types.
            let unused = 64 - 8 * u32::try_from(bytes.len()).expect("at most 8 bytes");
            (i64::from_le_bytes(wide) << unused >> unused).to_string()
        }
        DType::F32 | DType::F64 => unreachable!("floats are compared as floats"),
    }
}

impl Differences<'_> {
    fn add(&mut self, path: &str, expected: String, actual: String, note: String) {
        self.total += 1;
        if self.listed.len() < LISTED {
            self.listed.push(Difference {
                path: path.to_owned(),
                expected,
                actual,
                note,
            });
        }
    }

    fn float(&mut self, path: &str, expected: f64, actual: f64) {
        if !self.rule.accepts(expected, actual) {
            let note = float_note(expected, actual);
            self.add(path, show_float(expected), show_float(actual), note);
        }
    }

    fn array(&mut self, path: &str, expected: &Array, actual: &Array) {
        if expected.dtype() != actual.dtype() || expected.shape() != actual.shape() {
            let show = |array: &Array| {
                format!(
                    "an array of {} with shape {:?}",
                    array.dtype().code(),
                    array.shape()
                )
            };
            self.add(path, show(expected), show(actual), String::new());
            return;
        }
        let dtype = expected.dtype();
        let shape = expected.shape();
        for position in 0..expected.len() {
            let (left, right) = (expected.element(position), actual.element(position));
            let place = || {
                format!(
                    "{path}{} (element {position})",
                    array_index(shape, position)
                )
            };
            match dtype {
                DType::F64 => {
                    let left = f64::from_le_bytes(left.try_into().expect("8 bytes"));
                    let right = f64::from_le_bytes(right.try_into().expect("8 bytes"));
                    if !self.rule.accepts(left, right) {
                        self.float(&place(), left, right);
                    }
                }
                DType::F32 => {
                    let left = f32::from_le_bytes(left.try_into().expect("4 bytes"));
                    let right = f32::from_le_bytes(right.try_into().expect("4 bytes"));
                    let same =
                        left.to_bits() == right.to_bits() || (left.is_nan() && right.is_nan());
                    if !same
                        && !matches!(self.rule, Rule::Close(t) if t.accepts(left.into(), right.into()))
                    {
                        let show = |v: f32| format!("{v:?} (bits 0x{:08x})", v.to_bits());
                        self.add(&place(), show(left), show(right), String::new());
                    }
                }
                _ => {
                    if left != right {
                        let (left, right) = (show_element(dtype, left), show_element(dtype, right));
                        self.add(&place(), left, right, String::new());
                    }
                }
            }
        }
    }

    fn value(&mut self, path: &str, expected: &Value, actual: &Value) {
        match (expected, actual) {
            (Value::Float(expected), Value::Float(actual)) => self.float(path, *expected, *actual),
            (Value::Array(expected), Value::Array(actual)) => self.array(path, expected, actual),
            (Value::List(expected), Value::List(actual)) if expected.len() == actual.len() => {
                for (position, (left, right)) in expected.iter().zip(actual).enumerate() {
                    self.value(&format!("{path}[{position}]"), left, right);
                }
            }
            (Value::Map(expected), Value::Map(actual)) if expected.keys().eq(actual.keys()) => {
                for (key, left) in expected {
                    self.value(&format!("{path}.{key}"), left, &actual[key]);
                }
            }
            (Value::Map(expected), Value::Map(actual)) => {
                let keys = |map: &std::collections::BTreeMap<String, Value>| {
                    format!("a dict with the keys {:?}", map.keys().collect::<Vec<_>>())
                };
                self.add(path, keys(expected), keys(actual), String::new());
            }
            (Value::Null, Value::Null) => {}
            (Value::Bool(left), Value::Bool(right)) if left == right => {}
            (Value::Int(left), Value::Int(right)) if left == right => {}
            (Value::Str(left), Value::Str(right)) if left == right => {}
            (Value::Bytes(left), Value::Bytes(right)) if left == right => {}
            _ => self.add(path, expected.describe(), actual.describe(), String::new()),
        }
    }
}

fn compare(what: &str, expected: &Value, actual: &Value, rule: Rule<'_>) -> Result<(), Mismatch> {
    let mut differences = Differences {
        rule,
        listed: Vec::new(),
        total: 0,
    };
    differences.value("", expected, actual);
    if differences.total == 0 {
        return Ok(());
    }
    Err(Mismatch {
        what: what.to_owned(),
        rule: rule.describe(),
        differences: differences.listed,
        total: differences.total,
    })
}

/// Compares two values bit for bit.
///
/// Floats must have the same bits, so `0.0` differs from `-0.0`; only a NaN equals every
/// NaN. Kinds, element types and shapes must be the same: an int is not a float.
/// `what` names the compared thing in the report.
///
/// # Errors
///
/// The differences: for each the path into the value, the index in an array, and both
/// values as decimal and as bits.
pub fn compare_identical(what: &str, expected: &Value, actual: &Value) -> Result<(), Mismatch> {
    compare(what, expected, actual, Rule::Identical)
}

/// Compares two values within a tolerance.
///
/// Floats (also in arrays) must be close as [`Tolerance::accepts`] defines it. Everything
/// else must be the same.
///
/// # Errors
///
/// The differences, with the name of the tolerance.
pub fn compare_close(
    what: &str,
    expected: &Value,
    actual: &Value,
    tolerance: &Tolerance,
) -> Result<(), Mismatch> {
    compare(what, expected, actual, Rule::Close(tolerance))
}

/// Collects the mismatches of the calls of a test, so that one run shows all of them.
#[derive(Debug, Default)]
pub struct Report {
    compared: usize,
    mismatches: Vec<Mismatch>,
}

impl Report {
    /// Returns an empty report.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the outcome of one comparison.
    pub fn add(&mut self, outcome: Result<(), Mismatch>) {
        self.compared += 1;
        if let Err(mismatch) = outcome {
            self.mismatches.push(mismatch);
        }
    }

    /// Returns the number of comparisons added.
    #[must_use]
    pub fn compared(&self) -> usize {
        self.compared
    }

    /// Returns the mismatches added.
    #[must_use]
    pub fn mismatches(&self) -> &[Mismatch] {
        &self.mismatches
    }

    /// Ends the test.
    ///
    /// # Panics
    ///
    /// If a comparison found differences, with the first mismatches in full, or if nothing
    /// was compared (a test that replays no call proves nothing).
    #[track_caller]
    pub fn finish(self) {
        assert!(
            self.compared > 0,
            "the test compared nothing with the golden case"
        );
        if self.mismatches.is_empty() {
            return;
        }
        let mut message = format!(
            "{} of {} comparisons differ from the Python reference\n",
            self.mismatches.len(),
            self.compared
        );
        for mismatch in self.mismatches.iter().take(LISTED) {
            message.push('\n');
            message.push_str(&mismatch.to_string());
        }
        if self.mismatches.len() > LISTED {
            message.push_str("\n(further mismatches are not shown)\n");
        }
        panic!("{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEMO: Tolerance = Tolerance::relative("demo", 1e-9);

    #[test]
    fn identical_means_the_same_bits() {
        let nan = Value::Float(f64::NAN);
        let other_nan = Value::Float(f64::from_bits(0xfff8_0000_0000_0001));
        assert!(compare_identical("x", &nan, &other_nan).is_ok());
        assert!(compare_identical("x", &Value::Float(1.5), &Value::Float(1.5)).is_ok());
        assert!(compare_identical("x", &Value::Float(0.0), &Value::Float(-0.0)).is_err());
        assert!(compare_identical("x", &Value::Float(1.0), &Value::Int(1)).is_err());
        assert!(compare_identical("x", &Value::Float(f64::NAN), &Value::Float(0.0)).is_err());
    }

    #[test]
    fn a_float_difference_shows_decimal_bits_and_distance() {
        let expected = Value::Float(0.1 + 0.2);
        let report = compare_identical("demo result", &expected, &Value::Float(0.3)).unwrap_err();
        assert_eq!(
            report.to_string(),
            "demo result differs from the Python reference (bit-identical)\n    \
             expected 0.30000000000000004 (bits 0x3fd3333333333334)\n    \
             actual   0.3 (bits 0x3fd3333333333333)  [1 ulp apart, relative 1.850e-16]\n"
        );
    }

    #[test]
    fn an_array_difference_shows_path_and_index() {
        let expected = Value::map([(
            "soc",
            Value::list([Value::from(Array::from_f64(
                &[2, 3],
                &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            ))]),
        )]);
        let actual = Value::map([(
            "soc",
            Value::list([Value::from(Array::from_f64(
                &[2, 3],
                &[1.0, 2.0, 3.0, 4.0, -5.0, 6.0],
            ))]),
        )]);
        let report = compare_identical("demo result", &expected, &actual).unwrap_err();
        assert_eq!(report.total, 1);
        assert_eq!(report.differences[0].path, ".soc[0][1, 1] (element 4)");
        assert_eq!(
            report.differences[0].expected,
            "5.0 (bits 0x4014000000000000)"
        );
        assert_eq!(
            report.differences[0].actual,
            "-5.0 (bits 0xc014000000000000)"
        );
    }

    #[test]
    fn all_differences_are_counted_and_the_first_listed() {
        let expected = Value::from(vec![0.0; 100]);
        let actual = Value::from(vec![1.0; 100]);
        let report = compare_identical("demo", &expected, &actual).unwrap_err();
        assert_eq!((report.total, report.differences.len()), (100, LISTED));
        assert!(
            report
                .to_string()
                .contains("100 differences, the first 8 are shown")
        );
    }

    #[test]
    fn shapes_types_and_ints_are_compared_exactly() {
        let floats = Value::from(vec![1.0, 2.0]);
        let ints = Value::from(vec![1_i64, 2]);
        let wide = Value::from(Array::from_f64(&[1, 2], &[1.0, 2.0]));
        let report = compare_identical("demo", &floats, &ints).unwrap_err();
        assert_eq!(
            report.differences[0].expected,
            "an array of <f8 with shape [2]"
        );
        assert_eq!(
            report.differences[0].actual,
            "an array of <i8 with shape [2]"
        );
        assert!(compare_identical("demo", &floats, &wide).is_err());
        let report =
            compare_close("demo", &ints, &Value::from(vec![1_i64, -3]), &DEMO).unwrap_err();
        assert_eq!(report.differences[0].path, "[1] (element 1)");
        assert_eq!(
            (
                report.differences[0].expected.as_str(),
                report.differences[0].actual.as_str()
            ),
            ("2", "-3")
        );
        let flags = Value::from(Array::from_bool(&[2], &[true, false]));
        let other = Value::from(Array::from_bool(&[2], &[true, true]));
        let report = compare_identical("demo", &flags, &other).unwrap_err();
        assert_eq!(report.differences[0].expected, "false (byte 0x00)");
        let narrow = Value::from(Array::from_i32(&[1], &[-7]));
        let report = compare_identical("demo", &narrow, &Value::from(Array::from_i32(&[1], &[7])))
            .unwrap_err();
        assert_eq!(report.differences[0].expected, "-7");
    }

    #[test]
    fn a_tolerance_accepts_close_floats_and_names_itself() {
        let expected = Value::from(vec![1.0, 1e12, 0.0, f64::INFINITY, f64::NAN]);
        let close = Value::from(vec![
            1.0 + 5e-10,
            1e12 + 500.0,
            0.0,
            f64::INFINITY,
            f64::NAN,
        ]);
        assert!(compare_close("demo", &expected, &close, &DEMO).is_ok());
        assert!(compare_identical("demo", &expected, &close).is_err());
        let far = Value::from(vec![1.0 + 5e-9, 1e12, 1e-300, f64::INFINITY, 0.0]);
        let report = compare_close("demo", &expected, &far, &DEMO).unwrap_err();
        assert_eq!(report.total, 3);
        assert_eq!(
            report.rule,
            "tolerance \"demo\": relative 1e-9, absolute 0e0"
        );
        let around_zero = Tolerance {
            name: "around zero",
            relative: 1e-9,
            absolute: 1e-12,
        };
        assert!(around_zero.accepts(0.0, 1e-13));
        assert!(!around_zero.accepts(0.0, 1e-11));
        assert!(!DEMO.accepts(f64::INFINITY, f64::MAX));
    }

    #[test]
    fn a_report_passes_without_mismatch() {
        let mut report = Report::new();
        report.add(Ok(()));
        assert_eq!(report.compared(), 1);
        report.finish();
    }

    #[test]
    #[should_panic(expected = "1 of 2 comparisons differ from the Python reference")]
    fn a_report_fails_with_a_mismatch() {
        let mut report = Report::new();
        report.add(Ok(()));
        report.add(compare_identical("demo", &Value::Int(1), &Value::Int(2)));
        assert_eq!(report.mismatches().len(), 1);
        report.finish();
    }

    #[test]
    #[should_panic(expected = "compared nothing")]
    fn a_report_without_comparison_fails() {
        Report::new().finish();
    }
}
