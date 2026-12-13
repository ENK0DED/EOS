//! measurement/batterycapacity.py and Measurement.estimate_battery_capacity.
use std::sync::{Arc, OnceLock};

use crate::measurement::{Measurement, window};
use crate::quality::{SampleQuality, SampleStatus, quality};
use crate::settings::{field, number, text};
use crate::timestamp::instant_us;
use crate::{DataError, Result};
use eos_devsettings::batterysettings::BatteryDevice;
use eos_measurement::energy::{
    IntegrationMethod, MeasurementChannelSettings, Quantity, Unit, valid_reading,
};
use eos_numeric::py;
use eos_pydantic::model::model_validate;
use eos_pydantic::schema::{
    Config, Extra, Field, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::{aware_datetime, objects::as_datetime};
use eos_time::datetime::DateTime;

pub use eos_providersettings::measurement::batterycapacity::battery_capacity_estimation_settings;

fn capacity_model(name: &str) -> ModelBuilder {
    ModelBuilder::new(name)
        .module("akkudoktoreos.measurement.batterycapacity")
        .config(Config {
            extra: Extra::Forbid,
            allow_inf_nan: false,
            ..Config::default()
        })
}

/// BatteryCapacityRequest with aware dates, ordered anchors and independent SoC reference.
pub fn battery_capacity_request() -> &'static Arc<ModelClass> {
    static MODEL: OnceLock<Arc<ModelClass>> = OnceLock::new();
    MODEL.get_or_init(|| {
        capacity_model("BatteryCapacityRequest")
            .field("start", aware_datetime(), Field::required())
            .field("end", aware_datetime(), Field::required())
            .field(
                "start_soc_percentage",
                Type::Float,
                Field::required().ge(0).le(100),
            )
            .field(
                "end_soc_percentage",
                Type::Float,
                Field::default(100).ge(0).le(100),
            )
            .field(
                "soc_reference",
                Type::Literal(
                    ["bms", "external_calibration", "voltage_current_anchor"]
                        .into_iter()
                        .map(Value::from)
                        .collect(),
                ),
                Field::required(),
            )
            .field("store_estimate", Type::Bool, Field::default(false))
            .model_validator(
                "ordered",
                ModelValidatorFn::After(Arc::new(|v, _| {
                    let (start, end) = anchors(v).map_err(|e| FnError::Value(e.message))?;
                    if end.timestamp().map_err(|e| FnError::Value(e.message))?
                        <= start.timestamp().map_err(|e| FnError::Value(e.message))?
                    {
                        return Err(FnError::Value("end must be after start.".into()));
                    }
                    Ok(v.clone())
                })),
            )
            .build()
    })
}

/// BatteryCapacityEstimate. All output fields are required, including warnings.
pub fn battery_capacity_estimate() -> &'static Arc<ModelClass> {
    static MODEL: OnceLock<Arc<ModelClass>> = OnceLock::new();
    MODEL.get_or_init(|| {
        let mut b = capacity_model("BatteryCapacityEstimate")
            .field("battery_id", Type::Str, Field::required())
            .field("start", aware_datetime(), Field::required())
            .field("end", aware_datetime(), Field::required())
            .field("soc_reference", Type::Str, Field::required());
        for key in [
            "start_soc_percentage",
            "end_soc_percentage",
            "estimated_capacity_wh",
            "configured_capacity_wh",
            "capacity_change_percentage",
            "model_end_soc_percentage_unclipped",
            "model_soc_error_percentage_points",
            "charge_energy_wh",
            "discharge_energy_wh",
            "stored_energy_change_wh",
            "charging_efficiency",
            "discharging_efficiency",
        ] {
            b = b.field(key, Type::Float, Field::required());
        }
        for key in ["power_key", "positive_power", "integration_method"] {
            b = b.field(key, Type::Str, Field::required());
        }
        b.field("coverage_seconds", Type::Float, Field::required())
            .field("samples_used", Type::Int, Field::required())
            .field("warnings", Type::list(Type::Str), Field::required())
            .build()
    })
}

fn anchors(request: &Value) -> Result<(&DateTime, &DateTime)> {
    let date = |key| {
        as_datetime(field(request, key))
            .ok_or_else(|| DataError::value("Explicit timezone required."))
    };
    Ok((date("start")?, date("end")?))
}

fn check_duration(request: &Value, settings: &Value) -> Result<()> {
    let (a, b) = anchors(request)?;
    if b.timestamp()? - a.timestamp()? > number(settings, "max_duration_hours")? * 3600.0 {
        return Err(DataError::value(
            "Requested period exceeds capacity_estimation.max_duration_hours.",
        ));
    }
    Ok(())
}

/// Resolved battery parameters read by estimate_capacity.
#[derive(Clone, Copy, Debug)]
pub struct Parameters {
    /// Configured capacity in Wh.
    pub capacity_wh: f64,
    /// Fraction retained on charging.
    pub charging_efficiency: f64,
    /// Fraction delivered on discharging.
    pub discharging_efficiency: f64,
}

impl Parameters {
    /// battery.resolve_operating_parameters() at the reference operating point.
    ///
    /// # Errors
    /// Device profile resolution errors.
    pub fn resolve(device: &BatteryDevice) -> Result<Self> {
        let p = device
            .resolve_operating_parameters(None)
            .map_err(|e| DataError::new(e.class_name(), e.message()))?;
        Ok(Self {
            capacity_wh: p.capacity_wh.to_f64_saturating(),
            charging_efficiency: p.charging_efficiency,
            discharging_efficiency: p.discharging_efficiency,
        })
    }
}

/// One configured battery. Resolve the profile only after reading the bounded samples.
pub struct Battery<'a> {
    /// Device identifier in the configuration.
    pub device_id: &'a str,
    /// Validated BatteryCapacityEstimationSettings when configured.
    pub settings: Option<&'a Value>,
    /// Usually a closure calling Parameters::resolve.
    pub resolve: &'a dyn Fn() -> Result<Parameters>,
}

/// Raw signed DC sample of estimate_capacity.
pub type PowerSample = (DateTime, Value, SampleQuality);

#[derive(Default)]
struct Integral {
    charge: f64,
    discharge: f64,
    net: f64,
    min: f64,
    max: f64,
    coverage: f64,
    used: i64,
}

impl Integral {
    fn add(&mut self, energy: f64, params: Parameters) {
        self.charge += py::max(0.0, energy);
        self.discharge += py::max(0.0, -energy);
        self.net += if energy >= 0.0 {
            energy * params.charging_efficiency
        } else {
            energy / params.discharging_efficiency
        };
        self.min = py::min(self.min, self.net);
        self.max = py::max(self.max, self.net);
    }

    fn segment(&mut self, p: f64, q: f64, duration: f64, params: Parameters) {
        if p * q < 0.0 {
            let first = duration * p.abs() / (p.abs() + q.abs());
            self.add(p * first / 7200.0, params);
            self.add(q * (duration - first) / 7200.0, params);
        } else {
            self.add((p + q) * duration / 7200.0, params);
        }
        self.coverage += duration;
        self.used += 1;
    }
}

fn measured(value: &Value, q: &SampleQuality) -> Result<f64> {
    let reading = if q.status == SampleStatus::Measured {
        valid_reading(value, None)?
    } else {
        None
    };
    reading.ok_or_else(|| {
        DataError::value("Capacity estimation requires finite measured power samples throughout.")
    })
}

fn integrate(
    samples: &[PowerSample],
    bounds: (f64, f64),
    max_gap: f64,
    linear: bool,
    factor: f64,
    params: Parameters,
) -> Result<Integral> {
    let mut points = Vec::new();
    for (dt, value, q) in samples {
        if dt.tz.is_none() || dt.utcoffset()?.is_none() {
            return Err(DataError::value("Explicit sample timezone required."));
        }
        points.push((dt.timestamp()?, value, q));
    }
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    if points.windows(2).any(|p| p[0].0 == p[1].0) {
        return Err(DataError::value("Duplicate power sample timestamps."));
    }
    let (left, right) = bounds;
    let mut cursor = left;
    let mut total = Integral::default();
    for pair in points.windows(2) {
        let ((a, va, qa), (b, vb, qb)) = (pair[0], pair[1]);
        let (lo, hi) = (py::max(left, a), py::min(right, b));
        if hi <= lo {
            continue;
        }
        if lo > cursor + 1e-6 || b - a > max_gap {
            return Err(DataError::value(
                "Incomplete power coverage or sample gap exceeds max_gap_seconds.",
            ));
        }
        let (p, q) = (measured(va, qa)? * factor, measured(vb, qb)? * factor);
        if qb.reset || qa.generation != qb.generation {
            return Err(DataError::value(
                "Power sensor reset or generation change within the period.",
            ));
        }
        let (p, q) = if linear {
            let slope = (q - p) / (b - a);
            (p + slope * (lo - a), p + slope * (hi - a))
        } else {
            (p, p)
        };
        total.segment(p, q, hi - lo, params);
        cursor = hi;
    }
    if cursor < right - 1e-6 || (total.coverage - (right - left)).abs() > 1e-6 {
        return Err(DataError::value(
            "Incomplete power coverage; no extrapolation to the SoC anchors.",
        ));
    }
    // Intersecting segments are contiguous, hence one more endpoint than segments.
    if total.used > 0 {
        total.used += 1;
    }
    Ok(total)
}

/// estimate_capacity on validated request, estimation settings and channel.
/// Returns a validated BatteryCapacityEstimate instance.
///
/// # Errors
/// Invalid parameters, inadequate coverage, quality, energy flow or SoC bounds.
#[allow(clippy::too_many_lines)]
pub fn estimate_capacity(
    request: &Value,
    settings: &Value,
    channel: &MeasurementChannelSettings,
    samples: &[PowerSample],
    battery_id: &str,
    params: Parameters,
) -> Result<Value> {
    check_duration(request, settings)?;
    let (start, end) = anchors(request)?;
    let a = number(request, "start_soc_percentage")?;
    let b = number(request, "end_soc_percentage")?;
    let delta = (b - a) / 100.0;
    if delta.abs() * 100.0 + 1e-9 < number(settings, "min_soc_change_percentage")? {
        return Err(DataError::value(
            "Independent SoC change is too small; full-to-full cannot identify capacity.",
        ));
    }
    if channel.quantity != Quantity::Power {
        return Err(DataError::value(
            "Capacity estimation requires signed battery DC power in W or kW.",
        ));
    }
    let (Some(gap), Some(method)) = (&channel.max_gap_seconds, channel.integration_method) else {
        return Err(DataError::value(
            "Power channels require an integration method and maximum sample gap.",
        ));
    };
    let Parameters {
        capacity_wh,
        charging_efficiency: eta_c,
        discharging_efficiency: eta_d,
    } = params;
    if !capacity_wh.is_finite() || capacity_wh <= 0.0 {
        return Err(DataError::value(
            "Configured capacity must be positive and finite.",
        ));
    }
    if ![eta_c, eta_d]
        .into_iter()
        .all(|e| e.is_finite() && e > 0.0 && e <= 1.0)
    {
        return Err(DataError::value(
            "Battery efficiencies must be finite and in (0, 1].",
        ));
    }
    let linear = method == IntegrationMethod::Linear;
    let factor = if channel.unit == Unit::KW {
        1000.0
    } else {
        1.0
    } * if text(settings, "positive_power")? == "charging" {
        1.0
    } else {
        -1.0
    };
    let total = integrate(
        samples,
        (start.timestamp()?, end.timestamp()?),
        gap.to_f64_saturating(),
        linear,
        factor,
        params,
    )?;
    let net = total.charge * eta_c - total.discharge / eta_d;
    if delta == 0.0 {
        return Err(DataError::new(
            "ZeroDivisionError",
            "float division by zero",
        ));
    }
    let capacity = net / delta;
    if !capacity.is_finite() || capacity <= 0.0 {
        return Err(DataError::value(
            "Energy flow disagrees with SoC change; check polarity and anchors.",
        ));
    }
    if a + total.min / capacity * 100.0 < -1e-6 || a + total.max / capacity * 100.0 > 100.0 + 1e-6 {
        return Err(DataError::value(
            "Fitted SoC leaves 0..100% within the period; check anchors and use the first full point.",
        ));
    }
    let model_end = a + net / capacity_wh * 100.0;
    let mut warnings = vec![
        Value::from(
            "Conditional estimate: SoC anchors, DC measurement boundary and configured efficiencies must be correct.",
        ),
        Value::from(
            "A single interval cannot independently identify both capacity and efficiencies.",
        ),
        Value::from("The active capacity_wh is unchanged."),
    ];
    if text(request, "soc_reference")? == "voltage_current_anchor" {
        warnings.push(Value::from(
            "Voltage/current anchors depend on chemistry, temperature and operating conditions.",
        ));
    }
    let mut data = Dict::new();
    data.insert(Value::from("battery_id"), Value::from(battery_id));
    for name in [
        "start",
        "end",
        "soc_reference",
        "start_soc_percentage",
        "end_soc_percentage",
    ] {
        data.insert(Value::from(name), field(request, name).clone());
    }
    for (key, value) in [
        ("estimated_capacity_wh", capacity),
        ("configured_capacity_wh", capacity_wh),
        (
            "capacity_change_percentage",
            (capacity / capacity_wh - 1.0) * 100.0,
        ),
        ("model_end_soc_percentage_unclipped", model_end),
        ("model_soc_error_percentage_points", model_end - b),
        ("charge_energy_wh", total.charge),
        ("discharge_energy_wh", total.discharge),
        ("stored_energy_change_wh", net),
        ("charging_efficiency", eta_c),
        ("discharging_efficiency", eta_d),
        ("coverage_seconds", total.coverage),
    ] {
        data.insert(Value::from(key), Value::Float(value));
    }
    for key in ["power_key", "positive_power"] {
        data.insert(Value::from(key), field(settings, key).clone());
    }
    data.insert(
        Value::from("integration_method"),
        Value::from(if linear { "linear" } else { "hold" }),
    );
    data.insert(Value::from("samples_used"), Value::from(total.used));
    data.insert(Value::from("warnings"), Value::List(warnings));
    model_validate(battery_capacity_estimate(), &Value::Dict(data), None)
        .map_err(DataError::from_model)
}

impl Measurement {
    /// Measurement.estimate_battery_capacity does not change active capacity or samples.
    ///
    /// # Errors
    /// Missing configuration, excessive history, profile or estimation failure.
    pub fn estimate_battery_capacity(
        &mut self,
        id: &str,
        request: &Value,
        batteries: &[Battery<'_>],
    ) -> Result<Value> {
        let mut matching = batteries.iter().filter(|b| b.device_id == id);
        let (Some(battery), None) = (matching.next(), matching.next()) else {
            return Err(DataError::value(
                "Require exactly one configured battery with this device_id.",
            ));
        };
        let settings = battery.settings.ok_or_else(|| {
            DataError::value("Configure devices.batteries[device_id].capacity_estimation first.")
        })?;
        check_duration(request, settings)?;
        let key = text(settings, "power_key")?;
        let channel = self.energy_channel(key)?.clone();
        if channel.quantity != Quantity::Power {
            return Err(DataError::value(
                "Capacity estimation requires a battery DC power channel.",
            ));
        }
        let gap = channel.max_gap_seconds.as_ref().ok_or_else(|| {
            DataError::value("Capacity estimation requires a bounded power channel gap.")
        })?;
        let context = gap
            .as_i64()
            .and_then(|i| i.checked_mul(1_000_000))
            .ok_or_else(|| DataError::new("OverflowError", "date value out of range"))?;
        let (start, end) = anchors(request)?;
        let mut samples = Vec::new();
        for r in window(
            &mut self.sequence,
            instant_us(start)?.saturating_sub(context),
            instant_us(end)?.saturating_add(context).saturating_add(1),
        )? {
            if let (Some(dt), Some(v)) = (r.date_time(), r.configured_value(key)) {
                if samples.len() >= 250_000 {
                    return Err(DataError::value(
                        "More than 250000 power samples; request a shorter period.",
                    ));
                }
                samples.push((dt.clone(), v.clone(), quality(r, key)?));
            }
        }
        estimate_capacity(
            request,
            settings,
            &channel,
            &samples,
            id,
            (battery.resolve)()?,
        )
    }
}
