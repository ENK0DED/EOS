//! Native dashboard operations. The Python route table and schema remain unchanged.

use super::{Application, HandlerResult, Reply, Request, RouteRow, integer, internal, text};
use eos_config::base::attr;
use eos_http::{
    problem::{EosProblem, Raised},
    response::Response,
};
use eos_pydantic::value::Value;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum ModelId {
    #[default]
    AdaptivePv,
    ResidualLoad,
    Presence,
    Thermal,
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Reset,
    Retrain,
}

fn parameter<T: serde::de::DeserializeOwned>(request: &Request, key: &str) -> Option<T> {
    let value = request.path_param(key)?;
    T::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(value)).ok()
}

#[derive(Serialize)]
struct ModelMetric {
    code: &'static str,
    scope: &'static str,
    horizon_minutes: Option<i64>,
    pairs: Option<u64>,
    label: String,
    value: f64,
    baseline: Option<f64>,
    unit: &'static str,
}

impl ModelMetric {
    fn plant_mae(lead: i64, pairs: u64, value: f64, baseline: Option<f64>) -> Self {
        Self {
            code: "plant_mae",
            scope: "plant",
            horizon_minutes: Some(lead),
            pairs: Some(pairs),
            label: format!("Plant MAE · {lead} min ({pairs} pairs)"),
            value,
            baseline,
            unit: "W",
        }
    }

    fn residual_load_mae(value: f64) -> Self {
        Self {
            code: "residual_load_mae",
            scope: "market",
            horizon_minutes: None,
            pairs: None,
            label: "Historical residual-load MAE".to_owned(),
            value,
            baseline: None,
            unit: "MW",
        }
    }
}

#[derive(Default, Serialize)]
struct Model {
    id: ModelId,
    state: &'static str,
    reason: Option<String>,
    fallback: Option<String>,
    last_trained_at: Option<String>,
    progress: Option<Json>,
    coverage: Vec<Json>,
    metrics: Vec<ModelMetric>,
    actions: Vec<Action>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostics: Option<Json>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    zones: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    accuracy_history: Option<Json>,
}

impl Model {
    fn new(id: ModelId, state: &'static str, reason: &str) -> Self {
        Self {
            id,
            state,
            reason: (!reason.is_empty()).then(|| reason.to_owned()),
            ..Default::default()
        }
    }

    fn count(&mut self, code: &str, label: &str, value: impl Into<Json>, unit: &str) {
        let value = value.into();
        if value.is_number() {
            self.coverage
                .push(json!({"code":code,"label":label, "value":value, "unit":unit}));
        }
    }

    fn progress(&mut self, completed: f64, total: f64, unit: &str) {
        if total > 0. {
            self.progress = Some(
                json!({"completed":eos_numeric::py::min(completed, total),"total":total,"unit":unit}),
            );
        }
    }
}

fn pv_history(row: &mut Model, data: &Json) {
    let archive = &data["archive"];
    if let Some(bytes) = archive["bytes"].as_u64() {
        row.count(
            "archive_allocation",
            "Archive allocation",
            bytes as f64 / 1_048_576.,
            "MiB",
        );
    }
    for (key, code, label) in [
        (
            "longforecasts",
            "archived_long_forecasts",
            "Archived long forecasts",
        ),
        ("forecasts", "archived_forecasts", "Archived forecasts"),
        ("baselines", "issued_baselines", "Issued baselines"),
    ] {
        row.count(code, label, archive[key].clone(), "records");
    }
    row.count(
        "archived_readings",
        "Archived readings",
        data["samples"].clone(),
        "samples",
    );
    let usable = &data["usable_days"];
    row.count(
        "eligible_training_history",
        "Eligible training history",
        usable.clone(),
        "days",
    );
    if let (Some(days), Some(minimum)) = (usable.as_f64(), data["minimum"].as_f64()) {
        row.progress(days, minimum, "days");
    }
    row.accuracy_history = data["accuracy"]
        .as_array()
        .map(|rows| Json::Array(rows.clone()));
}

fn pv_metrics(row: &mut Model, status: &Json) {
    let Some(metrics) = status["metrics"].as_array() else {
        return;
    };
    for metric in metrics
        .iter()
        .filter(|m| m["scope"] == "plant" && m["method"] == "adaptive")
    {
        let (Some(lead), Some(value), Some(n)) = (
            metric["horizon_minutes"].as_i64(),
            metric["mae_w"].as_f64(),
            metric["n"].as_u64(),
        ) else {
            continue;
        };
        if n == 0 {
            continue;
        }
        let baseline = metrics
            .iter()
            .find(|m| {
                m["scope"] == "plant"
                    && m["method"] == "raw"
                    && m["horizon_minutes"] == lead
                    && m["n"] == n
            })
            .and_then(|m| m["mae_w"].as_f64());
        row.metrics
            .push(ModelMetric::plant_mae(lead, n, value, baseline));
    }
}

impl Application {
    // Out-of-sample hourly DE-LU benchmark. These are comparison values,
    // never estimates of the user's own tariff or residual-load accuracy.
    fn price_forecast(&self) -> Json {
        let provider = text(&self.config, "elecprice/provider");
        let lookback = integer(&self.config, "prediction/price_lookback_days").unwrap_or(35);
        let last_fit = provider
            .as_deref()
            .and_then(|id| self.price_models.training(id, &self.config))
            .map(|w| {
                json!({
                    "samples":w.samples,
                    "interval_seconds":w.interval_seconds,
                    "forecast_slots":w.forecast_slots
                })
            });
        let benchmark = [
            (35, 25.357),
            (56, 26.603),
            (90, 28.263),
            (180, 29.840),
            (365, 30.131),
        ];
        json!({
            "provider": provider,
            "uses_price_history": provider.as_deref().is_some_and(eos_prediction::uses_price_history),
            "last_fit": last_fit,
            "benchmark_source": "DE-LU hourly wholesale prices, 2024, 48-hour extrapolation (SMARD / Energy-Charts)",
            "lookback_days": lookback,
            "keep_history": matches!(self.config.get_nested_value("prediction/keep_price_history"), Ok(Value::Bool(true))),
            "benchmark": benchmark.map(|(days, mae)| json!({"days":days, "mae_eur_mwh":mae}))
        })
    }

    fn adaptive_pv(&self) -> Model {
        let id = ModelId::AdaptivePv;
        if text(&self.config, "pvforecast/provider").as_deref()
            != Some("PVForecastAdaptiveAkkudoktor")
        {
            return Model::new(
                id,
                "disabled",
                "Select the adaptive Akkudoktor PV provider to learn from production.",
            );
        }
        let Ok(data) = self
            .archive
            .model_status(&self.config, &self.data.measurement)
        else {
            return Model::new(
                id,
                "unavailable",
                "Check the site coordinates, PV planes, measurement channels and archive.",
            );
        };
        let status = &data["status"];
        let mut row = if data["trained"] == true {
            let mut row = Model::new(id, "ready", "");
            row.last_trained_at = data["fitted_at"].as_str().map(str::to_owned);
            row.actions.push(Action::Reset);
            row
        } else {
            Model::new(
                id,
                "learning",
                "Waiting for enough eligible production measurements paired with issued forecasts.",
            )
        };
        match status["state"].as_str() {
            Some("reference_missing") => {
                row.reason = Some("The last forecast lacked recent reference measurements.".into());
                row.fallback = Some("Weather forecast".into());
            }
            Some("night") => {
                row.reason =
                    Some("Local corrections were inactive at night on the last forecast.".into())
            }
            Some("learning") => row.fallback = Some("Calibrated weather forecast".into()),
            _ => {}
        }
        pv_history(&mut row, &data);
        row.count(
            "completed_comparisons",
            "Completed comparisons",
            status["completed_comparisons"].clone(),
            "pairs",
        );
        pv_metrics(&mut row, status);
        if data["can_train"] == true {
            row.actions.push(Action::Retrain);
        }
        row
    }

    fn prices(&self) -> Model {
        let id = ModelId::ResidualLoad;
        if text(&self.config, "elecprice/provider").as_deref() != Some("ElecPriceResidualLoad") {
            return Model::new(
                id,
                "disabled",
                "Select the residual-load electricity price provider.",
            );
        }
        let Ok(mut engine) = self.price_models.engine(&self.config) else {
            return Model::new(
                id,
                "unavailable",
                "Cannot open the local price model cache.",
            );
        };
        let data = engine.model_status();
        let ready = data["fitted"] == data["total"] && data["has_inputs"] == true;
        let (state, reason) = match data["status"].as_str() {
            Some("training") => ("training", "Fitting price models from local history."),
            Some("updating") => (
                "training",
                "Refreshing market and weather history and monthly models.",
            ),
            Some("rate-limited") => (
                "error",
                "The market data service limited requests. Automatic refresh will retry.",
            ),
            Some("error") if ready => (
                "error",
                "The last training or refresh failed. Previously fitted prices are still available.",
            ),
            Some("error") => (
                "error",
                "Price model refresh failed. Check market and weather history.",
            ),
            _ if ready => ("ready", ""),
            _ if data["can_train"] == true => (
                "learning",
                "The monthly model is incomplete. Each fit needs at least 1,500 eligible hours.",
            ),
            _ => (
                "unavailable",
                "Waiting for cached market measurements and weather forecasts.",
            ),
        };
        let mut row = Model::new(id, state, reason);
        row.fallback = data["fallback"].as_str().map(str::to_owned);
        row.last_trained_at = data["last_fit"].as_str().map(str::to_owned);
        row.count(
            "market_history",
            "Market history",
            data["hours"].clone(),
            "hours",
        );
        row.count(
            "reconstructed_issues",
            "Reconstructed issues",
            data["issues"].clone(),
            "days",
        );
        if let (Some(fitted), Some(total), Some(month)) = (
            data["fitted"].as_f64(),
            data["total"].as_f64(),
            data["month"].as_str(),
        ) {
            row.progress(fitted, total, &format!("fits for {month}"));
        }
        if let Some(value) = data["residual_mae"].as_f64() {
            row.metrics.push(ModelMetric::residual_load_mae(value));
        }
        if data["can_train"] == true {
            row.actions.push(Action::Retrain);
        }
        if data["can_reset"] == true {
            row.actions.push(Action::Reset);
        }
        row
    }

    fn presence(&self) -> Model {
        let id = ModelId::Presence;
        if text(&self.config, "presence/provider").as_deref() != Some("PresenceHistory") {
            return Model::new(
                id,
                "disabled",
                "Select PresenceHistory to learn occupancy from local measurements.",
            );
        }
        let zones = match self
            .config
            .section("presence")
            .and_then(|s| attr(s, "zones"))
        {
            Some(Value::Dict(zones)) => {
                let missing: Vec<_> = zones
                    .iter()
                    .filter(|(_, binding)| {
                        attr(binding, "measurement_key")
                            .and_then(Value::as_str_like)
                            .is_none_or(|key| {
                                self.data.measurement.measurement_channel(key).is_err()
                            })
                    })
                    .map(|(key, _)| key.str())
                    .collect();
                if !missing.is_empty() {
                    let mut row = Model::new(
                        id,
                        "unavailable",
                        "A configured presence area has no matching measurement channel.",
                    );
                    row.diagnostics = Some(json!({
                        "missing_areas": missing, "insufficient_areas": [], "stale_areas": []
                    }));
                    return row;
                }
                zones.len()
            }
            _ => 0,
        };
        if zones == 0 {
            return Model::new(
                id,
                "unavailable",
                "Configure a presence zone and its measurement channel.",
            );
        }
        let fit = self.presence_fit.borrow();
        let mut row = Model::new(
            id,
            "learning",
            "Presence is fitted on demand. No completed forecast for these settings yet.",
        );
        row.actions.push(Action::Retrain);
        row.count("configured_areas", "Configured areas", zones, "zones");
        if fit.generation == self.config.settings_generation() {
            row.last_trained_at.clone_from(&fit.trained_at);
            if !fit.failed {
                row.diagnostics = Some(json!({
                    "missing_areas":fit.missing_areas,
                    "insufficient_areas":fit.insufficient_areas,
                    "stale_areas":fit.stale_areas,
                }));
            }
            if let Some(days) = fit.support_days {
                row.count("least_supported_area", "Least supported area", days, "days");
                if let Some(total) = integer(&self.config, "presence/minimum_support_days") {
                    row.progress(days, total as f64, "days");
                    if days >= total as f64 && fit.has_baseline {
                        row.state = "ready";
                        row.reason = None;
                    } else {
                        row.reason = Some(
                            "Historical occupancy estimates need more observed quarter hours."
                                .into(),
                        );
                    }
                }
            }
            if fit.failed {
                row.state = "error";
                row.reason = Some(
                    "Presence update failed. Check the zone bindings and measured history.".into(),
                );
            }
        }
        row
    }

    fn thermal(&self) -> Model {
        let id = ModelId::Thermal;
        let Some(Value::Dict(zones)) = self
            .config
            .section("thermal")
            .and_then(|s| attr(s, "zones"))
        else {
            return Model::new(id, "disabled", "No thermal zones configured.");
        };
        let enabled = zones
            .iter()
            .filter(|(_, zone)| matches!(attr(zone, "enabled"), Some(Value::Bool(true))));
        let mut total = 0;
        let mut configured = 0;
        let mut ids = Vec::new();
        for (name, zone) in enabled {
            ids.push(name.str());
            total += 1;
            if attr(zone, "model_parameters").is_some_and(|v| !matches!(v, Value::None)) {
                configured += 1;
            }
        }
        if total == 0 {
            return Model::new(id, "disabled", "No enabled thermal zones.");
        }
        let mut row = Model::new(
            id,
            if configured == total {
                "ready"
            } else {
                "unavailable"
            },
            "Thermal planning uses configured building parameters. The runtime has no automatic parameter training.",
        );
        row.zones = ids;
        row.count("enabled_zones", "Enabled zones", total, "zones");
        row.count(
            "with_configured_parameters",
            "With configured parameters",
            configured,
            "zones",
        );
        row
    }

    fn model(&mut self, id: ModelId) -> Model {
        match id {
            ModelId::AdaptivePv => self.adaptive_pv(),
            ModelId::ResidualLoad => self.prices(),
            ModelId::Presence => self.presence(),
            ModelId::Thermal => self.thermal(),
        }
    }

    fn model_action(&mut self, request: &Request) -> Result<(), Raised> {
        let unknown = || {
            Raised::from(EosProblem::new(
                404,
                "Unknown model action",
                "Unknown model or operation.",
            ))
        };
        let id = parameter(request, "id").ok_or_else(unknown)?;
        let action = parameter(request, "action").ok_or_else(unknown)?;
        let model = self.model(id);
        validate_body(request, action)?;
        let unavailable = || {
            Raised::from(EosProblem::new(
                409,
                "Model action unavailable",
                "This model cannot perform that action in its current state.",
            ))
        };
        if !model.actions.contains(&action) {
            return Err(unavailable());
        }
        match (id, action) {
            (ModelId::AdaptivePv, Action::Retrain) => self.archive
                .retrain(&self.config, &self.data.measurement)
                .map_err(|error| {
                    if error.class != "ValueError" {
                        return internal(error);
                    }
                    EosProblem::new(
                        409,
                        "PV refit failed",
                        "Check the archive and eligible training history. Previous fits were preserved.",
                    ).into()
                }),
            (ModelId::AdaptivePv, Action::Reset) => self.archive
                .reset_models(&self.config)
                .map_err(internal),
            (ModelId::ResidualLoad, _) => {
                let mut engine = self.price_models.engine(&self.config).map_err(|_| unavailable())?;
                if action == Action::Reset {
                    engine.reset_model()
                } else {
                    engine.retrain()
                }.map_err(|error| {
                    if error.class == "ValueError" { unavailable() } else { internal(error) }
                })
            }
            (ModelId::Presence, Action::Retrain) => {
                let offline = eos_requests::Fixtures::new(vec![]);
                let mut inputs = eos_prediction::Inputs::new(
                    &self.config, &mut self.data.measurement, None, &self.data.cache, &offline
                );
                self.data.prediction
                    .update_provider("PresenceHistory", &mut inputs, false, true)
                    .map_err(|_| {
                        EosProblem::new(
                            409, "Presence refit failed", "Check the presence zones and measurement history."
                        ).into()
                    })
            }
            _ => Err(unavailable()),
        }
    }

    pub(super) fn models(&mut self, route: &RouteRow, request: &Request) -> HandlerResult {
        if route.0 == "POST" {
            self.model_action(request)?;
        }
        let rows = [
            ModelId::AdaptivePv,
            ModelId::ResidualLoad,
            ModelId::Presence,
            ModelId::Thermal,
        ]
        .map(|id| self.model(id));
        Ok(Reply::Response(Response::json_bytes(
            200,
            serde_json::to_vec(&json!({
                "models":rows,
                "weather": self.weather.summary(&self.config),
                "price_forecast": self.price_forecast()
            }))
            .map_err(internal)?,
            &[("cache-control", "no-store")],
        )))
    }
}

fn validate_body(request: &Request, action: Action) -> Result<(), Raised> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Reset {
        confirm: bool,
    }
    if !request.header("content-type").is_some_and(|h| {
        h.split(';')
            .next()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"))
    }) {
        return Err(EosProblem::new(415, "Invalid model request", "Use application/json.").into());
    }
    let body = &request.body;
    let valid = body.len() <= 1024
        && if action == Action::Reset {
            body.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
                && serde_json::from_slice::<Reset>(body).is_ok_and(|v| v.confirm)
        } else {
            serde_json::from_slice::<Json>(body).is_ok_and(|v| v == json!({}))
        };
    if !valid {
        return Err(EosProblem::new(
            422,
            "Invalid model request",
            "Send an empty object for retraining or confirm reset with {\"confirm\":true}.",
        )
        .into());
    }
    Ok(())
}

#[test]
fn adaptive_history_separates_allocated_pages_and_eligible_observations() {
    let mut row = Model::default();
    let data = json!({
        "archive": {"bytes": 1572864, "longforecasts": 211123, "forecasts": 653, "baselines": 12},
        "samples": 504, "usable_days": 4, "minimum": 5,
        "accuracy": [{"horizon_minutes": 15, "n": 203, "days": 7,
            "adaptive_mae_w": 90., "raw_mae_w": 100.,
            "target_from_ms": 1735732800000_i64, "target_until_ms": 1736337600000_i64}]
    });
    pv_history(&mut row, &data);
    assert_eq!(row.coverage[0]["value"], 1.5);
    assert_eq!(row.coverage[1]["value"], 211123);
    assert_eq!(row.progress.unwrap()["completed"], 4.);
    assert_eq!(row.accuracy_history.unwrap(), data["accuracy"]);
    assert!(row.metrics.is_empty());
}

#[test]
fn models_pv_metrics_only_compare_the_same_horizon_scope_and_sample_count() {
    let mut row = Model::default();
    pv_metrics(
        &mut row,
        &json!({"metrics":[
            {"scope":"plant","method":"raw","horizon_minutes":15,"n":10,"mae_w":128.},
            {"scope":"plant","method":"adaptive","horizon_minutes":15,"n":10,"mae_w":96.},
            {"scope":"reference","method":"raw","horizon_minutes":30,"n":3,"mae_w":80.},
            {"scope":"plant","method":"raw","horizon_minutes":30,"n":4,"mae_w":75.},
            {"scope":"plant","method":"adaptive","horizon_minutes":30,"n":3,"mae_w":71.},
            {"scope":"plant","method":"adaptive","horizon_minutes":60,"n":0,"mae_w":null}
        ]}),
    );
    let contract: Json = serde_json::from_str(include_str!(
        "../../../../../web/src/api/fixtures/plant-metric.json"
    ))
    .unwrap();
    assert_eq!(row.metrics.len(), 2);
    let metrics = json!(row.metrics);
    assert_eq!(metrics[0], contract);
    assert_eq!(metrics[1]["baseline"], Json::Null);
}

#[test]
fn models_residual_load_metric_preserves_zero_and_unavailable_fields() {
    assert_eq!(
        json!(ModelMetric::residual_load_mae(0.)),
        json!({
            "code": "residual_load_mae", "scope": "market",
            "horizon_minutes": null, "pairs": null,
            "label": "Historical residual-load MAE", "value": 0.,
            "baseline": null, "unit": "MW"
        })
    );
}
