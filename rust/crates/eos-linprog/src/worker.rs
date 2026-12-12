//! The one thread of the process that calls HiGHS.
//!
//! Counterpart of `_SOLVER_THREAD` in `optimization/search/heatplan.py`: HiGHS keeps
//! thread-local state of its task scheduler. The thread that solves first owns the
//! scheduler, and when that thread ends its worker threads are shut down under every other
//! thread that still solves; solves from several threads at once share that state too. The
//! reference saw this as access violations and gives every solve to one worker that never
//! ends (`scripts/heatplan_stress.py` is its proof). The same C++ code runs here, so this
//! crate does the same: callers on any thread hand their solve to one thread that lives as
//! long as the process, and the solves take turns.
//!
//! On Linux x86-64 the crash did not show when this thread was bypassed: 600 solves from
//! short-lived and concurrent threads (`tests/stress.rs`) ran three times without it, and
//! so did 620 direct calls of scipy's `linprog` from such threads. The reference does not
//! say on which platform it saw the crash. The thread is kept because such a crash depends
//! on platform and timing. The solutions were the same with and without it.

use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel};
use std::thread;

/// A solve, with the channel for its result inside.
type Job = Box<dyn FnOnce() + Send>;

/// The queue of the solver thread. It is never closed: the thread never ends.
static QUEUE: OnceLock<Option<Sender<Job>>> = OnceLock::new();

/// The solver thread could not be started, or it ended because a solve panicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkerUnavailable;

/// Runs `job` on the solver thread and returns its result. Jobs run one after the other in
/// the order they arrive.
pub(crate) fn run<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
) -> Result<T, WorkerUnavailable> {
    let queue = QUEUE
        .get_or_init(|| {
            let (sender, receiver) = channel::<Job>();
            thread::Builder::new()
                .name("eos-linprog-highs".to_owned())
                .spawn(move || {
                    for job in receiver {
                        job();
                    }
                })
                .ok()
                .map(|_| sender)
        })
        .as_ref()
        .ok_or(WorkerUnavailable)?;
    let (reply, result) = channel::<T>();
    queue
        .send(Box::new(move || {
            // The caller may be gone (its thread was cancelled): the result is dropped.
            let _ = reply.send(job());
        }))
        .map_err(|_| WorkerUnavailable)?;
    result.recv().map_err(|_| WorkerUnavailable)
}
