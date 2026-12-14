//! `server/eos.py:fastapi_prediction_{series,list,dataframe}_get` and range deletion.
use super::{
    DefaultArg, State, data_problem, flag, internal, object, optional, parameter, problem,
    response, text, timezone,
};
use eos_data::{
    DataError, Result as DataResult,
    import::{Frame, datetime_dataframe_model},
    record::RecordClass,
    sequence::{DataSequence, SeriesQuery},
    series::{Column, Series},
    timestamp::{DbTimestamp, datetime_utc, parse_datetime},
};
use eos_http::{
    app::HandlerResult,
    eosroutes::RouteRow,
    params::{Arguments, Signature},
    problem::{HttpException, Raised},
    request::Request,
};
use eos_prediction::Window;
use eos_pydantic::{
    schema::{Field, Type},
    value::{Dict, EnumClass, EnumKind, Value},
};
use eos_time::{
    datetime::DateTime,
    datetimeutil::{Formatted, Input, to_duration},
    duration::Duration,
    tz::TzArg,
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Read {
    Series,
    List,
    Frame,
}

fn bounds(signature: Signature) -> Result<Signature, Raised> {
    Ok(signature
        .param(optional("start_datetime", Type::Str)?)
        .param(optional("end_datetime", Type::Str)?))
}

fn signature(row: &RouteRow, kind: Read) -> Result<Signature, Raised> {
    let literal =
        |choices: &[&str]| Type::Literal(choices.iter().copied().map(Value::from).collect());
    let key = if kind == Read::Frame {
        parameter("keys", Type::list(Type::Str), DefaultArg::Required)?
    } else {
        parameter("key", Type::Str, DefaultArg::Required)?
    };
    let mut signature = bounds(Signature::new(row.1).param(key))?
        .param(optional("interval", Type::Str)?)
        .param(optional(
            "fill_method",
            literal(&["linear", "time", "ffill", "bfill"]),
        )?)
        .param(parameter(
            "resample_method",
            literal(&["first", "mean", "interval_mean"]),
            DefaultArg::Value("mean".into()),
        )?)
        .param(parameter(
            "dropna",
            Type::Bool,
            DefaultArg::Value(Value::Bool(true)),
        )?)
        .param(parameter(
            "boundary",
            literal(&["strict", "context"]),
            DefaultArg::Value("context".into()),
        )?)
        .param(parameter(
            "align_to_interval",
            Type::Bool,
            DefaultArg::Value(Value::Bool(false)),
        )?);
    if kind == Read::Series {
        let processing = EnumClass::new(
            "SeriesProcessing",
            EnumKind::StrMixin,
            vec![("RAW", "raw".into()), ("RESAMPLED", "resampled".into())],
        );
        signature = signature.param(parameter(
            "processing",
            Type::Enum(processing),
            DefaultArg::Value("raw".into()),
        )?);
    }
    Ok(signature)
}

fn bound(
    args: &Arguments,
    side: &str,
    title: Option<&str>,
    deleting: bool,
) -> Result<Option<DateTime>, Raised> {
    let Some(value) =
        text(args, &format!("{side}_datetime")).filter(|v| !deleting || !v.is_empty())
    else {
        return Ok(None);
    };
    parse_datetime(value).map(Some).map_err(|e| {
        // The frame handler resolves its bounds outside its HTTPException block.
        if let Some(title) = title {
            problem(400, title, &format!("Invalid {side} datetime '{value}'"))
        } else {
            internal(e)
        }
    })
}

pub(super) fn interval(value: &str) -> DataResult<Duration> {
    match to_duration(&Input::Str(value.to_owned()), &Input::None)? {
        Formatted::Value(d) => Ok(d),
        Formatted::Text(_) => Err(DataError::runtime("Expected a duration")),
    }
}

fn frame_failure(key: &str, e: DataError) -> Raised {
    HttpException::new(
        400,
        &format!("Error on prediction dataframe for '{key}': {}", e.py_str()),
    )
    .into()
}

fn keys(args: &Arguments, state: &State<'_>, title: Option<&str>) -> Result<Vec<String>, Raised> {
    let keys = match args.get("keys") {
        Some(Value::List(values)) => values.iter().map(Value::str).collect(),
        _ => vec![text(args, "key").ok_or_else(|| internal(()))?.to_owned()],
    };
    let available = state.prediction.record_keys(state.config);
    for key in &keys {
        if !available.contains(key) {
            let Some(title) = title else {
                return Err(
                    HttpException::new(404, &format!("Key '{key}' is not available.")).into(),
                );
            };
            return Err(problem(
                404,
                title,
                &format!("Key '{key}' not found in predictions"),
            ));
        }
    }
    Ok(keys)
}

// Every enabled record exposes date_time. pandas converts this column to
// integer microseconds *before* resampling. Project only the requested window
// and its adjacent records, then let DataSequence handle the grid and fill.
fn timestamps(state: &mut State<'_>, query: &SeriesQuery) -> DataResult<Series> {
    let id = state
        .prediction
        .enabled_provider_ids(state.config)
        .first()
        .ok_or_else(|| DataError::key("date_time"))?
        .to_string();
    let sequence = &mut state.prediction.provider_by_id(&id)?.sequence;
    let mut start = query.start.clone();
    let mut end = query.end.clone();
    if query.boundary == "context" {
        if let Some(dt) = &start
            && let Some(prev) = sequence.db_previous_timestamp(DbTimestamp::from_datetime(dt)?)?
        {
            start = Some(prev.to_datetime()?);
        }
        if let Some(dt) = &end {
            let ts = DbTimestamp::from_datetime(dt)?;
            end = Some(
                sequence
                    .db_next_timestamp(ts)?
                    .unwrap_or(ts)
                    .after()
                    .to_datetime()?,
            );
        }
    }
    let index = sequence
        .key_to_raw_series("date_time", start.as_ref(), end.as_ref(), true)?
        .index;
    if index.len() > 250_000 {
        return Err(DataError::not_supported("Too many prediction timestamps"));
    }
    let class = RecordClass::new("PredictionTimestamp", None, &[], |b| {
        b.field("instant", Type::Int, Field::required())
    });
    let mut projected = DataSequence::new(class, "PredictionTimestamp");
    projected.key_from_series(
        "instant",
        &Series::new(None, index.clone(), Column::Int(index)),
    )?;
    projected.key_to_series("instant", query)
}

fn dataframe(state: &mut State<'_>, keys: &[String], mut query: SeriesQuery) -> DataResult<Frame> {
    let mut frame = state
        .prediction
        .keys_to_dataframe(state.config, keys, &query)?;
    if let Some(column) = frame.columns.iter_mut().find(|c| c.name == "date_time") {
        // With prediction.hours unset DataContainer infers the common end
        // from the latest record of *any* enabled provider.
        if query.end.is_none() {
            let ids: Vec<_> = state
                .prediction
                .enabled_provider_ids(state.config)
                .into_iter()
                .map(str::to_owned)
                .collect();
            let mut last = None;
            for id in ids {
                let provider = state.prediction.provider_by_id(&id)?;
                last = last.max(provider.sequence.db_timestamp_range()?.1);
            }
            query.end = last.map(|ts| ts.after().to_datetime()).transpose()?;
        }
        column.values = timestamps(state, &query)?.values;
    }
    Ok(frame)
}

pub(super) fn read(
    row: &RouteRow,
    request: &Request,
    state: &mut State<'_>,
    kind: Read,
) -> HandlerResult {
    let args = signature(row, kind)?.solve(request)?;
    const SERIES: &str = "Prediction datetime range series retrieval failed";
    const LIST: &str = "Prediction list retrieval failed";
    let title = match kind {
        Read::Series => Some(SERIES),
        Read::List => Some(LIST),
        Read::Frame => None,
    };
    let keys = keys(&args, state, title)?;
    // The dataframe exception names the last key from the availability loop.
    let key = keys.last().ok_or_else(|| internal(()))?;
    let start = match bound(&args, "start", title, false)? {
        Some(dt) => dt,
        None => state.runtime.start(state.config).map_err(internal)?,
    };
    let end = match bound(&args, "end", title, false)? {
        Some(dt) => Some(dt),
        None => {
            let slot = state.runtime.start(state.config).map_err(internal)?;
            Window::new(state.config, Some(&slot), 0)
                .map_err(internal)?
                .end_datetime
        }
    };
    // Even raw requests parse an explicit duration before ignoring it.
    let step = match text(&args, "interval") {
        Some(value) => Some(interval(value).map_err(|e| {
            if let Some(title) = title {
                problem(400, title, &format!("Invalid interval '{value}'"))
            } else {
                frame_failure(key, e)
            }
        })?),
        None if kind == Read::Frame => None,
        None => Some(interval("1 hour").map_err(internal)?),
    };
    let query = SeriesQuery {
        start: Some(start),
        end,
        interval: step,
        fill_method: text(&args, "fill_method").map(str::to_owned),
        resample_method: text(&args, "resample_method").unwrap_or("mean").into(),
        dropna: flag(&args, "dropna"),
        boundary: text(&args, "boundary").unwrap_or("context").into(),
        align_to_interval: flag(&args, "align_to_interval"),
    };
    match kind {
        Read::Frame => {
            let frame = dataframe(state, &keys, query).map_err(|e| frame_failure(key, e))?;
            let zone = timezone(state.config)?.unwrap_or_else(|| "UTC".into());
            response(
                row,
                Type::Model(datetime_dataframe_model()),
                frame_value(&frame, &zone).map_err(internal)?,
            )
        }
        Read::List => {
            let array = if key == "date_time" {
                timestamps(state, &query).map(|s| s.values.to_array())
            } else {
                state.prediction.key_to_array(state.config, key, &query)
            }
            .map_err(|e| data_problem(LIST, e))?;
            response(row, Type::list(Type::Any), Value::List(array.to_values()))
        }
        Read::Series => {
            let series = if text(&args, "processing") == Some("raw") {
                state.prediction.key_to_raw_series(
                    state.config,
                    key,
                    query.start.as_ref(),
                    query.end.as_ref(),
                    query.dropna,
                )
            } else if key == "date_time" {
                timestamps(state, &query)
            } else {
                state.prediction.key_to_series(state.config, key, &query)
            };
            series_response(row, series, SERIES)
        }
    }
}

pub(super) fn delete(row: &RouteRow, request: &Request, state: &mut State<'_>) -> HandlerResult {
    const TITLE: &str = "Prediction value delete range failed";
    let args =
        bounds(Signature::new(row.1).param(parameter("key", Type::Str, DefaultArg::Required)?))?
            .solve(request)?;
    let keys = keys(&args, state, Some(TITLE))?;
    let key = keys.first().ok_or_else(|| internal(()))?;
    let start = bound(&args, "start", Some(TITLE), true)?;
    let end = bound(&args, "end", Some(TITLE), true)?;
    // Finish encoding before changing any provider. A client asking for a
    // receipt never needs to materialize the rest of the history.
    let reply = if request.header("prefer").as_deref() == Some("return=minimal") {
        Ok(eos_http::app::Reply::Response(
            eos_http::response::Response::json_bytes(
                200,
                br#"{"deleted":true}"#.to_vec(),
                &[("preference-applied", "return=minimal")],
            ),
        ))
    } else {
        let before = state
            .prediction
            .key_to_raw_series(state.config, key, None, None, true)
            .map_err(|e| data_problem(TITLE, e))?;
        let bounds = |d: Option<&DateTime>| {
            d.map(DbTimestamp::from_datetime)
                .transpose()
                .map_err(|e| data_problem(TITLE, e))
        };
        let (lo, hi) = (bounds(start.as_ref())?, bounds(end.as_ref())?);
        let mut index = Vec::new();
        let mut values = Vec::new();
        for (i, &us) in before.index.iter().enumerate() {
            let ts = DbTimestamp::from_instant(us);
            if lo.is_some_and(|s| ts < s) || hi.is_some_and(|e| ts >= e) {
                if index.len() == 500_000 {
                    return Err(problem(
                        413,
                        TITLE,
                        "More than 500000 values would remain. Retry with Prefer: return=minimal.",
                    ));
                }
                index.push(us);
                values.push(before.values.get(i).ok_or_else(|| internal(()))?);
            }
        }
        series_response(
            row,
            Ok(Series::new(
                Some(key.to_owned()),
                index,
                Column::infer(values),
            )),
            TITLE,
        )
    }?;
    state
        .prediction
        .key_delete_by_datetime(state.config, key, start.as_ref(), end.as_ref())
        .map_err(|e| data_problem(TITLE, e))?;
    Ok(reply)
}

fn series_response(row: &RouteRow, series: DataResult<Series>, title: &str) -> HandlerResult {
    let value = series
        .and_then(|s| series_value(&s))
        .map_err(|e| data_problem(title, e))?;
    response(row, Type::Any, value)
}

// core/pydantic.py:PydanticDateTimeSeries.from_series sees a UTC DatetimeIndex.
// With no samples the reference leaves the zone unset.
fn series_value(series: &Series) -> DataResult<Value> {
    if series.len() > 500_000 {
        return Err(DataError::not_supported(
            "Prediction series too large to serialize",
        ));
    }
    let mut data = Dict::new();
    let mut dtype = series.values.dtype().to_owned();
    for (i, &us) in series.index.iter().enumerate() {
        let key = datetime_utc(us)?.to_iso8601_string()?;
        let value = series
            .values
            .get(i)
            .ok_or_else(|| DataError::value("Missing series value"))?;
        let value = if let Some(dt) = eos_pydantic_time::objects::as_datetime(&value) {
            if i == 0
                && let Some(zone) = dt.timezone_name()
            {
                dtype = format!("datetime64[us, {zone}]");
            }
            Value::Str(dt.to_iso8601_string()?)
        } else {
            value
        };
        data.insert(Value::Str(key), value);
    }
    Ok(object([
        ("data", Value::Dict(data)),
        ("dtype", dtype.into()),
        (
            "tz",
            if series.is_empty() {
                Value::None
            } else {
                "UTC".into()
            },
        ),
    ]))
}

// core/pydantic.py:PydanticDateTimeDataFrame.from_dataframe forces the site zone.
fn frame_value(frame: &Frame, zone: &str) -> DataResult<Value> {
    let mut data = Dict::new();
    let mut dtypes = Dict::new();
    let mut date_columns = Vec::new();
    let tz = TzArg::Name(zone.to_owned());
    let index = frame.index.as_deref().unwrap_or_default();
    // Bound the wider row dictionaries and their validation copies separately
    // from eos-data's compact typed arrays.
    let name_bytes = frame
        .columns
        .iter()
        .fold(0usize, |n, c| n.saturating_add(c.name.len()));
    if name_bytes.saturating_mul(index.len()) > 32 * 1024 * 1024
        || index
            .len()
            .saturating_mul(frame.columns.len().saturating_add(1))
            > 500_000
    {
        return Err(DataError::not_supported(
            "Prediction frame too large to serialize",
        ));
    }
    for column in &frame.columns {
        dtypes.insert(column.name.clone().into(), column.values.dtype().into());
        if column.datetime {
            date_columns.push(column.name.clone().into());
        }
    }
    for (i, dt) in index.iter().enumerate() {
        let mut row = Dict::new();
        for column in &frame.columns {
            let value = column
                .values
                .get(i)
                .ok_or_else(|| DataError::value("Missing dataframe value"))?;
            row.insert(column.name.clone().into(), value);
        }
        data.insert(
            Value::Str(dt.in_timezone(&tz)?.to_iso8601_string()?),
            Value::Dict(row),
        );
    }
    Ok(object([
        ("data", Value::Dict(data)),
        ("dtypes", Value::Dict(dtypes)),
        ("tz", zone.into()),
        ("datetime_columns", Value::List(date_columns)),
    ]))
}
