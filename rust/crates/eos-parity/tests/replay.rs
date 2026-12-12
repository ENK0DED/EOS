//! What `Report::finish` judges when a test loads several recordings, catches a panic or
//! compares on another thread. Each of these let a failed or missing comparison pass.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use eos_parity::{Case, REFERENCE_COMMIT, Report};

/// A recording of `demo/half` with one call that returned 1.
const ONE: &str = r#"[{"label": "x", "args": {}, "result": 1}]"#;

/// A recording of `demo/half` with one call of the same label that returned 2.
const TWO: &str = r#"[{"label": "x", "args": {}, "result": 2}]"#;

/// A recording of `demo/half` with two calls, which returned 1 and 4.
const BOTH: &str = r#"[{"label": "x", "args": {}, "result": 1},
    {"label": "y", "args": {}, "result": 4}]"#;

/// Writes a case file of `demo/half` with the given calls and returns its path. `folder`
/// is the name of the test and of the recording: no two tests share a file.
fn recording(folder: &str, calls: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("replay")
        .join(folder)
        .join("demo/half.json");
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
    let text = format!(
        r#"{{"format": "eos-golden/3", "case": "demo/half", "function": "demo:half",
            "description": "A demo.",
            "reference": {{"commit": "{REFERENCE_COMMIT}", "python": "3.13.13", "lock": "0f",
                "libraries": {{"numpy": "2.4.6"}},
                "platform": {{"system": "Linux", "machine": "x86_64", "libc": "glibc 2.43",
                    "simd": ["X86_V2", "X86_V3"]}}}},
            "pinned": {{"TZ": "UTC"}}, "calls": {calls}}}"#
    );
    std::fs::write(&path, text).expect("the file");
    path
}

/// Returns the message `Report::finish` fails with on this thread.
fn failure() -> String {
    let panic =
        catch_unwind(AssertUnwindSafe(|| Report::new().finish())).expect_err("finish must fail");
    panic.downcast_ref::<String>().cloned().unwrap_or_default()
}

#[test]
fn two_recordings_of_one_case_do_not_share_a_replay() {
    // The reported defect: the calls were kept by the name of the case alone, so the
    // comparison of one file ticked the call of the other one off.
    let one = Case::load_file(&recording("two-recordings/one", ONE)).expect("the first");
    let refused = Case::load_file(&recording("two-recordings/two", TWO))
        .expect_err("another recording under the same name")
        .to_string();
    assert!(
        refused.contains("another recording of the case \"demo/half\" is loaded already"),
        "{refused}"
    );
    one.calls[0]
        .compare_result(1_i64)
        .expect("the recorded value");
    Report::new().finish();
}

#[test]
fn a_shorter_recording_does_not_replace_a_loaded_one() {
    // The reported defect: loading a file with one call under the same name replaced the
    // two calls that were owed.
    let _both = Case::load_file(&recording("shorter/both", BOTH)).expect("the first");
    assert!(Case::load_file(&recording("shorter/two", TWO)).is_err());
    let message = failure();
    assert!(
        message.contains("demo/half: 2 of 2 calls were not compared in full"),
        "{message}"
    );
}

#[test]
fn the_same_file_loaded_again_shares_what_was_compared() {
    let path = recording("again", BOTH);
    let first = Case::load_file(&path).expect("the file");
    let second = Case::load_file(&path).expect("the file again");
    first.calls[0]
        .compare_result(1_i64)
        .expect("the recorded value");
    second.calls[1]
        .compare_result(4_i64)
        .expect("the recorded value");
    Report::new().finish();
}

#[test]
fn a_call_of_a_case_that_was_judged_ticks_nothing_off() {
    let one = Case::load_file(&recording("judged/one", ONE)).expect("the first");
    one.calls[0]
        .compare_result(1_i64)
        .expect("the recorded value");
    Report::new().finish();
    // After `finish` the thread may load another recording, and the calls of the old one
    // do not stand for it.
    let _two = Case::load_file(&recording("judged/two", TWO)).expect("the second");
    one.calls[0]
        .compare_result(1_i64)
        .expect("the recorded value");
    let message = failure();
    assert!(
        message.contains("demo/half: 1 of 1 calls were not compared in full"),
        "{message}"
    );
}

#[test]
fn a_caught_panic_does_not_forget_what_the_test_owes() {
    // The reported defect: a report that was dropped while a panic unwound forgot the
    // failed comparison and the calls of the thread, also when the test caught the panic.
    let both = Case::load_file(&recording("caught", BOTH)).expect("the file");
    let _ = both.calls[0].compare_result(2_i64);
    let caught = catch_unwind(|| {
        let _other = Report::new();
        panic!("a panic that the test catches");
    });
    assert!(caught.is_err());
    both.calls[0]
        .compare_result(1_i64)
        .expect("the recorded value");
    let message = failure();
    assert!(message.contains("expected int 1"), "{message}");
    assert!(
        message.contains("1 of 2 calls were not compared in full, the first is call 1"),
        "{message}"
    );
}

#[test]
fn a_mismatch_on_another_thread_fails_the_thread_that_loaded_the_case() {
    // The reported defect: the mismatch stayed with the thread that made it and was gone
    // with it.
    let one = Case::load_file(&recording("worker", ONE)).expect("the file");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _ = one.calls[0].compare_result(2_i64);
        });
    });
    one.calls[0]
        .compare_result(1_i64)
        .expect("the recorded value");
    let message = failure();
    assert!(message.contains("expected int 1"), "{message}");
    assert!(message.contains("actual   int 2"), "{message}");
}

#[test]
fn a_mismatch_fails_the_thread_that_made_it_as_well() {
    let one = Case::load_file(&recording("maker", ONE)).expect("the file");
    let message = std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let _ = one.calls[0].compare_result(2_i64);
            failure()
        });
        worker.join().expect("the worker")
    });
    assert!(message.contains("expected int 1"), "{message}");
    // The thread that loaded the case still owes its own `finish` the same mismatch.
    assert!(failure().contains("expected int 1"));
}

#[test]
fn a_comparison_on_another_thread_counts_for_the_thread_that_loaded_the_case() {
    let both = Case::load_file(&recording("shared", BOTH)).expect("the file");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            both.calls[1]
                .compare_result(4_i64)
                .expect("the recorded value")
        });
    });
    both.calls[0]
        .compare_result(1_i64)
        .expect("the recorded value");
    Report::new().finish();
}

#[test]
fn the_message_counts_the_comparisons_that_were_made() {
    // The reported defect: one failed and one passed comparison whose outcomes the test
    // dropped were "1 of 1 comparisons".
    let one = Case::load_file(&recording("count", ONE)).expect("the file");
    let _ = one.calls[0].compare_result(2_i64);
    let _ = one.calls[0].compare_result(1_i64);
    let message = failure();
    assert!(
        message.contains(
            "1 comparisons differ from the Python reference: the test made 2 comparisons \
             with recorded values and added 0 outcomes to the report"
        ),
        "{message}"
    );
    assert!(
        message.contains("1 of them were not added to the report"),
        "{message}"
    );
}

#[test]
fn every_failure_names_both_counts() {
    // The reported gap: only a failure with a mismatch named the comparisons that were
    // made and the outcomes that were added.
    let both = Case::load_file(&recording("counts-omitted", BOTH)).expect("the file");
    let mut report = Report::new();
    report.add(both.calls[0].compare_result(1_i64));
    let panic = catch_unwind(AssertUnwindSafe(|| report.finish())).expect_err("finish must fail");
    let omitted = panic.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        omitted.starts_with(
            "the test made 1 comparisons with recorded values and added 1 outcomes to the \
             report\n"
        ),
        "{omitted}"
    );
    assert!(
        omitted.contains("1 of 2 calls were not compared in full"),
        "{omitted}"
    );

    // An outcome that is only added is no comparison.
    let _loaded = Case::load_file(&recording("counts-nothing", ONE)).expect("the file");
    let mut report = Report::new();
    report.add(Ok(()));
    let panic = catch_unwind(AssertUnwindSafe(|| report.finish())).expect_err("finish must fail");
    let nothing = panic.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        nothing.starts_with(
            "the test made 0 comparisons with recorded values and added 1 outcomes to the \
             report\n"
        ),
        "{nothing}"
    );
    assert!(
        nothing.contains("the test compared nothing with the golden case"),
        "{nothing}"
    );

    // With a mismatch the counts stand once, in the line of the mismatches.
    let one = Case::load_file(&recording("counts-mismatch", ONE)).expect("the file");
    let mut report = Report::new();
    report.add(one.calls[0].compare_result(2_i64));
    let panic = catch_unwind(AssertUnwindSafe(|| report.finish())).expect_err("finish must fail");
    let mismatch = panic.downcast_ref::<String>().cloned().unwrap_or_default();
    assert_eq!(
        mismatch.matches("comparisons with recorded values").count(),
        1,
        "{mismatch}"
    );
    assert!(
        mismatch.starts_with(
            "1 comparisons differ from the Python reference: the test made 1 comparisons \
             with recorded values and added 1 outcomes to the report\n"
        ),
        "{mismatch}"
    );
}
