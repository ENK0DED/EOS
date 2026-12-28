//! Thermal devices of `optimization/request/thermal.py`. Inputs are bound to one run.
use crate::forecast::{MAX_FORECAST_SLOTS, PredictionSource};
use crate::grid::{TimeGrid, add_seconds, read_series};
use crate::requestdevices::unknown_ids;
use crate::task::{ComfortBand, PlanningWarning, ThermalDeviceInfo};
use crate::{Error, Result};
use eos_heatpump::heatpump::{
    HeatPumpDefrostSettings, HeatPumpElectricalSettings, HeatPumpProfile, WaterHeatingCurve,
    WeatherAttributes, evaluate_water_heating_curve, infer_thermal_power_from_electric,
};
use eos_models::thermal::ThermalParams;
use eos_numeric::NdArray;
use eos_numeric::{py, pyfmt::float_fixed};
use eos_thermal::presencehistory::PresenceDiagnostics;
use eos_thermal::quality::MeasurementSample;
use eos_thermal::thermaldistribution::Distribution;
use eos_thermal::thermallearning::{
    StateOptions, estimate_thermal_state, latest_measurement, measured_samples, sample_values,
};
use eos_thermal::thermalmodels::{RoomModel, RoomModelKind};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, compare_datetimes, from_timestamp, to_datetime};
use eos_time::timedelta::Num;
use eos_time::tz::{self, TzArg};
use std::collections::BTreeMap;

/// `PlanningRequest.heat_source_blocks`: per heat source ID its periods, in the order of the
/// request (the first faulty block is the one reported). An ID appears once.
pub type Blocks = Vec<(String, Vec<(DateTime, DateTime)>)>;

/// `blocks.get(source_id)`: the periods of a heat source, none without an entry.
#[must_use]
pub fn periods_of<'a>(blocks: &'a Blocks, source_id: &str) -> &'a [(DateTime, DateTime)] {
    blocks
        .iter()
        .find(|(id, _)| id == source_id)
        .map_or(&[], |(_, periods)| periods.as_slice())
}

/// `ThermalResolver.__init__`: only enabled heat sources may be blocked.
///
/// # Errors
/// Unknown or disabled heat source.
pub fn check_blocks(blocks: &Blocks, enabled: &[&str]) -> Result<()> {
    if let Some(ids) = unknown_ids(blocks.iter().map(|(id, _)| id), |s| enabled.contains(&s)) {
        return Err(Error::value(format!(
            "Blocks supplied for unknown or disabled heat sources: {ids}."
        )));
    }
    Ok(())
}

/// The blocks of `ThermalResolver.__init__` as moments: a time without timezone is local
/// time of the configured location (`to_wall_datetime` in `general.timezone`, `UTC`
/// without one); an explicit offset or timezone keeps its instant.
///
/// # Errors
/// A time outside the calendar; `ValueError` for a block that does not end after its start.
pub fn wall_blocks(blocks: &Blocks, timezone: Option<&str>) -> Result<Blocks> {
    let zone = Input::Str(
        timezone
            .filter(|zone| !zone.is_empty())
            .unwrap_or("UTC")
            .to_owned(),
    );
    let wall = |moment: &DateTime| -> Result<DateTime> {
        // Written out, a datetime object without timezone is read like a text.
        let input = if moment.tz.is_none() {
            Input::Str(moment.isoformat('T')?)
        } else {
            Input::DateTime(moment.clone())
        };
        match to_datetime(&input, &Input::None, &zone, false, false)? {
            Formatted::Value(moment) => Ok(moment),
            Formatted::Text(_) => Err(Error::undefined("a date-time as text")),
        }
    };
    let mut result = Blocks::new();
    for (source_id, periods) in blocks {
        let mut intervals = Vec::with_capacity(periods.len());
        for (start, end) in periods {
            intervals.push((wall(start)?, wall(end)?));
        }
        result.push((source_id.clone(), intervals));
    }
    for (source_id, intervals) in &result {
        for (start, end) in intervals {
            if compare_datetimes(end, start, &Input::None)?.le() {
                return Err(Error::value(format!(
                    "A block of heat source {source_id} must end after its start: {} to {}.",
                    start.isoformat(' ')?,
                    end.isoformat(' ')?
                )));
            }
        }
    }
    Ok(result)
}

/// `at_shared_comfort_price`: the devices with the first two shortfall tiers relative to
/// the shared price.
///
/// The objective multiplies the tier weights of all heat sources by the highest comfort
/// price. The prices of the first two tiers belong to their source and must not rise with
/// it. The third tier is the comfort price itself.
///
/// # Errors
/// None for weights of the shape the device was built with.
pub fn at_shared_comfort_price(devices: Vec<ThermalDeviceInfo>) -> Result<Vec<ThermalDeviceInfo>> {
    // `max(..., default=0.0)`.
    let shared = devices
        .iter()
        .map(|info| info.comfort_eur_per_kh)
        .reduce(py::max)
        .unwrap_or(0.0);
    devices
        .into_iter()
        .map(|mut info| {
            // Only with a presence forecast there are tiers.
            if info.presence_comfort_weight.is_some() && info.comfort_eur_per_kh < shared {
                let ratio = info.comfort_eur_per_kh / shared;
                let weight = info.params.under_weight();
                let scaled: Vec<f64> = weight
                    .as_slice()
                    .chunks(3)
                    .flat_map(|row| [row[0] * ratio, row[1] * ratio, row[2] * 1.0])
                    .collect();
                let scaled = NdArray::from_vec(weight.shape(), scaled)
                    .map_err(|_| Error::value("Invalid comfort weight shape."))?;
                info.params = info.params.with_under_weight(scaled)?;
            }
            Ok(info)
        })
        .collect()
}

fn count(grid: &TimeGrid) -> Result<usize> {
    if !(1..=MAX_FORECAST_SLOTS as i64).contains(&grid.control_slots)
        || !matches!(grid.interval_seconds, 900 | 3600)
    {
        return Err(Error::undefined("unsupported thermal grid"));
    }
    Ok(grid.control_slots as usize)
}

/// `_blocked`: a period touching only a slot boundary does not overlap.
///
/// # Errors
/// Invalid grid or timestamp.
pub fn blocked(grid: &TimeGrid, periods: &[(DateTime, DateTime)]) -> Result<Option<Vec<bool>>> {
    if periods.is_empty() {
        return Ok(None);
    }
    let n = count(grid)?;
    let mut mask = vec![false; n];
    let times = periods
        .iter()
        .map(|(a, b)| Ok((a.timestamp()?, b.timestamp()?)))
        .collect::<Result<Vec<_>>>()?;
    for (slot, flag) in mask.iter_mut().enumerate() {
        let begin = grid.slot_start(slot as i64)?.timestamp()?;
        let end = begin + grid.interval_seconds as f64;
        *flag = times.iter().any(|&(a, b)| a < end && b > begin);
    }
    Ok(Some(mask))
}

/// `PresenceEstimate` fields of one quarter.
pub struct Estimate {
    /// Source such as manual_away or reported_return.
    pub source: String,
    /// Probability before safety overrides.
    pub probability: Option<f64>,
    /// History still provisional.
    pub provisional: bool,
}

/// `_slot_presence` aggregated over the quarters of one slot.
pub struct Presence {
    /// Maximum of all quarters, absent if any is missing.
    pub raw: Option<f64>,
    /// Effective probability after safety overrides.
    pub effective: f64,
    /// Count of specifically reported away quarters.
    pub away: i64,
}

/// `_slot_presence` and `_quarters`. Elapsed quarters use the first remaining one.
///
/// # Errors
/// Empty provider result or invalid grid.
pub fn slot_presence(
    grid: &TimeGrid,
    rows: &[Estimate],
    first: usize,
    allow_provisional: bool,
) -> Result<Vec<Presence>> {
    let n = count(grid)?;
    let last = rows
        .last()
        .ok_or_else(|| Error::new("IndexError", "list index out of range"))?;
    let quarters = grid.interval_seconds as usize / 900;
    Ok((0..n)
        .map(|slot| {
            let mut p = Presence {
                raw: Some(0.0),
                effective: 0.0,
                away: 0,
            };
            for q in slot * quarters..(slot + 1) * quarters {
                let row = rows.get(q.saturating_sub(first)).unwrap_or(last);
                p.raw = p.raw.zip(row.probability).map(|(a, b)| py::max(a, b));
                let probability = match row.source.as_str() {
                    "reported_absence" | "manual_away" => 0.0,
                    "reported_return" | "manual_comfort" | "unknown" => 1.0,
                    _ if row.provisional && !allow_provisional => 1.0,
                    _ => row.probability.unwrap_or(1.0),
                };
                p.effective = py::max(p.effective, probability);
                p.away += i64::from(row.source == "reported_absence");
            }
            p
        })
        .collect())
}

/// `_under_weight`: shortfall tier prices relative to the comfort penalty.
#[must_use]
pub fn under_weight(p: f64, prices: [f64; 3]) -> [f64; 3] {
    let base = py::max(prices[2], 1e-12);
    prices.map(|price| p * py::min(price / base, 1.0))
}

/// `_occupied_band`: shift the lower bound while keeping the configured upper bound.
#[must_use]
pub fn occupied_band(
    configured: ComfortBand,
    target: Option<f64>,
    minimum: Option<f64>,
) -> ComfortBand {
    let floor = minimum.filter(|m| *m != 0.0).unwrap_or(14.0);
    let Some(t) = target.filter(|v| (floor..=24.0).contains(v)) else {
        return configured;
    };
    ComfortBand {
        min_temperature_c: py::max(
            floor,
            configured.min_temperature_c + (t - configured.target_temperature_c),
        ),
        target_temperature_c: t,
        max_temperature_c: py::max(configured.max_temperature_c, t),
    }
}

/// `max_heat_w` of both performance maps.
///
/// # Errors
/// The maps contain no point.
pub fn max_heat_w(profile: &HeatPumpProfile) -> Result<f64> {
    profile
        .thermal_max_points
        .iter()
        .map(|p| p.thermal_power_w)
        .chain(profile.operating_points.iter().map(|p| p.thermal_power_w))
        .reduce(py::max)
        .ok_or_else(|| Error::value("max() arg is an empty sequence"))
}

/// Per-source fields of the validated heat-pump configuration.
pub struct Pump {
    /// Preset or custom performance map.
    pub profile: HeatPumpProfile,
    /// Electrical boundary.
    pub electrical: HeatPumpElectricalSettings,
    /// Defrost settings.
    pub defrost: Option<HeatPumpDefrostSettings>,
    /// Water heating curve.
    pub curve: Option<WaterHeatingCurve>,
    /// Fixed delivery rating when there is no curve.
    pub delivery_c: Option<f64>,
    /// Fixed brine or water temperature.
    pub source_c: Option<f64>,
    /// Measured brine or water temperature channel.
    pub source_key: Option<String>,
}

/// `HeatSourceSettings` fields read by the resolver.
pub struct HeatSource {
    /// Device ID.
    pub id: String,
    /// Disabled sources still participate in ID uniqueness.
    pub enabled: bool,
    /// Source kind.
    pub kind: String,
    /// IDs of the assigned zones.
    pub zones: Vec<String>,
    /// Resolved configuration, retaining profile failures for per-source warnings.
    pub pump: Option<Result<Pump>>,
    /// Minimum power used by the running detector.
    pub min_power_w: f64,
    /// Limit passed to the thermal model.
    pub max_power_w: Option<f64>,
    /// Measurement of electrical consumption.
    pub power_key: Option<String>,
    /// Delivered heat channel, if measured.
    pub heat_key: Option<String>,
    /// Below this electrical consumption, measured heat is zero.
    pub idle_threshold_w: Option<f64>,
    /// Permitted negative electrical idle noise.
    pub idle_tolerance_w: f64,
    /// First, second and final shortfall prices.
    pub prices: [f64; 3],
    /// Protection penalty.
    pub protection_price: f64,
}

/// Validated zone fields needed by `ThermalResolver._device`.
pub struct Zone {
    /// Whether this zone participates.
    pub enabled: bool,
    /// Calibrated building parameters.
    pub model: Option<RoomModel>,
    /// Distribution or Distribution::Direct.
    pub distribution: Distribution,
    /// Occupied comfort.
    pub comfort: Option<ComfortBand>,
    /// Unoccupied band.
    pub unoccupied: Option<ComfortBand>,
    /// Protection setting.
    pub minimum: Option<f64>,
    /// Allow heating above the usual away ceiling.
    pub warm_coasting: bool,
    /// Measured target.
    pub target_key: Option<String>,
    /// Age limit for a room target.
    pub target_age: i64,
    /// Room measurement.
    pub room_key: Option<String>,
    /// Outdoor measurement.
    pub outdoor_key: Option<String>,
    /// Air node measurement.
    pub air_key: Option<String>,
    /// Measurement history length.
    pub history_hours: i64,
    /// Required minimum history.
    pub minimum_hours: i64,
    /// Smoothing window.
    pub observation_window: Option<f64>,
    /// Presence area when PresenceHistory is selected.
    pub presence_area: Option<String>,
}

/// Arguments to `thermal.planninginput.build_thermal_device` computed for one source.
pub struct ThermalInput<'a> {
    /// Source settings, including electrical power limits.
    pub source: &'a HeatSource,
    /// Heat pump and electrical settings.
    pub pump: &'a Pump,
    /// Zone including model and distribution.
    pub zone: &'a Zone,
    /// Grid including first slot fraction.
    pub grid: &'a TimeGrid,
    /// Initial room, mass and optional air temperature.
    pub initial: Vec<f64>,
    /// Operating state before the run.
    pub running: bool,
    /// Outdoor temperatures.
    pub outdoor: Vec<f64>,
    /// Humidity, only if complete.
    pub humidity: Option<Vec<f64>>,
    /// Delivery temperatures.
    pub delivery: Vec<f64>,
    /// Brine or water temperature for all slots.
    pub source_c: Option<f64>,
    /// Grid and user blocks.
    pub blocked: Option<Vec<bool>>,
    /// Comfort bands.
    pub bands: Vec<ComfortBand>,
    /// Protection temperature for each slot.
    pub protection: Vec<f64>,
    /// Shortfall of occupied comfort, priced separately.
    pub shortfall: Option<f64>,
    /// Reference room temperature of each slot: the thermal references blended with the
    /// presence of the slot.
    pub reference: Option<Vec<f64>>,
    /// Relative penalties by tier.
    pub weights: Option<Vec<[f64; 3]>>,
}

/// External thermal inputs bound to this run's presence settings and reported absences.
pub trait ThermalData {
    /// Read quality-tagged samples in a half-open range.
    ///
    /// # Errors
    /// The channel is unusable.
    fn samples(
        &self,
        key: &str,
        start: &DateTime,
        end: &DateTime,
    ) -> Result<Vec<MeasurementSample>>;
    /// `forecast_zone` with the run's absences, maximum absence delay, minimum sample
    /// age limit, and publish=false.
    ///
    /// # Errors
    /// The provider failed.
    fn presence(
        &self,
        area: &str,
        starts: &[DateTime],
        first_end: &DateTime,
    ) -> Result<Vec<Estimate>>;
    /// Return the evidence used by a live forecast when available.
    ///
    /// # Errors
    /// The same errors as [Self::presence].
    fn presence_with_diagnostics(
        &self,
        area: &str,
        starts: &[DateTime],
        first_end: &DateTime,
    ) -> Result<(Vec<Estimate>, Option<PresenceDiagnostics>)> {
        self.presence(area, starts, first_end)
            .map(|rows| (rows, None))
    }
    /// `reported_absence_band` of the occupied and unoccupied settings.
    ///
    /// # Errors
    /// Invalid comfort configuration.
    fn absence_band(&self, occupied: ComfortBand, zone: &Zone) -> Result<ComfortBand>;
    /// Build the thermal kernel parameters for this source.
    ///
    /// # Errors
    /// Inconsistent dynamics, performance map or electrical boundary.
    fn build(&self, input: &ThermalInput<'_>) -> Result<ThermalParams>;
}

/// Configuration and data shared across the heat sources of a run.
pub struct ThermalResolver<'a> {
    /// Heat sources in configuration order.
    pub sources: &'a [HeatSource],
    /// Zones by ID.
    pub zones: &'a BTreeMap<String, Zone>,
    /// Runtime block periods. Times without timezone are local time of the configured
    /// location.
    pub blocks: &'a Blocks,
    /// `general.timezone` of the configuration, `None` without one (UTC).
    pub timezone: Option<&'a str>,
    /// Maximum measurement age.
    pub age: i64,
    /// Whether provisional history may lower comfort.
    pub allow_provisional: bool,
    /// Data boundary, unnecessary without enabled heat sources.
    pub data: Option<&'a dyn ThermalData>,
}

fn weather(t: f64) -> WeatherAttributes {
    WeatherAttributes {
        weather_temp_air: Some(t),
        weather_dew_point: None,
        weather_relative_humidity: None,
    }
}
fn latest(
    rows: &[MeasurementSample],
    now: &DateTime,
    age: i64,
    what: &str,
) -> Result<MeasurementSample> {
    latest_measurement(rows, now, age)
        .map_err(|e| Error::value(format!("The measurement of {what} is unusable: {e}.")))
}
fn series(
    prediction: &mut dyn PredictionSource,
    g: &TimeGrid,
    key: &str,
) -> Result<Option<Vec<f64>>> {
    let all = read_series(prediction, g, key, false, None)?;
    let first = usize::try_from(g.first).map_err(|_| Error::undefined("negative grid start"))?;
    Ok(all
        .get(first..first.saturating_add(count(g)?))
        .filter(|v| v.iter().all(|x| x.is_finite()))
        .map(<[f64]>::to_vec))
}

struct ZonePresence {
    slots: Vec<Presence>,
    diagnostics: Option<PresenceDiagnostics>,
}

fn presence_warnings(
    warnings: &mut Vec<PlanningWarning>,
    source: &str,
    area: &str,
    evidence: PresenceDiagnostics,
) {
    let mut warn = |code, reason: &str| {
        warnings.push(PlanningWarning::new(
            code,
            format!("Presence area {area} for heat source {source} {reason}"),
            vec![source.to_owned()],
        ));
    };
    if !evidence.has_valid {
        warn(
            "presence_missing",
            "has no measured 0 or 1 readings in the history window. Check the sensor and its measurement channel.",
        );
        return;
    }
    if !evidence.fresh {
        warn(
            "presence_stale",
            "has a stale or invalid latest reading. Check the sensor and its update interval.",
        );
    }
    if evidence.insufficient {
        warn(
            "presence_insufficient_history",
            "has too few covered days or consecutive quarter hours for a reliable profile.",
        );
    }
}

fn presence_span(g: &TimeGrid) -> Result<(f64, usize, usize)> {
    let quarter = (g.observation.timestamp()? / 900.0).floor() * 900.0;
    let first = ((quarter - g.start.timestamp()?) / 900.0).floor() as usize;
    let total = count(g)? * (g.interval_seconds as usize / 900);
    if total.saturating_sub(first) > eos_thermal::presencehistory::MAX_STARTS {
        return Err(Error::value(
            "The presence forecast covers at most 288 quarter hours (72 h); shorten the control horizon.",
        ));
    }
    if first >= total {
        return Err(Error::value(
            "The presence observation is outside the thermal control horizon.",
        ));
    }
    Ok((quarter, first, total))
}

fn check_slots(grid: &TimeGrid) -> Result<()> {
    let limit = eos_thermal::planninginput::MAX_SLOTS;
    if count(grid)? > limit {
        return Err(Error::value(format!(
            "optimization.horizon_hours={} at optimization.interval_sec={} requires {} thermal control slots. The maximum is {limit}.",
            grid.control_slots / grid.slots_per_hour(),
            grid.interval_seconds,
            grid.control_slots
        )));
    }
    Ok(())
}

// The preview needs no history. Live resolution checks the same bounds at
// their individual stages so earlier measurement errors retain precedence.
pub(crate) fn preview_horizon(grid: &TimeGrid, with_presence: bool) -> Result<()> {
    check_slots(grid)?;
    if with_presence {
        presence_span(grid)?;
    }
    Ok(())
}

fn presence(data: &dyn ThermalData, area: &str, g: &TimeGrid, allow: bool) -> Result<ZonePresence> {
    let (quarter, first, total) = presence_span(g)?;
    let utc = |s| from_timestamp(Num::Float(s), &TzArg::Tz(tz::utc()));
    let mut starts = vec![g.observation.clone()];
    for i in first + 1..total {
        starts.push(utc(g.start.timestamp()? + i as f64 * 900.0)?);
    }
    let (estimates, diagnostics) =
        data.presence_with_diagnostics(area, &starts, &utc(quarter + 900.0)?)?;
    Ok(ZonePresence {
        slots: slot_presence(g, &estimates, first, allow)?,
        diagnostics,
    })
}

/// Select the one enabled zone for both size estimation and live resolution.
pub(crate) fn assigned_zone<'a, T>(
    id: &str,
    zones: &'a [String],
    enabled: impl FnOnce(&str) -> Option<T>,
) -> Result<(&'a String, T)> {
    let [key] = zones else {
        return Err(Error::value(format!(
            "Heat source {id} needs exactly one zone in zone_ids, has {}.",
            zones.len()
        )));
    };
    let zone = enabled(key).ok_or_else(|| {
        Error::value(format!(
            "Thermal zone {} of heat source {id} is not configured or not enabled (thermal.zones).",
            eos_time::pystr::repr(key)
        ))
    })?;
    Ok((key, zone))
}

impl ThermalResolver<'_> {
    /// `resolve_available` if skip_failed, else `resolve`. A process failure is always fatal.
    ///
    /// # Errors
    /// Invalid block IDs, system failures or an unusable device in strict mode.
    pub fn resolve(
        &self,
        g: &TimeGrid,
        prediction: &mut dyn PredictionSource,
        skip_failed: bool,
    ) -> Result<(Vec<ThermalDeviceInfo>, Vec<PlanningWarning>)> {
        let blocks = wall_blocks(self.blocks, self.timezone)?;
        let enabled: Vec<_> = self.sources.iter().filter(|s| s.enabled).collect();
        check_blocks(
            &blocks,
            &enabled.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        )?;
        let mut devices = vec![];
        let mut warnings = vec![];
        let mut cache = BTreeMap::new();
        for s in enabled {
            match self.device(s, g, prediction, &blocks, &mut cache) {
                Ok(d) => {
                    if let Some(evidence) = cache.get(&d.zone_id).and_then(|p| p.diagnostics)
                        && let Some(area) = self
                            .zones
                            .get(&d.zone_id)
                            .and_then(|z| z.presence_area.as_deref())
                    {
                        presence_warnings(&mut warnings, &s.id, area, evidence);
                    }
                    devices.push(d);
                }
                Err(e)
                    if skip_failed
                        && !matches!(e.class, "MemoryError" | "RecursionError" | "SystemError") =>
                {
                    warnings.push(PlanningWarning::new(
                        "thermal_not_planned",
                        if e.message.is_empty() {
                            e.class.to_owned()
                        } else {
                            e.message
                        },
                        vec![s.id.clone()],
                    ));
                }
                Err(e) => return Err(e),
            }
        }
        Ok((at_shared_comfort_price(devices)?, warnings))
    }

    fn device(
        &self,
        s: &HeatSource,
        g: &TimeGrid,
        prediction: &mut dyn PredictionSource,
        blocks: &Blocks,
        cache: &mut BTreeMap<String, ZonePresence>,
    ) -> Result<ThermalDeviceInfo> {
        let id = &s.id;
        let Some(pump) = s.pump.as_ref().filter(|_| s.kind == "heat_pump") else {
            return Err(Error::value(format!(
                "Heat source {id} is of kind {}; only heat pump sources with a performance map are planned as thermal devices.",
                eos_time::pystr::repr(&s.kind)
            )));
        };
        let (zone_id, zone) = assigned_zone(id, &s.zones, |key| {
            self.zones.get(key).filter(|z| z.enabled)
        })?;
        let quoted = eos_time::pystr::repr(zone_id);
        let pump = pump.as_ref().map_err(Clone::clone)?;
        let model = zone
            .model
            .as_ref()
            .filter(|m| m.kind == RoomModelKind::Building)
            .ok_or_else(|| {
                Error::value(format!(
                    "Thermal zone {quoted} needs calibrated building parameters in \
                thermal.zones.<zone>.model_parameters (room_loss_per_hour, \
                room_mass_exchange_per_hour, mass_capacity_ratio, \
                heat_gain_kelvin_per_kwh); learned parameters are not stored in the \
                configuration."
                ))
            })?;
        let configured = zone.comfort.ok_or_else(|| {
            Error::value(format!(
                "Thermal zone {quoted} needs a comfort band (thermal.zones)."
            ))
        })?;
        let data = self
            .data
            .ok_or_else(|| Error::value("Thermal data unavailable"))?;
        // Presence checks run when the forecast is requested, after the
        // source's other inputs have been resolved in reference order.
        check_slots(g)?;
        let now = &g.observation;
        let end = add_seconds(now, 1)?;
        let target = if let Some(key) = &zone.target_key {
            let since = add_seconds(now, zone.target_age.saturating_neg())?;
            match data.samples(key, &since, &end) {
                Ok(rows) => latest_measurement(&rows, now, zone.target_age)
                    .ok()
                    .and_then(|r| r.value),
                Err(e) if e.is_value_error() => None,
                Err(e) => return Err(e),
            }
        } else {
            None
        };
        let occupied = occupied_band(configured, target, zone.minimum);
        let outdoor = series(prediction, g, "weather_temp_air")?.ok_or_else(|| {
            Error::value(
                "The weather forecast lacks the outdoor temperature (weather_temp_air) \
                for the control horizon; configure a weather provider that covers it.",
            )
        })?;
        let humidity = series(prediction, g, "weather_relative_humidity")?;
        let slots = outdoor.len();
        let delivery = if let Some(curve) = &pump.curve {
            outdoor
                .iter()
                .map(|&t| {
                    evaluate_water_heating_curve(curve, &weather(t), occupied.target_temperature_c)
                        .map(|v| v.value().flow_temperature_c)
                        .map_err(|e| Error::of(&e))
                })
                .collect::<Result<Vec<_>>>()?
        } else if let Some(t) = pump.delivery_c {
            vec![t; slots]
        } else {
            return Err(Error::value(
                "Configure a delivery rating temperature or a water heating curve of the heat pump.",
            ));
        };
        let history =
            |key: &Option<String>, what: &str, hours: i64| -> Result<Vec<MeasurementSample>> {
                let key = key.as_ref().ok_or_else(|| {
                    Error::value(format!("A measurement key for {what} is required."))
                })?;
                let start = add_seconds(
                    now,
                    hours
                        .checked_mul(-3600)
                        .ok_or_else(|| Error::undefined("history length"))?,
                )?;
                let rows = data.samples(key, &start, &end).map_err(|e| {
                    if e.is_value_error() {
                        Error::value(format!(
                            "Measurement {what} ({}): {e}",
                            eos_time::pystr::repr(key)
                        ))
                    } else {
                        e
                    }
                })?;
                measured_samples(&rows, now).map_err(|e| Error::of(&e))
            };
        let age = self.age;
        let source_c = if pump.profile.heat_pump_type.starts_with("air_to_") {
            None
        } else {
            let mut value = pump.source_c;
            if value.is_none() && pump.source_key.is_some() {
                let rows = history(&pump.source_key, "source temperature of the heat pump", 1)?;
                value = latest_measurement(&rows, now, age)
                    .map_err(|e| Error::of(&e))?
                    .value;
            }
            Some(value.ok_or_else(|| {
                Error::value(
                    "Water and brine heat pumps need a source temperature: set \
                    heat_pump.source_temperature_c or a measurement key for it.",
                )
            })?)
        };
        let hours = zone.history_hours;
        let room = history(
            &zone.room_key,
            &format!("room temperature of zone {zone_id}"),
            hours,
        )?;
        let outside = history(
            &zone.outdoor_key,
            &format!("outdoor temperature of zone {zone_id}"),
            hours,
        )?;
        let power = history(
            &s.power_key,
            &format!("electric power of heat source {id}"),
            hours,
        )?;
        let size = max_heat_w(&pump.profile)?;
        let electric = latest(&power, now, age, &format!("the electric power of {id}"))?
            .value
            .unwrap_or(0.0);
        let temp = latest(
            &outside,
            now,
            age,
            &format!("the outdoor temperature of {zone_id}"),
        )?
        .value
        .unwrap_or(f64::NAN);
        let mut heat_history = None;
        let heat = if s.heat_key.is_some() {
            let mut rows = history(
                &s.heat_key,
                &format!("delivered heat of heat source {id}"),
                hours,
            )?;
            if let Some(threshold) = s.idle_threshold_w {
                let times: Vec<_> = rows.iter().map(|r| r.date_time.clone()).collect();
                for (row, w) in rows
                    .iter_mut()
                    .zip(sample_values(&power, &times, age).map_err(|e| Error::of(&e))?)
                {
                    row.value = w.and_then(|v| if v <= threshold { Some(0.0) } else { row.value });
                }
            }
            let input = latest(&rows, now, age, &format!("the delivered heat of {id}"))?
                .value
                .filter(|x| x.is_finite())
                .ok_or_else(|| Error::value("Delivered heat input must be fresh and finite."))?;
            if input < -size {
                return Err(Error::value(format!(
                    "Delivered heat input {} W is below the plausible minimum {} W (the size of the heat pump, sensor error).",
                    float_fixed(input, 0),
                    float_fixed(-size, 0)
                )));
            }
            heat_history = Some(rows);
            input
        } else {
            let rating = delivery
                .first()
                .ok_or_else(|| Error::value("Missing delivery temperature"))?;
            infer_thermal_power_from_electric(
                &pump.profile,
                &weather(temp),
                *rating,
                py::max(0.0, electric),
                &pump.electrical,
                source_c,
            )
            .map_err(|e| {
                Error::value(format!(
                    "The delivered heat of {id} cannot be inferred from its electric power \
                    ({e}); bind a delivered heat measurement in \
                    devices.heat_sources.<source>.thermal_power_measurement_key."
                ))
            })?
            .value()
            .thermal_power_w
        };
        let air = matches!(zone.distribution, Distribution::Air(_));
        let current = latest(
            &room,
            now,
            age,
            &format!("the room temperature of {zone_id}"),
        )?;
        let anchor = if air { &current.date_time } else { now };
        let options = StateOptions {
            negative_idle_tolerance_w: s.idle_tolerance_w.into(),
            model_input_power_w: Some(heat.into()),
            model_input_history: heat_history.as_deref(),
            room_observation_window_seconds: zone.observation_window,
            min_model_input_w: (-size).into(),
            ..StateOptions::default()
        };
        let (state, _) = estimate_thermal_state(
            model,
            &room,
            &outside,
            &power,
            anchor,
            anchor,
            age,
            zone.minimum_hours,
            &options,
        )
        .map_err(|e| {
            Error::value(format!(
                "The thermal state of zone {quoted} cannot be estimated: {e}"
            ))
        })?;
        let mut initial = vec![];
        for key in ["room_temperature_c", "mass_temperature_c"] {
            initial.push(
                eos_devsettings::common::instance(&state)
                    .and_then(|m| m.get(key))
                    .and_then(eos_devsettings::common::float_of)
                    .ok_or_else(|| Error::value("Invalid thermal state"))?,
            );
        }
        if air {
            let key = zone.air_key.as_ref().ok_or_else(|| {
                Error::value(format!(
                    "Thermal zone {quoted} has an air distribution and needs \
                    distribution_measurements.air_temperature_measurement_key."
                ))
            })?;
            let rows = history(
                &zone.air_key,
                &format!("air temperature of zone {zone_id}"),
                hours,
            )?;
            initial.push(
                latest(
                    &rows,
                    anchor,
                    age,
                    &format!("the air temperature of {zone_id}"),
                )?
                .value
                .ok_or_else(|| {
                    Error::value(format!(
                        "The air temperature measurement {} has no value.",
                        eos_time::pystr::repr(key)
                    ))
                })?,
            );
        }
        let threshold =
            pump.electrical.standby_power_w.unwrap_or(0.0) + py::max(0.5 * s.min_power_w, 50.0);
        let running = power
            .iter()
            .rev()
            .filter_map(|row| row.value)
            .find(|v| v.is_finite())
            .ok_or_else(|| {
                Error::value(format!(
                    "No electric power measurement of heat source {id} to tell whether it \
                was running."
                ))
            })?
            >= threshold;
        let floor = zone.minimum.unwrap_or(14.0);
        let mut input = ThermalInput {
            source: s,
            pump,
            zone,
            grid: g,
            initial,
            running,
            outdoor,
            humidity,
            delivery,
            source_c,
            blocked: blocked(g, periods_of(blocks, id))?,
            bands: vec![occupied; slots],
            protection: vec![floor; slots],
            shortfall: None,
            reference: None,
            weights: None,
        };
        let mut raw = None;
        let mut effective = None;
        if let Some(area) = &zone.presence_area {
            let rows = match cache.entry(zone_id.clone()) {
                std::collections::btree_map::Entry::Occupied(v) => v.into_mut(),
                std::collections::btree_map::Entry::Vacant(v) => {
                    v.insert(presence(data, area, g, self.allow_provisional)?)
                }
            };
            let rows = &rows.slots;
            let absence = data.absence_band(occupied, zone)?;
            let target = py::min(occupied.target_temperature_c, absence.target_temperature_c);
            // Blend the two thermal references smoothly with the presence of each slot.
            input.reference = Some(
                rows.iter()
                    .map(|p| target + p.effective * (occupied.target_temperature_c - target))
                    .collect(),
            );
            let lower = py::min(floor, occupied.min_temperature_c);
            let upper = occupied.max_temperature_c;
            let mut away = zone.unoccupied.map_or(upper, |b| b.max_temperature_c);
            if zone.warm_coasting {
                away = py::max(away, upper);
            }
            for ((band, protection), p) in input
                .bands
                .iter_mut()
                .zip(&mut input.protection)
                .zip(rows.iter())
            {
                if p.away == g.interval_seconds / 900 {
                    *protection = absence.min_temperature_c;
                    *band = absence;
                } else {
                    *protection = if p.away > 0 {
                        py::max(lower, absence.min_temperature_c)
                    } else {
                        lower
                    };
                    let ceiling = py::max(away + p.effective * (upper - away), *protection);
                    *band = ComfortBand {
                        min_temperature_c: *protection,
                        target_temperature_c: py::min(
                            py::max(occupied.target_temperature_c, *protection),
                            ceiling,
                        ),
                        max_temperature_c: ceiling,
                    };
                }
            }
            input.shortfall = Some(occupied.min_temperature_c);
            input.weights = Some(
                rows.iter()
                    .map(|p| under_weight(p.effective, s.prices))
                    .collect(),
            );
            raw = Some(rows.iter().map(|p| p.raw).collect());
            effective = Some(rows.iter().map(|p| p.effective).collect());
        }
        Ok(ThermalDeviceInfo {
            source_id: id.clone(),
            zone_id: zone_id.clone(),
            params: data.build(&input)?,
            bands: input.bands,
            comfort_eur_per_kh: s.prices[2],
            protection_eur_per_kh: s.protection_price,
            presence_probability: raw,
            presence_comfort_weight: effective,
        })
    }
}
