//! `runtime::scoped`: nesting on the owning thread, a panic inside a scope, and other
//! threads waiting for the scope to end.

use std::ffi::OsString;
use std::sync::mpsc;
use std::time::Duration;

use eos_commonsettings::runtime::{self, FixedEnvironment, Runtime};

/// A runtime whose environment holds `MARK=<mark>`.
fn marked(mark: &str) -> Runtime {
    let mut runtime = Runtime::system();
    runtime.environment = std::sync::Arc::new(FixedEnvironment(vec![(
        "MARK".to_owned(),
        OsString::from(mark),
    )]));
    runtime
}

/// The mark of the current runtime.
fn mark() -> Option<OsString> {
    runtime::current().environment.get("MARK")
}

/// Runs `f` on another thread and fails where it does not end within five seconds (a
/// deadlock).
fn within_time<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(f());
    });
    receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("the scope ended")
}

#[test]
fn a_nested_scope_replaces_the_runtime_and_puts_the_outer_one_back() {
    let marks = within_time(|| {
        runtime::scoped(marked("outer"), || {
            let before = mark();
            let inner = runtime::scoped(marked("inner"), || {
                (mark(), runtime::scoped(marked("innermost"), mark))
            });
            (before, inner, mark())
        })
    });
    let some = |text: &str| Some(OsString::from(text));
    assert_eq!(
        marks,
        (
            some("outer"),
            (some("inner"), some("innermost")),
            some("outer")
        )
    );
}

#[test]
fn a_panic_inside_a_scope_restores_the_runtime_and_frees_the_scope() {
    let marks = within_time(|| {
        runtime::scoped(marked("outer"), || {
            let caught = std::panic::catch_unwind(|| {
                runtime::scoped(marked("panics"), || panic!("inside the scope"))
            });
            (caught.is_err(), mark())
        })
    });
    assert_eq!(marks, (true, Some(OsString::from("outer"))));
    // A panic that leaves the outermost scope: the next scope of another thread runs.
    let thread = std::thread::spawn(|| runtime::scoped(marked("lost"), || panic!("outermost")));
    assert!(thread.join().is_err());
    let next = within_time(|| runtime::scoped(marked("next"), mark));
    assert_eq!(next, Some(OsString::from("next")));
}

#[test]
fn scopes_of_other_threads_run_one_after_the_other() {
    let (entered, wait_entered) = mpsc::channel();
    let (release, wait_release) = mpsc::channel::<()>();
    let owner = std::thread::spawn(move || {
        runtime::scoped(marked("first"), || {
            entered.send(()).expect("the test waits");
            wait_release.recv().expect("the test releases");
            mark()
        })
    });
    wait_entered.recv().expect("the owner entered");
    let (done, wait_done) = mpsc::channel();
    let other = std::thread::spawn(move || {
        let seen = runtime::scoped(marked("second"), mark);
        done.send(()).expect("the test waits");
        seen
    });
    // The other thread waits while the owner is inside its scope.
    assert!(wait_done.recv_timeout(Duration::from_millis(200)).is_err());
    release.send(()).expect("the owner waits");
    assert_eq!(
        owner.join().expect("no panic"),
        Some(OsString::from("first"))
    );
    wait_done
        .recv_timeout(Duration::from_secs(5))
        .expect("the other scope ran");
    assert_eq!(
        other.join().expect("no panic"),
        Some(OsString::from("second"))
    );
}

#[test]
fn a_competing_scope_waits_through_the_outer_exit_after_a_nested_scope_returned() {
    let (inner_done, wait_inner_done) = mpsc::channel();
    let (release, wait_release) = mpsc::channel::<()>();
    let owner = std::thread::spawn(move || {
        runtime::scoped(marked("outer"), || {
            runtime::scoped(marked("inner"), || ());
            inner_done.send(()).expect("the test waits");
            wait_release.recv().expect("the test releases");
            mark()
        })
    });
    wait_inner_done
        .recv()
        .expect("the owner returned from its nested scope");
    let (done, wait_done) = mpsc::channel();
    let competitor = std::thread::spawn(move || {
        let seen = runtime::scoped(marked("competitor"), mark);
        done.send(()).expect("the test waits");
        seen
    });
    // The owner is back at depth 1, its outer closure still runs: the competitor waits.
    assert!(wait_done.recv_timeout(Duration::from_millis(300)).is_err());
    release.send(()).expect("the owner waits");
    assert_eq!(
        owner.join().expect("no panic"),
        Some(OsString::from("outer"))
    );
    wait_done
        .recv_timeout(Duration::from_secs(5))
        .expect("the competitor ran after the outer exit");
    assert_eq!(
        competitor.join().expect("no panic"),
        Some(OsString::from("competitor"))
    );
}
