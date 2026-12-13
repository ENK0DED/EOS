//! Compare every estimate field and every request validation issue.
mod common;
use common::{context, date_arg, decode, encode, error, setup};
use eos_data::batterycapacity::{
    Battery, Parameters, battery_capacity_estimation_settings, battery_capacity_request,
    estimate_capacity,
};
use eos_data::measurement::Measurement;
use eos_data::quality::{MeasurementSample, measurement_sample};
use eos_data::settings::{channel_settings, measurement_settings};
use eos_parity::{Call, Case, Error, Report, Value as G};
use eos_providersettings::measurement::measurement::measurement_channel_settings;
use eos_pydantic::model::{Error as ModelError, model_validate};
use eos_pydantic::serialize::model_dump_json_mode;
use eos_pydantic::value::{Dict, Value};
use eos_time::context::with_context;

fn output(value: &Value) -> G {
    match value {
        Value::Dict(d) => G::map(
            d.iter()
                .map(|(k, v)| (k.as_str_like().unwrap_or_default(), output(v))),
        ),
        Value::List(items) => G::list(items.iter().map(output)),
        _ => encode(value),
    }
}
fn run(call: &Call) -> Result<G, Error> {
    let data = call.arg("data")?;
    let request = match model_validate(
        battery_capacity_request(),
        &decode(data.get("request")?)?,
        None,
    ) {
        Ok(request) => request,
        Err(ModelError::Validation(v)) => {
            let mut problems = Vec::new();
            for issue in &v.errors {
                let Value::Dict(d) = issue.as_dict(v.input_type) else {
                    return Err(setup("validation issue"));
                };
                problems.push(G::list(
                    ["type", "loc", "msg"].map(|k| encode(d.get_str(k).unwrap_or(&Value::None))),
                ));
            }
            return Ok(G::map([("validation", G::list(problems))]));
        }
        Err(e) => return Err(setup(e)),
    };
    let settings = model_validate(
        &battery_capacity_estimation_settings(),
        &decode(data.get("settings")?)?,
        None,
    )
    .map_err(setup)?;
    let raw = decode(data.get("channel")?)?;
    let channel = channel_settings(
        &model_validate(&measurement_channel_settings(), &raw, None).map_err(setup)?,
    )
    .map_err(setup)?;
    let p = data.get("params")?;
    let params = Parameters {
        capacity_wh: p.get("capacity_wh")?.as_f64()?,
        charging_efficiency: p.get("charging_efficiency")?.as_f64()?,
        discharging_efficiency: p.get("discharging_efficiency")?.as_f64()?,
    };
    let mut samples = Vec::new();
    for row in data.get("points")?.as_list()? {
        let r = row.as_list()?;
        let date = decode(&r[0])?;
        let fields = Value::Dict(Dict::from_str_pairs(vec![
            ("key".into(), Value::from("dc")),
            ("date_time".into(), date.clone()),
            ("value".into(), Value::None),
            ("quality".into(), decode(&r[2])?),
        ]));
        let sample = MeasurementSample::from_instance(
            &model_validate(measurement_sample(), &fields, None).map_err(setup)?,
        )
        .map_err(setup)?;
        samples.push((
            date_arg(&date)?.ok_or_else(|| setup("date"))?,
            decode(&r[1])?,
            sample.quality,
        ));
    }
    let mode = data.get("mode")?.as_str()?;
    let result = if mode == "direct" {
        estimate_capacity(&request, &settings, &channel, &samples, "main", params)
    } else {
        let channels = Value::Dict(Dict::from_str_pairs(vec![("dc".into(), raw)]));
        let cfg = Value::Dict(Dict::from_str_pairs(vec![("channels".into(), channels)]));
        let mut m = Measurement::new(
            &model_validate(measurement_settings(), &cfg, None).map_err(setup)?,
            &[],
        )
        .map_err(setup)?;
        for (dt, v, _) in samples {
            m.sequence
                .update_value(&dt, vec![("dc".into(), v)])
                .map_err(setup)?;
        }
        let battery = Battery {
            device_id: "main",
            settings: (mode != "unset").then_some(&settings),
            resolve: &|| Ok(params),
        };
        m.estimate_battery_capacity(
            if mode == "missing" { "missing" } else { "main" },
            &request,
            &[battery],
        )
    };
    Ok(match result {
        Ok(v) => output(&model_dump_json_mode(&v, &Default::default()).map_err(setup)?),
        Err(e) => error(&e),
    })
}

#[test]
fn capacity() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("data/battery/run")?.calls {
        report.add(call.compare_result(with_context(context(call)?, || run(call))?));
    }
    report.finish();
    Ok(())
}
