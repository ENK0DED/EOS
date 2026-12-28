//! Forecast, calibration and asynchronous refresh (elecpriceresidualloadengine.py).
use crate::{
    Error, Result,
    cache::{DataCache, read},
    cal::{DAY, Day, Ns, SECOND, iso_utc},
    core::*,
    data,
    frame::{Frame, Series},
};
use eos_coremodel::pyjson;
use eos_elecprice::calibration::{self, Quantiles};
use eos_pricefeed::{DataError, elecpricerevisionlive as live};
use eos_pydantic::value::{Dict, Value};
use eos_requests::Transport;
use eos_time::{context, datetimeutil::Input, timedelta::Num};
use serde_json::{Value as Json, json};
use std::{cell::RefCell, collections::BTreeMap, sync::Arc, thread, time::Duration};

const MODULE: &str = "prediction.elecpriceresidualloadengine";

fn now() -> Ns {
    context::now_us().saturating_mul(1000)
}
const WEATHER_REFRESH: Ns = 21600 * SECOND;
const SMARD_REFRESH: Ns = 10800 * SECOND;
const BACKOFF: Ns = 1800 * SECOND;

/// A complete point forecast and any available U3 uncertainty bands.
#[derive(Clone, Debug)]
pub struct ForecastOutcome {
    /// Prices and anchor for D+2 to D+5.
    pub forecast: DayForecast,
    /// Month actually used, possibly the previous month.
    pub model_month: Day,
    /// Five quantiles in ct/kWh.
    pub quantiles: Option<Quantiles>,
    /// Missing history or non-finite scenarios.
    pub uncertainty_reason: Option<String>,
    /// Calibration diagnostics for finite scenarios.
    pub calibration: Option<Json>,
    /// Daily revision diagnostics.
    pub revision: Json,
}

const MAX_ISSUES: usize = 366;

fn window_days(value: &Json) -> Option<Num> {
    match value.as_f64()? {
        days @ (60.0 | 120.0) => Some(value.as_i64().map_or(Num::Float(days), Num::Int)),
        _ => None,
    }
}

fn policy(cache: &DataCache) -> Result<Json> {
    let bytes = read(
        &cache
            .folder
            .join(format!("calibration_policy_{BASIS_VERSION}.json")),
        65536,
    )?;
    let policy: Json = serde_json::from_slice(&bytes)
        .map_err(|_| Error::value("the calibration policy is no JSON"))?;
    let valid = policy["basis_version"] == BASIS_VERSION
        && matches!(policy["mode"].as_str(), Some("additive" | "normalized"))
        && window_days(&policy["window_days"]).is_some()
        && policy.get("outward_only").is_none_or(Json::is_boolean);
    if !valid {
        return Err(Error::value("calibration policy differs"));
    }
    Ok(policy)
}

fn archive(cache: &DataCache) -> Result<Value> {
    decode_archive(&cache.archive()?)
        .ok_or_else(|| Error::value("calibration archive basis differs"))
}

fn decode_archive(bytes: &[u8]) -> Option<Value> {
    // Dict in the calibration API uses linear key lookup. Check the shape
    // of our files before building Python-style values from disk.
    let doc: Json = serde_json::from_slice(bytes).ok()?;
    if doc.as_object()?.len() != 3
        || doc["schema_version"] != calibration::SCHEMA_VERSION
        || doc["basis_version"] != BASIS_VERSION
        || doc["entries"].as_object()?.len() > MAX_ISSUES
    {
        return None;
    }
    for (day, entry) in doc["entries"].as_object()? {
        let d = Day::parse(day).ok()?;
        let hours = entry["hours_utc"].as_array()?;
        if !(95..=97).contains(&hours.len())
            || !hours.iter().all(Json::is_string)
            || entry.as_object()?.len() != 6
            || entry["model_day"] != day.as_str()
            || ["model_month", "issued_at", "origin"]
                .iter()
                .any(|key| entry[*key].as_str().is_none_or(|s| s.len() > 64))
            || !hours.iter().filter_map(Json::as_str).eq(TARGET_DAYS
                .into_iter()
                .flat_map(|n| target_hours_of(d, n))
                .map(iso_utc))
            || entry["raw_quantiles"].as_object()?.len() != calibration::LEVELS.len()
        {
            return None;
        }
        for level in calibration::LEVELS {
            let row = entry["raw_quantiles"][level].as_array()?;
            if row.len() != hours.len() || !row.iter().all(Json::is_number) {
                return None;
            }
        }
    }
    pyjson::loads(&doc.to_string()).ok()
}

fn json_text(v: &Value) -> Result<String> {
    pyjson::dumps(
        v,
        &pyjson::DumpsOptions {
            allow_nan: false,
            ..Default::default()
        },
    )
    .map_err(|e| Error::value(e.message))
}

/// Immutable raw forecasts and the independently selected calibration policy.
pub struct Calibration {
    /// Archive passed to eos-elecprice.
    pub raw: Value,
    policy: Option<Json>,
    dirty: bool,
}

impl Calibration {
    /// A missing archive starts empty. A damaged one also disables calibration
    /// for the lifetime of this engine, as in _load_calibration.
    pub fn load(cache: &DataCache) -> Result<Self> {
        let mut raw = calibration::new_archive(BASIS_VERSION)?;
        let mut read = || -> Result<Option<Json>> {
            if !cache.missing(&format!("calibration_{BASIS_VERSION}.rl")) {
                raw = archive(cache)?;
            }
            if cache.missing(&format!("calibration_policy_{BASIS_VERSION}.json")) {
                return Ok(None);
            }
            policy(cache).map(Some)
        };
        let policy = read().unwrap_or_else(|e| {
            eos_log::warning!(
                MODULE,
                "ResidualLoad: calibration unavailable ({}: {e}); raw U3 retained",
                e.class
            );
            None
        });
        Ok(Self {
            raw,
            policy,
            dirty: false,
        })
    }

    fn apply(
        &mut self,
        cache: &DataCache,
        q: &Quantiles,
        inputs: &Inputs,
        fc: &DayForecast,
        month: Day,
    ) -> Result<(Quantiles, Json)> {
        let day = Input::Str(fc.day.iso());
        let time = |t: &Ns| Input::Str(iso_utc(*t));
        let hours = fc.point.index.iter().map(time).collect::<Vec<_>>();
        let added = calibration::archive_raw(
            &mut self.raw,
            q,
            &hours,
            &day,
            BASIS_VERSION,
            &month.year_month(),
            &time(&now()),
            "live",
        )?;
        if self.dirty || added {
            let cutoff = fc.day.plus_days(-150).iso();
            if let Value::Dict(raw) = &mut self.raw
                && let Some(Value::Dict(entries)) = raw.get_mut(&Value::from("entries"))
            {
                let mut retained = Dict::new();
                // Replaying an older issue must not discard newer issues. Bound
                // the archive by its load limit even when time runs backwards.
                for (key, value) in std::mem::take(entries).into_pairs() {
                    if key.as_str_like().is_some_and(|s| s >= cutoff.as_str()) {
                        retained.insert(key, value)
                    }
                }
                *entries = retained;
                if entries.len() > MAX_ISSUES {
                    entries.remove(&Value::from(fc.day.iso()));
                    return Err(Error::value("calibration archive exceeds issue limit"));
                }
            }
            self.dirty = true;
            cache.save_archive(json_text(&self.raw)?.into_bytes())?;
            self.dirty = false;
        }
        let Some(p) = &self.policy else {
            return Ok((
                q.clone(),
                json!({"status":"unconfigured","basis_version":BASIS_VERSION}),
            ));
        };
        let prices: Vec<_> = inputs
            .price
            .index
            .iter()
            .zip(&inputs.price.values)
            .filter(|(_, v)| !v.is_nan())
            .map(|(t, &v)| (time(t), Value::Float(v)))
            .collect();
        let (adjusted, diag) = calibration::apply(
            q,
            &hours,
            &day,
            &self.raw,
            &prices,
            BASIS_VERSION,
            window_days(&p["window_days"])
                .ok_or_else(|| Error::value("invalid calibration window"))?,
            p["mode"].as_str().unwrap_or(""),
            p["outward_only"].as_bool().unwrap_or(false),
        )?;
        let mut diagnostic: Json =
            serde_json::from_str(&json_text(&diag)?).map_err(|e| Error::value(e.to_string()))?;
        diagnostic["basis_version"] = json!(BASIS_VERSION);
        Ok((adjusted, diagnostic))
    }
    /// Archive before correcting. Persistence and calibration errors leave raw bands usable.
    pub fn calibrate(
        &mut self,
        cache: &DataCache,
        q: &Quantiles,
        inputs: &Inputs,
        fc: &DayForecast,
        month: Day,
    ) -> (Quantiles, Json) {
        self.apply(cache, q, inputs, fc, month).unwrap_or_else(|e| {
            eos_log::warning!(
                MODULE,
                "ResidualLoad: calibration failed ({}); raw U3 retained",
                e.class
            );
            (
                q.clone(),
                json!({"status":"unavailable","basis_version":BASIS_VERSION}),
            )
        })
    }
}

#[derive(Default)]
struct History {
    smard: Option<Frame>,
    weather: Option<Weather>,
    smard_at: Ns,
    weather_at: Ns,
    records: Vec<(String, ErrorRecord)>,
    last_fit: Option<(Day, Ns)>,
}

impl History {
    fn load(cache: &DataCache) -> Self {
        Self {
            smard: cache.load_smard(),
            weather: cache.load_weather(),
            records: cache.load_records().unwrap_or_default(),
            ..Default::default()
        }
    }
    fn inputs(&self, known: Option<&Series>) -> Result<Option<Inputs>> {
        match (&self.smard, &self.weather) {
            (Some(s), Some(w)) => data::to_inputs(s, w, known).map(Some),
            _ => Ok(None),
        }
    }
}

/// `_load_models`: whether the models of the month are in memory or could be read.
pub(crate) fn load_models(cache: &DataCache, stage: &mut StageA, month: Day) -> bool {
    let name = format!("stage_a_{}.rl", month.year_month());
    let Err(e) = cache.read_month(stage, month) else {
        return true;
    };
    if !cache.missing(&name) {
        eos_log::warning!(
            MODULE,
            "ResidualLoad: could not read saved model {name} ({}: {e}); retraining",
            e.class
        );
    }
    false
}

/// Fit the models of a month and note the time it takes.
fn train(cache: &DataCache, inputs: &Inputs, month: Day, complete: bool) -> Result<StageA> {
    let began = now();
    let name = month.year_month();
    eos_log::info!(MODULE, "ResidualLoad: training stage A models for {name}");
    let mut trained = StageA::default();
    trained.train_month(inputs, month)?;
    if complete && trained.models.values().any(Option::is_none) {
        return Err(Error::value("Insufficient eligible price history"));
    }
    cache.save_month(&trained, month)?;
    eos_log::info!(
        MODULE,
        "ResidualLoad: training for {name} completed in {:.0} s",
        now().saturating_sub(began) as f64 / 1e9
    );
    Ok(trained)
}

fn ensure_month(cache: &DataCache, stage: &mut StageA, inputs: &Inputs, month: Day) -> Result<()> {
    if !load_models(cache, stage, month) {
        let trained = train(cache, inputs, month, false)?;
        stage.import_month(trained.models);
        stage.audit.extend(trained.audit);
    }
    Ok(())
}

/// Reconstruct fully observed issues in order, committing a new history only on success.
pub fn extend_records(
    cache: &DataCache,
    stage: &mut StageA,
    curve: &mut PriceCurve,
    records: &mut Vec<(String, ErrorRecord)>,
    inputs: &Inputs,
    day: Day,
) -> Result<usize> {
    let mut next = records.clone();
    let mut added = 0;
    for age in (6..=WINDOW_DAYS).rev() {
        let d = day.plus_days(-age);
        let key = d.iso();
        if next.iter().any(|(s, _)| s == &key) {
            continue;
        }
        let month = month_start(d);
        stage.drop_months_before(month);
        ensure_month(cache, stage, inputs, month)?;
        let k = build_knowledge(inputs, d);
        let fc = forecast_day(inputs, &k, stage, curve, false, None)?;
        if let Some(record) = error_record(inputs, curve, &fc)? {
            next.push((key, record));
            added += 1;
        }
    }
    stage.drop_months_before(month_start(day));
    if added > 0 {
        let cutoff = day.plus_days(-WINDOW_DAYS - 30).iso();
        next.retain(|(key, _)| key >= &cutoff);
        cache.save_records(&next)?;
        *records = next;
        curve.drop_weeks_before(week_start(day.plus_days(-WINDOW_DAYS)).plus_days(-7));
    }
    Ok(added)
}

fn refresh(
    cache: &DataCache,
    history: &mut History,
    day: Day,
    transport: &dyn Transport,
    wait: &dyn Fn(f64),
) -> Result<()> {
    if history.smard.is_none() || now().saturating_sub(history.smard_at) > SMARD_REFRESH {
        history.smard = Some(cache.update_smard(transport, wait)?);
        history.smard_at = now();
    }
    if history.weather.is_none() || now().saturating_sub(history.weather_at) > WEATHER_REFRESH {
        history.weather =
            Some(cache.update_weather(transport, Day::from_epoch_days(now() / DAY), wait)?);
        history.weather_at = now();
    }
    let inputs = history
        .inputs(None)?
        .ok_or_else(|| Error::runtime("No price model inputs available"))?;
    let issue = day.plus_days(-1);
    let mut stage = StageA::default();
    let month = month_start(issue);
    ensure_month(cache, &mut stage, &inputs, month)?;
    if !stage.audit.is_empty() {
        history.last_fit = Some((month, now()));
    }
    extend_records(
        cache,
        &mut stage,
        &mut PriceCurve::default(),
        &mut history.records,
        &inputs,
        issue,
    )?;
    Ok(())
}

/// The state of the engine after a failed refresh and the reason.
fn failure(e: &Error) -> (&'static str, String) {
    if e.class == "RateLimited" {
        (
            "rate-limited",
            format!("{e}; next retry in at least 30 min"),
        )
    } else {
        ("error", format!("{}: {e}", e.class))
    }
}

/// Log a failed refresh where it fails, not when the engine looks at the result.
fn log_failure(result: &Result<()>) {
    if let Err(e) = result {
        match failure(e) {
            ("rate-limited", reason) => eos_log::warning!(MODULE, "ResidualLoad: {reason}"),
            (_, reason) => eos_log::warning!(
                MODULE,
                "ResidualLoad: background update failed ({reason}); using ETS"
            ),
        }
    }
}

/// A background worker owns its transport. A borrowed fixture used by update
/// is never silently replaced by a live network connection.
pub type Background = Arc<dyn Transport + Send + Sync>;
enum Worker {
    Refresh(thread::JoinHandle<(History, Result<()>, Ns)>),
    Refit(thread::JoinHandle<Result<(Day, Ns)>>),
}

impl Worker {
    fn finished(&self) -> bool {
        match self {
            Self::Refresh(handle) => handle.is_finished(),
            Self::Refit(handle) => handle.is_finished(),
        }
    }
}

#[derive(PartialEq)]
struct Key {
    day: Day,
    month: Day,
    prices: Vec<u64>,
    last: Option<Ns>,
    weather_at: Ns,
    records: usize,
    newest: Option<String>,
}

/// Retain one instance per data folder, including its retry and result caches.
pub struct ResidualLoadEngine {
    /// Persistent inputs and models.
    pub cache: DataCache,
    history: History,
    /// Current and fallback monthly models.
    pub stage: StageA,
    /// Weekly curves.
    pub curve: PriceCurve,
    calibration: Calibration,
    background: Option<Background>,
    worker: Option<Worker>,
    refresh_requested: bool,
    backoff_until: Ns,
    cached: Option<(Key, ForecastOutcome)>,
    /// Most recent worker state.
    pub status: &'static str,
    /// Failure visible while the provider serves ETS.
    pub last_error: Option<String>,
    requested_month: Option<Day>,
    /// What replaced the requested model on the last completed update.
    pub(crate) fallback: Option<&'static str>,
    /// `_last_fallback_log`: when each reason for the fallback was logged last.
    logged: BTreeMap<String, Ns>,
}

impl ResidualLoadEngine {
    /// Load this folder once. Supply an owned transport for automatic asynchronous refresh.
    pub fn new(cache: DataCache, background: Option<Background>) -> Result<Self> {
        if !cache.missing(&format!("records_{BASIS_VERSION}.rl"))
            && let Err(e) = cache.load_records()
        {
            eos_log::warning!(
                MODULE,
                "ResidualLoad: could not read error history ({}: {e}); rebuilding",
                e.class
            );
        }
        Ok(Self {
            history: History::load(&cache),
            calibration: Calibration::load(&cache)?,
            cache,
            stage: StageA::default(),
            curve: PriceCurve::default(),
            background,
            worker: None,
            refresh_requested: false,
            backoff_until: 0,
            cached: None,
            status: "new",
            last_error: None,
            requested_month: None,
            fallback: None,
            logged: BTreeMap::new(),
        })
    }
    /// `_log_fallback`: each reason at most once in six hours.
    pub(crate) fn log_fallback(&mut self, reason: &str) {
        const THROTTLE: Ns = 6 * 3600 * SECOND;
        let now = now();
        self.logged
            .retain(|_, at| now.saturating_sub(*at) <= THROTTLE);
        if !self.logged.contains_key(reason) {
            self.logged.insert(reason.to_owned(), now);
            eos_log::warning!(
                "prediction.elecpriceresidualload",
                "ElecPriceResidualLoad: falling back to ETS ({reason})"
            );
        }
    }
    /// Current model inputs, optionally overriding exchange prices.
    pub fn inputs(&self, known: Option<&Series>) -> Result<Option<Inputs>> {
        self.history.inputs(known)
    }
    /// Synchronous refresh with injectable delay for offline use.
    pub fn run_once(
        &mut self,
        day: Day,
        transport: &dyn Transport,
        wait: &dyn Fn(f64),
    ) -> Result<()> {
        self.wait();
        let result = refresh(&self.cache, &mut self.history, day, transport, wait);
        log_failure(&result);
        self.finished(&result, now());
        result
    }
    fn finished(&mut self, result: &Result<()>, end: Ns) {
        match result {
            Ok(()) => {
                self.status = "ready";
                self.last_error = None;
            }
            Err(e) => {
                self.backoff_until = end.saturating_add(BACKOFF);
                let (status, reason) = failure(e);
                self.status = status;
                self.last_error = Some(reason);
            }
        }
    }
    /// Publish the worker's completed snapshot, including any successful partial refresh.
    pub fn wait(&mut self) {
        match self.worker.take() {
            None => (),
            Some(Worker::Refit(worker)) => match worker.join() {
                Ok(Ok(fit)) => {
                    self.stage = StageA::default();
                    self.cached = None;
                    self.history.last_fit = Some(fit);
                    self.status = "ready";
                    self.last_error = None;
                }
                _ => {
                    self.status = "error";
                    self.last_error = Some("Local price model training failed".into());
                }
            },
            Some(Worker::Refresh(worker)) => match worker.join() {
                Ok((mut history, result, end)) => {
                    history.last_fit = history.last_fit.or(self.history.last_fit);
                    self.history = history;
                    self.finished(&result, end)
                }
                Err(_) => {
                    let result = Err(Error::runtime("price worker stopped"));
                    log_failure(&result);
                    self.finished(&result, now());
                }
            },
        }
    }
    fn poll(&mut self) {
        if self.worker.as_ref().is_some_and(Worker::finished) {
            self.wait()
        }
    }

    fn model_month(&self) -> Day {
        let today = crate::cal::local_day(now());
        self.requested_month
            .filter(|m| *m == month_start(today) || *m == month_start(today.plus_days(-1)))
            .unwrap_or_else(|| month_start(today.plus_days(-1)))
    }

    fn can_train(&self) -> bool {
        self.history
            .smard
            .as_ref()
            .is_some_and(|s| s.index.len() >= MIN_TRAIN_ROWS)
            && self.history.weather.as_ref().is_some_and(|w| {
                w.iter()
                    .all(|(_, frame)| frame.index.len() >= MIN_TRAIN_ROWS)
            })
    }

    /// Inspect local training evidence without starting a network refresh.
    pub fn model_status(&mut self) -> Json {
        self.poll();
        let month = self.model_month();
        // An in-memory fit is still usable after a failed save. Only offer
        // reset for a persisted fit that passes the same check as reset_model.
        let saved = if self.stage.has_month(month) {
            self.cache.load_month(&mut StageA::default(), month)
        } else {
            self.cache.load_month(&mut self.stage, month)
        };
        let fitted = self
            .stage
            .models
            .iter()
            .filter(|((m, _, _), v)| *m == month && v.is_some())
            .count();
        let errors = self
            .history
            .records
            .iter()
            .flat_map(|(_, r)| &r.n)
            .flat_map(|(_, day)| &day.e_r)
            .filter(|e| e.is_finite());
        let (sum, n) = errors.fold((0., 0usize), |(sum, n), v| (sum + v.abs(), n + 1));
        json!({
            "month": month.year_month(),
            "status": self.status,
            "fallback": self.fallback,
            "last_fit": self.history.last_fit.filter(|(m,_)| *m == month).map(|(_,t)| iso_utc(t)),
            "hours": self.history.smard.as_ref().map(|s| s.index.len()),
            "has_inputs": self.history.smard.is_some() && self.history.weather.is_some(),
            "issues": self.history.records.len(),
            "residual_mae": (n > 0).then(|| sum / n as f64),
            "fitted": fitted,
            "total": WEATHER_LEADS.len() * STAGE_A_TARGETS.len(),
            "can_train": self.worker.is_none() && self.can_train(),
            "can_reset": self.worker.is_none() && saved && fitted > 0
        })
    }

    /// Replace the selected month's trees only after all fits succeed. Share the
    /// automatic refresh worker slot so it cannot overwrite an operator's change.
    pub fn retrain(&mut self) -> Result<()> {
        self.poll();
        if self.worker.is_some() || !self.can_train() {
            return Err(Error::value("Price model cannot be trained now"));
        }
        let month = self.model_month();
        let cache = self.cache.clone();
        let (ctx, sink) = (context::current(), eos_log::current());
        let inputs = self
            .inputs(None)?
            .ok_or_else(|| Error::value("Missing history"))?;
        self.worker = Some(Worker::Refit(
            thread::Builder::new()
                .name("price-refit".into())
                .spawn(move || {
                    let work = || train(&cache, &inputs, month, true).map(|_| (month, now()));
                    eos_log::with_sink(sink, || context::with_context(ctx, work))
                })?,
        ));
        self.status = "training";
        Ok(())
    }

    /// Remove only the selected Stage A fit. Preserve all history and calibration data.
    pub fn reset_model(&mut self) -> Result<()> {
        self.poll();
        let month = self.model_month();
        if self.worker.is_some() || !self.cache.load_month(&mut StageA::default(), month) {
            return Err(Error::value("Price model cannot be reset now"));
        }
        std::fs::remove_file(
            self.cache
                .folder
                .join(format!("stage_a_{}.rl", month.year_month())),
        )?;
        self.stage = StageA::default();
        self.cached = None;
        self.history.last_fit = None;
        self.status = "new";
        self.last_error = None;
        Ok(())
    }
    /// At most one refresh at a time, with thirty minutes of backoff on failure.
    pub fn kick(&mut self, today: Day) {
        self.poll();
        self.start_refresh(today);
    }

    // Only poll between forecasts. The visible history and its cache key
    // must describe the same snapshot throughout one prediction.
    fn start_refresh(&mut self, today: Day) {
        if self.worker.is_some() || now() < self.backoff_until {
            return;
        }
        let Some(transport) = self.background.clone() else {
            self.refresh_requested = true;
            return;
        };
        let cache = self.cache.clone();
        let (smard_at, weather_at) = (self.history.smard_at, self.history.weather_at);
        let (ctx, sink) = (context::current(), eos_log::current());
        let worker = thread::Builder::new()
            .name("elecprice-residualload".into())
            .spawn(move || {
                let work = || {
                    let mut history = History::load(&cache);
                    history.smard_at = smard_at;
                    history.weather_at = weather_at;
                    let result = refresh(&cache, &mut history, today, transport.as_ref(), &|s| {
                        thread::sleep(Duration::from_secs_f64(s))
                    });
                    log_failure(&result);
                    (history, result, now())
                };
                eos_log::with_sink(sink, || context::with_context(ctx, work))
            });
        match worker {
            Ok(w) => {
                self.worker = Some(Worker::Refresh(w));
                self.status = "updating"
            }
            Err(e) => {
                let result = Err(e.into());
                log_failure(&result);
                self.finished(&result, now());
            }
        }
    }

    /// Service the same refresh requests on the caller's thread when the
    /// transport is borrowed. Keep a usable forecast on refresh failure.
    pub fn forecast_foreground(
        &mut self,
        day: Day,
        known: &Series,
        today: Day,
        transport: &dyn Transport,
        wait: &dyn Fn(f64),
    ) -> Result<(Option<ForecastOutcome>, String)> {
        self.refresh_requested = false;
        let result = self.forecast(day, known, today);
        if self.refresh_requested
            && self.run_once(today, transport, wait).is_ok()
            && matches!(result, Ok((None, _)))
        {
            return self.forecast(day, known, today);
        }
        result
    }

    /// Why there is no forecast for the issue day, `ok` if there is one. Unlike
    /// [`ResidualLoadEngine::forecast`] this neither runs a model nor starts a refresh.
    pub(crate) fn readiness(&mut self, day: Day, known: &Series) -> Result<String> {
        self.poll();
        Ok(match self.prepare(day, known, None)? {
            Ok(_) => "ok".into(),
            Err(reason) => reason,
        })
    }

    /// The inputs, the knowledge of the issue day and the month of the model, or the reason
    /// why there is no forecast. Starts a refresh for `today` where data is missing or old.
    fn prepare(
        &mut self,
        day: Day,
        known: &Series,
        today: Option<Day>,
    ) -> Result<std::result::Result<(Inputs, Knowledge, Day), String>> {
        let refresh = |engine: &mut Self| {
            if let Some(today) = today {
                engine.start_refresh(today);
            }
        };
        let Some(inputs) = self.inputs(Some(known))? else {
            refresh(self);
            return Ok(Err("Data cache is being populated".into()));
        };
        if self.history.weather_at == 0
            || now().saturating_sub(self.history.weather_at) > WEATHER_REFRESH
        {
            refresh(self);
        }
        let mut month = month_start(day);
        let prev = month_start(month.plus_days(-1));
        self.stage
            .models
            .retain(|(m, _, _), _| *m == month || *m == prev);
        let first = week_start(day.plus_days(-WINDOW_DAYS - 7));
        let last = week_start(day);
        self.curve.curves.retain(|w, _| (first..=last).contains(w));
        self.curve
            .thresholds
            .retain(|w, _| (first..=last).contains(w));
        if !load_models(&self.cache, &mut self.stage, month) {
            refresh(self);
            if !load_models(&self.cache, &mut self.stage, prev) {
                return Ok(Err(format!(
                    "Stage A model for {} is being trained",
                    month.year_month()
                )));
            }
            month = prev;
        }
        let k = build_knowledge(&inputs, day);
        for n in TARGET_DAYS {
            let count = k
                .weather
                .iter()
                .find(|(lead, _)| *lead == n + 1)
                .map_or(0, |(_, w)| {
                    w.reindex(&k.target_hours(n))
                        .all_present()
                        .into_iter()
                        .filter(|x| *x)
                        .count()
                });
            if count < 20 {
                refresh(self);
                return Ok(Err(format!(
                    "Weather forecast for day D+{n} is missing from the cache"
                )));
            }
        }
        Ok(Ok((inputs, k, month)))
    }

    /// Issue the forecast or give the reason to keep the base provider's ETS slots.
    pub fn forecast(
        &mut self,
        day: Day,
        known: &Series,
        today: Day,
    ) -> Result<(Option<ForecastOutcome>, String)> {
        self.poll();
        self.requested_month = Some(month_start(day));
        let (inputs, k, month) = match self.prepare(day, known, Some(today))? {
            Ok(ready) => ready,
            Err(reason) => return Ok((None, reason)),
        };
        let key = Key {
            day,
            month,
            prices: known.values.iter().map(|v| v.to_bits()).collect(),
            last: known.index.last().copied(),
            weather_at: self.history.weather_at,
            records: self.history.records.len(),
            newest: self.history.records.iter().map(|r| &r.0).max().cloned(),
        };
        if let Some((prev, out)) = &self.cached
            && prev == &key
        {
            return Ok((Some(out.clone()), "ok".into()));
        }
        let sa = self.stage.predict(&k, Some(&inputs), false, Some(month))?;
        let fc = forecast_from_stage_a(&inputs, &k, &sa, &mut self.curve)?;
        let mut out = ForecastOutcome {
            forecast: fc,
            model_month: month,
            quantiles: None,
            uncertainty_reason: None,
            calibration: None,
            revision: Json::Null,
        };
        match residual_scenarios(
            &inputs,
            &k,
            &mut self.curve,
            &out.forecast,
            &self.history.records,
            true,
        ) {
            Ok(s) if s.iter().flatten().all(|v| v.is_finite()) => {
                let (q, diag) = self.calibration.calibrate(
                    &self.cache,
                    &scenario_quantiles(&s),
                    &inputs,
                    &out.forecast,
                    month,
                );
                out.quantiles = Some(q);
                out.calibration = Some(diag);
            }
            Ok(_) => out.uncertainty_reason = Some("Scenarios contain missing values".into()),
            Err(e) if e.class == "ValueError" => {
                out.uncertainty_reason = Some(e.message);
                self.start_refresh(today)
            }
            Err(e) => return Err(e),
        }
        match revise(&self.cache, &inputs, &sa, &mut self.curve, known, &out) {
            Ok(revision) => {
                out.forecast.point.values = revision.point;
                out.quantiles = revision.quantiles;
                out.revision = revision.meta;
            }
            Err(e) => {
                eos_log::warning!(MODULE, "Price revision unavailable: {}", e.py_str());
                out.revision = json!({"status":"unavailable"});
            }
        }
        if out.revision["status"]
            .as_str()
            .is_some_and(|s| live::OBSERVED_ISSUE_STATUSES.contains(&s))
            && out.uncertainty_reason.is_none()
            && !self.calibration.dirty
            && out
                .calibration
                .as_ref()
                .is_none_or(|d| d["status"] != "unavailable")
        {
            self.cached = Some((key, out.clone()));
        }
        Ok((Some(out), "ok".into()))
    }
}

fn revise(
    cache: &DataCache,
    inputs: &Inputs,
    sa: &StageAForecast,
    curve: &mut PriceCurve,
    known: &Series,
    out: &ForecastOutcome,
) -> eos_pricefeed::Result<live::Correction> {
    let fc = &out.forecast;
    let known = known
        .index
        .iter()
        .zip(&known.values)
        .map(|(&t, &v)| (t / 1000, v))
        .collect();
    let forecast = fc
        .point
        .index
        .iter()
        .enumerate()
        .map(|(i, &t)| live::ForecastHour {
            stamp: t / 1000,
            point: fc.point.values[i],
            residual: fc.resid_hat.values[i],
            adjustment: fc.adjustment.as_ref().map(|s| s.values[i]),
        })
        .collect::<Vec<_>>();
    let stage = || {
        Ok(sa
            .index
            .iter()
            .enumerate()
            .map(|(i, &t)| {
                (
                    t / 1000,
                    live::StageHour {
                        horizon: sa.n[i],
                        mw: [
                            sa.resid_mw[i],
                            sa.load_mw[i],
                            sa.wind_on_mw[i],
                            sa.wind_off_mw[i],
                            sa.pv_mw[i],
                        ],
                    },
                )
            })
            .collect::<BTreeMap<_, _>>())
    };
    let curve = RefCell::new(curve);
    let evaluate = |rows: &[(i64, f64)]| {
        let (idx, vals) = rows
            .iter()
            .map(|&(t, v)| (t.saturating_mul(1000), v))
            .unzip();
        curve
            .borrow_mut()
            .price_from_resid(inputs, fc.day, &Series::new(idx, vals), true)
            .map(|s| s.values)
            .map_err(|e| DataError::new(e.class, e.message))
    };
    live::correct(&live::RevisionInputs {
        folder: &cache.folder,
        issue: &fc.day.iso(),
        known: &known,
        forecast: &forecast,
        offset: fc.offset,
        quantiles: out.quantiles.as_deref(),
        stage: &stage,
        curve: &evaluate,
    })
}
