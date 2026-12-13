//! Deep recursion on a bounded stack.
//!
//! CPython 3.13 loads, compares and prints a `list` nested 9,000 levels deep (`json.loads`
//! raises `RecursionError` below 30,000 levels). Clone, [`py_eq`](crate::value::py_eq) and
//! `repr` of a [`Value`](crate::value::Value) call [`deep`] at each nested container. [`deep`]
//! measures the stack used since the outermost call on this thread and continues on a new
//! thread with a fresh stack once the used part passes a budget: [`CALLER_BUDGET`] on the
//! caller's thread, [`HELPER_BUDGET`] of [`HELPER_STACK`] on a helper.
//!
//! Dropping a `Value` stays recursive (the type has no `Drop` impl): its drop glue releases
//! on a 2 MiB stack a dict nested 21,785 levels deep (`{"a": ...}`; one more level overflows
//! it) and a list, tuple, set or frozenset nested 43,573 levels deep (measured on the test
//! profile). JSON input cannot reach these depths (jiter stops at 200 levels) and
//! `json.loads` neither; a direct caller can build such a value, or hand it in under
//! `Any`. [`drop_deep`] releases a value of any depth without recursion. The crate holds
//! the owned values it creates or takes and lets go of in one guard, `Releasing` (a value, a
//! list of values or of named values, a dict), which releases them through [`drop_deep`]
//! on every exit, `?` included: the state an assignment replaces and its scratch copies,
//! the inputs and outputs of before validators, the fields built before a private factory
//! or a default factory fails, the values `model_construct` ignores, the entries and
//! partial outputs of a dump, an item a set refuses or already holds, a dict value
//! replaced. Test `deep_release` runs each of these at 30,000 levels on a 2 MiB stack.
//! Validation and serialization need no helper: a schema has no cycles, JSON input stops at
//! 200 levels and serialization at the recursion guard of pydantic-core (255 levels).
//! `Debug` of a `Value` calls [`deep`] as `repr` does.
//!
//! [`enter`] counts the nested calls CPython counts against its C recursion limit
//! (`_Py_EnterRecursiveCallTstate`: `PyObject_Repr`, `PyObject_RichCompare`, the call of a
//! builtin), across the helper threads of one call. At the top of a script CPython 3.13
//! allows [`C_RECURSION_REMAINING`] of them; one more raises `RecursionError`.

use std::cell::Cell;

use crate::value::{PyErrorValue, Value};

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

/// Levels a caller has open around a call of the crate, counted by [`enter`] until it is
/// dropped.
pub(crate) struct Opened(usize);

impl Drop for Opened {
    fn drop(&mut self) {
        ENTERED.with(|entered| entered.set(entered.get().saturating_sub(self.0)));
    }
}

/// Counts `levels` nested calls as running, at most [`C_RECURSION_REMAINING`] (where the
/// first [`enter`] raises): the levels Python has open where the caller's call runs, a
/// validator or a `__repr__` inside other calls.
pub(crate) fn open_levels(levels: usize) -> Opened {
    let levels = levels.min(C_RECURSION_REMAINING);
    ENTERED.with(|entered| entered.set(entered.get() + levels));
    Opened(levels)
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

/// Releases the inputs that line errors hold (copies of the input) through [`drop_deep`].
pub(crate) fn drop_lines(lines: Vec<crate::errors::LineError>) {
    for line in lines {
        drop_deep(line.input);
    }
}

/// What [`Releasing`] holds: an owned value, list of values, dict or list of named values
/// that can be released without recursion, and an empty one to leave behind.
pub(crate) trait Release: Sized {
    /// An empty value, which releases nothing.
    fn empty() -> Self;
    /// Releases the value through [`drop_deep`].
    fn release(self);
}

impl Release for Value {
    fn empty() -> Self {
        Value::None
    }
    fn release(self) {
        drop_deep(self);
    }
}

impl Release for Vec<Value> {
    fn empty() -> Self {
        Vec::new()
    }
    fn release(self) {
        self.into_iter().for_each(drop_deep);
    }
}

impl Release for crate::value::Dict {
    fn empty() -> Self {
        crate::value::Dict::new()
    }
    fn release(self) {
        drop_deep(Value::Dict(self));
    }
}

impl Release for Vec<(String, Value)> {
    fn empty() -> Self {
        Vec::new()
    }
    fn release(self) {
        for (_, value) in self {
            drop_deep(value);
        }
    }
}

impl Release for Vec<(Value, Value)> {
    fn empty() -> Self {
        Vec::new()
    }
    fn release(self) {
        for (key, value) in self {
            drop_deep(key);
            drop_deep(value);
        }
    }
}

impl<T: Release> Release for Option<T> {
    fn empty() -> Self {
        None
    }
    fn release(self) {
        if let Some(value) = self {
            value.release();
        }
    }
}

/// The one guard of the owned values the crate creates or takes and lets go of: what it
/// holds is released through [`drop_deep`] when it goes out of scope, on every exit of the
/// function (`?` included), unless [`Releasing::take`] hands it on.
pub(crate) struct Releasing<T: Release = Value>(T);

impl<T: Release> Releasing<T> {
    /// Holds `value`.
    pub(crate) fn new(value: T) -> Self {
        Self(value)
    }

    /// The value held.
    pub(crate) fn get(&self) -> &T {
        &self.0
    }

    /// The value held, to change in place.
    pub(crate) fn get_mut(&mut self) -> &mut T {
        &mut self.0
    }

    /// Holds `value` and releases the value it held.
    pub(crate) fn replace(&mut self, value: T) {
        std::mem::replace(&mut self.0, value).release();
    }

    /// The value, no longer released here.
    pub(crate) fn take(mut self) -> T {
        std::mem::replace(&mut self.0, T::empty())
    }
}

impl<T: Release> Drop for Releasing<T> {
    fn drop(&mut self) {
        std::mem::replace(&mut self.0, T::empty()).release();
    }
}

/// Releases `old` through [`drop_deep`] after `slot` takes `new`: an assignment that
/// replaces an owned value.
pub(crate) fn replace_released<T: Release>(slot: &mut T, new: T) {
    std::mem::replace(slot, new).release();
}

/// Releases `value` without recursion, at any depth: the containers inside are emptied one
/// by one before they are dropped (the items of lists, tuples, sets and frozensets, the keys
/// and values of dicts, the field, extra and private values of models), so no drop nests in
/// another. An extension object is released by its own drop.
pub fn drop_deep(value: Value) {
    let mut pending = vec![value];
    while let Some(mut value) = pending.pop() {
        match &mut value {
            Value::List(items)
            | Value::Tuple(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => {
                pending.append(items);
            }
            Value::Dict(dict) => {
                for (key, item) in std::mem::take(dict).into_pairs() {
                    pending.push(key);
                    pending.push(item);
                }
            }
            Value::Model(model) => {
                let lists = [
                    std::mem::take(&mut model.dict),
                    model.extra.take().unwrap_or_default(),
                    model.private.take().unwrap_or_default(),
                ];
                pending.extend(lists.into_iter().flatten().map(|(_, item)| item));
            }
            _ => {}
        }
    }
}
