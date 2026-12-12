//! Ends the process while the solver thread serves solves: the counterpart of
//! `scripts/heatplan_stress.py --leave-running`. The test has no harness; it fails if the
//! process does not end with exit code 0 (a crash of HiGHS at the end of the process), a
//! solve fails or returns another solution than the reference, or the test does not get
//! where it ends within [`DEADLINE`]. The deadline is checked before every wait and once
//! before the end, whatever is queued or raised.
//!
//! Four threads solve the stress house in an endless loop, each calling `linprog` again as
//! soon as the previous call returned. The main thread returns from `main`, which ends the
//! process, once every one of them has completed two solves and then all four counters are
//! raised at once. What is certain then:
//!
//! - the solver thread runs and has served all four threads (it returned their solves);
//! - each of the four threads is in its loop and stays in it until the process ends;
//! - each of the four has raised its counter and not lowered it again: it is somewhere
//!   between the line before its call of `linprog` and the line after the call, that is
//!   checking and building its program, waiting for the solver thread, being solved, or
//!   receiving its result. Which of these, and so how many solves wait in the queue of
//!   the solver thread, the counters do not tell: the submission cannot be observed from
//!   outside the crate. (One solver thread serves the four one after the other, about a
//!   millisecond per solve, against microseconds for the rest of a call, so most of the
//!   time three of them wait; that is a likelihood, not a proof.)
//!
//! So the end of the process (the static and thread-local destructors of HiGHS, run by
//! `exit` while the other threads go on) meets a solver thread that runs, most likely with
//! solves submitted to it. The output says how many counters were raised when the main
//! thread left.
//!
//! A panic on any thread (a failed solve: `OwnedProgram::solve` expects success) ends the
//! process at once with exit code 101, so the main thread cannot wait for a thread that
//! has died.

mod common;

use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use common::{OwnedProgram, is_expected};

/// The threads that solve until the process ends.
const SOLVERS: usize = 4;

/// The solves every thread completes before the process ends.
const SOLVES_SEEN: usize = 2;

/// The longest the test may take until it ends the process: a solve takes about a
/// millisecond.
const DEADLINE: Duration = Duration::from_secs(60);

/// Ends the process with a failure.
fn fail(text: &str) -> ! {
    eprintln!("exit_while_solving: {text}");
    process::exit(1);
}

/// Fails with the text `waiting` returns when the test has run [`DEADLINE`] or longer.
/// The test calls it before each step it waits for and once before it succeeds, so what
/// is queued or raised cannot carry it past the deadline.
fn check_deadline(started: Instant, waiting: impl FnOnce() -> String) {
    if started.elapsed() >= DEADLINE {
        fail(&waiting());
    }
}

fn main() {
    // A panic of a solving thread ends the process instead of leaving the main thread
    // waiting for it.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default_hook(info);
        process::exit(101);
    }));
    let started = Instant::now();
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
                    fail("the solution differs from the reference");
                }
                // The main thread stops listening before the process ends.
                let _ = done.send(index);
            }
        });
    }
    drop(done);
    let mut seen = [0_usize; SOLVERS];
    let too_few = |seen: &[usize; SOLVERS]| {
        format!("the solving threads completed {seen:?} solves within {DEADLINE:?}")
    };
    while seen.iter().any(|&count| count < SOLVES_SEEN) {
        check_deadline(started, || too_few(&seen));
        let left = DEADLINE.saturating_sub(started.elapsed());
        match completed.recv_timeout(left) {
            Ok(index) => seen[index] += 1,
            Err(RecvTimeoutError::Timeout) => fail(&too_few(&seen)),
            Err(RecvTimeoutError::Disconnected) => fail("every solving thread ended"),
        }
    }
    // A thread lowers its counter for a few microseconds between two calls.
    let never_at_once = || {
        format!("the counters of the {SOLVERS} threads were not raised at once within {DEADLINE:?}")
    };
    loop {
        check_deadline(started, never_at_once);
        if inside.load(Ordering::SeqCst) == SOLVERS {
            break;
        }
        thread::yield_now();
    }
    check_deadline(started, || {
        format!("the test reached its end after {DEADLINE:?}")
    });
    println!(
        "leaving after {} solves, with {} of {SOLVERS} counters raised",
        seen.iter().sum::<usize>(),
        inside.load(Ordering::SeqCst)
    );
}
