//! `devices/settings/homeappliancesettings.py` fields consumed by appliance planning.
use crate::live::integer;
use crate::{Error, Result};
use eos_appliance::appliancescheduling::{ApplianceSettings, DeadlinePolicy, ScheduleMode};
use eos_appliance::pynum::Int;
use eos_devsettings::common::{field, float_of, instance, int_of};
use eos_pydantic::value::{ModelInstance, Value};
use eos_pydantic_time::objects::as_datetime;
use eos_time::datetime::DateTime;
use eos_timewindow::configabc::{TimeWindow, ValueTimeWindow};
use eos_timewindow_model::configabc::SequenceFields;

pub(crate) fn windows(value: &Value) -> Result<Option<SequenceFields>> {
    if matches!(value, Value::None) {
        return Ok(None);
    }
    let m = instance(value).ok_or_else(|| Error::value("Invalid time windows."))?;
    SequenceFields::of(m)
        .map(Some)
        .map_err(|e| Error::value(e.message))
}

pub(crate) fn check_profile(model: &ModelInstance) -> Result<()> {
    let Value::List(values) = field(model, "load_profile_power_w") else {
        return Ok(());
    };
    let interval = field(model, "load_profile_interval_seconds");
    // Keep the existing conservative hourly bound for an unspecified interval.
    let seconds = match interval {
        Value::None => Some(3600),
        value => int_of(value),
    };
    if seconds.is_none_or(|step| (values.len() as i64).saturating_mul(step) > 900 * 1_000_000) {
        return Err(Error::value(format!(
            "devices.home_appliances.{} has {} load_profile_power_w entries at load_profile_interval_seconds={}. The maximum profile span is 900000000 seconds.",
            field(model, "device_id").str(),
            values.len(),
            if matches!(interval, Value::None) {
                "None (checked at 3600 seconds)".into()
            } else {
                interval.str()
            }
        )));
    }
    Ok(())
}

/// One appliance with its validated scheduling windows.
pub struct ApplianceSchedule<'a> {
    model: &'a ModelInstance,
    id: &'a str,
    cycles: Int,
    gap: Int,
    time_windows: Option<Vec<TimeWindow>>,
    cycle_windows: Option<Vec<ValueTimeWindow>>,
    profile: Option<Vec<f64>>,
    interval: Option<Int>,
    duration: Option<i64>,
    consumption: Option<Int>,
}

impl<'a> ApplianceSchedule<'a> {
    /// Read all appliances in configuration order.
    ///
    /// # Errors
    /// Malformed settings or values beyond the supported scheduling bounds.
    pub fn from_devices(devices: &'a ModelInstance) -> Result<Vec<Self>> {
        let Value::Dict(items) = field(devices, "home_appliances") else {
            return Ok(vec![]);
        };
        items
            .iter()
            .map(|(_, value)| {
                let model =
                    instance(value).ok_or_else(|| Error::value("Invalid home appliance."))?;
                let get = |key| field(model, key);
                let optional = |key| {
                    if matches!(get(key), Value::None) {
                        Ok(None)
                    } else {
                        integer(model, key).map(Some)
                    }
                };
                let id = get("device_id")
                    .as_str_like()
                    .ok_or_else(|| Error::value("Invalid device ID."))?;
                let time_windows = windows(get("time_windows"))?
                    .map(|w| {
                        w.to_plain()
                            .map(|s| s.windows)
                            .ok_or_else(|| Error::value("Invalid appliance time windows."))
                    })
                    .transpose()?;
                let cycle_windows = windows(get("cycle_time_windows"))?
                    .map(|w| {
                        w.to_plain_cycles()
                            .ok_or_else(|| Error::value("Invalid cycle time windows."))
                    })
                    .transpose()?;
                let cycles = match &cycle_windows {
                    Some(w) => Int::from(w.num_cycles().map_err(|e| Error::of(&e))?),
                    None => Int::from(integer(model, "num_cycles")?),
                };
                check_profile(model)?;
                let profile = match get("load_profile_power_w") {
                    Value::List(items) => Some(
                        items
                            .iter()
                            .map(|v| {
                                float_of(v).ok_or_else(|| Error::value("Invalid load profile."))
                            })
                            .collect::<Result<Vec<_>>>()?,
                    ),
                    _ => None,
                };
                let interval = optional("load_profile_interval_seconds")?;
                Ok(Self {
                    model,
                    id,
                    cycles,
                    gap: integer(model, "min_cycle_gap_h")?.into(),
                    time_windows,
                    cycle_windows: cycle_windows.map(|w| w.sequence.sequence.windows),
                    profile,
                    interval: interval.map(Int::from),
                    duration: optional("duration_h")?,
                    consumption: optional("consumption_wh")?.map(Int::from),
                })
            })
            .collect()
    }
    /// Borrow the schedules for `Devices::from_settings`.
    pub fn as_settings(items: &[Self]) -> Vec<&dyn ApplianceSettings> {
        items.iter().map(|a| a as &dyn ApplianceSettings).collect()
    }
}

impl ApplianceSettings for ApplianceSchedule<'_> {
    fn device_id(&self) -> &str {
        self.id
    }
    fn schedule_mode(&self) -> ScheduleMode {
        if field(self.model, "schedule_mode").as_str_like() == Some("DAILY") {
            ScheduleMode::Daily
        } else {
            ScheduleMode::Once
        }
    }
    fn earliest_start_datetime(&self) -> Option<&DateTime> {
        as_datetime(field(self.model, "earliest_start_datetime"))
    }
    fn deadline_datetime(&self) -> Option<&DateTime> {
        as_datetime(field(self.model, "deadline_datetime"))
    }
    fn deadline_policy(&self) -> DeadlinePolicy {
        if field(self.model, "deadline_policy").as_str_like() == Some("STRICT") {
            DeadlinePolicy::Strict
        } else {
            DeadlinePolicy::BestEffort
        }
    }
    fn effective_num_cycles(&self) -> eos_timewindow::Result<Int> {
        Ok(self.cycles.clone())
    }
    fn min_cycle_gap_h(&self) -> Int {
        self.gap.clone()
    }
    fn time_windows(&self) -> Option<&[TimeWindow]> {
        self.time_windows.as_deref()
    }
    fn cycle_time_windows(&self) -> Option<&[ValueTimeWindow]> {
        self.cycle_windows.as_deref()
    }
    fn load_profile_power_w(&self) -> Option<&[f64]> {
        self.profile.as_deref()
    }
    fn load_profile_interval_seconds(&self) -> Option<Int> {
        self.interval.clone()
    }
    fn duration_h(&self) -> Option<i64> {
        self.duration
    }
    fn consumption_wh(&self) -> Option<Int> {
        self.consumption.clone()
    }
}
