//! Ends the process while the solver thread serves a queue of solves: the counterpart of
//! `scripts/heatplan_stress.py --leave-running`. The test has no harness; it fails if the
//! process does not end with exit code 0 (a crash of HiGHS at the end of the process) or a
//! solution differs from the reference.
//!
//! Four threads solve the stress house in an endless loop, each submitting its next solve
//! as soon as the previous one returned. The main thread returns from `main`, which ends
//! the process, once every one of them has completed two solves and then all four are
//! inside `linprog` at once. What is certain then:
//!
//! - the solver thread runs and has served all four threads (it returned their solves);
//! - each of the four threads is in its loop and stays in it until the process ends;
//! - all four were inside `linprog` at the last look: each waits for a solve it submitted,
//!   which the solver thread runs or holds in its queue, or is about to submit it (the
//!   counter is raised just before the call). One solver thread serves them one after the
//!   other, about a millisecond per solve, so at least three of them wait in the queue.
//!
//! So the end of the process (the static and thread-local destructors of HiGHS, run by
//! `exit` while the other threads go on) meets a solver thread with solves submitted to it
//! and running. The submission itself cannot be observed from outside the crate. The output
//! says how many threads were inside `linprog` when the main thread left.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::thread;

use common::{OwnedProgram, is_expected};

/// The threads that solve until the process ends.
const SOLVERS: usize = 4;

/// The solves every thread completes before the process ends.
const SOLVES_SEEN: usize = 2;

fn main() {
    let (program, expected) = OwnedProgram::stress_house().expect("the golden case is readable");
    let program = Arc::new(program);
    let expected = Arc::new(expected);
    let inside = Arc::new(AtomicUsize::new(0));
    let (done, completed) = channel::<usize>();
    for index in 0..SOLVERS {
        let (program, expected) = (Arc::clone(&program), Arc::clone(&expected));
        let (inside, done) = (Arc::clone(&inside), done.clone());
        thread::spawn(move || {
            loop {
                inside.fetch_add(1, Ordering::SeqCst);
                let result = program.solve();
                inside.fetch_sub(1, Ordering::SeqCst);
                if !is_expected(&result, &expected) {
                    eprintln!("the solution differs from the reference");
                    std::process::exit(1);
                }
                // The main thread stops listening before the process ends.
                let _ = done.send(index);
            }
        });
    }
    let mut seen = [0_usize; SOLVERS];
    while seen.iter().any(|&count| count < SOLVES_SEEN) {
        let index = completed
            .recv()
            .expect("the solving threads run until the process ends");
        seen[index] += 1;
    }
    // A thread leaves `linprog` for a few microseconds between two solves.
    while inside.load(Ordering::SeqCst) < SOLVERS {
        thread::yield_now();
    }
    println!(
        "leaving after {} solves, with {} of {SOLVERS} threads inside linprog",
        seen.iter().sum::<usize>(),
        inside.load(Ordering::SeqCst)
    );
}
