//! Settings read by prediction/pvakkuadapt.py after provider-settings validation.
//! Keep the ordered dumps for the physical signature, separate from fit parameters.

use crate::{
    error::{Error, Result},
    quality::{Groups, Validation},
    time::Zone,
};
use eos_coremodel::pyjson::{DumpsOptions, dumps, loads};
use eos_measurement::energy::{IntegrationMethod, MeasurementChannelSettings, Quantity, Unit};
use eos_pvlib::{
    irradiance::SkyDiffuseModel,
    prediction::pvforecastakkudoktorlocal::{Plane, Settings},
};
use eos_pydantic::value::{Dict, Value as Py};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) fn dump(v: &Py) -> Result<String> {
    dumps(
        v,
        &DumpsOptions {
            separators: Some((",".into(), ":".into())),
            ..Default::default()
        },
    )
    .map_err(|e| Error::value(e.message))
}
pub(crate) fn dict(pairs: impl IntoIterator<Item = (String, Py)>) -> Py {
    Py::Dict(Dict::from_str_pairs(pairs.into_iter().collect()))
}
pub(crate) fn digest(v: &Py) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(dump(v)?.as_bytes())))
}
pub(crate) fn object(v: &Py) -> Result<&Dict> {
    if let Py::Dict(d) = v {
        Ok(d)
    } else {
        Err(Error::value("Expected PV object"))
    }
}
pub(crate) fn json_value(v: &Py) -> Result<Value> {
    serde_json::from_str(&dump(v)?).map_err(|e| Error::value(e.to_string()))
}
fn optional(row: &Value, k: &str) -> Option<String> {
    row[k].as_str().map(str::to_owned)
}

#[derive(Debug, Clone)]
pub(crate) struct Learning {
    pub key: String,
    pub sensitive: bool,
    pub reference: bool,
    pub group: Option<String>,
    pub flag: Option<String>,
    pub guard: Option<String>,
    pub maximum: Option<f64>,
    pub gap: i64,
    pub channel: MeasurementChannelSettings,
}
impl Learning {
    pub fn guarded(&self) -> bool {
        self.flag.is_some() || self.guard.is_some()
    }
    pub fn disabled(&self) -> bool {
        self.sensitive && !self.guarded()
    }
    fn new(key: String, p: &Value, channel: &Value, total: bool) -> Self {
        let prefix = if total { "total_" } else { "" };
        let sensitive = p[format!("{prefix}curtailment_sensitive")] == true;
        let flag = optional(p, &format!("{prefix}curtailment_key"));
        let guard = optional(p, &format!("{prefix}learning_guard_key"));
        let reference = if total {
            !sensitive || flag.is_some() || guard.is_some()
        } else {
            p["nowcast_reference"] == true
        };
        Self {
            key,
            sensitive,
            reference,
            group: if total {
                Some("plant".into())
            } else {
                optional(p, "correction_group")
            },
            flag,
            guard,
            maximum: p[format!("{prefix}learning_guard_max")].as_f64(),
            gap: p[format!("{prefix}learning_guard_max_gap_seconds")]
                .as_i64()
                .unwrap_or(600),
            channel: MeasurementChannelSettings {
                quantity: if channel["quantity"] == "power" {
                    Quantity::Power
                } else {
                    Quantity::IntervalEnergy
                },
                unit: match channel["unit"].as_str() {
                    Some("kW") => Unit::KW,
                    Some("W") => Unit::W,
                    _ => Unit::Wh,
                },
                integration_method: match channel["integration_method"].as_str() {
                    Some("hold") => Some(IntegrationMethod::Hold),
                    Some("linear") => Some(IntegrationMethod::Linear),
                    _ => None,
                },
                max_gap_seconds: channel["max_gap_seconds"].as_i64().map(Into::into),
                interval_seconds: None,
                timestamp_reference: None,
            },
        }
    }
}

/// Values of the validated adaptive, plane and measurement channel models.
pub struct Config {
    pub(crate) zone: Zone,
    pub(crate) lat: f64,
    pub(crate) lon: f64,
    pub(crate) settings: Settings,
    pub(crate) planes: Vec<Plane>,
    pub(crate) keys: Vec<String>,
    pub(crate) learning: Vec<Learning>,
    pub(crate) references: Vec<String>,
    pub(crate) groups: Groups,
    pub(crate) total: Option<String>,
    pub(crate) validation: Validation,
    pub(crate) days: i64,
    pub(crate) min_days: i64,
    pub(crate) outage: f64,
    pub(crate) diagnostic_days: i64,
    pub(crate) delay: i64,
    pub(crate) retention: i64,
    pub(crate) nowcast: bool,
    pub(crate) trend: bool,
    pub(crate) solar: bool,
    pub(crate) weather: bool,
    pub(crate) models: Vec<String>,
    pub(crate) regional: Option<String>,
    pub(crate) horizon: f64,
    pub(crate) mode: String,
    pub(crate) capacity: f64,
    pub(crate) estimated: bool,
    pub(crate) adaptive: Value,
    pub(crate) sample_keys: BTreeSet<String>,
    signature_fields: Vec<(String, Py)>,
    signature_tail: Vec<(String, Py)>,
}
impl Config {
    /// Build from ordered model_dump(mode="json") objects. Channels are keyed by
    /// measurement name. The validated settings supply defaults.
    pub fn from_dumps(
        lat: f64,
        lon: f64,
        timezone: &str,
        adaptive: &Py,
        planes: &[Py],
        channels: &Py,
    ) -> Result<Self> {
        let a = json_value(adaptive)?;
        let models: Vec<_> = a["weather_models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect();
        if planes.is_empty()
            || planes.len() > 64
            || models.is_empty()
            || models.len() > 32
            || models.iter().any(|m| m.len() > 128)
        {
            return Err(Error::value(
                "Adaptive planes require distinct measurement keys.",
            ));
        }
        let total = optional(&a, "total_measurement_key");
        // A plant meter changes which channels train the model, but every
        // configured plane and guard still participates in ingestion.
        let mut sample_keys: BTreeSet<_> = [
            "total_measurement_key",
            "total_curtailment_key",
            "total_learning_guard_key",
        ]
        .into_iter()
        .filter_map(|k| optional(&a, k))
        .collect();
        let mut keys = Vec::new();
        let mut physical = Vec::new();
        let mut learning = Vec::new();
        let mut channel_values = Vec::new();
        let mut signatures = Vec::new();
        let mut estimated = false;
        let channels = object(channels)?;
        for (i, p) in planes.iter().enumerate() {
            let row = json_value(p)?;
            sample_keys.extend(
                ["measurement_key", "curtailment_key", "learning_guard_key"]
                    .into_iter()
                    .filter_map(|k| optional(&row, k)),
            );
            let key = optional(&row, "measurement_key");
            if key.is_none() && total.is_none() {
                return Err(Error::value(
                    "Adaptive planes require distinct measurement keys.",
                ));
            }
            if let Some(k) = &key {
                let channel = channels.get_str(k).cloned().unwrap_or(Py::None);
                if total.is_none() {
                    learning.push(Learning::new(
                        k.clone(),
                        &row,
                        &json_value(&channel)?,
                        false,
                    ))
                }
                channel_values.push((k.clone(), channel));
            }
            keys.push(key.unwrap_or_else(|| format!("plane_{i}")));
            estimated |= row["parameters_estimated"] == true;
            physical.push(Plane {
                surface_tilt: row["surface_tilt"].as_f64(),
                surface_azimuth: row["surface_azimuth"].as_f64(),
                trackingtype: row["trackingtype"].as_i64(),
                peakpower: row["peakpower"].as_f64(),
                userhorizon: row["userhorizon"]
                    .as_array()
                    .filter(|v| !v.is_empty())
                    .map(|v| v.iter().filter_map(Value::as_f64).collect())
                    .filter(|v: &Vec<_>| !v.is_empty()),
                albedo: row["albedo"].as_f64(),
                mountingplace: optional(&row, "mountingplace"),
                loss: row["loss"].as_f64(),
                inverter_paco: row["inverter_paco"].as_f64(),
            });
            signatures.push(dict(object(p)?.iter().filter_map(|(k, v)| {
                let k = k.as_str_like()?;
                (!matches!(
                    k,
                    "name"
                        | "parameters_estimated"
                        | "correction_group"
                        | "curtailment_key"
                        | "learning_guard_key"
                        | "learning_guard_max"
                        | "learning_guard_max_gap_seconds"
                ))
                .then(|| (k.to_owned(), v.clone()))
            })));
        }
        if keys.iter().collect::<BTreeSet<_>>().len() != keys.len() {
            return Err(Error::value(
                "Adaptive planes require distinct measurement keys.",
            ));
        }
        let mut signature_tail = Vec::new();
        if let Some(k) = &total {
            if keys.contains(k) {
                return Err(Error::value(
                    "A total measurement key must be distinct from individual plane keys.",
                ));
            }
            let channel = channels.get_str(k).cloned().unwrap_or(Py::None);
            learning.push(Learning::new(k.clone(), &a, &json_value(&channel)?, true));
            signature_tail.push((
                "total_measurement".into(),
                dict([
                    ("key".into(), Py::Str(k.clone())),
                    ("channel".into(), channel),
                ]),
            ));
        }
        if physical.iter().any(|p| p.inverter_paco.is_some()) {
            signature_tail.push(("bounded_power_model_version".into(), Py::Int(2.into())))
        }
        if learning.iter().any(|p| p.reference && p.disabled()) {
            return Err(Error::value(
                "Curtailed hybrid planes cannot serve as weather references.",
            ));
        }
        if learning.iter().any(|p| {
            [&p.flag, &p.guard]
                .into_iter()
                .flatten()
                .any(|k| learning.iter().any(|q| q.key == *k))
        }) {
            return Err(Error::value(
                "Power and learning-status measurements must use distinct keys.",
            ));
        }
        let mut references = Vec::new();
        for condition in [
            |p: &Learning| p.reference,
            |p: &Learning| !p.sensitive,
            Learning::guarded,
        ] {
            references = learning
                .iter()
                .filter(|p| condition(p))
                .map(|p| p.key.clone())
                .collect();
            if !references.is_empty() {
                break;
            }
        }
        let mut groups = Groups::new();
        for p in &learning {
            let name = if total.is_some() {
                "plant".into()
            } else if let Some(g) = &p.group {
                format!("group:{g}")
            } else if references.contains(&p.key) {
                "reference".into()
            } else {
                format!("plane:{}", p.key)
            };
            groups.entry(name).or_default().push(p.key.clone());
        }
        let settings = Settings {
            albedo: a["albedo"].as_f64().unwrap_or(0.25),
            transposition_model: SkyDiffuseModel::from_name(
                a["transposition_model"].as_str().unwrap_or("perez"),
            )
            .map_err(|e| Error::value(e.to_string()))?,
            apply_iam: a["apply_iam"] == true,
            temperature_coefficient: a["temperature_coefficient"].as_f64().unwrap_or(-0.36),
            inverter_efficiency: a["inverter_efficiency"].as_f64().unwrap_or(0.96),
        };
        let mut capacity = a["max_ac_power_w"].as_f64().unwrap_or(0.);
        if capacity == 0. {
            capacity = physical
                .iter()
                .map(|p| p.inverter_paco.unwrap_or(p.peakpower.unwrap_or(0.) * 1000.))
                .sum()
        }
        let source = object(adaptive)?;
        let signature_fields = vec![
            ("latitude".into(), Py::Float(lat)),
            ("longitude".into(), Py::Float(lon)),
            ("timezone".into(), Py::Str(timezone.into())),
            (
                "settings".into(),
                dict(
                    [
                        "weather_models",
                        "regional_weather_model",
                        "regional_horizon_hours",
                        "transposition_model",
                        "inverter_efficiency",
                        "temperature_coefficient",
                        "albedo",
                        "apply_iam",
                    ]
                    .map(|k| (k.into(), source.get_str(k).cloned().unwrap_or(Py::None))),
                ),
            ),
            ("planes".into(), Py::List(signatures)),
            ("channels".into(), dict(channel_values)),
        ];
        let nowcast = a["nowcast_enabled"] == true;
        let trend = a["trend_enabled"] == true;
        let int = |k: &str, default: i64, max: i64| a[k].as_i64().unwrap_or(default).clamp(0, max);
        Ok(Self {
            zone: Zone::new(timezone)?,
            lat,
            lon,
            settings,
            planes: physical,
            keys,
            learning,
            references,
            groups,
            total,
            validation: Validation {
                window: int("validation_days", 7, 30),
                days: int("min_validation_days", 3, 14) as usize,
                samples: int("min_validation_samples", 32, i64::MAX) as usize,
                improvement: a["min_validation_improvement"].as_f64().unwrap_or(0.02),
                enabled: [nowcast, nowcast && trend],
            },
            days: int("learning_days", 21, 30),
            min_days: int("min_training_days", 5, 14),
            outage: if a["calibration_outage_filter_enabled"] == false {
                0.
            } else {
                a["calibration_outage_threshold"].as_f64().unwrap_or(0.55)
            },
            diagnostic_days: int("diagnostics_days", 7, 30),
            delay: int("training_delay_minutes", 15, 120),
            retention: int("archive_retention_days", 60, 365),
            nowcast,
            trend,
            solar: a["solar_response_enabled"] == true,
            weather: a["weather_response_enabled"] == true,
            models,
            regional: optional(&a, "regional_weather_model"),
            horizon: a["regional_horizon_hours"].as_f64().unwrap_or(6.),
            mode: optional(&a, "correction_mode").unwrap_or_else(|| "auto".into()),
            capacity,
            estimated,
            adaptive: a,
            sample_keys,
            signature_fields,
            signature_tail,
        })
    }

    /// Physical signature, independent of learning guards and candidate selection.
    pub fn signature(&self, profiles: &Value) -> Result<String> {
        let profiles = if profiles.is_null() {
            json!({})
        } else {
            profiles.clone()
        };
        let mut fields = self.signature_fields.clone();
        fields.push((
            "profiles".into(),
            loads(&profiles.to_string()).map_err(|e| Error::value(e.message))?,
        ));
        fields.extend(self.signature_tail.clone());
        digest(&dict(fields))
    }

    pub(crate) fn indices(&self, keys: &[String]) -> Vec<usize> {
        if self.total.is_some() && !keys.is_empty() {
            return (0..self.keys.len()).collect();
        }
        keys.iter()
            .filter_map(|k| self.keys.iter().position(|key| key == k))
            .collect()
    }
}
