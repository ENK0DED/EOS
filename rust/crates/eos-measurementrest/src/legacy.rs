//! server/eos.py: measurement keys, series, value, dataframe, data and range.

use eos_data::import::{self, ImportOptions};
use eos_data::sequence::{DataSequence, SeriesQuery};
use eos_data::timestamp::parse_datetime_in;
use eos_data::{DataError, Result};
use eos_http::app::{HandlerResult, Reply};
use eos_http::eosroutes::RouteRow;
use eos_http::params::{Arguments, Signature};
use eos_http::problem::{EosProblem, Raised};
use eos_http::request::Request;
use eos_pydantic::schema::Type;
use eos_pydantic::value::{EnumClass, EnumKind, Value};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_duration};
use eos_time::duration::Duration;
use eos_time::pystr;

use crate::{State, argument, defaulted, location_timezone, required, respond, series, text};

const GET: &str = "Measurement series retrieval failed";
const PUT: &str = "Measurement series merge failed";
const VALUE: &str = "Measurement value merge failed";
const DELETE: &str = "Measurement value delete range failed";
const DATA: &str = "Measurement data merge failed";
const FRAME: &str = "Measurement dataframe merge failed";

fn failure(title: &str, error: DataError) -> Raised {
    let status = if error.is_key_error() && title != VALUE {
        404
    } else if error.is_key_error()
        || error.is_value_error()
        || error.is_type_error()
        || error.class == "NotSupported"
        || (title == DATA && error.class == "NotImplementedError")
    {
        400
    } else {
        return Raised::other(&error.class, &error.py_str());
    };
    EosProblem::new(status, title, &error.py_str()).into()
}

fn check_key(sequence: &DataSequence, key: &str, title: &str) -> std::result::Result<(), Raised> {
    if !sequence.record_class().has_key(key) {
        // The extra s is part of the detail in fastapi_measurement_series_get.
        let noun = if title == GET {
            "measurementss"
        } else {
            "measurements"
        };
        return Err(
            EosProblem::new(404, title, &format!("Key '{key}' not found in {noun}")).into(),
        );
    }
    Ok(())
}

fn bounds(sig: Signature) -> std::result::Result<Signature, Raised> {
    Ok(sig
        .param(required("key", Type::Str)?)
        .param(defaulted(
            "start_datetime",
            Type::optional(Type::Str),
            Value::None,
        )?)
        .param(defaulted(
            "end_datetime",
            Type::optional(Type::Str),
            Value::None,
        )?))
}

fn duration(input: &str) -> Result<Duration> {
    match to_duration(&Input::Str(input.into()), &Input::None)? {
        Formatted::Value(d) => Ok(d),
        Formatted::Text(_) => Err(DataError::type_error("Expected duration")),
    }
}

fn read(
    row: &RouteRow,
    request: &Request,
    sequence: &mut DataSequence,
    zone: &str,
) -> HandlerResult {
    let literal =
        |choices: &[&str]| Type::Literal(choices.iter().copied().map(Value::from).collect());
    let processing = Type::Enum(EnumClass::new(
        "SeriesProcessing",
        EnumKind::StrMixin,
        vec![("RAW", "raw".into()), ("RESAMPLED", "resampled".into())],
    ));
    let args = bounds(Signature::new(row.1))?
        .param(defaulted(
            "interval",
            Type::optional(Type::Str),
            Value::None,
        )?)
        .param(defaulted(
            "fill_method",
            Type::optional(literal(&["linear", "time", "ffill", "bfill"])),
            Value::None,
        )?)
        .param(defaulted(
            "resample_method",
            literal(&["first", "mean", "interval_mean"]),
            "mean",
        )?)
        .param(defaulted("dropna", Type::Bool, true)?)
        .param(defaulted(
            "boundary",
            literal(&["strict", "context"]),
            "context",
        )?)
        .param(defaulted("align_to_interval", Type::Bool, false)?)
        .param(defaulted("processing", processing, "raw")?)
        .solve(request)?;
    let key = text(&args, "key")?;
    check_key(sequence, key, GET)?;
    let optional = |name| args.get(name).and_then(Value::as_str_like);
    let flag = |name| matches!(args.get(name), Some(Value::Bool(true)));
    let parsed = |name| {
        optional(name)
            .map(|text| parse_datetime_in(text, Some(zone)))
            .transpose()
            .map_err(|e| failure(GET, e))
    };
    let start = parsed("start_datetime")?;
    let end = parsed("end_datetime")?;
    let dropna = flag("dropna");
    let result = if text(&args, "processing")? == "raw" {
        sequence.key_to_raw_series(key, start.as_ref(), end.as_ref(), dropna)
    } else {
        let query = SeriesQuery {
            start,
            end,
            dropna,
            interval: optional("interval")
                .map(duration)
                .transpose()
                .map_err(|e| failure(GET, e))?,
            fill_method: optional("fill_method").map(str::to_owned),
            resample_method: text(&args, "resample_method")?.to_owned(),
            boundary: text(&args, "boundary")?.to_owned(),
            align_to_interval: flag("align_to_interval"),
        };
        sequence.key_to_series(key, &query)
    };
    respond(
        row,
        result
            .and_then(series::from_series)
            .map_err(|e| failure(GET, e))?,
        Type::Any,
    )
}

fn delete_bound(
    args: &Arguments,
    name: &str,
    which: &str,
    zone: &str,
) -> std::result::Result<Option<DateTime>, Raised> {
    args.get(name)
        .and_then(Value::as_str_like)
        .filter(|s| !s.is_empty())
        .map(|s| {
            parse_datetime_in(s, Some(zone)).map_err(|_| {
                EosProblem::new(400, DELETE, &format!("Invalid {which} datetime '{s}'")).into()
            })
        })
        .transpose()
}

// A list or series names the key once, but each stored record owns a copy.
// Check the expansion against the store's conversion budget before any write.
fn check_import_size(columns: impl Iterator<Item = (usize, usize)>) -> Result<()> {
    let mut keys = 0usize;
    let mut cells = 0usize;
    for (width, count) in columns {
        keys = keys.saturating_add(width.saturating_mul(count));
        cells = cells.saturating_add(count);
        if keys > 256 * 1024 * 1024 || cells > 2_000_000 {
            return Err(DataError::not_supported("Measurement import too large"));
        }
    }
    Ok(())
}

fn change(
    row: &RouteRow,
    request: &Request,
    sequence: &mut DataSequence,
    zone: &str,
) -> HandlerResult {
    let sig = Signature::new(row.1);
    let (args, title) = match row.2 {
        "fastapi_measurement_value_put" => (
            sig.param(required("datetime", Type::Str)?)
                .param(required("key", Type::Str)?)
                .param(required(
                    "value",
                    Type::Union(vec![Type::Float, Type::Str]),
                )?)
                .solve(request)?,
            VALUE,
        ),
        "fastapi_measurement_series_put" => {
            let sig = sig
                .param(required("key", Type::Str)?)
                .body(required("series", series::model())?);
            let args = import::with_naive_input_timezone(zone, || sig.solve(request))?;
            (args, PUT)
        }
        _ => (bounds(sig)?.solve(request)?, DELETE),
    };
    let key = text(&args, "key")?;
    let changed = match title {
        VALUE => {
            // Conversion precedes even the key check.
            let value = match argument(&args, "value")? {
                Value::Float(x) => *x,
                other => pystr::float(&other.str()).map_err(|_| {
                    EosProblem::new(
                        400,
                        VALUE,
                        &format!("Value '{}' cannot be converted to float", other.str()),
                    )
                })?,
            };
            check_key(sequence, key, title)?;
            let raw = text(&args, "datetime")?;
            let dt = parse_datetime_in(raw, Some(zone))
                .map_err(|_| EosProblem::new(400, VALUE, &format!("Invalid datetime '{raw}'")))?;
            sequence.update_value(&dt, vec![(key.into(), Value::Float(value))])
        }
        PUT => {
            check_key(sequence, key, title)?;
            series::to_series(argument(&args, "series")?).and_then(|s| {
                check_import_size(std::iter::once((key.len(), s.len())))?;
                sequence.key_from_series(key, &s)
            })
        }
        _ => {
            check_key(sequence, key, title)?;
            let start = delete_bound(&args, "start_datetime", "start", zone)?;
            let end = delete_bound(&args, "end_datetime", "end", zone)?;
            let reply = eos_http::exchange::deletion(
                request,
                DELETE,
                |limit| {
                    sequence
                        .key_to_raw_series(key, None, None, true)
                        .and_then(|s| s.after_deletion(start.as_ref(), end.as_ref(), limit))
                        .map_err(|e| failure(title, e))
                },
                |projected| {
                    respond(
                        row,
                        series::from_series(projected).map_err(|e| failure(title, e))?,
                        Type::Any,
                    )
                },
            )?;
            sequence
                .key_delete_by_datetime(key, start.as_ref(), end.as_ref())
                .map_err(|e| failure(title, e))?;
            return Ok(reply);
        }
    };
    let snapshot = changed
        .and_then(|()| sequence.key_to_raw_series(key, None, None, true))
        .and_then(series::from_series)
        .map_err(|e| failure(title, e))?;
    respond(row, snapshot, Type::Any)
}

/// core/coreabc.py:StartMixin.ems_start_datetime is lazy, shared across calls.
fn options(state: &mut State<'_>, needs_start: bool) -> Result<ImportOptions> {
    let mut options = ImportOptions::default();
    if needs_start {
        options.ems_start = Some(
            state
                .ems
                .ensure_start_datetime(state.config)
                .map_err(|e| DataError::new(e.class, e.message))?,
        );
    }
    Ok(options)
}

fn import(row: &RouteRow, request: &Request, state: &mut State<'_>, zone: &str) -> HandlerResult {
    let frame = row.2 == "fastapi_measurement_dataframe_put";
    let (title, model) = if frame {
        (FRAME, import::datetime_dataframe_model())
    } else {
        (DATA, import::datetime_data_model())
    };
    let sig = Signature::new(row.1).body(required("data", Type::Model(model))?);
    let args = import::with_naive_input_timezone(zone, || sig.solve(request))?;
    let data = argument(&args, "data")?;
    let conversion = |e: DataError| EosProblem::new(400, title, &e.py_str());
    let result = if frame {
        // to_dataframe discovers columns by scanning previously seen names.
        // The validator has already checked that every row has the same keys.
        if let Value::Model(model) = data
            && let Some(Value::Dict(rows)) = model.get("data")
            && let Some((_, Value::Dict(first))) = rows.iter().next()
            && first.len() > 4096
        {
            return Err(EosProblem::new(400, FRAME, "Too many measurement columns").into());
        }
        eos_http::exchange::check_column(request, FRAME, |column| {
            state
                .measurement
                .sequence
                .record_keys_writable()
                .iter()
                .any(|key| key == column)
        })?;
        let df = import::to_measurement_dataframe(data).map_err(conversion)?;
        let options = options(state, df.index.is_none()).map_err(|e| failure(title, e))?;
        state
            .measurement
            .sequence
            .import_from_dataframe(&df, &options)
    } else {
        let dict = import::datetime_data_to_dict(data).map_err(conversion)?;
        if let Value::Dict(columns) = &dict {
            check_import_size(columns.iter().filter_map(|(name, values)| match values {
                Value::List(items) => Some((name.as_str_like()?.len(), items.len())),
                _ => None,
            }))
            .map_err(conversion)?;
        }
        let needs_start = matches!(&dict, Value::Dict(d) if d.get_str("start_datetime").is_none());
        let options = options(state, needs_start).map_err(|e| failure(title, e))?;
        state.measurement.sequence.import_from_dict(&dict, &options)
    };
    result.map_err(|e| failure(title, e))?;
    Ok(Reply::Content(Value::None))
}

pub(super) fn handle(row: &RouteRow, request: &Request, state: &mut State<'_>) -> HandlerResult {
    let zone = location_timezone(state.config)?;
    match row.2 {
        "fastapi_measurement_keys_get" => {
            let mut keys = state.measurement.sequence.record_keys();
            keys.sort();
            Ok(Reply::Content(Value::List(
                keys.into_iter().map(Value::Str).collect(),
            )))
        }
        "fastapi_measurement_series_get" => {
            read(row, request, &mut state.measurement.sequence, &zone)
        }
        "fastapi_measurement_value_put"
        | "fastapi_measurement_series_put"
        | "fastapi_measurement_range_delete" => {
            change(row, request, &mut state.measurement.sequence, &zone)
        }
        "fastapi_measurement_dataframe_put" | "fastapi_measurement_data_put" => {
            import(row, request, state, &zone)
        }
        _ => Err(Raised::other("RuntimeError", "Unknown measurement route")),
    }
}

#[cfg(test)]
mod tests {
    use super::check_import_size;

    #[test]
    fn import_budget_includes_every_repeated_key() {
        assert!(check_import_size([(32, 20_000), (64, 20_000)].into_iter()).is_ok());
        assert!(check_import_size([(4096, 40_000), (4096, 40_000)].into_iter()).is_err());
        assert!(check_import_size([(usize::MAX, 2)].into_iter()).is_err());
        assert!(check_import_size([(1, 2_000_001)].into_iter()).is_err());
    }
}
