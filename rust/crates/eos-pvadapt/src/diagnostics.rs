//! Public paired errors and learning health of prediction/pvakkuadapt.py:_diagnostics.

use crate::{
    error::Result,
    quality::{Observations, stage},
    settings::Config,
    store::Store,
    time::{DAY, QUARTER, Stamp, milliseconds, seconds},
};
use serde_json::{Value, json};

/// Compute paired, horizon-specific error statistics over the entire diagnostics window.
pub fn metrics(rows: &[Value]) -> Vec<Value> {
    let mut metrics = Vec::new();
    for lead in [15, 30, 60, 120] {
        for (prefix, truth) in [("reference", "reference_actual_w"), ("plant", "actual_w")] {
            let raw = format!("{prefix}_raw_w");
            for method in ["raw", "calibrated", "local", "adaptive"] {
                let key = format!("{prefix}_{method}_w");
                let errors = rows
                    .iter()
                    .filter_map(|row| {
                        let actual = row[truth].as_f64()?;
                        if stage(row["lead_minutes"].as_f64()?) != lead
                            || (actual <= 50. && row[&raw].as_f64().unwrap_or_default() <= 50.)
                        {
                            return None;
                        }
                        Some(row[&key].as_f64()? - actual)
                    })
                    .collect::<Vec<_>>();
                let n = errors.len() as f64;
                metrics.push(json!({
                    "horizon_minutes": lead,
                    "scope": prefix,
                    "method": method,
                    "n": errors.len(),
                    "mae_w": errors.iter().map(|v|v.abs()).sum::<f64>()/n,
                    "rmse_w": (errors.iter().map(|v|v*v).sum::<f64>()/n).sqrt(),
                    "bias_w": errors.iter().sum::<f64>()/n
                }))
            }
        }
    }
    metrics
}

pub(crate) fn training_days(models: &Value) -> i64 {
    models["gains"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(_, m)| {
            let d = m["days"].as_i64()?;
            (m["curtailed"] != true || d > 0).then_some(d)
        })
        .min()
        .unwrap_or_default()
}

/// Persist the public status before the next forecast is archived.
pub fn diagnostics(
    store: &mut Store,
    c: &Config,
    sig: &str,
    issue: &Stamp,
    models: &Value,
    observed: &Observations,
    night: bool,
) -> Result<Value> {
    let rows = store.metric_rows(sig, issue.us - c.diagnostic_days * DAY, issue.us)?;
    let age = observed
        .iter()
        .rev()
        .find(|(_, r)| r.reference.is_some())
        .map(|(&time, _)| seconds(issue.us - time - QUARTER) / 60.);
    let trained = models["coefficients"].as_object().map_or(0, |m| m.len());
    let (state, code, message) = if age.is_none_or(|a| a > 30.) {
        (
            "reference_missing",
            3,
            "Referenzdaten fehlen oder sind zu alt; Wetterprognose aktiv.".into(),
        )
    } else if night {
        (
            "night",
            4,
            "Nacht: keine lokale Leistungskorrektur; Lernen und Datenempfang laufen weiter.".into(),
        )
    } else if trained > 0 {
        (
            "active",
            2,
            if c.mode == "auto" {
                "Automatische Korrekturwahl aktiv.".into()
            } else {
                format!("PV-Korrekturmodus: {}.", c.mode)
            },
        )
    } else {
        ("learning",1,"Lernphase: kalibrierte Wetterprognose aktiv; zusätzliche Korrekturen warten auf ausreichende Validierung.".into())
    };
    let days = training_days(models);
    let mut versions = std::collections::BTreeMap::new();
    for r in &rows {
        *versions
            .entry(r["algorithm_version"].as_i64().unwrap_or(1))
            .or_insert(0) += 1;
    }
    let targets = rows.iter().filter_map(|r| r["target_ms"].as_i64());
    let daily = store.daily_metrics(
        sig,
        c.zone
            .add_days(c.zone.normalize(issue.us)?, -c.diagnostic_days)?,
        issue.us,
        &c.zone,
    )?;
    let result = json!({
        "signature": sig,
        "updated_at": issue.isoformat(),
        "observed_ms": milliseconds(issue.us),
        "state": state,
        "state_code": code,
        "message": message,
        "model_fitted_at": models["fitted_at"],
        "training_days": days,
        "minimum_training_days": c.min_days,
        "trained_leads": trained,
        "training_counts": models["training_counts"],
        "reference_age_minutes": age,
        "references": c.references,
        "gains": models["gains"],
        "coefficients": models["coefficients"],
        "metrics": metrics(&rows),
        "metrics_window_days": c.diagnostic_days,
        "completed_comparisons": rows.len(),
        "metrics_target_from_ms": targets.clone().min(),
        "metrics_target_until_ms": targets.max(),
        "correction_mode": c.mode,
        "correction_groups": c.groups,
        "selection": models["selection"],
        "storage": store.storage_status()?,
        "long_response": store.metadata("response_models",None)?,
        "algorithm_version": 2,
        "metrics_algorithm_versions": versions,
        "training_delay_minutes": c.delay,
        "daily_metrics": daily,
        "estimated_parameters": c.estimated,
        "nominal_total_peakpower_kw": c.adaptive["nominal_total_peakpower_kw"],
        "notes": "Reference errors exclude hybrid curtailment. Whole-plant errors include delivered production and curtailment. Configured guard thresholds express site assumptions, not detected curtailment. Increasing data does not guarantee monotonically decreasing error."
    });
    store.metadata("status", Some(&result))
}
