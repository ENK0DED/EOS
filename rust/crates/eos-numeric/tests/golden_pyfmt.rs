//! Replays the golden cases of the text Python writes for floats and shapes.

use eos_numeric::pyfmt;
use eos_parity::{Case, Error, Report, Value};

/// Returns strings as the recorded list of `str`.
fn texts(strings: &[String]) -> Value {
    Value::list(strings.iter().map(String::as_str))
}

#[test]
fn float_repr() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pyfmt/float_repr_each")?.calls {
        let actual: Vec<String> = call
            .arg("values")?
            .to_f64s()?
            .into_iter()
            .map(pyfmt::float_repr)
            .collect();
        report.add(call.compare_result(texts(&actual)));
    }
    assert_eq!(report.compared(), 10);
    report.finish();
    Ok(())
}

#[test]
fn float_fixed() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pyfmt/float_fixed_each")?.calls {
        let digits = call.arg("digits")?.as_usize()?;
        let actual: Vec<String> = call
            .arg("values")?
            .to_f64s()?
            .into_iter()
            .map(|value| pyfmt::float_fixed(value, digits))
            .collect();
        report.add(call.compare_result(texts(&actual)));
    }
    assert_eq!(report.compared(), 16);
    report.finish();
    Ok(())
}

#[test]
fn float_general() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pyfmt/float_general_each")?.calls {
        let actual: Vec<String> = call
            .arg("values")?
            .to_f64s()?
            .into_iter()
            .map(pyfmt::float_general)
            .collect();
        report.add(call.compare_result(texts(&actual)));
    }
    assert_eq!(report.compared(), 6);
    report.finish();
    Ok(())
}

#[test]
fn shape_repr() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pyfmt/shape_text")?.calls {
        let shape: Vec<usize> = call
            .arg("shape")?
            .as_list()?
            .iter()
            .map(Value::as_usize)
            .collect::<Result<_, _>>()?;
        report.add(call.compare_result(pyfmt::shape_repr(&shape).as_str()));
    }
    assert_eq!(report.compared(), 8);
    report.finish();
    Ok(())
}
