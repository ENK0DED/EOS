//! Deep recursion on a bounded stack.
//!
//! CPython 3.13 loads, compares and prints a `list` nested 9,000 levels deep (`json.loads`
//! raises `RecursionError` below 30,000 levels). Clone, [`py_eq`](crate::value::py_eq) and
//! `repr` of a [`Value`](crate::value::Value) call [`deep`] at each nested container. [`deep`]
//! measures the stack used since the outermost call on this thread and continues on a new
//! thread with a fresh stack once the used part passes a budget: [`CALLER_BUDGET`] on the
//! caller's thread, [`HELPER_BUDGET`] of [`HELPER_STACK`] on a helper.
//!
//! Dropping stays recursive: the drop glue of a `Value` fits 30,000 levels in a 2 MiB stack.
//! Validation and serialization need no helper: a schema has no cycles, JSON input stops at
//! 200 levels and serialization at the recursion guard of pydantic-core (255 levels).
//! `Debug` of a `Value` calls [`deep`] as `repr` does.
//!
//! [`enter`] counts the nested calls CPython counts against its C recursion limit
//! (`_Py_EnterRecursiveCallTstate`: `PyObject_Repr`, `PyObject_RichCompare`, the call of a
//! builtin), across the helper threads of one call. At the top of a script CPython 3.13
//! allows [`C_RECURSION_REMAINING`] of them; one more raises `RecursionError`.

use std::cell::Cell;

use crate::value::PyErrorValue;

/// The bytes of stack the recursion may use on the thread of the caller.
pub const CALLER_BUDGET: usize = 256 << 10;
/// The stack size of a helper thread.
pub const HELPER_STACK: usize = 16 << 20;
/// The bytes of stack the recursion may use on a helper thread.
pub const HELPER_BUDGET: usize = 12 << 20;

thread_local! {
    /// The stack address of the outermost [`deep`] frame on this thread and the budget.
    static SEGMENT: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
    /// Whether this thread is a helper thread of [`deep`].
    static HELPER: Cell<bool> = const { Cell::new(false) };
    /// The calls [`enter`] counts that are running, on this thread and the threads that
    /// started it through [`deep`].
    static ENTERED: Cell<usize> = const { Cell::new(0) };
}

/// The nested calls CPython 3.13 allows a call at the top of a script (`python -c`): of
/// `Py_C_RECURSION_LIMIT` (10,000) the script itself takes one. `repr` of a list nested
/// 9,997 levels deep enters 9,999 times (the builtin, then `PyObject_Repr` of each list and
/// of the item inside); case `pydantic/features/depth/deep_value`.
pub const C_RECURSION_REMAINING: usize = 9_999;

/// A call [`enter`] counts, until it is dropped.
pub(crate) struct Entered;

impl Drop for Entered {
    fn drop(&mut self) {
        ENTERED.with(|entered| entered.set(entered.get().saturating_sub(1)));
    }
}

/// `_Py_EnterRecursiveCallTstate(tstate, where)`: counts a nested call, or raises
/// `RecursionError` "maximum recursion depth exceeded{where}" past
/// [`C_RECURSION_REMAINING`].
pub(crate) fn enter(place: &str) -> Result<Entered, PyErrorValue> {
    let entered = ENTERED.with(Cell::get) + 1;
    if entered > C_RECURSION_REMAINING {
        return Err(PyErrorValue {
            class: "RecursionError".into(),
            message: format!("maximum recursion depth exceeded{place}"),
        });
    }
    ENTERED.with(|cell| cell.set(entered));
    Ok(Entered)
}

/// Resets the segment start when the outermost [`deep`] frame on a thread returns.
struct Outermost;

impl Drop for Outermost {
    fn drop(&mut self) {
        SEGMENT.with(|segment| segment.set(None));
    }
}

/// Runs `f`, on a new thread with a fresh stack when this thread used its budget.
///
/// A panic in `f` continues in the caller with the same payload. If the helper thread cannot
/// be started, `f` runs on this thread.
pub fn deep<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    let marker = 0u8;
    let here = std::ptr::from_ref(&marker).addr();
    let start = SEGMENT.with(Cell::get);
    let Some((base, budget)) = start else {
        let budget = if HELPER.with(Cell::get) {
            HELPER_BUDGET
        } else {
            CALLER_BUDGET
        };
        SEGMENT.with(|segment| segment.set(Some((here, budget))));
        let _outermost = Outermost;
        return f();
    };
    if base.abs_diff(here) <= budget {
        return f();
    }
    let mut slot = Some(f);
    let entered = ENTERED.with(Cell::get);
    let outcome = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(HELPER_STACK)
            .spawn_scoped(scope, || {
                HELPER.with(|helper| helper.set(true));
                ENTERED.with(|cell| cell.set(entered));
                slot.take().map(deep)
            })
            .map(std::thread::ScopedJoinHandle::join)
    });
    match outcome {
        Ok(Ok(Some(result))) => result,
        Ok(Err(payload)) => std::panic::resume_unwind(payload),
        // The helper did not start, so `slot` still holds `f`: the helper takes `f` only once
        // it runs, and then returns the result of `f` or panics.
        Ok(Ok(None)) | Err(_) => match slot {
            Some(f) => f(),
            None => std::process::abort(),
        },
    }
}
