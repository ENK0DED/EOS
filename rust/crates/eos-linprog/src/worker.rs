//! The one thread of the process that calls HiGHS.
//!
//! Counterpart of `_SOLVER_THREAD` in `optimization/search/heatplan.py`, a
//! `ThreadPoolExecutor(max_workers=1)` that runs every solve. HiGHS keeps its task scheduler
//! per thread (`highs/parallel/HighsTaskExecutor.{h,cpp}`): a `thread_local`
//! `ExecutorHandle`, which `Highs::run` fills on its thread with a new scheduler and its own
//! worker threads (`highs::parallel::initialize_scheduler`, called at `Highs.cpp:843` before
//! presolve and at `Highs.cpp:1072`; `(hardware_concurrency() + 1) / 2` threads by default,
//! `HighsParallel.h:20-28`). When that thread ends, the destructor of the handle stops the
//! workers, detaches them and the last of them frees the scheduler. So every thread that
//! solves starts a pool of worker threads, and every thread that ends after a solve tears
//! one down while its workers may still run; threads that solve at the same time run
//! separate pools. The reference reports access violations from solves on short-lived
//! threads and gives every solve to one worker that never ends
//! (`scripts/heatplan_stress.py` is its proof). The same C++ code runs here, so this crate
//! does the same: callers on any thread hand their solve to one thread that lives as long
//! as the process, the solves take turns, and HiGHS keeps one scheduler for the process.
//!
//! On Linux x86-64 the crash did not show when this thread was bypassed: 600 solves from
//! short-lived and concurrent threads (`tests/stress.rs`) ran three times without it, and
//! so did 620 direct calls of scipy's `linprog` from such threads. The reference does not
//! say on which platform it saw the crash ("access violation" is the Windows name). On
//! Windows the handle is a `static thread_local` at file scope of `HighsTaskExecutor.cpp`
//! that a function returns (`HighsTaskExecutor.cpp:13-23`); elsewhere it is a static
//! `thread_local` member of the class. The thread is kept because such a crash depends on
//! platform and timing. The solutions were the same with and without it.
//!
//! A job that panics, with the default panic strategy (`panic = "unwind"`), does not end
//! the thread: the panic is caught on the thread, its caller gets [`WorkerError::Panicked`]
//! and the next job runs as usual, as an exception of a job does not end the worker of a
//! Python executor. With `panic = "abort"` in the profile of the binary a panicking job
//! ends the whole process (exit by `SIGABRT`, code 134 in a shell), where Python's executor
//! survives the exception of its job. A thread that could not be started is not
//! remembered: the next call tries again.

use std::any::Any;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::mpsc::{SendError, Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::thread;

/// A solve, with the channel for its result inside.
type Job = Box<dyn FnOnce() + Send>;

/// Why a job did not return its result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WorkerError {
    /// The solver thread could not be started, or it ended.
    Unavailable,
    /// The job panicked on the solver thread; the text of the panic.
    Panicked(String),
}

/// A thread that runs jobs one after the other, started on the first job.
struct Worker {
    /// The queue of the thread, None until it runs. It is never closed: the thread never
    /// ends.
    queue: Mutex<Option<Sender<Job>>>,
    /// Starts the thread and returns its queue.
    start: fn() -> io::Result<Sender<Job>>,
}

/// Starts the solver thread.
fn start_solver_thread() -> io::Result<Sender<Job>> {
    let (sender, receiver) = channel::<Job>();
    thread::Builder::new()
        .name("eos-linprog-highs".to_owned())
        .spawn(move || {
            for job in receiver {
                job();
            }
        })?;
    Ok(sender)
}

/// The solver thread of the process.
static SOLVER: Worker = Worker {
    queue: Mutex::new(None),
    start: start_solver_thread,
};

/// Returns the text of a panic.
fn panic_text(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without text".to_owned())
}

impl Worker {
    /// Returns the queue of the thread, starting the thread if it does not run yet.
    fn queue(&self) -> Result<Sender<Job>, WorkerError> {
        // The lock guards a plain Option, which no panic leaves half written.
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        if queue.is_none() {
            *queue = Some((self.start)().map_err(|_| WorkerError::Unavailable)?);
        }
        queue.clone().ok_or(WorkerError::Unavailable)
    }

    /// Runs `job` on the thread and returns its result. Jobs run one after the other in
    /// the order they arrive.
    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, WorkerError> {
        let (reply, result) = channel::<thread::Result<T>>();
        self.queue()?
            .send(Box::new(move || {
                // Unwind safety, for the two jobs of the crate (`linprog::linprog` and
                // `linprog::effective_options`; tests add their own): each owns everything
                // it touches (its model and bounds, or its options, are moved in and
                // consumed; the result it builds is returned), so after a
                // panic nothing of it is seen again but its drop during the unwinding. A
                // job in general could capture shared state; these do not. HiGHS is not
                // re-entered then: the only Rust code the shim calls
                // (`highs::receive_text`) aborts instead of unwinding, so a panic can only
                // start in Rust code before or after a call of the shim, never inside
                // HiGHS, and no drop of these jobs calls HiGHS. The next job starts after
                // `catch_unwind` has returned. Under `panic = "abort"` nothing is caught:
                // the process ends.
                let outcome = panic::catch_unwind(AssertUnwindSafe(job));
                // The caller may be gone (its thread was cancelled): the result is dropped
                // here, except a panic, whose drop could panic again and end the thread.
                if let Err(SendError(Err(payload))) = reply.send(outcome) {
                    std::mem::forget(payload);
                }
            }))
            .map_err(|_| WorkerError::Unavailable)?;
        match result.recv() {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(payload)) => Err(WorkerError::Panicked(panic_text(payload.as_ref()))),
            Err(_) => Err(WorkerError::Unavailable),
        }
    }
}

/// Runs `job` on the solver thread and returns its result. Jobs run one after the other in
/// the order they arrive.
///
/// # Errors
///
/// [`WorkerError::Panicked`] if the job panicked, [`WorkerError::Unavailable`] if the thread
/// could not be started (the next call tries again).
pub(crate) fn run<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
) -> Result<T, WorkerError> {
    SOLVER.run(job)
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    use super::{Job, SOLVER, Worker, WorkerError, start_solver_thread};

    #[test]
    fn a_panicking_job_leaves_the_thread_serving() {
        let before = SOLVER.run(|| thread::current().id());
        let panicked = SOLVER.run(|| -> u8 { panic!("a test panic") });
        assert_eq!(
            panicked,
            Err(WorkerError::Panicked("a test panic".to_owned()))
        );
        let formatted = SOLVER.run(|| -> u8 { panic!("{} panic", "a formatted") });
        assert_eq!(
            formatted,
            Err(WorkerError::Panicked("a formatted panic".to_owned()))
        );
        // A panic with a text built at run time carries a String.
        let built = SOLVER.run(|| -> u8 { std::panic::panic_any(String::from("a String panic")) });
        assert_eq!(
            built,
            Err(WorkerError::Panicked("a String panic".to_owned()))
        );
        let other = SOLVER.run(|| -> u8 { std::panic::panic_any(42_u32) });
        assert_eq!(
            other,
            Err(WorkerError::Panicked("a panic without text".to_owned()))
        );
        let after = SOLVER.run(|| thread::current().id());
        assert!(before.is_ok());
        assert_eq!(
            before, after,
            "the same thread serves before and after the panic"
        );
        assert_ne!(after, Ok(thread::current().id()));
    }

    /// The number of starts of the worker of `a_failed_start_is_tried_again`.
    static STARTS: AtomicUsize = AtomicUsize::new(0);

    /// Fails the first start, then starts a thread like the solver thread.
    fn fail_first_start() -> io::Result<std::sync::mpsc::Sender<Job>> {
        if STARTS.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(io::Error::other("no thread for the test"));
        }
        start_solver_thread()
    }

    /// Starts a thread that takes one job off its queue and drops it without running it.
    fn drop_the_first_job() -> io::Result<std::sync::mpsc::Sender<Job>> {
        let (sender, receiver) = std::sync::mpsc::channel::<Job>();
        thread::spawn(move || drop(receiver.recv()));
        Ok(sender)
    }

    #[test]
    fn a_job_that_is_dropped_unrun_is_reported() {
        let worker = Worker {
            queue: Mutex::new(None),
            start: drop_the_first_job,
        };
        assert_eq!(worker.run(|| 1), Err(WorkerError::Unavailable));
        // The thread has ended: the queue refuses the next job.
        assert_eq!(worker.run(|| 2), Err(WorkerError::Unavailable));
    }

    #[test]
    fn a_failed_start_is_tried_again() {
        let worker = Worker {
            queue: Mutex::new(None),
            start: fail_first_start,
        };
        assert_eq!(worker.run(|| 1), Err(WorkerError::Unavailable));
        assert_eq!(worker.run(|| 2), Ok(2));
        assert_eq!(worker.run(|| 3), Ok(3));
        assert_eq!(
            STARTS.load(Ordering::SeqCst),
            2,
            "started once more, then kept"
        );
    }
}
