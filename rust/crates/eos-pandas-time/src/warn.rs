//! `warnings.warn` of the ported code, and `warnings.catch_warnings(record=True)` with the
//! filter `"always"` around a call.
//!
//! The warnings go to the innermost [`catch`] of the thread; without one they are dropped,
//! as a caller that does not look at them would not see them either.

use std::cell::RefCell;

/// A warning pandas issues.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    /// `type(warning).__name__`: `UserWarning`, `Pandas4Warning`.
    pub category: &'static str,
    /// `str(warning)`.
    pub message: String,
}

thread_local! {
    static CAUGHT: RefCell<Option<Vec<Warning>>> = const { RefCell::new(None) };
}

/// `warnings.warn(message, category)`.
pub fn warn(category: &'static str, message: impl Into<String>) {
    CAUGHT.with(|caught| {
        if let Some(list) = caught.borrow_mut().as_mut() {
            list.push(Warning {
                category,
                message: message.into(),
            });
        }
    });
}

/// Runs `f` and returns its result with the warnings it issued, in order.
pub fn catch<R>(f: impl FnOnce() -> R) -> (R, Vec<Warning>) {
    let outer = CAUGHT.with(|caught| caught.borrow_mut().replace(Vec::new()));
    let result = f();
    let warnings = CAUGHT.with(|caught| {
        let mut slot = caught.borrow_mut();
        let mine = slot.take().unwrap_or_default();
        *slot = outer;
        mine
    });
    (result, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_catches_keep_their_own_warnings() {
        warn("UserWarning", "dropped");
        let (((), inner), outer) = catch(|| {
            warn("UserWarning", "first");
            let caught = catch(|| warn("Pandas4Warning", "second"));
            warn("UserWarning", "third");
            caught
        });
        assert_eq!(inner.len(), 1);
        assert_eq!(inner[0].message, "second");
        let messages: Vec<&str> = outer.iter().map(|w| w.message.as_str()).collect();
        assert_eq!(messages, ["first", "third"]);
    }
}
