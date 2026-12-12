//! Replays the SAM databases: `pvlib/pvsystem/retrieve_sam` and the database functions of
//! `prediction/pvforecastpvlib.py` (`pvlib/eos`).
//!
//! The tests read the SAM library files themselves: the ones of the reference from
//! `src/akkudoktoreos/data`, the ones bundled with pvlib from the Python environment of the
//! reference (see `common::sam::pvlib_data`).

mod common;

use std::sync::OnceLock;

use common::message;
use common::sam::{cec_database, digest, sam_text, sam_value, value, values};
use eos_parity::{Call, Case, Error, Report, Value};
use eos_pvlib::prediction::pvforecastpvlib::{
    DeviceType, ModelSpec, find_closest_model, get_model, get_model_power,
};
use eos_pvlib::sam::{SamDatabase, SamError, SamValue};

/// Returns the databases of the reference, built once for all tests.
fn databases() -> &'static (SamDatabase, SamDatabase) {
    static DATABASES: OnceLock<(SamDatabase, SamDatabase)> = OnceLock::new();
    DATABASES.get_or_init(|| (cec_database("module"), cec_database("inverter")))
}

/// Returns the device type of a call with its database of the reference.
fn device(call: &Call) -> Result<(DeviceType, &'static SamDatabase), Error> {
    Ok(match call.arg("device_type")?.as_str()? {
        "module" => (DeviceType::Module, &databases().0),
        "inverter" => (DeviceType::Inverter, &databases().1),
        other => panic!("device type {other} is not known"),
    })
}

#[test]
fn retrieve_sam() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/pvsystem/retrieve_sam")?.calls {
        let text = sam_text(call.arg("source")?.as_str()?);
        let database = SamDatabase::parse(&text).expect("a SAM library");
        report.add(call.compare_result(digest(&database)));
    }
    report.finish();
    Ok(())
}

/// Returns a database in full as `_contents` of the target records it.
fn contents(database: &SamDatabase) -> Value {
    let products = database
        .models()
        .map(|model| Value::list(model.items().map(|(_, entry)| value(entry))));
    Value::map([
        (
            "parameters",
            Value::list(database.parameters().iter().map(String::as_str)),
        ),
        (
            "names",
            Value::list(database.names().iter().map(String::as_str)),
        ),
        ("values", Value::list(products)),
    ])
}

#[test]
fn parse_raw_sam_df() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/pvsystem/_parse_raw_sam_df")?.calls {
        let database = SamDatabase::parse(call.arg("csv")?.as_str()?).expect("a SAM library");
        report.add(call.compare_result(contents(&database)));
    }
    report.finish();
    Ok(())
}

#[test]
fn parse_raw_sam_df_errors() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/pvsystem/_parse_raw_sam_df_errors")?.calls {
        match SamDatabase::parse(call.arg("csv")?.as_str()?) {
            Ok(database) => report.add(call.compare_result(contents(&database))),
            Err(error) => {
                let kind = error.kind().expect("an error of the reference");
                report.add(call.compare_raised(kind));
                assert_eq!(error.to_string(), message(call), "{}", call.place());
            }
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn files_that_pandas_reads_otherwise() {
    // Not behaviour of the reference: pandas reads these files (see `SamDatabase::parse`).
    let longer_first_line = SamDatabase::parse("Name,A,B\nUnits,,\n[0],,\nx,1,2,3\n");
    assert_eq!(
        longer_first_line.err(),
        Some(SamError::ImplicitIndex { line: 4 })
    );
    let missing_name = SamDatabase::parse("Name,A\nUnits,\n[0],\n,2\nx,4\n");
    assert_eq!(missing_name.err(), Some(SamError::NameMissing));
}

#[test]
fn cec_database_digest() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/cec_database")?.calls {
        let (_, database) = device(call)?;
        report.add(call.compare_result(digest(database)));
    }
    report.finish();
    Ok(())
}

#[test]
fn cec_models() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/cec_models")?.calls {
        let (_, database) = device(call)?;
        let mut models = Vec::new();
        for name in call.arg("names")?.as_list()? {
            let name = name.as_str()?;
            let model = database.get(name).expect("the database holds the product");
            models.push((name.to_owned(), values(&model)));
        }
        report.add(call.compare_result(Value::map(models)));
    }
    report.finish();
    Ok(())
}

/// Returns a database of the products a call gives as parameters by name.
fn small_database(models: &Value) -> Result<SamDatabase, Error> {
    let models = models.as_map()?;
    let mut parameters: Vec<String> = Vec::new();
    for values in models.values() {
        for parameter in values.as_map()?.keys() {
            if !parameters.contains(parameter) {
                parameters.push(parameter.clone());
            }
        }
    }
    let mut products = Vec::new();
    for (name, values) in models {
        let values = values.as_map()?;
        let row: Vec<SamValue> = parameters
            .iter()
            .map(|parameter| {
                values
                    .get(parameter)
                    .map_or(SamValue::Float(f64::NAN), sam_value)
            })
            .collect();
        products.push((name.clone(), row));
    }
    Ok(SamDatabase::from_models(parameters, products))
}

/// Returns the device type of a call.
fn device_type(call: &Call) -> Result<DeviceType, Error> {
    Ok(match call.arg("device_type")?.as_str()? {
        "module" => DeviceType::Module,
        "inverter" => DeviceType::Inverter,
        other => panic!("device type {other} is not known"),
    })
}

#[test]
fn model_power() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/_get_model_power")?.calls {
        // One product whose parameters are the ones of the call: a missing parameter is
        // a row the series does not have.
        let params = call.arg("params")?.as_map()?;
        let parameters: Vec<String> = params.keys().cloned().collect();
        let row: Vec<SamValue> = params.values().map(sam_value).collect();
        let database = SamDatabase::from_models(parameters, vec![("product".to_owned(), row)]);
        let model = database.get("product").expect("the product");
        let actual = match get_model_power(&model, device_type(call)?) {
            // The rating keeps the Python type of the parameter it is read from.
            Some(power) => match call.result() {
                #[expect(clippy::cast_possible_truncation, reason = "a whole rating")]
                Some(Value::Int(_)) => Value::Int(power as i64),
                _ => Value::Float(power),
            },
            None => Value::Null,
        };
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn closest_model() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/_find_closest_model")?.calls {
        let database = small_database(call.arg("models")?)?;
        let target = common::number(call.arg("target_power")?)?;
        let actual = match find_closest_model(target, &database, device_type(call)?) {
            Some(model) => Value::from(model.name()),
            None => Value::Null,
        };
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_model_by_name_or_power() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/_get_model")?.calls {
        let (device_type, database) = device(call)?;
        let spec = match call.arg("model_spec")? {
            Value::Str(name) => ModelSpec::Name(name.clone()),
            other => ModelSpec::Power(common::number(other)?),
        };
        match get_model(&spec, database, device_type) {
            Ok(Some(model)) => report.add(call.compare_result(Value::map([
                ("name", Value::from(model.name())),
                ("values", values(&model)),
            ]))),
            Ok(None) => report.add(call.compare_result(Value::Null)),
            Err(error) => {
                report.add(call.compare_raised("KeyError"));
                assert_eq!(error.to_string(), message(call), "{}", call.place());
            }
        }
    }
    report.finish();
    Ok(())
}
