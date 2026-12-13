//! Replay measurement/measurement.py on both sides of daylight saving transitions.
mod common;
use common::{
    columns, context, date_arg, decode, duration_arg, encode, encode_datetime, error,
    first_difference, ok, setup,
};
use eos_core::pathlib::{Fs, PyPath};
use eos_data::{
    DataError,
    measurement::Measurement,
    quality::{MeasurementSample, measurement_sample},
    series::Column,
    settings::measurement_settings,
};
use eos_measurement::energy::EnergyInterval;
use eos_parity::{Call, Case, Error, Report, Value as G};
use eos_pydantic::{model::model_validate, value::Value};
use eos_time::context::with_context;
use std::os::unix::ffi::OsStrExt;

fn strings(data: &G) -> Result<Vec<String>, Error> {
    data.as_list()?
        .iter()
        .map(|k| k.as_str().map(str::to_owned))
        .collect()
}
fn array(v: Vec<f64>) -> G {
    G::map(columns(&Column::Float(v)))
}
fn dict(items: impl Iterator<Item = (String, G)>) -> G {
    G::map([("dict", G::list(items.map(|(k, v)| G::list([G::Str(k), v]))))])
}
fn rows(intervals: &[EnergyInterval]) -> eos_data::Result<G> {
    let mut result = Vec::new();
    for r in intervals {
        let mut spans = Vec::new();
        for (a, b) in &r.coverage_ranges {
            spans.push(G::list([a.timestamp()?, b.timestamp()?]));
        }
        result.push(G::list([
            G::Float(r.start.timestamp()?),
            G::Float(r.end.timestamp()?),
            r.energy_wh.map_or(G::Null, G::Float),
            r.observed_energy_wh.map_or(G::Null, G::Float),
            // household_intervals uses sum over the support, with integer zero for an empty sum.
            if r.methods.contains(&"ac_balance") && r.coverage_ranges.is_empty() {
                G::Int(0)
            } else {
                G::Float(r.coverage_seconds)
            },
            G::Str(r.coverage_status.as_str().into()),
            G::list(r.methods.iter().copied()),
            G::list(r.flags.iter().copied()),
            G::list(spans),
        ]));
    }
    Ok(G::list(result))
}

#[allow(clippy::too_many_lines)]
fn apply(
    m: &mut Measurement,
    op: &[G],
    fs: &Fs,
    path: Option<&PyPath>,
) -> Result<eos_data::Result<G>, Error> {
    let name = op[0].as_str()?;
    let a = &op[1..];
    let dt = |i: usize| date_arg(&decode(&a[i])?)?.ok_or_else(|| setup("date"));
    let file = || {
        path.map(|p| p.join("measurement.json"))
            .ok_or_else(|| setup("no file"))
    };
    Ok(match name {
        "samples" => {
            let mut samples = Vec::new();
            for s in a[0].as_list()? {
                let instance =
                    model_validate(measurement_sample(), &decode(s)?, None).map_err(setup)?;
                samples.push(MeasurementSample::from_instance(&instance).map_err(setup)?);
            }
            m.import_samples(&samples).map(|()| G::Null)
        }
        "insert" => m
            .sequence
            .record_class()
            .validate(&decode(&a[0])?)
            .and_then(|r| m.insert_by_datetime(r))
            .map(|()| G::Null),
        "get" => m
            .get_samples(a[0].as_str()?, &dt(1)?, &dt(2)?, a[3].as_i64()?)
            .and_then(|samples| {
                samples
                    .iter()
                    .map(|s| {
                        s.to_instance()
                            .map(|v| encode(&v))
                            .map_err(|e| DataError::value(e.to_string()))
                    })
                    .collect::<eos_data::Result<Vec<_>>>()
                    .map(G::list)
            }),
        "period" => m.keys_common_period(&strings(&a[0])?, "test").map(|p| {
            p.map_or(G::Null, |p| {
                G::list([
                    encode_datetime(&p.first),
                    encode_datetime(&p.last),
                    G::Str(p.last_key),
                ])
            })
        }),
        "keys_first_datetime" | "keys_last_datetime" => {
            let keys = strings(&a[0])?;
            let result = if name == "keys_first_datetime" {
                m.keys_first_datetime(&keys)
            } else {
                m.keys_last_datetime(&keys)
            };
            result.map(|values| dict(values.into_iter().map(|(k, d)| (k, encode_datetime(&d)))))
        }
        "keys_valid_datetimes" => m
            .keys_valid_datetimes(&strings(&a[0])?, &dt(1)?, &dt(2)?)
            .map(|values| {
                dict(
                    values
                        .into_iter()
                        .map(|(k, d)| (k, G::list(d.iter().map(encode_datetime)))),
                )
            }),
        "energy" => m
            .energy_intervals(a[0].as_str()?, &dt(1)?, &dt(2)?, a[3].as_i64()?)
            .and_then(|v| rows(&v)),
        "balance" => m
            .household_intervals(&dt(0)?, &dt(1)?, a[2].as_i64()?)
            .and_then(|all| {
                all.into_iter()
                    .map(|(key, v)| Ok(G::list([G::Str(key.into()), rows(&v)?])))
                    .collect::<eos_data::Result<Vec<_>>>()
                    .map(G::list)
            }),
        "load_total" => {
            let arg = |i| {
                a.get(i)
                    .map(decode)
                    .transpose()
                    .map(|v| v.unwrap_or(Value::None))
            };
            m.load_total_kwh(
                date_arg(&arg(0)?)?.as_ref(),
                date_arg(&arg(1)?)?.as_ref(),
                duration_arg(&arg(2)?).map_err(setup)?.as_ref(),
            )
            .map(array)
        }
        "meters" => m
            .meter_energy_kwh(
                &strings(&a[0])?,
                &dt(1)?,
                &dt(2)?,
                &duration_arg(&decode(&a[3])?)
                    .map_err(setup)?
                    .ok_or_else(|| setup("interval"))?,
            )
            .map(|v| dict(v.into_iter().map(|(k, v)| (k, array(v))))),
        "keys" => Ok(G::list([
            G::list(m.sequence.record_keys()),
            G::list(m.sequence.record_keys_writable()),
        ])),
        "keep" => m.db_keep_datetime().map(|d| encode_datetime(&d)),
        "warnings" => Ok(G::list(m.reported_warnings().iter().cloned())),
        "save" => m.save(fs, path).map(G::Bool),
        "file" => Ok(G::Str(fs.read_text(&file()?).map_err(setup)?)),
        "restore" => {
            if let Some(s) = a.first() {
                std::fs::write(fs.os_path(&file()?), s.as_str()?).map_err(setup)?;
            }
            m.load(fs, path).map(G::Bool)
        }
        "clear" => m.sequence.delete_by_datetime(None, None).map(|_| G::Null),
        "compact" => m
            .sequence
            .db_compact(None)
            .map(|n| G::Int(i64::try_from(n).unwrap_or(-1))),
        "import" => m
            .sequence
            .import_from_json(a[0].as_str()?, &Default::default())
            .map(|()| G::Null),
        _ => return Err(setup(name)),
    })
}
fn run(call: &Call) -> Result<Vec<G>, Error> {
    let setup_value = call.arg("setup")?;
    let fields = setup_value.as_map()?;
    let settings = model_validate(
        measurement_settings(),
        &decode(setup_value.get("measurement")?)?,
        None,
    )
    .map_err(setup)?;
    let keys = fields
        .get("measurement_keys")
        .map(strings)
        .transpose()?
        .unwrap_or_default();
    let mut m = Measurement::new(&settings, &keys).map_err(setup)?;
    m.sequence.settings.timezone = fields
        .get("timezone")
        .map(|k| k.as_str().map(str::to_owned))
        .transpose()?;
    let fs = Fs::current().map_err(setup)?;
    let folder = std::env::temp_dir().join(format!("eos-measurement-{}", std::process::id()));
    let path = if fields.get("data_folder").is_some() {
        std::fs::create_dir(&folder).map_err(setup)?;
        Some(PyPath::new(folder.as_os_str().as_bytes()))
    } else {
        None
    };
    let mut out = Vec::new();
    for op in call.arg("ops")?.as_list()? {
        let result = apply(&mut m, op.as_list()?, &fs, path.as_ref())?;
        out.push(result.map_or_else(|e| error(&e), ok));
    }
    if path.is_some() {
        std::fs::remove_dir_all(&folder).map_err(setup)?;
    }
    out.push(G::map([(
        "state",
        encode(&m.sequence.to_dict().map_err(setup)?),
    )]));
    Ok(out)
}

#[test]
fn measurement() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("data/measurement/run")?.calls {
        let actual = with_context(context(call)?, || run(call))?;
        if let Some(diff) = first_difference(call, &actual) {
            eprintln!("{diff}");
        }
        report.add(call.compare_result(G::list(actual)));
    }
    report.finish();
    Ok(())
}
