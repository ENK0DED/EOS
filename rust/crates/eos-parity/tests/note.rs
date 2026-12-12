//! The note that the first comparison with a tolerance above the approved bound writes
//! to the standard error stream, also when the comparison passes.

use std::process::Command;

use eos_parity::{Exempt, Tolerance, Value, compare_close};

/// The variable that tells the comparing test that it runs in a process of its own.
const CHILD: &str = "EOS_PARITY_NOTE_CHILD";

/// Makes two comparisons that pass with a tolerance above the approved bound.
///
/// A test cannot read its own standard error stream, so the test below runs this one in
/// a process of its own and reads the stream of that. Run with the other tests it
/// compares nothing.
#[test]
fn compare_with_a_wider_tolerance_in_a_process_of_its_own() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let wider = Tolerance::wider(
        Exempt::GradientBoostingPriceForecast,
        1e-6,
        "probe of the note",
    );
    let (expected, actual) = (Value::Float(1.0), Value::Float(1.000_000_1));
    for _ in 0..2 {
        compare_close("gbm/demo", "demo result", &expected, &actual, &wider)
            .expect("the values are within the tolerance");
    }
}

#[test]
fn the_first_comparison_with_a_wider_tolerance_writes_one_note() {
    let output = Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "--exact",
            "compare_with_a_wider_tolerance_in_a_process_of_its_own",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .output()
        .expect("the test binary runs");
    let (stdout, stderr) = (
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(stdout.contains("1 passed"), "{stdout}");
    let notes: Vec<&str> = stderr
        .lines()
        .filter(|line| line.contains("above the approved"))
        .collect();
    assert_eq!(
        notes,
        [
            "note: demo result is compared with a tolerance \"gradient-boosting price forecast\": \
          relative 1e-6 (probe of the note) above the approved 1e-9"
        ],
        "{stderr}"
    );
}
