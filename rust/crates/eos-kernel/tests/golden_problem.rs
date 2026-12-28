//! Replays the golden cases of `akkudoktoreos.optimization.kernel.problem`.

mod support;

use eos_kernel::selfconsumption::load_table;
use eos_kernel::{Plan, PlanningProblem};
use eos_parity::{Error, Value};
use support::common::{compare_outcome, thermal_data_value, thermal_value, two_to};
use support::{
    Scenarios, change_arguments, change_plan, int, kernel_arrays_value, plan, plan_value, replay,
};

/// The calls of the case `planning_problem` that the types of the port cannot express, by
/// label, each with the reason it is not replayed. A call that starts with "python only"
/// and is not listed here fails the test.
const PYTHON_ONLY: [(&str, &str); 5] = [
    (
        "python only: pv_wh with two dimensions",
        "pv_wh is a Vec<f64>, which has one dimension",
    ),
    (
        "python only: load_wh with two dimensions",
        "load_wh is a Vec<f64>, which has one dimension",
    ),
    (
        "python only: a tail with two dimensions",
        "tail_load_wh is a Vec<f64>, which has one dimension",
    ),
    (
        "python only: a load margin with two dimensions",
        "load_margin_wh is a Vec<f64>, which has one dimension",
    ),
    (
        "python only: a first slot fraction that is the int 2",
        "first_slot_fraction is an f64: its message ends with 'got 2.0.', that of the int \
         with 'got 2.' (the float 2.0 is recorded and replayed)",
    ),
];

/// Returns a problem as the recorded dataclass.
fn problem_value(problem: &PlanningProblem) -> Value {
    let floats = |values: &Vec<f64>| Value::from(values.as_slice());
    let optional = |limit: Option<f64>| limit.map_or(Value::Null, Value::from);
    Value::map([
        ("slot_duration_h", Value::from(problem.slot_duration_h)),
        ("pv_wh", floats(&problem.pv_wh)),
        ("load_wh", floats(&problem.load_wh)),
        ("import_price_per_wh", floats(&problem.import_price_per_wh)),
        (
            "feed_in_tariff_per_wh",
            floats(&problem.feed_in_tariff_per_wh),
        ),
        (
            "appliance_cycles",
            Value::list(problem.appliance_cycles.iter().map(|&cycles| int(cycles))),
        ),
        (
            "grid",
            Value::map([
                ("import_limit_w", optional(problem.grid.import_limit_w)),
                ("export_limit_w", optional(problem.grid.export_limit_w)),
            ]),
        ),
        (
            "first_slot_fraction",
            Value::from(problem.first_slot_fraction),
        ),
        ("direct_marketing", Value::from(problem.direct_marketing)),
        ("tail_pv_wh", floats(&problem.tail_pv_wh)),
        ("tail_load_wh", floats(&problem.tail_load_wh)),
        (
            "tail_import_price_per_wh",
            floats(&problem.tail_import_price_per_wh),
        ),
        (
            "tail_feed_in_tariff_per_wh",
            floats(&problem.tail_feed_in_tariff_per_wh),
        ),
        ("load_margin_wh", floats(&problem.load_margin_wh)),
    ])
}

#[test]
fn scenarios_are_built_like_recorded() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/problem/scenario", |call, report| {
        let name = call.arg("name")?.as_str()?;
        let problem = scenarios.problem(name)?;
        // The devices are compared as far as they have a recorded form of their own; the
        // storages, inverters and appliances are read by the readers of eos-models and
        // show in the kernel arrays.
        let recorded = call.result().expect("a scenario is built");
        let actual = problem_value(problem);
        for (field, value) in actual.as_map()? {
            report.add(call.compare_result_entry(field, value.clone()));
        }
        let thermal = recorded.get("thermal")?.as_list()?;
        assert_eq!(thermal.len(), problem.thermal.len(), "{}", call.place());
        let devices = problem.thermal.iter().map(|unit| {
            let mut actual = thermal_value(unit);
            // The recorded device has its cache of arrays filled.
            if let Value::Map(fields) = &mut actual {
                fields.insert("_arrays".to_owned(), thermal_data_value(&unit.arrays()));
            }
            actual
        });
        report.add(call.compare_result_entry("thermal", Value::list(devices)));
        for devices in ["batteries", "vehicles", "inverters", "appliances"] {
            call.skip_result_entry(
                devices,
                "read by the readers of eos-models, whose values show in the kernel arrays \
                 (kernel/problem/kernel_arrays); the number of devices is checked below",
            );
        }
        assert_eq!(
            recorded.get("batteries")?.as_list()?.len(),
            problem.batteries.len()
        );
        assert_eq!(
            recorded.get("vehicles")?.as_list()?.len(),
            problem.vehicles.len()
        );
        assert_eq!(
            recorded.get("inverters")?.as_list()?.len(),
            problem.inverters.len()
        );
        assert_eq!(
            recorded.get("appliances")?.as_list()?.len(),
            problem.appliances.len()
        );
        Ok(())
    })
}

#[test]
fn planning_problem_validates_like_post_init() -> Result<(), Error> {
    let scenarios = Scenarios::load()?;
    let mut skipped = Vec::new();
    replay("kernel/problem/planning_problem", |call, report| {
        if let Some((label, reason)) = PYTHON_ONLY.iter().find(|(label, _)| *label == call.label) {
            call.skip(reason);
            skipped.push(*label);
            return Ok(());
        }
        assert!(
            !call.label.starts_with("python only"),
            "{}: a call that is not replayed needs its reason in PYTHON_ONLY",
            call.label
        );
        let mut args = scenarios.args(call.arg("scenario")?.as_str()?)?;
        change_arguments(&mut args, call.arg("changes")?)?;
        let actual = PlanningProblem::new(args).map(|problem| {
            let floats = |values: &Vec<f64>| Value::from(values.as_slice());
            Value::map([
                ("slots", int(problem.slots())),
                (
                    "appliance_cycles",
                    Value::list(problem.appliance_cycles.iter().map(|&cycles| int(cycles))),
                ),
                ("pv_wh", floats(&problem.pv_wh)),
                ("load_wh", floats(&problem.load_wh)),
                ("import_price_per_wh", floats(&problem.import_price_per_wh)),
                (
                    "feed_in_tariff_per_wh",
                    floats(&problem.feed_in_tariff_per_wh),
                ),
                ("tail_pv_wh", floats(&problem.tail_pv_wh)),
                ("tail_load_wh", floats(&problem.tail_load_wh)),
                (
                    "tail_import_price_per_wh",
                    floats(&problem.tail_import_price_per_wh),
                ),
                (
                    "tail_feed_in_tariff_per_wh",
                    floats(&problem.tail_feed_in_tariff_per_wh),
                ),
                ("load_margin_wh", floats(&problem.load_margin_wh)),
            ])
        });
        report.add(compare_outcome(call, actual));
        Ok(())
    })?;
    let expected: Vec<&str> = PYTHON_ONLY.iter().map(|(label, _)| *label).collect();
    assert_eq!(skipped, expected, "the calls Rust cannot build");
    Ok(())
}

#[test]
fn kernel_arrays() -> Result<(), Error> {
    let scenarios = Scenarios::load()?;
    replay("kernel/problem/kernel_arrays", |call, report| {
        let name = call.arg("scenario")?.as_str()?;
        let problem = PlanningProblem::new(scenarios.args(name)?).expect("a recorded problem");
        let actual = problem.kernel_arrays().map(kernel_arrays_value);
        report.add(compare_outcome(call, actual));
        // Built once: the second call gives the same arrays, or the same failure.
        match (problem.kernel_arrays(), problem.kernel_arrays()) {
            (Ok(first), Ok(second)) => {
                assert!(std::ptr::eq(first, second), "{}", call.place());
                let table = load_table();
                assert!(std::ptr::eq(first.load_axis, table.axis.as_slice()));
                assert!(std::ptr::eq(first.load_levels, table.levels.as_slice()));
                assert!(std::ptr::eq(first.load_values, &table.values));
            }
            (Err(first), Err(second)) => assert_eq!(first, second, "{}", call.place()),
            _ => panic!("{}: two calls differ", call.place()),
        }
        Ok(())
    })
}

#[test]
fn idle() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/problem/idle", |call, report| {
        let problem = scenarios.of(call)?;
        report.add(call.compare_result(plan_value(
            &Plan::idle(problem).expect("the arrays of a small problem"),
        )));
        Ok(())
    })
}

#[test]
fn idle_cycles() -> Result<(), Error> {
    let scenarios = Scenarios::load()?;
    replay("kernel/problem/idle_cycles", |call, report| {
        let mut args = scenarios.args(call.arg("scenario")?.as_str()?)?;
        let cycles = two_to(call.arg("power")?, -call.arg("less")?.as_i64()?)?;
        args.appliance_cycles = vec![cycles; args.appliances.len()];
        let problem = PlanningProblem::new(args).expect("any number of cycles is a problem");
        let actual = Plan::idle(&problem).map(|plan| plan_value(&plan));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn copy() -> Result<(), Error> {
    replay("kernel/problem/copy", |call, report| {
        let original = plan(call.arg("plan")?)?;
        let duplicate = original.copy();
        assert_eq!(original, duplicate, "{}", call.place());
        report.add(call.compare_result(Value::map([
            ("plan", plan_value(&duplicate)),
            // A copy in Rust owns its arrays.
            ("same_array", Value::from(false)),
        ])));
        Ok(())
    })
}

#[test]
fn validate() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/problem/validate", |call, report| {
        let problem = scenarios.of(call)?;
        let mut plan = Plan::idle(problem).expect("the arrays of a small problem");
        change_plan(&mut plan, call.arg("changes")?)?;
        let actual = plan.validate(problem).map(|()| Value::Null);
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}
