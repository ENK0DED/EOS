//! Replays `pvlib/python`: `float(str)`, `repr(str)` and `str.lower()` of Python.

mod common;

use common::{array, long_text};
use eos_parity::{Call, Case, Error, Report, Value};
use eos_pvlib::pystr;
use sha2::{Digest, Sha256};

/// Returns the texts of a call.
fn texts(call: &Call) -> Result<Vec<String>, Error> {
    call.arg("texts")?
        .as_list()?
        .iter()
        .map(|text| Ok(text.as_str()?.to_owned()))
        .collect()
}

/// Returns the characters of the code points of a range, surrogates left out:
/// `_code_points` of the target.
fn code_points(call: &Call) -> Result<Vec<char>, Error> {
    let first = u32::try_from(call.arg("first")?.as_i64()?).expect("a code point");
    let last = u32::try_from(call.arg("last")?.as_i64()?).expect("a code point");
    Ok((first..=last).filter_map(char::from_u32).collect())
}

#[test]
fn float() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/python/float")?.calls {
        let (values, errors): (Vec<f64>, Vec<String>) = texts(call)?
            .iter()
            .map(|text| match pystr::float(text) {
                Ok(value) => (value, String::new()),
                Err(error) => (f64::NAN, error.to_string()),
            })
            .unzip();
        report.add(call.compare_result(Value::map([
            ("values", array(&values)),
            (
                "errors",
                Value::List(errors.into_iter().map(Value::Str).collect()),
            ),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn float_of_long_texts() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/python/float_long")?.calls {
        let text = long_text(call)?;
        match pystr::float(&text) {
            Ok(value) => report.add(call.compare_result(Value::Float(value))),
            Err(error) => {
                report.add(call.compare_raised("ValueError"));
                assert_eq!(error.to_string(), common::message(call), "{}", call.place());
            }
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn repr_of_floats() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/python/float_repr")?.calls {
        let reprs: Vec<Value> = common::floats(call, "values")?
            .into_iter()
            .map(|value| Value::Str(pystr::float_repr(value)))
            .collect();
        report.add(call.compare_result(Value::List(reprs)));
    }
    report.finish();
    Ok(())
}

/// Returns `float(text)` as `_outcome` of the target writes it.
fn outcome(text: &str) -> Vec<u8> {
    match pystr::float(text) {
        Ok(value) => {
            let hex: String = value
                .to_le_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            format!("v{hex}\n").into_bytes()
        }
        Err(_) => b"e\n".to_vec(),
    }
}

#[test]
fn float_of_every_code_point() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/python/float_digest")?.calls {
        let mut digest = Sha256::new();
        for character in code_points(call)? {
            for text in [
                character.to_string(),
                format!("{character}1{character}"),
                format!("1{character}2"),
            ] {
                digest.update(outcome(&text));
            }
        }
        report.add(call.compare_result(Value::Str(format!("{:x}", digest.finalize()))));
    }
    report.finish();
    Ok(())
}

#[test]
fn repr() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/python/repr")?.calls {
        let reprs: Vec<String> = texts(call)?.iter().map(|text| pystr::repr(text)).collect();
        report.add(call.compare_result(Value::List(reprs.into_iter().map(Value::Str).collect())));
    }
    report.finish();
    Ok(())
}

#[test]
fn repr_of_every_code_point() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/python/repr_digest")?.calls {
        let size = call.arg("size")?.as_usize()?;
        let mut digest = Sha256::new();
        for chunk in code_points(call)?.chunks(size) {
            let text: String = chunk.iter().collect();
            digest.update(pystr::repr(&text).as_bytes());
            digest.update(b"\n");
        }
        report.add(call.compare_result(Value::Str(format!("{:x}", digest.finalize()))));
    }
    report.finish();
    Ok(())
}

#[test]
fn lower() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/python/lower")?.calls {
        let lowered: Vec<Value> = texts(call)?
            .iter()
            .map(|text| Value::Str(pystr::lower(text)))
            .collect();
        report.add(call.compare_result(Value::List(lowered)));
    }
    report.finish();
    Ok(())
}

#[test]
fn lower_of_every_code_point() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/python/lower_digest")?.calls {
        let size = call.arg("size")?.as_usize()?;
        let mut digest = Sha256::new();
        for chunk in code_points(call)?.chunks(size) {
            let text: String = chunk.iter().collect();
            digest.update(pystr::lower(&text).as_bytes());
            digest.update(b"\n");
        }
        report.add(call.compare_result(Value::Str(format!("{:x}", digest.finalize()))));
    }
    report.finish();
    Ok(())
}

#[test]
fn final_sigma_next_to_every_code_point() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/python/sigma_digest")?.calls {
        let mut digest = Sha256::new();
        for character in code_points(call)? {
            for text in [
                format!("A{character}\u{3a3}"),
                format!("A\u{3a3}{character}"),
                format!("A\u{3a3}{character}b"),
            ] {
                digest.update(pystr::lower(&text).as_bytes());
                digest.update(b"\n");
            }
        }
        report.add(call.compare_result(Value::Str(format!("{:x}", digest.finalize()))));
    }
    report.finish();
    Ok(())
}
