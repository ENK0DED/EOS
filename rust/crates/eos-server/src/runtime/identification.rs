//! On-demand observation of direct space heating. Results never enter the planner.
use super::{Application, DateTime, HandlerResult, Measurement, TzArg, admin, internal};
use eos_http::problem::EosProblem;
use eos_measurement::energy::{Quantity, Unit};
use eos_optimization::{live_thermal::ThermalSettings, thermal::Zone};
use eos_thermal::{
    quality::MeasurementSample,
    thermaldistribution::Distribution,
    thermallearning::{compare_room_model, sample_values},
};
use eos_time::{datetimeutil::from_timestamp, timedelta::Num};
use serde_json::{Value, json};

const STEP: i64 = 300;
const DAY: i64 = 86_400;
const READ_ERROR: &str = "Check the channel, its units and the measurement history.";

impl Application {
    pub(super) fn identify_zone(&mut self, id: &str) -> HandlerResult {
        let settings =
            ThermalSettings::from_config(&self.config, &self.ems.package_root).map_err(internal)?;
        let zone = settings
            .zones
            .get(id)
            .filter(|z| z.enabled)
            .ok_or_else(|| {
                EosProblem::new(404, "Unknown zone", "Select an enabled thermal zone.")
            })?;
        let now = DateTime::now(&TzArg::Name("UTC".into()))
            .map_err(internal)?
            .int_timestamp()
            .map_err(internal)?;
        let mut report = json!({"zone":id,"basis":"delivered_heat","state":"insufficient","observation_only":true});
        if let Err(reason) = evaluate(
            &mut self.data.measurement,
            &settings,
            zone,
            id,
            now,
            &mut report,
        ) {
            report["reason"] = json!(reason);
        }
        crate::monitor::reply(&report)
    }
}

fn utc(second: i64) -> Result<DateTime, String> {
    from_timestamp(Num::Int(second), &TzArg::Name("UTC".into()))
        .map_err(|_| "Invalid observation time.".into())
}

// A new meter cannot be compared with the old one as though it were the same sensor.
fn stable(
    samples: &[MeasurementSample],
    generation: &mut Option<Option<String>>,
) -> Result<(), String> {
    for sample in samples {
        if sample.quality.reset
            || *generation.get_or_insert_with(|| sample.quality.generation.clone())
                != sample.quality.generation
        {
            return Err("Meter reset or sensor replacement in the last seven days.".into());
        }
    }
    Ok(())
}

fn evaluate(
    m: &mut Measurement,
    settings: &ThermalSettings,
    zone: &Zone,
    id: &str,
    now: i64,
    out: &mut Value,
) -> Result<(), String> {
    if !matches!(zone.distribution, Distribution::Direct) {
        return Err("Only direct room heating can be evaluated.".into());
    }
    let sources = settings
        .sources
        .iter()
        .filter(|s| s.enabled && s.zones.iter().any(|name| name == id))
        .collect::<Vec<_>>();
    let [source] = sources.as_slice() else {
        return Err("Select one dedicated heat source for this zone.".into());
    };
    let heat = source
        .heat_key
        .as_deref()
        .ok_or("Bind a delivered heat power meter in W or kW.")?;
    if source.zones.len() != 1
        || settings.sources.iter().any(|s| {
            s.power_key.as_deref() == Some(heat)
                || (s.id != source.id && s.heat_key.as_deref() == Some(heat))
        })
    {
        return Err("Shared or electrical power cannot identify delivered space heat.".into());
    }
    let room = zone
        .room_key
        .as_deref()
        .ok_or("Bind a room temperature sensor.")?;
    let outside = zone
        .outdoor_key
        .as_deref()
        .ok_or("Bind an outdoor temperature sensor.")?;
    if room == outside
        || ![room, outside]
            .iter()
            .all(|k| m.measurement_channel(k).is_ok_and(|c| c.unit == Unit::DegC))
        || !m
            .measurement_channel(heat)
            .is_ok_and(|c| c.quantity == Quantity::Power && matches!(c.unit, Unit::W | Unit::KW))
    {
        return Err(
            "Use two distinct temperature channels in °C and delivered thermal power in W or kW."
                .into(),
        );
    }
    out["source"] = json!(source.id);
    out["channels"] = json!([room, outside, heat]);
    let end = eos_numeric::py::floor_div_int(now, STEP).map_err(|_| "Invalid grid")? * STEP;
    let start = end - 7 * DAY;
    let mut times = Vec::new();
    let mut indoor = Vec::new();
    let mut outdoor = Vec::new();
    let mut power = Vec::new();
    let mut generations = [None, None, None];
    for day in 0..7 {
        let day_start = start + day * DAY;
        let left = utc(day_start)?;
        let right = utc(day_start + DAY)?;
        let grid = (0..DAY / STEP)
            .map(|i| utc(day_start + i * STEP))
            .collect::<Result<Vec<_>, _>>()?;
        for (i, key) in [room, outside, heat].into_iter().enumerate() {
            let samples = m
                .get_samples(key, &utc(day_start - STEP)?, &right, 100_000)
                .map_err(|e| e.py_str())?;
            stable(&samples, &mut generations[i])?;
            if i < 2 {
                let values = sample_values(&samples, &grid, STEP).map_err(|_| READ_ERROR)?;
                if i == 0 {
                    indoor.extend(values)
                } else {
                    outdoor.extend(values)
                }
            }
        }
        let energy = m
            .energy_intervals(heat, &left, &right, STEP)
            .map_err(|_| READ_ERROR)?;
        power.extend(energy.iter().map(|v| {
            v.energy_wh
                .filter(|_| v.flags.is_empty())
                .map(|wh| wh * 12.)
        }));
        times.extend(grid);
    }
    out["examined"] = json!(times.len());
    out["negative"] = json!(power.iter().flatten().filter(|n| **n < 0.).count());
    // Invalid heat must not count towards the minimum training variation.
    for sample in &mut power {
        *sample = sample.filter(|p| *p >= 0.);
    }
    let complete =
        |i: usize| indoor[i].is_some() && outdoor[i].is_some() && power[i].is_some_and(|p| p >= 0.);
    let usable = (0..times.len())
        .filter(|&i| complete(i))
        .collect::<Vec<_>>();
    out["usable"] = json!(usable.len());
    let (Some(&first), Some(&last)) = (usable.first(), usable.last()) else {
        return Err(
            "No aligned room, outdoor and delivered heat measurements in seven days.".into(),
        );
    };
    let first = usable
        .windows(2)
        .rev()
        .find(|pair| pair[1] - pair[0] > 12)
        .map_or(first, |pair| pair[1]);
    out["start"] = json!(admin::timestamp(Some(&times[first])).ok());
    out["end"] = json!(admin::timestamp(Some(&times[last])).ok());
    let span = first..=last;
    let scores = compare_room_model(
        &times[span.clone()],
        &indoor[span.clone()],
        &outdoor[span.clone()],
        &power[span],
        zone.model.as_ref(),
    )
    .map_err(|e| e.to_string())?;
    out["training"] = json!(scores.training);
    out["validation"] = json!(scores.validation);
    out["candidate"] = json!(scores.candidate);
    out["configured"] = json!(scores.configured);
    out["persistence"] = json!(scores.persistence);
    let model = scores
        .model
        .ok_or("Known-input held-out room model does not meet the 0.75 K admission bound")?;
    if scores.at_bound {
        return Err("Estimate reached a fitting limit. Collect more varied heating data.".into());
    }
    out["parameters"] = json!({"loss":model.room_loss_per_hour,"exchange":model.room_mass_exchange_per_hour,"capacity_ratio":model.mass_capacity_ratio,"gain":model.gain_kelvin_per_kwh});
    out["state"] = json!("observed");
    Ok(())
}
