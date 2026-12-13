//! The depth of the nesting a schema is built through, and the stack it is built on.
//!
//! The port builds a schema by recursion, as pydantic does. pydantic stops at Python's
//! recursion limit (1000 frames) with a `RecursionError`; the port stops earlier with
//! [`SchemaError::Unsupported`], counted in units of nesting: one per type (`list[...]`,
//! `Optional[...]`, `Annotated[...]`, ...), one per item of `Annotated` metadata, and
//! [`CLASS_UNITS`] per class whose schema is built inside another. Measured with
//! pydantic 2.14.4, Python raises from 165 nested `list`s, 99 `Optional[list[...]]`,
//! 67 `Annotated[list[...], Field(min_length=1)]`, 62 models in a chain and 50 classes
//! whose field serializers return the next one: at least 164 units for each kind
//! measured, above [`LIMIT`].
//!
//! Each public entry point builds and generates on a thread of its own with a stack of
//! [`STACK_BYTES`], so the depth the limit allows fits whatever the stack of the calling
//! thread and the build profile.

use std::cell::Cell;

use eos_pydantic::schema::Type;

use crate::error::SchemaError;

/// The most units of nesting a schema is built through.
pub(crate) const LIMIT: usize = 150;

/// The units of a class whose schema is built inside another, or whose built schema is
/// used inside another (with the units it was built through).
pub(crate) const CLASS_UNITS: usize = 3;

/// The stack of the thread each public entry point runs on.
const STACK_BYTES: usize = 64 << 20;

thread_local! {
    /// The units of the nesting the thread builds through now.
    static DEPTH: Cell<usize> = const { Cell::new(0) };
    /// The most units reached since the start of the build of the innermost class.
    static PEAK: Cell<usize> = const { Cell::new(0) };
    /// Whether the thread is one [`on_own_stack`] started.
    static OWN_STACK: Cell<bool> = const { Cell::new(false) };
}

/// A level of nesting, left when dropped.
pub(crate) struct Level(usize);

impl Drop for Level {
    fn drop(&mut self) {
        DEPTH.with(|depth| depth.set(depth.get().saturating_sub(self.0)));
    }
}

fn too_deep() -> SchemaError {
    SchemaError::Unsupported(format!(
        "a declaration nested more than {LIMIT} units deep (pydantic raises RecursionError \
         at a depth that depends on the kind of nesting)"
    ))
}

/// Enters a level of `units`, or refuses one beyond [`LIMIT`].
pub(crate) fn descend(units: usize) -> Result<Level, SchemaError> {
    let depth = DEPTH.with(Cell::get) + units;
    if depth > LIMIT {
        return Err(too_deep());
    }
    DEPTH.with(|d| d.set(depth));
    PEAK.with(|peak| peak.set(peak.get().max(depth)));
    Ok(Level(units))
}

/// Checks that `units` more fit below [`LIMIT`] here, as for the schema of a class built
/// before, which holds that many levels.
pub(crate) fn reach(units: usize) -> Result<(), SchemaError> {
    let depth = DEPTH.with(Cell::get) + units;
    if depth > LIMIT {
        return Err(too_deep());
    }
    PEAK.with(|peak| peak.set(peak.get().max(depth)));
    Ok(())
}

/// Runs the build of a class and returns its result with the units it was built through.
pub(crate) fn measure<T>(build: impl FnOnce() -> T) -> (T, usize) {
    let start = DEPTH.with(Cell::get);
    let outer = PEAK.with(|peak| peak.replace(start));
    let result = build();
    let peak = PEAK.with(|peak| peak.replace(outer.max(peak.get())));
    (result, peak.saturating_sub(start))
}

/// Refuses an annotation nested deeper than the units left, before the recursions over
/// it. The walk keeps its own stack, so any depth of annotation is checked.
pub(crate) fn check_type(annotation: &Type) -> Result<(), SchemaError> {
    let base = DEPTH.with(Cell::get);
    let mut pending: Vec<(&Type, usize)> = vec![(annotation, 1)];
    while let Some((annotation, depth)) = pending.pop() {
        if base + depth > LIMIT {
            return Err(too_deep());
        }
        match annotation {
            Type::Optional(inner)
            | Type::List(inner)
            | Type::Set(inner)
            | Type::FrozenSet(inner)
            | Type::TupleOf(inner) => {
                pending.push((inner, depth + 1));
            }
            // The form with `Any`, built at the same level.
            Type::Bare(form) => pending.push((form, depth)),
            Type::TypeVar(variable) => {
                pending.extend(variable.bound.iter().map(|bound| (bound, depth + 1)));
                pending.extend(variable.constraints.iter().map(|c| (c, depth + 1)));
            }
            Type::Union(members) | Type::Tuple(members) => {
                pending.extend(members.iter().map(|member| (member, depth + 1)));
            }
            Type::Dict(key, value) => {
                pending.push((key, depth + 1));
                pending.push((value, depth + 1));
            }
            Type::Annotated(inner, metadata) => pending.push((inner, depth + 1 + metadata.len())),
            _ => {}
        }
    }
    Ok(())
}

/// Runs `work` on a thread with a stack of [`STACK_BYTES`] and returns its result; runs
/// it on the calling thread when that is such a thread already, or where no thread can be
/// started.
///
/// A panic of `work` (a defect of the port) is raised again on the calling thread.
pub(crate) fn on_own_stack<T: Send, E: Send + From<SchemaError>>(
    work: impl FnOnce() -> Result<T, E> + Send,
) -> Result<T, E> {
    if OWN_STACK.with(Cell::get) {
        return work();
    }
    let mut work = Some(work);
    let mut output = None;
    std::thread::scope(|scope| {
        let (work, output) = (&mut work, &mut output);
        let spawned = std::thread::Builder::new()
            .name("eos-pydantic-schema".to_owned())
            .stack_size(STACK_BYTES)
            .spawn_scoped(scope, move || {
                OWN_STACK.with(|own| own.set(true));
                *output = work.take().map(|work| work());
            });
        if let Ok(handle) = spawned
            && let Err(payload) = handle.join()
        {
            std::panic::resume_unwind(payload);
        }
    });
    match (output, work) {
        (Some(result), _) => result,
        // No thread started: the work runs here.
        (None, Some(work)) => work(),
        // A thread takes the work only to put its result in `output`.
        (None, None) => Err(SchemaError::Unsupported(
            "a generation whose thread ended without a result".to_owned(),
        )
        .into()),
    }
}
