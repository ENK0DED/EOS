//! What a message says of an answer from outside: kind, position and size, never the text.
//!
//! The reference quotes damaged entries whole. An entry of Home Assistant can hold an
//! address, and an answer can hold thousands of damaged entries, one message each. Here a
//! message names an entry by its place in the answer, and only the first ones singly.

use eos_log::Level;
use eos_pydantic::value::Value;

use crate::DataError;

/// The damaged entries of one answer that are named one by one.
pub const NAMED: usize = 5;

/// The kind and the size of a value (`dict of size 3`, `str of size 12`, `float`).
#[must_use]
pub fn kind(value: &Value) -> String {
    let size = match value {
        Value::Dict(dict) => dict.len(),
        Value::List(items) | Value::Tuple(items) => items.len(),
        Value::Str(text) => text.chars().count(),
        _ => return value.type_name(),
    };
    format!("{} of size {size}", value.type_name())
}

/// Why an entry is damaged. A `KeyError` names the missing key and a `TypeError` the types;
/// any other error can quote the value, so only its class is told.
#[must_use]
pub fn reason(error: &DataError) -> String {
    if error.is_key_error() || error.is_type_error() {
        format!("{}: {}", error.class, error.py_str())
    } else {
        error.class.clone()
    }
}

/// Logs the damaged entries of one answer: the first [`NAMED`] by their position, then, when
/// it is dropped, one message with their number if there were more.
pub struct Skipped {
    level: Level,
    module: &'static str,
    /// `Skipping malformed forecast entry`: the message up to the position.
    message: &'static str,
    count: usize,
}

impl Skipped {
    /// Nothing skipped yet.
    #[must_use]
    pub fn new(level: Level, module: &'static str, message: &'static str) -> Self {
        Self {
            level,
            module,
            message,
            count: 0,
        }
    }

    /// The entry at `index` (from 0) is skipped because of `error`. `value` is what is
    /// damaged: the entry or its time stamp.
    #[track_caller]
    pub fn entry(&mut self, index: usize, value: &Value, error: &DataError) {
        self.count += 1;
        if self.count <= NAMED {
            eos_log::log(
                self.level,
                self.module,
                format_args!(
                    "{} at index {index} ({}): {}",
                    self.message,
                    kind(value),
                    reason(error)
                ),
            );
        }
    }
}

impl Drop for Skipped {
    fn drop(&mut self) {
        if self.count > NAMED {
            eos_log::log(
                self.level,
                self.module,
                format_args!(
                    "{}: {} in this answer, the first {NAMED} are named above.",
                    self.message, self.count
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_named_by_position_and_then_counted() {
        let secret = Value::from("Main Street 1");
        let error = DataError::value("Unable to parse string [Main Street 1]");
        for (count, lines) in [(0, 0), (1, 1), (NAMED, NAMED), (8192, NAMED + 1)] {
            let ((), logged) = eos_log::capture(Level::Debug, || {
                let mut skipped = Skipped::new(Level::Warning, "a", "Skipping entry");
                for index in 0..count {
                    skipped.entry(index, &secret, &error);
                }
            });
            assert_eq!(logged.len(), lines, "{count}");
            assert!(logged.iter().all(|e| !e.message.contains("Main")));
            if lines > 0 {
                assert_eq!(
                    logged[0].message,
                    "Skipping entry at index 0 (str of size 13): ValueError"
                );
            }
            if lines > NAMED {
                assert_eq!(
                    logged[NAMED].message,
                    "Skipping entry: 8192 in this answer, the first 5 are named above."
                );
            }
        }
        assert_eq!(reason(&DataError::key("watts")), "KeyError: 'watts'");
        assert_eq!(kind(&Value::List(vec![secret])), "list of size 1");
        assert_eq!(kind(&Value::None), "NoneType");
    }
}
