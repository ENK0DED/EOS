//! The forecast when memory runs out (found by the review: the port aborted the process
//! where numpy raises a `MemoryError`).
//!
//! Each limit runs in a child process, this test binary started again for the test
//! `forecast_child` alone: a first child fits the model and reports the size of its
//! address space; each further child gets that size plus some MiB as its limit
//! (`ulimit -v`, `RLIMIT_AS`), fits the same model and forecasts 5,000,000 hours. The
//! outcomes are those of Python under the same limits (48 zeros, period 24, measured
//! with `OPENBLAS_NUM_THREADS=1` and `resource.setrlimit` after a first forecast of one
//! hour): each array of `_predict` in its turn, then the list of the repeated seasonal
//! values, and enough room for all.

use std::process::Command;

use eos_holtwinters::priceabc::fit_ets;

/// The environment variable that makes `forecast_child` run: `measure` or `forecast`.
const CHILD: &str = "EOS_HOLTWINTERS_MEMORY_CHILD";

/// The horizon: each array of it takes 38.1 MiB.
const HOURS: i64 = 5_000_000;

/// What precedes the outcome in the output of a child (libtest writes the name of the test
/// before it on the same line).
const OUTCOME: &str = "outcome: ";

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

/// Fits the model and either reports the size of the address space (`measure`) or the
/// outcome of the long forecast (`forecast`). Does nothing outside a child.
#[test]
fn forecast_child() {
    let Ok(mode) = std::env::var(CHILD) else {
        return;
    };
    let fitted = fit_ets(&[0.0; 48], 24).expect("48 zeros fit");
    fitted.forecast(1).expect("one hour");
    let outcome = match mode.as_str() {
        "measure" => address_space().to_string(),
        "forecast" => match fitted.forecast(HOURS) {
            Ok(forecast) => format!("ok {}", forecast.len()),
            Err(error) => format!("{}: {error}", error.name()),
        },
        other => panic!("unknown mode {other}"),
    };
    println!("{OUTCOME}{outcome}");
}

/// Runs `forecast_child` in a child process, under a limit of the address space in KiB,
/// and returns its outcome.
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
        .args([
            "forecast_child",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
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
fn forecast_raises_where_python_runs_out_of_memory() {
    let measured: u64 = child("measure", None).parse().expect("a size in bytes");
    for (room_mib, expected) in [
        (
            30,
            "MemoryError: Unable to allocate 38.1 MiB for an array with shape (5000049,) and \
             data type float64",
        ),
        (
            60,
            "MemoryError: Unable to allocate 38.1 MiB for an array with shape (5000049,) and \
             data type float64",
        ),
        (
            100,
            "MemoryError: Unable to allocate 38.1 MiB for an array with shape (5000073,) and \
             data type float64",
        ),
        (
            130,
            "MemoryError: Unable to allocate 38.1 MiB for an array with shape (5000001,) and \
             data type int64",
        ),
        (200, "MemoryError: "),
        (400, "ok 5000000"),
    ] {
        let limit_kib = measured / 1024 + room_mib * 1024;
        assert_eq!(
            child("forecast", Some(limit_kib)),
            expected,
            "{room_mib} MiB of room"
        );
    }
}
