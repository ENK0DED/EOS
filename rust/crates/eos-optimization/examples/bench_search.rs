//! Release worker for `python -m parity.bench`. Reads fresh inputs from the pinned
//! Python constructors and emits one JSON line per real, threaded search.

#[path = "../../eos-objective/tests/support/mod.rs"]
mod support;

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::Path;
use std::time::Instant;

use eos_kernel::PlanningProblem;
use eos_objective::objective::Objective;
use eos_parity::Case;
use eos_search::{DeviceSearch, SearchSettings};
use serde_json::json;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

// Linux process totals include all search threads. The driver converts USER_HZ to seconds.
fn cpu_ticks() -> Result<u64> {
    let stat = fs::read_to_string("/proc/self/stat")?;
    let (_, after_name) = stat.rsplit_once(')').ok_or("missing process name")?;
    let mut fields = after_name.split_whitespace().skip(11);
    let user: u64 = fields.next().ok_or("missing utime")?.parse()?;
    let system: u64 = fields.next().ok_or("missing stime")?.parse()?;
    Ok(user + system)
}

fn peak_kib() -> Result<u64> {
    let status = fs::read_to_string("/proc/self/status")?;
    let field = status.lines().find_map(|line| line.strip_prefix("VmHWM:"));
    Ok(field
        .and_then(|s| s.split_whitespace().next())
        .ok_or("missing VmHWM")?
        .parse()?)
}

fn main() -> Result<()> {
    if cfg!(debug_assertions) {
        return Err("build bench_search with --release".into());
    }
    let mut args = std::env::args().skip(1);
    let file = args.next().ok_or("missing input file")?;
    let case = Case::load_file(Path::new(&file))?;
    let [call] = case.calls.as_slice() else {
        return Err("expected one scenario".into());
    };
    let problem = PlanningProblem::new(support::kernel::problem_args(call.arg("problem")?)?)?;
    let objective = Objective::new(
        &problem,
        support::objective_settings(call.arg("settings")?)?,
    )?;
    for mode in args {
        let settings = SearchSettings {
            time_budget_s: if mode == "fixed" {
                None
            } else {
                Some(mode.parse()?)
            },
            ..SearchSettings::default()
        };
        let cpu = cpu_ticks()?;
        let started = Instant::now();
        let result =
            DeviceSearch::new(&problem, &objective, None, Some(&settings))?.solve(None, &[])?;
        let wall_s = started.elapsed().as_secs_f64();
        let ticks = cpu_ticks()? - cpu;
        let peak = peak_kib()?;
        let plan = result.plan;
        let stats = result.stats;
        let parts = support::breakdown_value(&result.objective);
        let costs = parts
            .as_map()?
            .iter()
            .map(|(key, value)| Ok((key, value.as_f64()?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let row = json!({
            "wall_s": wall_s, "cpu_ticks": ticks, "peak_kib": peak,
            "phases_s": stats.seconds.entries.into_iter().collect::<BTreeMap<_, _>>(),
            "objective": costs, "trace": result.trace, "violations": result.violations.len(),
            "failed_heat_sources": stats.failed_heat_sources,
            "work": {
                "starts": stats.starts, "passes": stats.passes, "stop": stats.stop,
                "full": stats.full_simulations, "partial": stats.partial_simulations,
                "winner": stats.winner,
            },
            "controls": {
                "battery_grid_charge": plan.battery_grid_charge.as_slice(),
                "battery_discharge_limit": plan.battery_discharge_limit.as_slice(),
                "battery_pv_charge": plan.battery_pv_charge.as_slice(),
                "battery_export": plan.battery_export.as_slice(),
                "appliance_starts": plan.appliance_starts.as_slice(),
                "vehicle_charge": plan.vehicle_charge.as_slice(),
                "thermal_heat_w": plan.thermal_heat_w.as_slice(),
            }
        });
        println!("{row}");
    }
    Ok(())
}
