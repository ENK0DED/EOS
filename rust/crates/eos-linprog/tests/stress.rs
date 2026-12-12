//! Solves from threads that start, solve and end, one after the other and many at once:
//! the counterpart of `scripts/heatplan_stress.py`. The reference saw HiGHS crash the
//! process when a thread that solved ends or when solves run concurrently; the solver
//! thread of the crate must hold, and every solution must be the one of the reference, bit
//! for bit. On Linux x86-64 this test also passes without the solver thread
//! (`src/worker.rs`), so here it proves the solutions and not the need for the thread.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use common::{OwnedProgram, is_expected};
use eos_parity::Error;

const SOLVES: usize = 600;

#[test]
fn the_solver_survives_short_lived_and_concurrent_threads() -> Result<(), Error> {
    let (program, expected) = OwnedProgram::stress_house()?;
    let program = Arc::new(program);
    let expected = Arc::new(expected);
    let failures = Arc::new(AtomicUsize::new(0));
    let count = Arc::new(AtomicUsize::new(0));
    let solve = || {
        let (program, expected) = (Arc::clone(&program), Arc::clone(&expected));
        let (failures, count) = (Arc::clone(&failures), Arc::clone(&count));
        thread::spawn(move || {
            if !is_expected(&program.solve(), &expected) {
                failures.fetch_add(1, Ordering::SeqCst);
            }
            count.fetch_add(1, Ordering::SeqCst);
        })
    };
    // 1. one short-lived thread per solve, ending before the next one starts
    for _ in 0..SOLVES / 2 {
        solve().join().expect("a solving thread does not panic");
    }
    // 2. many threads at once, in waves
    let mut remaining = SOLVES - SOLVES / 2;
    while remaining > 0 {
        let wave: Vec<_> = (0..remaining.min(8)).map(|_| solve()).collect();
        remaining -= wave.len();
        for handle in wave {
            handle.join().expect("a solving thread does not panic");
        }
    }
    assert_eq!(count.load(Ordering::SeqCst), SOLVES);
    assert_eq!(
        failures.load(Ordering::SeqCst),
        0,
        "solutions differ from the reference"
    );
    Ok(())
}
