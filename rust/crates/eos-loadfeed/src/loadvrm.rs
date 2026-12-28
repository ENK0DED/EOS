//! prediction/loadvrm.py and the common VRM request of pvforecastvrm.py.
use crate::support::*;
use eos_data::{DataError, Result, sequence::DataSequence};
use eos_numeric::py;
use eos_pydantic::{
    schema::{Field, ModelBuilder, Type},
    value::{ModelInstance, Value},
};
use eos_requests::Transport;
use eos_time::{datetime::DateTime, datetimeutil::Input};

/// LoadVrm.provider_id.
pub const ID: &str = "LoadVrm";
/// Inputs of either VRM provider, with the corresponding validated common settings.
pub struct VrmInputs<'a> {
    /// LoadCommonSettings or PVForecastCommonSettings.
    pub settings: &'a ModelInstance,
    /// Local EMS start.
    pub start: &'a DateTime,
    /// Prediction hours.
    pub hours: i64,
    /// Location zone.
    pub zone: Option<&'a str>,
}
/// What tells the two VRM providers apart.
pub struct VrmSeries {
    /// The module of their messages below `akkudoktoreos`.
    pub module: &'static str,
    /// The records of the answer.
    pub key: &'static str,
    /// The start of the message of an update.
    pub updating: &'static str,
    /// The start of the message of a failed request.
    pub failed: &'static str,
    /// The error of a failed request.
    pub error: &'static str,
    /// The start of the message of an answer that is not valid.
    pub invalid: &'static str,
}
const LOAD: VrmSeries = VrmSeries {
    module: "prediction.loadvrm",
    key: "vrm_consumption_fc",
    updating: "Updating Load forecast from VRM",
    failed: "Error during VRM API request",
    error: "Failed to fetch load forecast from VRM API",
    invalid: "VRM-API schema validation failed",
};
/// Validate both mandatory series before returning the requested one.
pub fn parse(body: &[u8], kind: &VrmSeries) -> Result<Vec<(i64, f64)>> {
    let series = Type::list(Type::Tuple(vec![Type::Int, Type::Float]));
    let records = ModelBuilder::new("VrmForecastRecords")
        .field("vrm_consumption_fc", series.clone(), Field::required())
        .field("solar_yield_forecast", series, Field::required())
        .build();
    let schema = ModelBuilder::new("VrmForecastResponse")
        .field("success", Type::Bool, Field::required())
        .field("records", Type::Model(records), Field::required())
        .field(
            "totals",
            Type::dict(Type::Any, Type::Any),
            Field::required(),
        )
        .build();
    let model = validate(&schema, body, false).inspect_err(|e| {
        eos_log::error!(kind.module, "{}:\n{}", kind.invalid, e.message);
    })?;
    let values = list(field(field(&model, "records"), kind.key));
    if values.len() > MAX_ROWS {
        return Err(limit());
    }
    values
        .iter()
        .map(|pair| {
            if let Value::Tuple(v) = pair
                && let [Value::Int(ms), Value::Float(w)] = v.as_slice()
            {
                return Ok((ms.as_i64().ok_or_else(limit)?, *w));
            }
            Err(DataError::value("Invalid forecast pair"))
        })
        .collect()
}
/// Request the statistics from local midnight to EMS start plus the horizon, with a
/// timestamp before parsing the returned series.
pub fn forecast_tracked(
    i: &VrmInputs<'_>,
    t: &dyn Transport,
    kind: &VrmSeries,
    received: &mut Option<DateTime>,
) -> Result<Vec<(i64, f64)>> {
    let vrm = section(i.settings, "vrm")?;
    let site = field(vrm, "site_id").str();
    let token = field(vrm, "token").str();
    let start = i.start.start_of("day")?;
    let end = hours(i.start, i.hours)?;
    eos_log::info!(
        kind.module,
        "{}: {} to {}",
        kind.updating,
        start.str()?,
        end.str()?
    );
    let (start, end) = (start.timestamp()? as i64, end.timestamp()? as i64);
    let url = format!(
        "https://vrmapi.victronenergy.com/v2/installations/{site}/stats?type=forecast&start={start}&end={end}&interval=hours"
    );
    let r = request_logged(
        t,
        &url,
        &[
            ("X-Authorization", &format!("Token {token}")),
            ("Content-Type", "application/json"),
        ],
        30,
        None,
        &Failure {
            module: kind.module,
            message: kind.failed,
            error: kind.error,
        },
    )?;
    *received = Some(datetime(Input::None, i.zone)?);
    parse(&r.content, kind)
}
/// _ts_to_datetime from milliseconds.
pub fn timestamp(ms: i64, zone: Option<&str>) -> Result<DateTime> {
    datetime(Input::Float(ms as f64 / 1000.), zone)
}
/// LoadVrm._update_data. Return the update time for the provider.
pub fn update(seq: &mut DataSequence, i: &VrmInputs<'_>, t: &dyn Transport) -> Result<DateTime> {
    update_tracked(seq, i, t, &mut None)
}

/// Report the HTTP receipt even if response validation or a later write fails.
pub fn update_tracked(
    seq: &mut DataSequence,
    i: &VrmInputs<'_>,
    t: &dyn Transport,
    received: &mut Option<DateTime>,
) -> Result<DateTime> {
    for (ms, power) in forecast_tracked(i, t, &LOAD, received)? {
        seq.update_value(
            &timestamp(ms, i.zone)?,
            vec![(crate::POWER.into(), py::round_digits(power, 2).into())],
        )?;
    }
    datetime(Input::None, i.zone)
}
