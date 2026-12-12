//! Replays the golden cases of `parity/targets/coremodeljson.py`: `json.dumps(...,
//! default=str)` and `json.loads` of CPython, which `PydanticBaseModel` uses for its JSON.

mod common;

use common::{decode, encode};
use eos_coremodel::pyjson;
use eos_parity::{Case, Error, Report, Value as Golden};

#[test]
fn json_dumps_with_default_str() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/json/json_dumps")?.calls {
        let data = decode(call.arg("data")?);
        let indent = match call.arg("indent")? {
            Golden::Null => None,
            other => Some(other.as_i64()?),
        };
        report.add(call.compare_outcome(pyjson::dumps(&data, indent, &pyjson::default_str)));
    }
    report.finish();
    Ok(())
}

#[test]
fn json_loads_values_and_errors() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/json/json_loads")?.calls {
        let result = match pyjson::loads(call.arg("text")?.as_str()?) {
            Ok(value) => Ok(encode(&value)),
            // A str with a lone surrogate, which the recorder writes as a marker.
            Err(error) if error.is("LoneSurrogate") => {
                Ok(Golden::list([Golden::from("lone surrogate")]))
            }
            Err(error) => Err(error),
        };
        report.add(call.compare_outcome(result));
    }
    report.finish();
    Ok(())
}
