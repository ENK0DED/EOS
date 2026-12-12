//! What a test has replayed of the cases it loaded.
//!
//! A test that loads a case and compares one call of it, or none, proves little. So
//! loading a case registers its calls for the thread of the test, each comparison that
//! passed ticks its part of a call off, and [`crate::Report::finish`] fails unless every
//! call of every loaded case was compared in full or skipped with a reason.
//!
//! What a thread has to prove does not belong to a [`crate::Report`] value: a case can be
//! loaded before the report exists. So nothing but `finish` takes it away. A report that
//! is dropped without `finish` leaves it where it is (the next `finish` on the thread
//! still fails for it), unless the thread is panicking: then the test has failed, and
//! what it left must not fail another test that runs on the same thread later.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use crate::Mismatch;

/// What a replay of one call has to compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Expected {
    /// The label of the call.
    pub(crate) label: String,
    /// The keys of a result that is a dict: comparing each of them is comparing the result.
    pub(crate) entries: Vec<String>,
    /// The arguments the call changed.
    pub(crate) changed: Vec<String>,
}

/// What a test compared of one call.
#[derive(Default)]
struct Seen {
    skipped: bool,
    outcome: bool,
    entries: BTreeSet<String>,
    after: BTreeSet<String>,
    aliases: bool,
}

/// The calls of one loaded case and what the test compared of them.
struct Progress {
    expected: Vec<Expected>,
    seen: Vec<Seen>,
}

impl Progress {
    fn new(expected: Vec<Expected>) -> Self {
        let seen = expected.iter().map(|_| Seen::default()).collect();
        Self { expected, seen }
    }

    /// Returns what the test did not compare of a call, empty if nothing is missing.
    fn missing(&self, index: usize) -> Vec<String> {
        let (expected, seen) = (&self.expected[index], &self.seen[index]);
        if seen.skipped {
            return Vec::new();
        }
        let mut missing = Vec::new();
        let entries: Vec<&String> = expected
            .entries
            .iter()
            .filter(|key| !seen.entries.contains(*key))
            .collect();
        if !seen.outcome && (expected.entries.is_empty() || !entries.is_empty()) {
            if seen.entries.is_empty() {
                missing.push("the result".to_owned());
            } else {
                missing.push(format!("the result entries {entries:?}"));
            }
        }
        for name in &expected.changed {
            if !seen.after.contains(name) {
                missing.push(format!("the changed argument {name:?}"));
            }
        }
        missing
    }
}

/// What the comparisons of a call tick off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Part {
    /// The whole result or the exception.
    Outcome,
    /// One entry of a result that is a dict.
    Entry(String),
    /// An argument as it was after the call.
    After(String),
}

/// What the tests of a thread loaded and compared since the last `finish`.
#[derive(Default)]
struct Replay {
    /// The loaded cases by name.
    cases: BTreeMap<String, Progress>,
    /// The number of comparisons with recorded values, passed or failed.
    compared: usize,
    /// The comparisons with recorded values that failed.
    failed: Vec<Mismatch>,
}

/// What `finish` judges a test by.
pub(crate) struct Taken {
    /// A line for each case with calls that were not compared in full.
    pub(crate) unreplayed: Vec<String>,
    /// The number of comparisons with recorded values, passed or failed.
    pub(crate) compared: usize,
    /// The comparisons with recorded values that failed.
    pub(crate) failed: Vec<Mismatch>,
}

thread_local! {
    static REPLAY: RefCell<Replay> = RefCell::new(Replay::default());
}

/// Registers a loaded case with what a replay of each call has to compare. A case that is
/// loaded again keeps what was ticked off.
pub(crate) fn register(case: &str, expected: Vec<Expected>) {
    REPLAY.with_borrow_mut(|replay| match replay.cases.get(case) {
        Some(progress) if progress.expected == expected => {}
        _ => {
            replay
                .cases
                .insert(case.to_owned(), Progress::new(expected));
        }
    });
}

fn tick(case: &str, index: usize, tick: impl FnOnce(&mut Seen)) {
    REPLAY.with_borrow_mut(|replay| {
        if let Some(seen) = replay
            .cases
            .get_mut(case)
            .and_then(|progress| progress.seen.get_mut(index))
        {
            tick(seen);
        }
    });
}

/// Ticks off a call that the test skips with a reason.
pub(crate) fn skipped(case: &str, index: usize) {
    tick(case, index, |seen| seen.skipped = true);
}

/// Ticks off one entry of a result that is a dict, which the test skips with a reason.
pub(crate) fn skipped_entry(case: &str, index: usize, key: &str) {
    tick(case, index, |seen| {
        seen.entries.insert(key.to_owned());
    });
}

/// Counts a comparison with a recorded value that passed, and ticks its part of the call
/// off.
pub(crate) fn passed(case: &str, index: usize, part: Part) {
    REPLAY.with_borrow_mut(|replay| replay.compared += 1);
    tick(case, index, |seen| match part {
        Part::Outcome => seen.outcome = true,
        Part::Entry(key) => {
            seen.entries.insert(key);
        }
        Part::After(name) => {
            seen.after.insert(name);
        }
    });
}

/// Counts and keeps a comparison with a recorded value that failed. It ticks nothing off.
pub(crate) fn failed(mismatch: &Mismatch) {
    REPLAY.with_borrow_mut(|replay| {
        replay.compared += 1;
        replay.failed.push(mismatch.clone());
    });
}

/// Notes that the test read the aliases of a call.
pub(crate) fn read_aliases(case: &str, index: usize) {
    tick(case, index, |seen| seen.aliases = true);
}

/// Returns whether the test read the aliases of a call. A call of a case that is not
/// registered (it was loaded with `Case::inspect`) counts as read.
pub(crate) fn has_read_aliases(case: &str, index: usize) -> bool {
    REPLAY.with_borrow(|replay| {
        replay
            .cases
            .get(case)
            .and_then(|progress| progress.seen.get(index))
            .is_none_or(|seen| seen.aliases)
    })
}

/// Forgets what this thread loaded and compared, and returns it: a line for each case
/// with calls that were not compared in full, the number of comparisons and those that
/// failed.
pub(crate) fn take() -> Taken {
    let replay = REPLAY.take();
    let mut unreplayed = Vec::new();
    for (case, progress) in &replay.cases {
        let open: Vec<(usize, Vec<String>)> = (0..progress.expected.len())
            .map(|index| (index, progress.missing(index)))
            .filter(|(_, missing)| !missing.is_empty())
            .collect();
        if let Some((first, missing)) = open.first() {
            unreplayed.push(format!(
                "{case}: {} of {} calls were not compared in full, the first is call {first} \
                 ({:?}): {} not compared",
                open.len(),
                progress.expected.len(),
                progress.expected[*first].label,
                missing.join(", ")
            ));
        }
    }
    Taken {
        unreplayed,
        compared: replay.compared,
        failed: replay.failed,
    }
}
