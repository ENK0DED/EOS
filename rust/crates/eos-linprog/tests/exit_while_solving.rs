//! Ends the process while solves are still queued on the solver thread: the counterpart of
//! `scripts/heatplan_stress.py --leave-running`. The test has no harness; it fails if the
//! process does not end with exit code 0 (a crash of HiGHS at the end of the process).

mod common;

use std::sync::Arc;
use std::thread;

use common::{OwnedProgram, is_expected};

fn main() {
    let (program, expected) = OwnedProgram::stress_house().expect("the golden case is readable");
    let program = Arc::new(program);
    assert!(
        is_expected(&program.solve(), &expected),
        "the solution differs from the reference"
    );
    // The process ends while the solver thread still has solves queued.
    for _ in 0..20 {
        let program = Arc::clone(&program);
        thread::spawn(move || program.solve());
    }
    println!("leaving with solves queued");
}
