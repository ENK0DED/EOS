//! Lists sized by the number of orders or cycles when memory runs out (found by the
//! review: the port aborted the process where Python raises a `MemoryError`).
//!
//! Each call runs in a child process, this test binary started again for the test
//! `memory_child` alone: a first child reports the size of its address space; each further
//! child gets that size plus 64 MiB as its limit (`ulimit -v`, `RLIMIT_AS`) and makes the
//! call. Python under the same room (its address space after the imports and the model,
//! plus 64 MiB, set with `resource.setrlimit`) raises `MemoryError` with empty text for
//! each call (measured); the port raises its typed `MemoryError`.

use std::process::Command;

use eos_appliance::appliancehistory::safe_choices;
use eos_appliance::appliancescheduling::{
    ApplianceSettings, ApplianceTimes, DeadlinePolicy, ScheduleMode, plan_appliance,
};
use eos_appliance::pynum::{Int, Mask};
use eos_numeric::PyException;
use eos_time::datetime::{DateTime, DtClass, Naive};
use eos_timewindow::configabc::{TimeWindow, ValueTimeWindow};

/// The environment variable that makes `memory_child` run: `measure` or `<call> <n>`.
const CHILD: &str = "EOS_APPLIANCE_MEMORY_CHILD";

/// What precedes the outcome in the output of a child (libtest writes the name of the test
/// before it on the same line).
const OUTCOME: &str = "outcome: ";

/// The room above the address space of a child.
const ROOM_MIB: u64 = 64;

/// A daily appliance of `0` cycles without windows, a run of 1 h and 1000 Wh.
struct Daily(Int);

impl ApplianceSettings for Daily {
    fn device_id(&self) -> &str {
        "a"
    }
    fn schedule_mode(&self) -> ScheduleMode {
        ScheduleMode::Daily
    }
    fn earliest_start_datetime(&self) -> Option<&DateTime> {
        None
    }
    fn deadline_datetime(&self) -> Option<&DateTime> {
        None
    }
    fn deadline_policy(&self) -> DeadlinePolicy {
        DeadlinePolicy::BestEffort
    }
    fn effective_num_cycles(&self) -> Result<Int, eos_timewindow::Error> {
        Ok(self.0.clone())
    }
    fn min_cycle_gap_h(&self) -> Int {
        Int::zero()
    }
    fn time_windows(&self) -> Option<&[TimeWindow]> {
        None
    }
    fn cycle_time_windows(&self) -> Option<&[ValueTimeWindow]> {
        None
    }
    fn load_profile_power_w(&self) -> Option<&[f64]> {
        None
    }
    fn load_profile_interval_seconds(&self) -> Option<Int> {
        None
    }
    fn duration_h(&self) -> Option<i64> {
        Some(1)
    }
    fn consumption_wh(&self) -> Option<Int> {
        Some(Int::from(1000_i64))
    }
}

/// Returns the size of the address space of this process in bytes.
fn address_space() -> u64 {
    let statm = std::fs::read_to_string("/proc/self/statm").expect("Linux has /proc");
    let pages: u64 = statm
        .split_whitespace()
        .next()
        .and_then(|field| field.parse().ok())
        .expect("the first field of statm is the size in pages");
    // The page size of x86-64 Linux, the platform of the reference.
    pages * 4096
}

/// The class and text of the error of a call, or `ok`.
fn outcome<T, E: PyException + std::fmt::Display>(result: Result<T, E>) -> String {
    match result {
        Ok(_) => "ok".to_owned(),
        Err(error) => format!("{}: {error}", error.class_name()),
    }
}

/// Reports the size of the address space (`measure`) or makes one call: `safe <orders>`
/// (`safe_choices(orders, [], 0, {0})`), `open <cycles>` (`open_orders` of an hourly model
/// of one slot at midnight UTC) or `plan <cycles>` (`plan_appliance` of that model, with
/// missing runs allowed). Does nothing outside a child.
#[test]
fn memory_child() {
    let Ok(mode) = std::env::var(CHILD) else {
        return;
    };
    if mode == "measure" {
        println!("{OUTCOME}{}", address_space());
        return;
    }
    let (call, count) = mode.split_once(' ').expect("a call and a count");
    let count: i64 = count.parse().expect("a count");
    let midnight = DateTime::new(
        Naive::new(2024, 1, 1, 0, 0, 0, 0).expect("a date-time"),
        0,
        Some(eos_time::tz::utc()),
        DtClass::Pendulum,
    );
    let settings = Daily(Int::from(count));
    let model = || {
        ApplianceTimes::new(&settings, 1.0, 1, Int::zero(), None, false, false).expect("a model")
    };
    let result = match call {
        "safe" => outcome(safe_choices(
            count,
            &[],
            &Int::zero(),
            &[Mask::zero()].into(),
        )),
        "open" => outcome(model().open_orders(&midnight)),
        "plan" => outcome(plan_appliance(model(), &midnight, 0, true, false)),
        other => panic!("unknown call {other}"),
    };
    println!("{OUTCOME}{result}");
}

/// Runs `memory_child` in a child process, under a limit of the address space in KiB, and
/// returns its outcome.
fn child(mode: &str, limit_kib: Option<u64>) -> String {
    let test_binary = std::env::current_exe().expect("the path of the test binary");
    let mut command = match limit_kib {
        Some(limit) => {
            let mut shell = Command::new("sh");
            shell
                .args(["-c", "ulimit -v \"$1\" && shift && exec \"$@\"", "sh"])
                .arg(limit.to_string())
                .arg(&test_binary);
            shell
        }
        None => Command::new(&test_binary),
    };
    let output = command
        .args(["memory_child", "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, mode)
        // libtest runs the test on a thread of its own, whose malloc arena reserves 64 MiB
        // that a failed `mmap` falls back into; Python allocates in the main arena.
        .env("MALLOC_ARENA_MAX", "1")
        .output()
        .expect("the child runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "child {mode} failed: {}\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
        .lines()
        .find_map(|line| line.split_once(OUTCOME).map(|(_, outcome)| outcome))
        .unwrap_or_else(|| panic!("child {mode} wrote no outcome:\n{stdout}"))
        .to_owned()
}

#[test]
fn lists_of_orders_and_cycles_raise_where_python_runs_out_of_memory() {
    let measured: u64 = child("measure", None).parse().expect("a size in bytes");
    let limit_kib = measured / 1024 + ROOM_MIB * 1024;
    // 2**31 and 2**32 spare counts of 8 bytes: 16 and 32 GiB, within MEMORY_BOUND.
    let mut calls = vec!["safe 31".to_owned(), "safe 32".to_owned()];
    // Around CYCLE_BOUND (2**29) cycles, the most whose lists the port keeps.
    for cycles in [(1_i64 << 29) - 1, 1 << 29, (1 << 29) + 1] {
        calls.push(format!("open {cycles}"));
        calls.push(format!("plan {cycles}"));
    }
    for call in calls {
        let outcome = child(&call, Some(limit_kib));
        assert!(outcome.starts_with("MemoryError: "), "{call}: {outcome}");
    }
}
