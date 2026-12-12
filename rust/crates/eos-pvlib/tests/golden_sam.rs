//! Replays the SAM databases: `pvlib/pvsystem/retrieve_sam` and the database functions of
//! `prediction/pvforecastpvlib.py` (`pvlib/eos`).
//!
//! The tests read the SAM library files themselves: the ones of the reference from
//! `src/akkudoktoreos/data`, the ones bundled with pvlib from the Python environment of the
//! reference (see `common::sam::pvlib_data`).

mod common;

use std::sync::OnceLock;

use common::sam::{cec_database, digest, sam_text, sam_value, value, values};
use eos_parity::{Call, Case, Error, Exception, Report, Value};
use eos_pvlib::prediction::pvforecastpvlib::{
    DeviceType, ModelError, ModelPower, ModelSpec, find_closest_model, get_model, get_model_power,
};
use eos_pvlib::sam::{Dtype, SamDatabase, SamError, SamValue, SeriesError, Unsupported};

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

/// Returns the database `_merged` of the target builds from texts: the first without its
/// repeated names, then the products of each further text whose names it does not hold.
fn merged(texts: &[Value]) -> Result<SamDatabase, Error> {
    let parse = |text: &Value| -> Result<SamDatabase, Error> {
        Ok(SamDatabase::parse(text.as_str()?).expect("a SAM library"))
    };
    let mut database = parse(&texts[0])?.without_duplicated_names();
    for text in &texts[1..] {
        database = database.with_missing_from(&parse(text)?).0;
    }
    Ok(database)
}

#[test]
fn digest_of_merged_texts() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/merged_digest")?.calls {
        let database = merged(call.arg("texts")?.as_list()?)?;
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
        (
            "dtypes",
            Value::list(database.models().map(|model| model.dtype().name())),
        ),
        ("values", Value::list(products)),
    ])
}

/// Returns the name `_unsupported` of the target gives a reason of the port.
fn reason_name(reason: &Unsupported) -> &'static str {
    match reason {
        Unsupported::NameMissing => "name missing",
        Unsupported::Nul => "NUL",
        Unsupported::BigIntegers { .. } => "ints beyond signed 64 bits",
        Unsupported::MixedChunks { .. } => "mixed chunks",
        Unsupported::RepeatedParameter(_) => "repeated parameter",
        Unsupported::AdrCoefficients => "ADRCoefficients",
        Unsupported::DuplicatedName(_) => "duplicated name",
    }
}

/// Returns the reasons a label gives after `unsupported: `, which `_unsupported` of the
/// target found with pandas.
fn recorded_reasons(label: &str) -> Vec<&str> {
    label
        .rsplit_once("(unsupported: ")
        .and_then(|(_, reasons)| reasons.strip_suffix(')'))
        .map_or_else(Vec::new, |reasons| reasons.split(", ").collect())
}

/// Replays texts of `_parse_raw_sam_df`: the table, or the exception with its message. A
/// text whose label says `unsupported` must be [`SamError::Unsupported`] for one of the
/// reasons the label names, and only such a text. Returns the number of unsupported
/// texts.
fn replay_texts(case: &Case) -> Result<usize, Error> {
    let mut report = Report::new();
    let mut unsupported = 0;
    let mut wrong = Vec::new();
    for call in &case.calls {
        let expected_unsupported = call.label.contains("unsupported");
        match SamDatabase::parse(call.arg("csv")?.as_str()?) {
            Err(SamError::Unsupported(reason)) if expected_unsupported => {
                if !recorded_reasons(&call.label).contains(&reason_name(&reason)) {
                    wrong.push(format!("{}: the port names {reason}", call.place()));
                }
                call.skip("the port refuses the text for a reason the call records");
                unsupported += 1;
            }
            Err(SamError::Unsupported(reason)) => wrong.push(format!("{}: {reason}", call.place())),
            _ if expected_unsupported => {
                wrong.push(format!("{}: read, but marked unsupported", call.place()));
            }
            Ok(database) => report.add(call.compare_result(contents(&database))),
            Err(error) => report.add(call.compare_raised(&Exception::new(
                error.kind().expect("an error of the reference"),
                error.to_string(),
            ))),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    report.finish();
    Ok(unsupported)
}

#[test]
fn parse_raw_sam_df() -> Result<(), Error> {
    assert_eq!(
        replay_texts(&Case::load("pvlib/pvsystem/parse_raw_sam_df")?)?,
        0
    );
    Ok(())
}

#[test]
fn parse_raw_sam_df_errors() -> Result<(), Error> {
    assert_eq!(
        replay_texts(&Case::load("pvlib/pvsystem/parse_raw_sam_df_errors")?)?,
        0
    );
    Ok(())
}

#[test]
fn parse_raw_sam_df_texts() -> Result<(), Error> {
    let unsupported = replay_texts(&Case::load("pvlib/pvsystem/parse_raw_sam_df_text")?)?;
    assert!(
        unsupported > 0,
        "the case covers texts the port does not read"
    );
    Ok(())
}

#[test]
fn parse_raw_sam_df_long() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/pvsystem/parse_raw_sam_df_long")?.calls {
        let text = format!("Name,A\nUnits,\n[0],\nx,{}\n", common::long_text(call)?);
        let database = SamDatabase::parse(&text).expect("a SAM library");
        report.add(call.compare_result(contents(&database)));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_model_by_a_long_rating() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/get_model_long")?.calls {
        let (device_type, database) = device(call)?;
        let spec = ModelSpec::Name(common::long_text(call)?);
        let found = get_model(&spec, database, device_type).expect("a rating");
        report
            .add(call.compare_result(found.map_or(Value::Null, |model| Value::from(model.name()))));
    }
    report.finish();
    Ok(())
}

/// Bytes pandas reads at a time.
const BLOCK: usize = 256 * 1024;

/// Returns the text `_large_sam_text` of the target builds for a kind.
fn large_text(kind: &str) -> String {
    let head = "Name,A\nUnits,\n[0],\n";
    match kind {
        "blanks cut by a block boundary" | "byte order mark after a line" => {
            let mut text = head.to_owned();
            let mut number = 0;
            while text.len() < BLOCK - 40 {
                text.push_str(&format!("x{number},1\n"));
                number += 1;
            }
            let before = if kind == "blanks cut by a block boundary" {
                2
            } else {
                0
            };
            let filler = BLOCK - before - text.len();
            text.push_str(&format!("y,{}\n", "a".repeat(filler - 3)));
            if before > 0 {
                text.push_str(&" ".repeat(before));
                text.push_str("  q,1\n");
            } else {
                text.push_str("\u{feff}z,1\n");
            }
            text
        }
        "byte order mark at a block boundary" => {
            format!("{},\u{feff}A\nUnits,\n[0],\nx,1\n", "N".repeat(BLOCK - 1))
        }
        _ => {
            let header: Vec<String> = std::iter::once("Name".to_owned())
                .chain((0..63).map(|column| format!("P{column}")))
                .collect();
            let mut rows = vec![header.join(","), "Units".to_owned(), "[0]".to_owned()];
            for number in 0..8200 {
                let value = match (number, kind) {
                    (8199, "chunks of ints and floats") => "1.5",
                    (8199, "chunks of ints and text") => "a",
                    _ => "1",
                };
                let mut row = vec![format!("x{number}")];
                row.extend(std::iter::repeat_n(value.to_owned(), 63));
                rows.push(row.join(","));
            }
            rows.join("\n") + "\n"
        }
    }
}

#[test]
fn parse_raw_sam_df_large() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/pvsystem/parse_raw_sam_df_large")?.calls {
        let parsed = SamDatabase::parse(&large_text(call.arg("kind")?.as_str()?));
        if call.label.contains("unsupported") {
            assert!(
                matches!(
                    parsed,
                    Err(SamError::Unsupported(Unsupported::MixedChunks { .. }))
                ),
                "{}: {parsed:?}",
                call.place()
            );
            call.skip("the port refuses the mixed chunks that the call records");
        } else {
            report.add(call.compare_result(digest(&parsed.expect("a database"))));
        }
    }
    report.finish();
    Ok(())
}

/// Replays a case of random texts written outside the repository: `EOS_SAM_TEXTS` names
/// the file (made with `_parse_raw_sam_df_texts` of the target and a larger count), whose
/// path ends with `pvlib/pvsystem/parse_raw_sam_df_text.json`, the name of the case.
#[test]
#[ignore = "needs a case file named by EOS_SAM_TEXTS"]
fn parse_raw_sam_df_more_texts() -> Result<(), Error> {
    let path = std::env::var_os("EOS_SAM_TEXTS").expect("EOS_SAM_TEXTS names a case file");
    replay_texts(&Case::load_file(std::path::Path::new(&path))?)?;
    Ok(())
}

#[test]
fn files_that_pandas_reads_otherwise() {
    // Not behaviour of the reference: pandas reads these files (see `SamDatabase::parse`).
    let missing_name = SamDatabase::parse("Name,A\nUnits,\n[0],\n,2\nx,4\n");
    assert_eq!(
        missing_name.err(),
        Some(SamError::Unsupported(Unsupported::NameMissing))
    );
    let twice = SamDatabase::parse("Name,A\nUnits,\n[0],\nx,1\nx,2\n").expect("a database");
    assert_eq!(
        twice.get("x").err(),
        Some(SamError::Unsupported(Unsupported::DuplicatedName(
            "x".to_owned()
        )))
    );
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
            let model = database
                .get(name)
                .expect("a name of one product")
                .expect("the database holds the product");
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
    // `_table` of the target: series of dtype object.
    Ok(
        SamDatabase::from_models(parameters, products, Dtype::Object)
            .expect("any value for object"),
    )
}

/// `from_models` refuses a product with another number of values than parameters, which
/// pandas refuses with its own `ValueError` "Length of values (1) does not match length of
/// index (2)".
#[test]
fn products_of_another_length() {
    let parameters = |count: usize| (0..count).map(|row| format!("p{row}")).collect();
    for (count, values) in [(2, 1), (1, 2)] {
        let product = vec![SamValue::Float(1.0); values];
        assert_eq!(
            SamDatabase::from_models(
                parameters(count),
                vec![("s".to_owned(), product)],
                Dtype::Float64
            )
            .map(|_| ()),
            Err(SeriesError::Length {
                name: "s".to_owned(),
                values,
                parameters: count,
            }),
        );
    }
}

#[test]
fn series_of_a_dtype() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/pandas/series_values")?.calls {
        let dtype = Dtype::from_name(call.arg("dtype")?.as_str()?).expect("a dtype");
        let recorded = call.arg("values")?.as_list()?;
        // None of Python is NaN in a series of these dtypes but bool, where it is False.
        let values: Vec<SamValue> = recorded
            .iter()
            .map(|value| match value {
                Value::Null if dtype == Dtype::Bool => SamValue::Bool(false),
                Value::Null => SamValue::Float(f64::NAN),
                other => sam_value(other),
            })
            .collect();
        let parameters = (0..values.len()).map(|row| format!("p{row}")).collect();
        match SamDatabase::from_models(parameters, vec![("s".to_owned(), values)], dtype) {
            Ok(database) => {
                let model = database
                    .get("s")
                    .expect("one product")
                    .expect("the product");
                report.add(
                    call.compare_result(Value::list(model.items().map(|(_, entry)| value(entry)))),
                );
            }
            Err(error) => match error.kind() {
                Some(kind) => {
                    report.add(call.compare_raised(&Exception::new(kind, error.to_string())));
                }
                // Text to a number, which the port refuses (`SeriesError::TextToNumber`)
                // with the dtype of the call.
                None => {
                    assert!(
                        error == SeriesError::TextToNumber(dtype)
                            && recorded.iter().any(|value| matches!(value, Value::Str(_))),
                        "{}: {error}",
                        call.place()
                    );
                    call.skip("the port refuses text in a series of numbers");
                }
            },
        }
    }
    report.finish();
    Ok(())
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
    for call in &Case::load("pvlib/eos/get_model_power")?.calls {
        // One product whose parameters are the ones of the call: a missing parameter is
        // a row the series does not have.
        let params = call.arg("params")?.as_map()?;
        let parameters: Vec<String> = params.keys().cloned().collect();
        let dtype = Dtype::from_name(call.arg("dtype")?.as_str()?).expect("a dtype");
        // `pd.Series(params, dtype=dtype)`, which converts the values to the dtype.
        let row: Vec<SamValue> = params.values().map(sam_value).collect();
        let database =
            SamDatabase::from_models(parameters, vec![("product".to_owned(), row)], dtype)
                .expect("values that pandas converts");
        let model = database
            .get("product")
            .expect("one product")
            .expect("the product");
        match get_model_power(&model, device_type(call)?) {
            Ok(power) => {
                report.add(
                    call.compare_result(power.map_or(Value::Null, |power| match power {
                        ModelPower::Int(int) => Value::Int(int),
                        ModelPower::Float(float) => Value::Float(float),
                        ModelPower::Bool(flag) => Value::Bool(flag),
                        ModelPower::Str(text) => Value::Str(text),
                    })),
                )
            }
            Err(error) => {
                report.add(call.compare_raised(&Exception::new(
                    error.kind().expect("an error of the reference"),
                    error.to_string(),
                )));
            }
        }
    }
    report.finish();
    Ok(())
}

/// Returns a power rating as a result value.
fn power_value(power: Option<ModelPower>) -> Value {
    power.map_or(Value::Null, |power| match power {
        ModelPower::Int(int) => Value::Int(int),
        ModelPower::Float(float) => Value::Float(float),
        ModelPower::Bool(flag) => Value::Bool(flag),
        ModelPower::Str(text) => Value::Str(text),
    })
}

/// Returns the outcome of `models_of_texts` of the target: the database merged from the
/// texts as `_merged` of the target merges them, the ratings of its products and the
/// closest one.
fn models_of_texts(call: &Call) -> Result<Result<Value, ModelError>, Error> {
    let database = merged(call.arg("texts")?.as_list()?)?;
    let device_type = device_type(call)?;
    let target = common::py_number(call.arg("target_power")?)?;
    let found = match find_closest_model(target, &database, device_type) {
        Ok(found) => found.map_or(Value::Null, |model| Value::from(model.name())),
        Err(error) => return Ok(Err(error)),
    };
    let mut powers = Vec::new();
    for model in database.models() {
        match get_model_power(&model, device_type) {
            Ok(power) => powers.push(power_value(power)),
            Err(error) => return Ok(Err(error)),
        }
    }
    Ok(Ok(Value::map([
        (
            "dtypes",
            Value::list(database.models().map(|model| model.dtype().name())),
        ),
        ("powers", Value::list(powers)),
        ("closest", found),
    ])))
}

#[test]
fn ratings_of_merged_texts() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/models_of_texts")?.calls {
        match models_of_texts(call)? {
            Ok(result) => report.add(call.compare_result(result)),
            Err(error) => {
                report.add(call.compare_raised(&Exception::new(
                    error.kind().expect("an error of the reference"),
                    error.to_string(),
                )));
            }
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn closest_model() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/find_closest_model")?.calls {
        let database = small_database(call.arg("models")?)?;
        let target = common::py_number(call.arg("target_power")?)?;
        match find_closest_model(target, &database, device_type(call)?) {
            Ok(model) => report.add(
                call.compare_result(model.map_or(Value::Null, |model| Value::from(model.name()))),
            ),
            Err(error) => {
                report.add(call.compare_raised(&Exception::new(
                    error.kind().expect("an error of the reference"),
                    error.to_string(),
                )));
            }
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn get_model_by_name_or_power() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/eos/get_model")?.calls {
        let (device_type, database) = device(call)?;
        let spec = match call.arg("model_spec")? {
            Value::Str(name) => ModelSpec::Name(name.clone()),
            other => ModelSpec::Power(common::py_number(other)?),
        };
        match get_model(&spec, database, device_type) {
            Ok(Some(model)) => report.add(call.compare_result(Value::map([
                ("name", Value::from(model.name())),
                ("values", values(&model)),
            ]))),
            Ok(None) => report.add(call.compare_result(Value::Null)),
            Err(error) => {
                report.add(call.compare_raised(&Exception::new(
                    error.kind().expect("an error of the reference"),
                    error.to_string(),
                )));
            }
        }
    }
    report.finish();
    Ok(())
}
