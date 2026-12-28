//! thermal/planninginput.py assembles the optimizer's thermal device from validated
//! models and forecasts. All powers are watts and slot durations are seconds on input.

use std::collections::BTreeMap;

use eos_heatpump::heatpump::{
    HeatPumpDefrostSettings, HeatPumpElectricalSettings, HeatPumpProfile, WeatherAttributes,
    describe_rated_temperatures, evaluate_heat_pump, frost_defrost_rate_per_hour,
    frost_energy_per_defrost_kwh, frost_physics_skip_flag, get_heat_pump_operating_points,
    outside_operating_range,
};
use eos_models::thermal::{ThermalParams, ThermalParamsArgs};
use eos_numeric::pyfmt::float_fixed;
use eos_numeric::{NdArray, np, py};
use eos_pydantic::value::Value;

use crate::fields::float_of;
use crate::thermalcomfort::DEFAULT_ABSENCE_MINIMUM_C;
use crate::thermaldistribution::{
    Distribution, DistributionDynamics, FlowOrFan, build_distribution_dynamics,
    distribution_capacities_j_per_k, distribution_electric_power_w,
};
use crate::thermalmodels::RoomModel;
use crate::{Error, Result};

/// Number of operating points per slot in the optimizer's tables.
pub const MAX_OPERATING_POINTS: usize = 16;
/// Maximum control slots per heat source, shared with the workload preview.
pub const MAX_SLOTS: usize = 4096;

impl From<eos_heatpump::error::Error> for Error {
    fn from(error: eos_heatpump::error::Error) -> Self {
        match error {
            eos_heatpump::error::Error::Validation(e) => Self::Validation(e),
            other => Self::from_exception(&other),
        }
    }
}

/// A temperature that is constant or specified for each slot.
#[derive(Clone, Copy)]
pub enum PerSlot<'a> {
    /// Same value throughout the horizon.
    Scalar(f64),
    /// One value per slot.
    Series(&'a [f64]),
}

impl PerSlot<'_> {
    fn expand(self, slots: usize, name: &str) -> Result<Vec<f64>> {
        match self {
            Self::Scalar(v) => Ok(vec![v; slots]),
            Self::Series(values) if values.len() == slots => Ok(values.to_vec()),
            Self::Series(values) => Err(Error::value(format!(
                "{name} needs {slots} values, got ({},).",
                values.len()
            ))),
        }
    }
}

/// Optional arguments of build_thermal_device, with the defaults of the reference.
pub struct PlanningOptions<'a> {
    /// Fixed shortfall threshold, otherwise the band minimum.
    pub comfort_shortfall_c: Option<f64>,
    /// Nominal duration.
    pub slot_seconds: f64,
    /// Unelapsed share of slot zero.
    pub first_slot_fraction: f64,
    /// Consumption outside the performance map.
    pub electrical: HeatPumpElectricalSettings,
    /// Compressor state before the horizon.
    pub initial_running: bool,
    /// User or grid restrictions.
    pub blocked: Option<&'a [bool]>,
    /// Fan level IDs, one per slot.
    pub fan_levels: Option<&'a [String]>,
    /// Inlet temperatures of non-air sources.
    pub source_temperature_c: Option<&'a [f64]>,
    /// Outdoor relative humidity in percent.
    pub relative_humidity: Option<&'a [f64]>,
    /// Defrost correction.
    pub defrost: HeatPumpDefrostSettings,
    /// Load share at which to evaluate a fixed rating.
    pub assumed_thermal_load_fraction: f64,
    /// Protection minimum, disabled with None.
    pub protection_min_c: Option<PerSlot<'a>>,
    /// Room temperature of the reference state, the target of the last band by default. The
    /// last slot counts for the end value of the heat, the mean of the last 24 hours for the
    /// heat after the horizon.
    pub reference_room_c: Option<PerSlot<'a>>,
    /// Accept map values outside the rated region.
    pub allow_clamped_rating: bool,
    /// Electrical limit including fixed and auxiliary consumption.
    pub max_electric_power_w: Option<f64>,
    /// Weights of the three shortfall tiers, by slot.
    pub under_weight: Option<&'a NdArray<f64>>,
    /// Device name.
    pub name: &'a str,
}

impl Default for PlanningOptions<'_> {
    fn default() -> Self {
        Self {
            comfort_shortfall_c: None,
            slot_seconds: 900.0,
            first_slot_fraction: 1.0,
            electrical: HeatPumpElectricalSettings::default(),
            initial_running: false,
            blocked: None,
            fan_levels: None,
            source_temperature_c: None,
            relative_humidity: None,
            defrost: HeatPumpDefrostSettings::default(),
            assumed_thermal_load_fraction: 1.0,
            protection_min_c: Some(PerSlot::Scalar(DEFAULT_ABSENCE_MINIMUM_C)),
            reference_room_c: None,
            allow_clamped_rating: false,
            max_electric_power_w: None,
            under_weight: None,
            name: "heat_pump",
        }
    }
}

/// steady_reference solves the augmented steady-state system with the room held fixed.
///
/// # Errors
/// Invalid shapes or a singular system.
pub fn steady_reference(
    a: &NdArray<f64>,
    b: &[f64],
    e: &[f64],
    outdoor_c: f64,
    room_c: f64,
) -> Result<(Vec<f64>, f64)> {
    let n = b.len();
    if !(2..=3).contains(&n) || a.shape() != [n, n] || e.len() != n {
        return Err(Error::value(
            "Expected thermal dynamics with two or three states",
        ));
    }
    let mut system = vec![vec![0.0; n + 1]; n + 1];
    let mut rhs = vec![0.0; n + 1];
    for i in 0..n {
        for (j, entry) in system[i][..n].iter_mut().enumerate() {
            *entry = f64::from(i == j) - a.as_slice()[i * n + j];
        }
        system[i][n] = -b[i];
        rhs[i] = e[i] * outdoor_c;
    }
    system[n][0] = 1.0;
    rhs[n] = room_c;
    let solution = crate::solve::solve(system, rhs)?;
    Ok((solution[..n].to_vec(), solution[n]))
}

/// _within_electric_limit keeps the prefix up to the first point over the limit.
///
/// # Errors
/// Mismatched or oversized operating tables.
pub fn within_electric_limit(
    heat: &[f64],
    power: &[f64],
    limit_w: f64,
) -> Result<(Vec<f64>, Vec<f64>)> {
    if heat.len() != power.len() || heat.len() > MAX_OPERATING_POINTS {
        return Err(Error::value("Invalid operating table size"));
    }
    for (i, &value) in power.iter().enumerate() {
        if value <= limit_w + 1e-9 {
            continue;
        }
        if i == 0 {
            return Ok((Vec::new(), Vec::new()));
        }
        let weight = py::true_div(limit_w - power[i - 1], value - power[i - 1])?;
        let cut = heat[i - 1] + weight * (heat[i] - heat[i - 1]);
        let (mut h, mut p) = (heat[..i].to_vec(), power[..i].to_vec());
        if cut > heat[i - 1] + 1e-6 {
            h.push(cut);
            p.push(limit_w);
        }
        return Ok((h, p));
    }
    Ok((heat.to_vec(), power.to_vec()))
}

fn value_at<T: Copy>(values: Option<&[T]>, slot: usize) -> Result<Option<T>> {
    values
        .map(|v| {
            v.get(slot).copied().ok_or_else(|| Error::Other {
                class: "IndexError",
                message: format!(
                    "index {slot} is out of bounds for axis 0 with size {}",
                    v.len()
                ),
            })
        })
        .transpose()
}

struct Frost {
    energy_kwh: Option<f64>,
    flags: Vec<String>,
}

impl Frost {
    fn new(profile: &HeatPumpProfile, options: &PlanningOptions<'_>) -> Result<Self> {
        let mut flags = Vec::new();
        let mut energy_kwh = None;
        let settings = &options.defrost;
        if settings.mode == "frost_physics" {
            if !profile.heat_pump_type.starts_with("air_to_") {
                return Err(Error::value(
                    "Air frost correction cannot be applied to water or brine sources",
                ));
            }
            flags.push("defrost_frost_physics_expected_count_not_event_prediction".to_owned());
            let available = options
                .relative_humidity
                .is_some_and(|v| v.iter().all(|h| h.is_finite()));
            if let Some(skip) = frost_physics_skip_flag(profile, settings, available) {
                flags.push(skip.to_owned());
            } else {
                energy_kwh = Some(frost_energy_per_defrost_kwh(profile, settings)?);
            }
        }
        Ok(Self { energy_kwh, flags })
    }
}

struct Table {
    heat: Vec<f64>,
    power: Vec<f64>,
    rate: Vec<f64>,
    extra: Vec<f64>,
}

impl Table {
    fn for_slot(
        profile: &HeatPumpProfile,
        options: &PlanningOptions<'_>,
        slot: usize,
        outdoor: f64,
        delivery: f64,
        frost: &mut Frost,
    ) -> Result<Self> {
        let humidity = value_at(options.relative_humidity, slot)?;
        let weather = WeatherAttributes {
            weather_temp_air: Some(outdoor),
            weather_relative_humidity: humidity,
            weather_dew_point: None,
        };
        let source = value_at(options.source_temperature_c, slot)?;
        let rated_at = source.unwrap_or(outdoor);
        if !profile.operating_points.is_empty() {
            let points = get_heat_pump_operating_points(profile, &weather, delivery, source)?;
            let barred = value_at(options.blocked, slot)?.unwrap_or(false);
            if points.is_empty() && !barred && !outside_operating_range(profile, rated_at) {
                return Err(Error::value(format!(
                    "The heat pump profile has no operating point for slot {slot} ({} C outdoor \
                     or source, {} C delivery temperature). It has data for {}.",
                    float_fixed(rated_at, 1),
                    float_fixed(delivery, 1),
                    describe_rated_temperatures(profile)
                )));
            }
            if points.len() > MAX_OPERATING_POINTS {
                return Err(Error::value("At most 16 operating points per slot."));
            }
            let (rate, extra) = if let (Some(energy), Some(humidity)) = (frost.energy_kwh, humidity)
            {
                let rate = frost_defrost_rate_per_hour(outdoor, humidity, &options.defrost)?;
                (rate, rate * energy * 1000.0)
            } else {
                (0.0, 0.0)
            };
            return Ok(Self {
                heat: points.iter().map(|p| p.thermal_power_w).collect(),
                power: points.iter().map(|p| p.electric_power_w + extra).collect(),
                rate: vec![rate; points.len()],
                extra: vec![extra; points.len()],
            });
        }
        let rating = evaluate_heat_pump(profile, &weather, delivery, None, None, source)?;
        if !rating.supported && !options.allow_clamped_rating {
            return Err(Error::value(format!(
                "The rating of slot {slot} ({} C outdoor or source, {} C delivery temperature) is \
                 outside of the support of the performance map ({}). The map covers {}.",
                float_fixed(rated_at, 1),
                float_fixed(delivery, 1),
                rating.quality_flags.join(", "),
                describe_rated_temperatures(profile)
            )));
        }
        let load = rating.max_thermal_power_w * options.assumed_thermal_load_fraction;
        let performance = evaluate_heat_pump(
            profile,
            &weather,
            delivery,
            Some(load),
            Some(&options.defrost),
            source,
        )?;
        let low = performance.min_thermal_power_w.unwrap_or(0.0);
        let high = performance.max_thermal_power_w;
        let heat = if high > low {
            vec![low, high]
        } else {
            vec![high]
        };
        let power = heat
            .iter()
            .map(|&h| py::true_div(h, performance.cop))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let raw = py::true_div(performance.cop, performance.defrost_multiplier)?;
        let rate = vec![performance.defrost_rate_per_hour.unwrap_or(0.0); heat.len()];
        let extra = power
            .iter()
            .zip(&heat)
            .map(|(p, h)| Ok(p - py::true_div(*h, raw)?))
            .collect::<Result<Vec<_>>>()?;
        if options.defrost.mode == "frost_physics" {
            for flag in &performance.quality_flags {
                if flag.starts_with("defrost_") && !frost.flags.contains(flag) {
                    frost.flags.push(flag.clone());
                }
            }
        }
        Ok(Self {
            heat,
            power,
            rate,
            extra,
        })
    }

    fn limit(&mut self, limit: f64, active: bool) -> Result<()> {
        let (heat, power) = within_electric_limit(&self.heat, &self.power, limit)?;
        if active && !heat.is_empty() {
            let interpolate = |v: &[f64]| {
                np::interp_array(&heat, &self.heat, v).map_err(|e| Error::value(e.to_string()))
            };
            self.rate = interpolate(&self.rate)?;
            self.extra = interpolate(&self.extra)?;
        }
        if heat.is_empty() {
            self.rate.clear();
            self.extra.clear();
        }
        self.heat = heat;
        self.power = power;
        Ok(())
    }
}

fn append_row(data: &mut Vec<f64>, row: &[f64]) {
    let end = data.len() + MAX_OPERATING_POINTS;
    data.extend_from_slice(row);
    data.resize(end, row.last().copied().unwrap_or(0.0));
}

fn array(shape: &[usize], data: Vec<f64>) -> Result<NdArray<f64>> {
    NdArray::from_vec(shape, data).map_err(|e| Error::value(e.to_string()))
}

/// build_thermal_device prepares the exact per-slot dynamics, operating tables,
/// comfort bounds and terminal reference for the optimizer.
///
/// # Errors
/// Unsupported distribution, inconsistent lengths, invalid rating, singular reference
/// state or invalid optimizer parameters.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub fn build_thermal_device(
    building: &RoomModel,
    distribution: &Distribution,
    profile: &HeatPumpProfile,
    outdoor_c: &[f64],
    comfort_bands: &[Value],
    initial_temperature_c: &[f64],
    delivery_temperature_c: Option<PerSlot<'_>>,
    options: &PlanningOptions<'_>,
) -> Result<ThermalParams> {
    let states = match distribution {
        Distribution::Direct => 2,
        Distribution::Air(_) if profile.heat_pump_type.ends_with("_to_air") => 3,
        Distribution::Air(_) => {
            return Err(Error::value(
                "An air distribution needs a heat pump that heats air.",
            ));
        }
        Distribution::Water(_) => {
            return Err(Error::value(concat!(
                "Only direct and air distributions are supported (2 or 3 states); water and ",
                "buffer distributions (4-5 states) are not available yet."
            )));
        }
    };
    let slots = outdoor_c.len();
    if slots == 0 || comfort_bands.len() != slots {
        return Err(Error::value(
            "outdoor_c and comfort_bands need one value per slot.",
        ));
    }
    if slots > MAX_SLOTS
        || options
            .under_weight
            .is_some_and(|v| v.len() > MAX_SLOTS * 3)
        || options.blocked.is_some_and(|v| v.len() > MAX_SLOTS)
    {
        return Err(Error::value(
            "Thermal planning exceeds the supported horizon",
        ));
    }
    let delivery = delivery_temperature_c
        .ok_or_else(|| Error::value("delivery_temperature_c is required."))?
        .expand(slots, "delivery_temperature_c")?;
    if !(0.0 < options.first_slot_fraction && options.first_slot_fraction <= 1.0) {
        return Err(Error::value("first_slot_fraction must be in (0, 1]."));
    }
    let mut frost = Frost::new(profile, options)?;
    if initial_temperature_c.len() != states {
        return Err(Error::value(format!(
            "initial_temperature_c needs {states} values."
        )));
    }
    let electrical = &options.electrical;
    let standby = electrical.standby_power_w.unwrap_or(0.0);
    let auxiliary = electrical.running_auxiliary_power_w.unwrap_or(0.0);
    let mut cache = BTreeMap::new();
    let mut dynamics_a = Vec::new();
    let mut dynamics_b = Vec::new();
    let mut dynamics_e = Vec::new();
    let mut fixed = Vec::new();
    let mut hours = Vec::new();
    let mut last_key = None;
    for slot in 0..slots {
        let seconds = if slot == 0 {
            options.slot_seconds * options.first_slot_fraction
        } else {
            options.slot_seconds
        };
        hours.push(seconds / 3600.0);
        let id = options
            .fan_levels
            .map(|levels| {
                levels
                    .get(slot)
                    .map(String::as_str)
                    .ok_or_else(|| Error::Other {
                        class: "IndexError",
                        message: "list index out of range".into(),
                    })
            })
            .transpose()?;
        let fan = id.map_or(FlowOrFan::None, |s| FlowOrFan::Text(s.to_owned()));
        let key = (seconds.to_bits(), id);
        let dynamics = match cache.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => entry.insert(
                build_distribution_dynamics(building, distribution, seconds, &fan)?,
            ),
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
        };
        dynamics_a.extend_from_slice(dynamics.a.as_slice());
        dynamics_b.extend_from_slice(&dynamics.b);
        dynamics_e.extend_from_slice(&dynamics.e);
        last_key = Some(key);
        let (circulation, _) = distribution_electric_power_w(distribution, &fan)?;
        fixed.push(standby + circulation.unwrap_or(0.0));
    }
    let mut points = Vec::new();
    let mut power = Vec::new();
    let mut counts = Vec::new();
    let mut rates = Vec::new();
    let mut extras = Vec::new();
    let active = frost.energy_kwh.is_some();
    for slot in 0..slots {
        let mut table = Table::for_slot(
            profile,
            options,
            slot,
            outdoor_c[slot],
            delivery[slot],
            &mut frost,
        )?;
        if let Some(limit) = options.max_electric_power_w {
            table.limit(limit - fixed[slot] - auxiliary, active)?;
        }
        counts.push(
            i64::try_from(table.heat.len())
                .map_err(|_| Error::value("Too many operating points"))?,
        );
        append_row(&mut points, &table.heat);
        append_row(&mut power, &table.power);
        if active {
            append_row(&mut rates, &table.rate);
            append_row(&mut extras, &table.extra);
        }
    }

    let band_values = |field| {
        comfort_bands
            .iter()
            .map(|b| float_of(b, "ThermalComfortBand", field))
            .collect::<Result<Vec<_>>>()
    };
    let lower = band_values("min_temperature_c")?;
    let upper = band_values("max_temperature_c")?;
    let protection = options
        .protection_min_c
        .map(|v| v.expand(slots, "protection_min_c"))
        .transpose()?
        .map(|v| {
            v.into_iter()
                .zip(&lower)
                .map(|(p, &min)| np::minimum(p, min))
                .collect()
        });
    let shortfall = options
        .comfort_shortfall_c
        .map_or(lower, |v| vec![v; slots]);
    let day = py::round(py::true_div(86400.0, options.slot_seconds)?)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(usize::MAX);
    let last = slots.saturating_sub(day);
    let mean_outdoor = np::mean(&outdoor_c[last..]);
    let room = match options.reference_room_c {
        Some(value) => value,
        None => PerSlot::Scalar(float_of(
            &comfort_bands[slots - 1],
            "ThermalComfortBand",
            "target_temperature_c",
        )?),
    }
    .expand(slots, "reference_room_c")?;
    let DistributionDynamics { a, b, e } = last_key
        .and_then(|key| cache.get(&key))
        .ok_or_else(|| Error::value("Missing slot dynamics"))?;
    let (reference, heat) = steady_reference(a, b, e, mean_outdoor, room[slots - 1])?;
    // The time after the horizon has every hour of the day, not only the last one.
    let (_, expected_heat) = steady_reference(a, b, e, mean_outdoor, np::mean(&room[last..]))?;
    // Within the horizon the days can differ: the 24 hours around each slot, moved into the
    // horizon at its ends. A horizon of up to 24 hours is one window, the one above.
    let window = slots - last;
    let expected_slot_heat = (0..slots)
        .map(|slot| {
            let start = slot.saturating_sub(window / 2).min(last);
            let day = start..start + window;
            let (_, heat) = steady_reference(
                a,
                b,
                e,
                np::mean(&outdoor_c[day.clone()]),
                np::mean(&room[day]),
            )?;
            Ok(heat)
        })
        .collect::<Result<Vec<_>>>()?;
    let table_shape = [slots, MAX_OPERATING_POINTS];
    let capacity = distribution_capacities_j_per_k(building, distribution)?
        .into_iter()
        .map(|v| v / 3600.0)
        .collect();
    ThermalParams::new(ThermalParamsArgs {
        name: options.name.to_owned(),
        initial_temperature_c: initial_temperature_c.to_vec(),
        initial_running: options.initial_running,
        dynamics_a: array(&[slots, states, states], dynamics_a)?,
        dynamics_b: array(&[slots, states], dynamics_b)?,
        dynamics_e: array(&[slots, states], dynamics_e)?,
        outdoor_c: outdoor_c.to_vec(),
        slot_hours: hours,
        comfort_min_c: shortfall,
        comfort_max_c: upper,
        protection_min_c: protection,
        operating_heat_w: array(&table_shape, points)?,
        operating_electric_w: array(&table_shape, power)?,
        operating_count: counts,
        blocked: options.blocked.map(<[bool]>::to_vec),
        fixed_power_w: Some(fixed),
        running_auxiliary_power_w: auxiliary,
        startup_energy_wh: electrical.startup_energy_wh.unwrap_or(0.0),
        startup_warmup_s: electrical.startup_warmup_seconds.unwrap_or(0.0),
        capacity_wh_per_k: capacity,
        reference_temperature_c: reference,
        reference_heat_w: heat,
        expected_heat_w: expected_heat,
        expected_slot_heat_w: Some(expected_slot_heat),
        max_electric_power_w: options.max_electric_power_w.unwrap_or(f64::INFINITY),
        under_weight: options.under_weight.cloned(),
        defrost_rate_per_hour: active.then(|| array(&table_shape, rates)).transpose()?,
        defrost_electric_w: active.then(|| array(&table_shape, extras)).transpose()?,
        defrost_flags: frost.flags,
    })
    .map_err(|e| Error::from_exception(&e))
}
