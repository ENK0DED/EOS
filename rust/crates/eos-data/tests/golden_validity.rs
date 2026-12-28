//! How long a stored forecast value is valid (`optimization/forecast.py`).

use eos_data::validity::validity_seconds;
use eos_parity::{Case, Error, Report, Value};

fn floats(value: &Value) -> Result<Vec<f64>, Error> {
    value.as_list()?.iter().map(Value::as_f64).collect()
}

#[test]
fn validity() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("forecastvalidity/validity")?.calls {
        let stamps = floats(call.arg("stamps")?)?;
        let records = floats(call.arg("records")?)?;
        report.add(call.compare_result(Value::list(validity_seconds(&stamps, &records))));
    }
    report.finish();
    Ok(())
}
