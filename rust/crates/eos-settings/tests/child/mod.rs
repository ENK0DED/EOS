//! Runs a test on a thread with the stack of a default thread (2 MiB) in a child process,
//! so that a stack overflow fails the test instead of ending the test binary.

use std::fmt::Debug;
use std::process::Command;

/// The variable that tells the child process to run the body.
const CHILD: &str = "EOS_SETTINGS_SMALL_STACK";

/// The stack of the thread the body runs on: that of a thread Rust spawns by default.
pub const STACK: usize = 2 << 20;

/// In the test binary, runs the test `name` again in a child process and fails unless the
/// child succeeds; in the child, runs `body` on a thread of [`STACK`] bytes and fails if it
/// fails.
pub fn on_small_stack<E: Debug + Send + 'static>(name: &str, body: fn() -> Result<(), E>) {
    if std::env::var_os(CHILD).is_some() {
        let thread = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(body)
            .expect("a thread for the body");
        match thread.join() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => panic!("{name}: {error:?}"),
            Err(_) => panic!("{name}: the body panicked"),
        }
        return;
    }
    let status = Command::new(std::env::current_exe().expect("the test binary"))
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .status()
        .expect("the child process");
    assert!(
        status.success(),
        "{name} on a {STACK}-byte stack in a child process: {status}"
    );
}
