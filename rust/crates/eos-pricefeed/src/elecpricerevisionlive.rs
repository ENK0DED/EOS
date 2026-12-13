//! `prediction/elecpricerevisionlive.py`: immutable daily issues and band correction.
use crate::{
    DataError, Result,
    elecpricerevision::*,
    service::{bounded, date},
};
use eos_data::timestamp::{datetime_in, datetime_utc, instant_us};
use eos_time::datetimeutil::Input;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

/// Observations that may be used for training even if no valid fit was available.
pub const OBSERVED_ISSUE_STATUSES: [&str; 5] = [
    "revision",
    "profile_fallback",
    "missing_weekly_fit",
    "incompatible_weekly_fit",
    "invalid_weekly_fit",
];

/// An hour from stage A, all powers in MW.
pub struct StageHour {
    /// Days since the issue.
    pub horizon: i64,
    /// Residual, load, onshore and offshore wind, and PV.
    pub mw: [f64; 5],
}

/// Forecast values passed by the residual-load engine.
pub struct ForecastHour {
    /// UTC microseconds.
    pub stamp: i64,
    /// Point price in ct/kWh.
    pub point: f64,
    /// Residual load in MW.
    pub residual: f64,
    /// Applied price adjustment, when distinct anchors are active.
    pub adjustment: Option<f64>,
}

/// Residual-load pricing curve for an ordered grid.
pub type PriceCurve<'a> = dyn Fn(&[(i64, f64)]) -> Result<Vec<f64>> + 'a;

/// Inputs to `correct`. The stage and curve callbacks close over the engine,
/// its inputs, knowledge and month and are only invoked for a new observed issue.
pub struct RevisionInputs<'a> {
    /// Engine folder.
    pub folder: &'a Path,
    /// ISO market day.
    pub issue: &'a str,
    /// Published day-ahead prices by UTC microsecond.
    pub known: &'a BTreeMap<i64, f64>,
    /// Original point forecast.
    pub forecast: &'a [ForecastHour],
    /// Single undamped anchor.
    pub offset: f64,
    /// Price bands in target-hour order.
    pub quantiles: Option<&'a [Vec<f64>]>,
    /// Stage A predictions by UTC microsecond.
    pub stage: &'a dyn Fn() -> Result<BTreeMap<i64, StageHour>>,
    /// Price curve evaluated on a grid of timestamp and residual load.
    pub curve: &'a PriceCurve<'a>,
}

/// Replacement fields of the forecast, optional shifted bands, and issue metadata.
pub struct Correction {
    /// Prices in ct/kWh.
    pub point: Vec<f64>,
    /// Corrected bands.
    pub quantiles: Option<Vec<Vec<f64>>>,
    /// Diagnostic fields returned by the reference.
    pub meta: Value,
}

fn io_error(error: io::Error) -> DataError {
    DataError::new("OSError", error.to_string())
}

fn read(path: &Path) -> Result<Value> {
    // Opening a FIFO for reading could block before we get a file handle.
    if !fs::metadata(path).map_err(io_error)?.is_file() {
        return Err(DataError::value("invalid issue file"));
    }
    let mut bytes = Vec::new();
    let file = File::open(path).map_err(io_error)?;
    if !file.metadata().map_err(io_error)?.is_file() {
        return Err(DataError::value("invalid issue file"));
    }
    file.take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    serde_json::from_str(bounded(&bytes)?).map_err(|e| DataError::value(e.to_string()))
}

// Publish the complete, flushed file without replacing a concurrent winner.
fn write(path: &Path, doc: &Value) -> Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), id));
    let mut file = File::create_new(&tmp).map_err(io_error)?;
    let result = (|| -> io::Result<()> {
        serde_json::to_writer(&mut file, doc)?;
        file.flush()?;
        file.sync_all()?;
        match fs::hard_link(&tmp, path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            other => other,
        }
    })();
    let cleanup = fs::remove_file(tmp);
    result.and(cleanup).map_err(io_error)
}

fn read_issue(folder: &Path, day: &str) -> Result<Value> {
    let doc = read(&folder.join(format!("issue-{day}.json")))?;
    if doc["basis_version"] != BASIS_VERSION || doc["issue"] != day {
        return Err(DataError::value("issue identity or basis differs"));
    }
    Ok(doc)
}

fn weights(folder: &Path, week: &str) -> (Option<Value>, &'static str) {
    let path = folder.join(format!("weights-{week}.json"));
    if matches!(path.try_exists(), Ok(false)) {
        return (None, "missing_weekly_fit");
    }
    let Ok(data) = read(&path) else {
        return (None, "invalid_weekly_fit");
    };
    if data["week"] != week || data["basis_version"] != BASIS_VERSION || !data["models"].is_object()
    {
        return (None, "incompatible_weekly_fit");
    }
    if !(2..=5).any(|h| {
        ["half", "revision"]
            .iter()
            .any(|key| !data["models"][h.to_string()][key].is_null())
    }) {
        return (None, "invalid_weekly_fit");
    }
    (Some(data), "revision")
}

fn stamps(doc: &Value) -> Result<Vec<i64>> {
    let Some(times) = doc["hours"].as_array().filter(|v| v.len() <= 128) else {
        return Err(DataError::value("invalid issue hours"));
    };
    times
        .iter()
        .map(|t| {
            instant_us(&date(
                Input::Str(
                    t.as_str()
                        .ok_or_else(|| DataError::value("invalid issue timestamp"))?
                        .into(),
                ),
                "UTC",
            )?)
        })
        .collect()
}

fn read_frame(doc: &Value) -> Option<Vec<Row>> {
    let stamps = stamps(doc).ok()?;
    let raw = &doc["raw"];
    for key in COMPONENTS
        .into_iter()
        .chain(["horizon", "anchor", "curve_up10", "curve_down10"])
    {
        if raw[key].as_array()?.len() != stamps.len() {
            return None;
        }
    }
    stamps
        .into_iter()
        .enumerate()
        .map(|(i, stamp)| {
            let number = |key: &str| raw[key][i].as_f64();
            let mut components = [0.0; 6];
            for (v, key) in components.iter_mut().zip(COMPONENTS) {
                *v = number(key)?;
            }
            Some(Row {
                stamp,
                components,
                horizon: number("horizon")? as i64,
                anchor: number("anchor")?,
                up: number("curve_up10")?,
                down: number("curve_down10")?,
            })
        })
        .collect()
}

fn iso(us: i64) -> Result<String> {
    Ok(datetime_utc(us)?.isoformat('T')?)
}

fn raw_frame(rows: &[Row]) -> Value {
    let mut raw = json!({
        "anchor":rows.iter().map(|r|r.anchor).collect::<Vec<_>>(),
        "horizon":rows.iter().map(|r|r.horizon).collect::<Vec<_>>(),
        "curve_up10":rows.iter().map(|r|r.up).collect::<Vec<_>>(),
        "curve_down10":rows.iter().map(|r|r.down).collect::<Vec<_>>()
    });
    for (i, key) in COMPONENTS.iter().enumerate() {
        raw[key] = json!(rows.iter().map(|r| r.components[i]).collect::<Vec<_>>());
    }
    raw
}

fn publish(
    inputs: &RevisionInputs<'_>,
    folder: &Path,
    path: &Path,
    issue: &str,
) -> Result<Option<&'static str>> {
    let day = market_day(issue)?;
    let now = datetime_in(eos_time::context::now_us(), ZONE)?;
    if now.to_date_string()? != issue || now.n.hour < 13 {
        return Ok(Some("awaiting_observed_issue"));
    }
    let week = monday(&day)?;
    let (fit, mut status) = weights(folder, &week);
    let published = grid(&shift(&day, 1)?)?;
    let prices: Vec<_> = published
        .iter()
        .map(|t| inputs.known.get(t).copied().unwrap_or(f64::NAN))
        .collect();
    if prices.iter().any(|v| !v.is_finite()) {
        return Ok(Some("incomplete_published_day"));
    }
    let stage = (inputs.stage)()?;
    let resid = |delta: f64| {
        inputs
            .forecast
            .iter()
            .map(|r| (r.stamp, r.residual + delta))
            .collect::<Vec<_>>()
    };
    let curve = |values: &[(i64, f64)]| -> Result<Vec<f64>> {
        let out = (inputs.curve)(values)?;
        if out.len() != values.len() {
            return Err(DataError::value("curve grid mismatch"));
        }
        Ok(out)
    };
    let base = curve(&resid(0.0))?;
    let known: Vec<_> = published
        .iter()
        .map(|&t| (t, stage.get(&t).map_or(f64::NAN, |r| r.mw[0])))
        .collect();
    let d1_curve = curve(&known)?;
    let up = curve(&resid(10000.0))?;
    let down = curve(&resid(-10000.0))?;
    let d1: Vec<_> = published
        .iter()
        .zip(&prices)
        .zip(&d1_curve)
        .map(|((&stamp, &actual), &curve)| Published {
            stamp,
            actual,
            curve,
        })
        .collect();
    let mut frame = Vec::new();
    let mut adjustments = Vec::new();
    for (i, row) in inputs.forecast.iter().enumerate() {
        let Some(sa) = stage.get(&row.stamp) else {
            return Ok(Some("incomplete_inputs"));
        };
        let damp = damping(sa.horizon);
        let adjustment = row.adjustment.unwrap_or(damp * inputs.offset);
        let anchor = if row.adjustment.is_some() {
            adjustment / damp
        } else {
            inputs.offset
        };
        adjustments.push(adjustment);
        let [_, load, on, off, pv] = sa.mw;
        let components = [
            row.point,
            row.residual / 1000.0,
            load / 1000.0,
            on / 1000.0,
            off / 1000.0,
            pv / 1000.0,
        ];
        let (up, down) = (up[i] - base[i], base[i] - down[i]);
        if components
            .into_iter()
            .chain([anchor, up, down, adjustment])
            .any(|v| !v.is_finite())
            || d1_curve.iter().any(|v| !v.is_finite())
        {
            return Ok(Some("incomplete_inputs"));
        }
        frame.push(Row {
            stamp: row.stamp,
            components,
            horizon: sa.horizon,
            anchor,
            up,
            down,
        });
    }
    let previous = read_issue(folder, &shift(&day, -1)?.to_date_string()?)
        .ok()
        .and_then(|d| read_frame(&d));
    if feature_frame(&frame, &d1, previous.as_deref(), issue)?.is_none() {
        return Ok(Some("incomplete_hours"));
    }
    let mut corrected: Vec<_> = inputs.forecast.iter().map(|r| r.point).collect();
    if let Some(weights) = fit {
        match apply_revision(&frame, &d1, previous.as_deref(), &weights, issue) {
            Ok(prices) if prices.iter().all(|v| v.is_finite()) => {
                corrected = prices;
                status = if previous.is_some() {
                    "revision"
                } else {
                    "profile_fallback"
                };
            }
            _ => status = "invalid_weekly_fit",
        }
    }
    let doc = json!({
        "issue":issue,"basis_version":BASIS_VERSION,"status":status,"observed_at":now.isoformat('T')?,
        "hours":frame.iter().map(|r|iso(r.stamp)).collect::<Result<Vec<_>>>()?,
        "raw":raw_frame(&frame),"anchor_adjustment_ct":adjustments,
        "d1_hours":published.into_iter().map(iso).collect::<Result<Vec<_>>>()?,
        "d1":{"actual":prices,"curve":d1_curve},"corrected":corrected,
        "had_previous":previous.is_some(),"week":week
    });
    write(path, &doc)?;
    Ok(None)
}

// WAITING (residual load): the engine supplies Stage A and the curve.
/// Apply or publish today's observed correction. The first publication wins.
/// Shift every quantile by exactly the change in point price.
pub fn correct(inputs: &RevisionInputs<'_>) -> Result<Correction> {
    if inputs.forecast.len() > 128
        || inputs.quantiles.is_some_and(|bands| {
            bands.len() > 128 || bands.iter().any(|v| v.len() != inputs.forecast.len())
        })
    {
        return Err(DataError::value("invalid revision grid"));
    }
    let folder = inputs.folder.join(format!("revision_{BASIS_VERSION}"));
    fs::create_dir_all(&folder).map_err(io_error)?;
    let day = market_day(inputs.issue)?.to_date_string()?;
    let path = folder.join(format!("issue-{day}.json"));
    let mut result = Correction {
        point: inputs.forecast.iter().map(|r| r.point).collect(),
        quantiles: inputs.quantiles.map(<[_]>::to_vec),
        meta: Value::Null,
    };
    if !path.exists()
        && let Some(status) = publish(inputs, &folder, &path, &day)?
    {
        result.meta = json!({"status":status});
        return Ok(result);
    }
    let Ok(doc) = read_issue(&folder, &day) else {
        result.meta = json!({"status":"incompatible_issue"});
        return Ok(result);
    };
    result.meta = json!({});
    for key in [
        "status",
        "basis_version",
        "observed_at",
        "had_previous",
        "week",
    ] {
        result.meta[key] = doc.get(key).ok_or_else(|| DataError::key(key))?.clone();
    }
    if !matches!(
        doc["status"].as_str(),
        Some("revision" | "profile_fallback")
    ) {
        return Ok(result);
    }
    if !inputs.forecast.iter().map(|r| r.stamp).eq(stamps(&doc)?) {
        return Err(DataError::value("issue grid mismatch"));
    }
    let corrected = doc["corrected"]
        .as_array()
        .filter(|v| v.len() == result.point.len())
        .ok_or_else(|| DataError::value("invalid issue prices"))?;
    for (i, (price, new)) in result.point.iter_mut().zip(corrected).enumerate() {
        let new = new
            .as_f64()
            .ok_or_else(|| DataError::value("invalid price"))?;
        if let Some(bands) = &mut result.quantiles {
            for band in bands {
                band[i] += new - *price;
            }
        }
        *price = new;
    }
    Ok(result)
}
