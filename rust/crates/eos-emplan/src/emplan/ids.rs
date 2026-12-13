//! The random source of `core/emplan.py`: `uuid.uuid4()` of
//! `BaseInstruction.accept_resource_id`.
//!
//! The source is an input: [`uuid4`] takes the text from the source set for the current
//! thread by [`with_uuid_source`], else from `eos_coremodel::pydantic::uuid4` (the random
//! source of the standard library). [`with_counted_uuids`] is the sequence the recorder
//! uses (`parity/emplanmodels.py:counted_uuids`), so that a replay derives the same ids.
//! The private `_uuid` of every instance keeps `eos-coremodel`'s own random factory.

use std::cell::RefCell;

/// A source of the text of `str(uuid.uuid4())`.
pub type UuidSource = Box<dyn FnMut() -> String>;

thread_local! {
    static SOURCE: RefCell<Option<UuidSource>> = const { RefCell::new(None) };
}

/// `str(uuid.uuid4())`: the next text of the source of this thread.
#[must_use]
pub fn uuid4() -> String {
    SOURCE.with(|source| match source.borrow_mut().as_mut() {
        Some(next) => next(),
        None => eos_coremodel::pydantic::uuid4(),
    })
}

/// Runs `f` with `source` as the UUID source of this thread, restoring the previous source
/// after (also when `f` panics).
pub fn with_uuid_source<T>(source: UuidSource, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<UuidSource>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            SOURCE.with(|source| *source.borrow_mut() = previous);
        }
    }
    let previous = SOURCE.with(|current| current.borrow_mut().replace(source));
    let _restore = Restore(previous);
    f()
}

/// The text of the `n`-th UUID of the recorder's sequence:
/// `00000000-0000-4000-8000-<n as 12 hex digits>`.
#[must_use]
pub fn counted_uuid(n: u64) -> String {
    format!("00000000-0000-4000-8000-{n:012x}")
}

/// Runs `f` with the recorder's sequence as the UUID source: [`counted_uuid`] of 1, 2, ...
pub fn with_counted_uuids<T>(f: impl FnOnce() -> T) -> T {
    let mut count = 0_u64;
    with_uuid_source(
        Box::new(move || {
            count += 1;
            counted_uuid(count)
        }),
        f,
    )
}

/// Run a REST recording with the reference harness's per-process instruction
/// sequence. The production server continues to draw random UUIDs.
pub fn with_rest_uuids<T>(f: impl FnOnce() -> T) -> T {
    use sha2::{Digest, Sha256};
    let mut n = 0_u64;
    with_uuid_source(
        Box::new(move || {
            n += 1;
            let mut digest = Sha256::digest(format!("eos-parity/plan-instruction/{n}").as_bytes());
            digest[6] = (digest[6] & 15) | 64;
            digest[8] = (digest[8] & 63) | 128;
            let hex = format!("{digest:x}");
            format!(
                "{}-{}-{}-{}-{}",
                &hex[..8],
                &hex[8..12],
                &hex[12..16],
                &hex[16..20],
                &hex[20..32]
            )
        }),
        f,
    )
}
