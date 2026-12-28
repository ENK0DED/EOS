//! Replays the golden cases of `parity/targets/dataimport.py`: import scripts on a
//! `ParityImport`.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use common::{
    context, date_arg, datetime, decode, duration_arg, encode, encode_datetime, error,
    first_difference, logged, ok, parity_sequence, setup,
};
use eos_core::pathlib::{Fs, PyPath};
use eos_data::error::DataError;
use eos_data::import::{
    Frame, ImportOptions, datetime_data_model, datetime_data_to_dict, datetime_dataframe_model,
    to_dataframe,
};
use eos_data::sequence::DataSequence;
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::model;
use eos_pydantic::value::Value;
use eos_pydantic_time::objects::as_datetime;
use eos_time::context::with_context;

static FOLDERS: AtomicUsize = AtomicUsize::new(0);

fn arg(args: &[Value], i: usize) -> Value {
    args.get(i).cloned().unwrap_or(Value::None)
}

fn text(value: &Value) -> Result<String, Error> {
    value
        .as_str_like()
        .map(str::to_owned)
        .ok_or_else(|| setup("not a str"))
}

/// `prefix start interval` at `args[from..]`, with the start of the energy management.
fn options(
    args: &[Value],
    from: usize,
    ems: Option<&eos_time::datetime::DateTime>,
    prediction: bool,
) -> Result<Result<ImportOptions, DataError>, Error> {
    let interval = match duration_arg(&arg(args, from + 2)) {
        Ok(d) => d,
        Err(e) => return Ok(Err(e)),
    };
    Ok(Ok(ImportOptions {
        key_prefix: text(&arg(args, from))?,
        start_datetime: date_arg(&arg(args, from + 1))?,
        interval,
        ems_start: ems.cloned(),
        replace_covered: prediction,
    }))
}

/// `_plain(value)`: NaN floats as `{"nan": true}`.
fn plain(value: &Value) -> Golden {
    match value {
        Value::Float(f) if f.is_nan() => Golden::map([("nan", Golden::Bool(true))]),
        other => encode(other),
    }
}

/// `_frame(df)`.
fn encode_frame(frame: &Frame) -> Golden {
    let index = frame.index.as_ref().map_or(Golden::Null, |index| {
        Golden::list(index.iter().map(encode_datetime))
    });
    let columns = frame.columns.iter().map(|column| {
        let kind = if column.datetime {
            "datetime"
        } else {
            column.values.dtype()
        };
        let values = column.values.to_values();
        let encoded = if column.datetime {
            Golden::list(values.iter().map(|v| match as_datetime(v) {
                Some(dt) => encode_datetime(dt),
                None => Golden::map([("dt", Golden::Str("NaT".into())), ("tz", Golden::Null)]),
            }))
        } else {
            Golden::list(values.iter().map(plain))
        };
        Golden::list([
            Golden::Str(column.name.clone()),
            Golden::Str(kind.into()),
            encoded,
        ])
    });
    Golden::map([("index", index), ("columns", Golden::list(columns))])
}

fn outcome(result: Result<Golden, DataError>) -> Golden {
    match result {
        Ok(value) => ok(value),
        Err(e) => error(&e),
    }
}

fn frame_steps(
    sequence: &mut DataSequence,
    args: &[Value],
    ems: Option<&eos_time::datetime::DateTime>,
) -> Result<Vec<Golden>, Error> {
    let mut steps = Vec::new();
    let model = match model::model_validate_json(
        &datetime_dataframe_model(),
        &text(&arg(args, 0))?,
        None,
    ) {
        Ok(model) => model,
        Err(e) => {
            steps.push(error(&DataError::from_model(e)));
            return Ok(steps);
        }
    };
    let dumped = eos_pydantic::serialize::model_dump(&model, &Default::default())
        .map_err(|e| setup(format!("model_dump: {e:?}")))?;
    steps.push(ok(encode(&dumped)));
    let frame = match to_dataframe(&model) {
        Ok(frame) => frame,
        Err(e) => {
            steps.push(error(&e));
            return Ok(steps);
        }
    };
    steps.push(ok(encode_frame(&frame)));
    let result = match options(args, 1, ems, false)? {
        Ok(options) => sequence.import_from_dataframe(&frame, &options),
        Err(e) => Err(e),
    };
    steps.push(outcome(result.map(|()| Golden::Null)));
    Ok(steps)
}

fn data_steps(
    sequence: &mut DataSequence,
    args: &[Value],
    ems: Option<&eos_time::datetime::DateTime>,
) -> Result<Vec<Golden>, Error> {
    let mut steps = Vec::new();
    let model =
        match model::model_validate_json(&datetime_data_model(), &text(&arg(args, 0))?, None) {
            Ok(model) => model,
            Err(e) => {
                steps.push(error(&DataError::from_model(e)));
                return Ok(steps);
            }
        };
    let data = datetime_data_to_dict(&model).map_err(setup)?;
    steps.push(ok(encode(&data)));
    let options = ImportOptions {
        ems_start: ems.cloned(),
        ..ImportOptions::default()
    };
    steps.push(outcome(
        sequence
            .import_from_dict(&data, &options)
            .map(|()| Golden::Null),
    ));
    Ok(steps)
}

fn file_outcome(
    sequence: &mut DataSequence,
    content: &Golden,
    prefix: &str,
    ems: Option<&eos_time::datetime::DateTime>,
) -> Result<Golden, Error> {
    let folder = std::env::temp_dir().join(format!(
        "eos-data-import-{}-{}",
        std::process::id(),
        FOLDERS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&folder).map_err(|e| setup(format!("folder: {e}")))?;
    let path = folder.join("import.json");
    match content {
        Golden::Str(s) if s == "folder" => {
            std::fs::create_dir(&path).map_err(|e| setup(format!("folder: {e}")))?;
        }
        Golden::Str(_) => {}
        Golden::Map(map) => {
            let bytes = if let Some(text) = map.get("text") {
                text.as_str()?.as_bytes().to_vec()
            } else {
                map.get("bytes")
                    .ok_or_else(|| setup("content"))?
                    .as_list()?
                    .iter()
                    .map(|b| b.as_i64().map(|b| u8::try_from(b).unwrap_or(0)))
                    .collect::<Result<Vec<u8>, _>>()?
            };
            std::fs::write(&path, bytes).map_err(|e| setup(format!("write: {e}")))?;
        }
        other => return Err(setup(format!("content {}", other.describe()))),
    }
    let cwd = std::env::current_dir().map_err(|e| setup(format!("cwd: {e}")))?;
    let fs = Fs::new(cwd);
    let options = ImportOptions {
        key_prefix: prefix.to_owned(),
        ems_start: ems.cloned(),
        ..ImportOptions::default()
    };
    let raw = path.to_str().ok_or_else(|| setup("path"))?.to_owned();
    let result = sequence.import_from_file(&fs, &PyPath::new(raw.as_bytes()), &options);
    let _ = std::fs::remove_dir_all(&folder);
    let folder_text = folder.to_str().ok_or_else(|| setup("path"))?;
    Ok(match result {
        Ok(()) => ok(Golden::Null),
        Err(e) => Golden::map([(
            "error",
            Golden::list([
                Golden::Str(e.class.clone()),
                Golden::Str(e.py_str().replace(folder_text, "@DIR@")),
            ]),
        )]),
    })
}

fn apply(
    sequence: &mut DataSequence,
    op: &[Golden],
    ems: Option<&eos_time::datetime::DateTime>,
    prediction: bool,
) -> Result<Golden, Error> {
    let name = op.first().ok_or_else(|| setup("empty op"))?.as_str()?;
    let args: Vec<Value> = op.iter().skip(1).map(decode).collect::<Result<_, _>>()?;
    Ok(match name {
        "file" => {
            let content = op.get(1).ok_or_else(|| setup("content"))?;
            return file_outcome(sequence, content, &text(&arg(&args, 1))?, ems);
        }
        "frame" => Golden::map([("steps", Golden::list(frame_steps(sequence, &args, ems)?))]),
        "data" => Golden::map([("steps", Golden::list(data_steps(sequence, &args, ems)?))]),
        "dict" => outcome(match options(&args, 1, ems, prediction)? {
            Ok(options) => sequence
                .import_from_dict(&arg(&args, 0), &options)
                .map(|()| Golden::Null),
            Err(e) => Err(e),
        }),
        "json" => outcome(match options(&args, 1, ems, prediction)? {
            Ok(options) => sequence
                .import_from_json(&text(&arg(&args, 0))?, &options)
                .map(|()| Golden::Null),
            Err(e) => Err(e),
        }),
        other => return Err(setup(format!("op {other}"))),
    })
}

fn ems_start(setup_value: &Golden) -> Result<Option<eos_time::datetime::DateTime>, Error> {
    match setup_value.as_map()?.get("ems_start") {
        None | Some(Golden::Null) => Ok(None),
        Some(spec) => {
            let parts = spec.as_list()?;
            let (Some(iso), Some(zone)) = (parts.first(), parts.get(1)) else {
                return Err(setup("ems_start"));
            };
            Ok(Some(datetime(iso.as_str()?, zone.as_str()?)?))
        }
    }
}

fn run(call: &Call) -> Result<Vec<Golden>, Error> {
    let setup_value = call.arg("setup")?;
    let mut sequence = parity_sequence(setup_value)?;
    let ems = ems_start(setup_value)?;
    let prediction = setup_value.as_map()?.get("prediction") == Some(&Golden::Bool(true));
    let mut outcomes = Vec::new();
    for op in call.arg("ops")?.as_list()? {
        outcomes.push(apply(
            &mut sequence,
            op.as_list()?,
            ems.as_ref(),
            prediction,
        )?);
    }
    let state = sequence.to_dict().map_err(setup)?;
    outcomes.push(Golden::map([("state", encode(&state))]));
    Ok(outcomes)
}

fn replay(name: &str) -> Result<(), Error> {
    let case = Case::load(name)?;
    let mut report = Report::new();
    for call in &case.calls {
        let (outcomes, messages) = logged(|| with_context(context(call)?, || run(call)));
        let mut outcomes = outcomes?;
        outcomes.push(messages);
        if let Some(difference) = first_difference(call, &outcomes) {
            eprintln!("{difference}");
        }
        report.add(call.compare_result(Golden::list(outcomes)));
    }
    report.finish();
    Ok(())
}

#[test]
fn run_dicts() -> Result<(), Error> {
    replay("data/import/run_dicts")
}

#[test]
fn run_texts() -> Result<(), Error> {
    replay("data/import/run_texts")
}

#[test]
fn run_frames() -> Result<(), Error> {
    replay("data/import/run_frames")
}

#[test]
fn run_files() -> Result<(), Error> {
    replay("data/import/run_files")
}

#[test]
fn run_covered() -> Result<(), Error> {
    replay("data/import/run_covered")
}

#[test]
fn run_location() -> Result<(), Error> {
    replay("data/import/run_location")
}
