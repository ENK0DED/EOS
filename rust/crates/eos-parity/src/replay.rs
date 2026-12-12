//! What a test has replayed of the cases it loaded.
//!
//! A test that loads a case and compares one call of it, or none, proves little. So
//! loading a case registers its calls for the thread of the test, each comparison that
//! passed ticks its part of a call off, and [`crate::Report::finish`] fails unless every
//! call of every loaded case was compared in full or skipped with a reason.
//!
//! What a thread has to prove does not belong to a [`crate::Report`] value: a case can be
//! loaded before the report exists. So nothing but `finish` takes it away: not a report
//! that is dropped, and not one that is dropped while a panic unwinds either, because the
//! test can catch that panic and go on. A test that ends with a panic leaves what it had
//! to prove behind for its thread. The test runner of the pinned toolchain gives every
//! test a thread of its own (measured, also with `--test-threads=1`), so nothing of it
//! reaches another test; a runner that puts several tests on one thread would fail the
//! next one for it.
//!
//! The calls of a case belong to the **recording** that was loaded: the text of the file.
//! A case that is loaded again from the same text shares the progress; another text with
//! the name of a loaded case is refused, so one recording cannot tick the calls of
//! another one off. A call knows the registration it came from: a call of a case that was
//! only inspected, or of one that a `finish` has judged already, ticks nothing off.
//!
//! All of it is filed for the thread that loaded the case, in one place for all threads.
//! A comparison on another thread counts for the thread that loaded the case, and one
//! that failed also for the thread that made it, so that the `finish` of either fails.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::thread::ThreadId;

use crate::Mismatch;

/// Where the comparisons of a call are noted: the thread that loaded its case and the
/// registration of the recording, if the case was loaded for a replay.
///
/// It is no part of what was recorded: two calls are equal wherever they were loaded.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Place {
    owner: ThreadId,
    registration: Option<u64>,
}

impl PartialEq for Place {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Place {
    /// Returns the place of a call that this thread loaded without registering it.
    pub(crate) fn inspected() -> Self {
        Self {
            owner: std::thread::current().id(),
            registration: None,
        }
    }
}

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
    /// The number of this registration, which the calls of the loaded case carry.
    registration: u64,
    /// The text of the case file: the recording these calls belong to.
    content: String,
    expected: Vec<Expected>,
    seen: Vec<Seen>,
}

impl Progress {
    fn new(registration: u64, content: &str, expected: Vec<Expected>) -> Self {
        let seen = expected.iter().map(|_| Seen::default()).collect();
        Self {
            registration,
            content: content.to_owned(),
            expected,
            seen,
        }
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

/// What every thread loaded and compared since its last `finish`.
static REPLAYS: LazyLock<Mutex<HashMap<ThreadId, Replay>>> = LazyLock::new(Mutex::default);

/// The number of the next registration. Numbers are not used again, so a call of a case
/// that was judged cannot tick the calls of a later registration off.
static NEXT_REGISTRATION: AtomicU64 = AtomicU64::new(0);

/// Runs a function on what every thread loaded and compared.
fn with_replays<T>(function: impl FnOnce(&mut HashMap<ThreadId, Replay>) -> T) -> T {
    // Nothing panics while it holds the lock; if something did, the data is still whole.
    let mut replays = REPLAYS.lock().unwrap_or_else(PoisonError::into_inner);
    function(&mut replays)
}

/// Registers a case that this thread loaded, with the text of its file and what a replay
/// of each call has to compare, and returns the place of its calls. A case that is loaded
/// again from the same text keeps what was ticked off.
///
/// # Errors
///
/// If the thread has loaded another text under the name of the case since its last
/// `finish`: the calls of two recordings cannot be told apart by the name.
pub(crate) fn register(
    case: &str,
    content: &str,
    expected: Vec<Expected>,
) -> Result<Place, String> {
    let owner = std::thread::current().id();
    let registration = with_replays(|replays| {
        let replay = replays.entry(owner).or_default();
        match replay.cases.get(case) {
            Some(progress) if progress.content == content => Ok(progress.registration),
            Some(_) => Err(format!(
                "another recording of the case {case:?} is loaded already: a test replays \
                 one recording of a case, and this file has another content"
            )),
            None => {
                let registration = NEXT_REGISTRATION.fetch_add(1, Ordering::Relaxed);
                let progress = Progress::new(registration, content, expected);
                replay.cases.insert(case.to_owned(), progress);
                Ok(registration)
            }
        }
    })?;
    Ok(Place {
        owner,
        registration: Some(registration),
    })
}

/// Runs a function on what was seen of a call, if its registration is still open.
fn seen<T>(
    place: Place,
    case: &str,
    index: usize,
    function: impl FnOnce(&mut Seen) -> T,
) -> Option<T> {
    let registration = place.registration?;
    with_replays(|replays| {
        replays
            .get_mut(&place.owner)
            .and_then(|replay| replay.cases.get_mut(case))
            .filter(|progress| progress.registration == registration)
            .and_then(|progress| progress.seen.get_mut(index))
            .map(function)
    })
}

/// Counts a comparison with a recorded value, and keeps its mismatch: for the thread that
/// loaded the case and for this one.
fn count(place: Place, mismatch: Option<&Mismatch>) {
    let current = std::thread::current().id();
    with_replays(|replays| {
        for thread in [
            Some(place.owner),
            (current != place.owner).then_some(current),
        ] {
            let Some(thread) = thread else { continue };
            let replay = replays.entry(thread).or_default();
            replay.compared += 1;
            replay.failed.extend(mismatch.cloned());
        }
    });
}

/// Ticks off a call that the test skips with a reason.
pub(crate) fn skipped(place: Place, case: &str, index: usize) {
    seen(place, case, index, |seen| seen.skipped = true);
}

/// Ticks off one entry of a result that is a dict, which the test skips with a reason.
pub(crate) fn skipped_entry(place: Place, case: &str, index: usize, key: &str) {
    seen(place, case, index, |seen| {
        seen.entries.insert(key.to_owned());
    });
}

/// Counts a comparison with a recorded value that passed, and ticks its part of the call
/// off.
pub(crate) fn passed(place: Place, case: &str, index: usize, part: Part) {
    count(place, None);
    seen(place, case, index, |seen| match part {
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
pub(crate) fn failed(place: Place, mismatch: &Mismatch) {
    count(place, Some(mismatch));
}

/// Notes that the test read the aliases of a call.
pub(crate) fn read_aliases(place: Place, case: &str, index: usize) {
    seen(place, case, index, |seen| seen.aliases = true);
}

/// Returns whether the test read the aliases of a call. A call without an open
/// registration (its case was loaded with `Case::inspect`, or a `finish` has judged it)
/// counts as read.
pub(crate) fn has_read_aliases(place: Place, case: &str, index: usize) -> bool {
    seen(place, case, index, |seen| seen.aliases).unwrap_or(true)
}

/// Forgets what this thread loaded and compared, and returns it: a line for each case
/// with calls that were not compared in full, the number of comparisons and those that
/// failed.
pub(crate) fn take() -> Taken {
    let current = std::thread::current().id();
    let replay = with_replays(|replays| replays.remove(&current)).unwrap_or_default();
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
