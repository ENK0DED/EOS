//! Appliance report processing and fallback rules of `request/devices.py`.
use super::{Appliance, ApplianceInput, DeviceResolver, PlanningWarning, warn};
use crate::grid::add_hours;
use crate::{Error, Result};
use eos_appliance::appliancehistory::{
    CountValue, MAX_EXACT_APPLIANCES, MAX_EXACT_CYCLES, OpenOrders, count_of_day, run_ends,
};
use eos_appliance::appliancescheduling::{ApplianceTimes, daily_run_has_no_room, plan_appliance};
use eos_appliance::pynum::Int;
use eos_numeric::pyfmt::float_repr;
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::from_timestamp;
use eos_time::timedelta::Num;
use eos_time::tz::TzArg;

#[derive(Default)]
struct Reports {
    running: Option<DateTime>,
    starts: Vec<DateTime>,
    reports: Vec<(f64, f64)>,
    finished: Vec<f64>,
}

impl DeviceResolver<'_> {
    fn reports(&self, key: &str, name: &str) -> Result<Reports> {
        let now = &self.grid.observation;
        let stamp = now.timestamp()?;
        let zone = TzArg::Tz(now.timezone().cloned().unwrap_or_else(eos_time::tz::utc));
        let convert = |s| from_timestamp(Num::Float(s), &zone);
        let mut rows = vec![];
        let mut result = Reports::default();
        let mut indices = std::collections::HashMap::new();
        for (date, value) in self.history(key, &add_hours(now, -48)?)? {
            let report = date.timestamp()?;
            let Some(seconds) = value else { continue };
            if report > stamp {
                continue;
            }
            rows.push((report, seconds));
            if seconds == 0.0 {
                result.finished.push(report);
            } else if seconds > 0.0 && seconds <= stamp {
                let start = convert(seconds)?;
                let time = start.timestamp()?;
                let index = indices.entry(time.to_bits()).or_insert_with(|| {
                    result.starts.push(start);
                    result.reports.push((time, report));
                    result.reports.len() - 1
                });
                if let Some((_, last)) = result.reports.get_mut(*index) {
                    *last = eos_numeric::py::max(*last, report);
                }
            }
        }
        let order = |s: f64| if s.is_nan() { f64::NEG_INFINITY } else { s };
        let latest = rows
            .iter()
            .max_by(|a, b| a.0.total_cmp(&b.0).then(order(a.1).total_cmp(&order(b.1))));
        if latest.is_some_and(|(_, s)| *s > 0.0 && *s <= stamp) {
            let stopped = result
                .finished
                .iter()
                .copied()
                .fold(f64::NEG_INFINITY, eos_numeric::py::max);
            result.running = rows
                .iter()
                .filter(|(t, s)| *t >= stopped && *s > 0.0 && *s <= stamp)
                .map(|(_, s)| *s)
                .max_by(f64::total_cmp)
                .map(convert)
                .transpose()?;
        } else if let Some((_, value)) = latest.filter(|(_, s)| *s != 0.0) {
            eos_log::error!(
                super::MODULE,
                "Invalid run start {} in '{key}' for home appliance '{name}'; planned as not \
                 running.",
                float_repr(*value)
            );
        }
        Ok(result)
    }

    pub(super) fn appliance<'a>(
        &self,
        a: &Appliance<'a>,
        total: usize,
        warnings: &mut Vec<PlanningWarning>,
    ) -> Result<Option<ApplianceInput<'a>>> {
        let grid = self.grid;
        let name = a.settings.device_id();
        let channel = |key: &Option<String>, suffix: &str| {
            key.clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("{name}.{suffix}"))
        };
        let cycles = a
            .settings
            .effective_num_cycles()
            .map_err(|e| Error::of(&e))?;
        let slots = grid.control_slots;
        crate::workload::check_cycles(name, cycles.to_i64(), grid, || cycles.to_string())?;
        let reports = self.reports(&channel(&a.run_started_key, "run_started_at"), name)?;
        let now = &grid.observation;
        let stamp = now.timestamp()?;
        let mut counts = vec![];
        for (date, value) in self.history(
            &channel(&a.completed_key, "cycles_completed"),
            &now.start_of("day")?,
        )? {
            let time = date.timestamp()?;
            if time <= stamp
                && let Some(v) = value
            {
                counts.push((time, v));
            }
        }
        counts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let none_until = counts
            .iter()
            .take_while(|(_, v)| *v == 0.0)
            .last()
            .map(|(t, _)| *t);
        let values: Vec<_> = counts.iter().map(|(_, v)| CountValue::Float(*v)).collect();
        let (count, invalid) = count_of_day(&values, &cycles)?;
        let completed = count.as_ref().unwrap_or(&cycles);
        let plan = |deadline, gap| -> Result<ApplianceInput<'a>> {
            let mut times = ApplianceTimes::new(
                a.settings,
                grid.slot_duration_h(),
                slots,
                completed.clone(),
                reports.running.clone(),
                deadline,
                gap,
            )?;
            times.reported_starts.clone_from(&reports.starts);
            times.reported_ends = run_ends(
                &reports.reports,
                &reports.finished,
                times.run_duration_seconds,
            )?;
            times.none_completed_until = none_until;
            times.pin_run_in_progress(&grid.start, &grid.observation)?;
            Ok(plan_appliance(
                times,
                &grid.start,
                0,
                true,
                total > MAX_EXACT_APPLIANCES as usize,
            )?)
        };
        let complete = |p: &ApplianceInput<'_>| -> Result<bool> {
            Ok(p.missing_runs.is_zero() && !daily_run_has_no_room(p, &grid.start)?)
        };
        let mut planned = plan(false, false)?;
        let running = planned.model.run_in_progress();
        if let Some(reason) = invalid {
            let used = if let Some(c) = &count {
                format!("{c} completed cycles are assumed")
            } else if running {
                "only its run in progress is planned".into()
            } else {
                "it is left out of the plan".into()
            };
            warn(
                warnings,
                name,
                "appliance_count_invalid",
                format!(
                    "The count of completed cycles of home appliance {name} is {reason}; {used}. See devices/home_appliances/{name}/cycles_completed_measurement_key."
                ),
            );
        }
        if count.is_none() {
            if !running {
                return Ok(None);
            }
            planned.runs.clear();
            planned.missing_runs = Int::zero();
            planned.open_orders = Some(OpenOrders::new(cycles, Int::zero()));
            return Ok(Some(planned));
        }
        if planned.strict_rule {
            warn(
                warnings,
                name,
                "appliance_rule_strict",
                format!(
                    "Home appliance {name} is planned with the strict rule, as it has more than {MAX_EXACT_CYCLES} cycles per day or there are more than {MAX_EXACT_APPLIANCES} appliances: an order that an earlier run may have served is left out. See devices/home_appliances/{name}."
                ),
            );
        }
        if complete(&planned)? {
            return Ok(Some(planned));
        }
        let deadline = a.settings.deadline_datetime().is_some() && complete(&plan(true, false)?)?;
        let gap = !a.settings.min_cycle_gap_h().is_zero() && complete(&plan(false, true)?)?;
        let suffix = match (deadline, gap) {
            (true, false) => "/deadline_datetime",
            (false, true) => "/min_cycle_gap_h",
            _ => "",
        };
        let limits = "its windows, the deadline, the horizon and the minimum gap";
        let n = planned.runs.len();
        let missing = planned
            .missing_runs
            .to_i64()
            .ok_or_else(|| Error::undefined("missing cycles"))?;
        let mut code = "appliance_cycles_reduced";
        let mut keep = true;
        let message = if n > 0 && missing == 0 {
            format!(
                "No run of home appliance {name} is planned today: no run fits {limits}. Its runs on the next days are planned."
            )
        } else if n > 0 {
            format!(
                "Only {n} of {} cycles of home appliance {name} are planned: the others do not fit {limits}.",
                n as i64 + missing
            )
        } else if running {
            format!(
                "Only the run in progress of home appliance {name} is planned: no further run fits {limits}."
            )
        } else if !completed.is_zero() && missing != 0 {
            format!(
                "No further run of home appliance {name} is planned after its completed cycles: no run fits {limits}."
            )
        } else if missing != 0 {
            code = "appliance_not_planned";
            keep = false;
            format!(
                "Home appliance {name} is left out of the plan: no valid start within {limits}."
            )
        } else {
            code = "appliance_not_planned";
            format!("No run of home appliance {name} is planned: no run fits {limits}.")
        };
        warn(
            warnings,
            name,
            code,
            format!("{message} See devices/home_appliances/{name}{suffix}."),
        );
        Ok(keep.then_some(planned))
    }
}
