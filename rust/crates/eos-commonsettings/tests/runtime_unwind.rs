//! `runtime::scoped` in a process of its own: an outermost scope that panics where no
//! runtime was installed before leaves none installed.

use std::ffi::OsString;
use std::sync::Arc;

use eos_commonsettings::runtime::{self, FixedEnvironment, Runtime};

/// The variable of the mark; the environment of the process does not set it.
const MARK: &str = "EOS_COMMONSETTINGS_SCOPE_MARK";

#[test]
fn an_outermost_panicking_scope_restores_the_absent_runtime() {
    assert_eq!(runtime::current().environment.get(MARK), None);
    let mut lost = Runtime::system();
    lost.environment = Arc::new(FixedEnvironment(vec![(
        MARK.to_owned(),
        OsString::from("lost"),
    )]));
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime::scoped(lost, || panic!("outermost"))
    }));
    assert!(caught.is_err());
    // Checked before the next scope is entered: the system runtime, not the lost one.
    assert_eq!(runtime::current().environment.get(MARK), None);
}
